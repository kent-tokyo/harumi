//! Digital signature verification for PDFs.
//!
//! This module provides complete signature verification for PKCS#7-signed PDFs,
//! including cryptographic validation and certificate extraction.

use lopdf::{Dictionary, Object};

use crate::{Document, Result};

/// Read a PDF string entry (`/Key (value)`) from a dictionary as a `String`.
///
/// Returns `None` when the key is absent or not a string object.
fn dict_string(dict: &Dictionary, key: &[u8]) -> Option<String> {
    match dict.get(key) {
        Ok(Object::String(bytes, _)) => Some(String::from_utf8_lossy(bytes).to_string()),
        _ => None,
    }
}

/// Information about a PDF signature field.
///
/// Returned by [`Document::verify_signatures`].
#[derive(Clone, Debug)]
pub struct SignatureInfo {
    /// The signature field name (from `/T` in the signature dictionary).
    pub field_name: String,
    /// Signer name from the signature's `/Name` entry, or else the signing
    /// certificate's subject common name (CN), if available.
    pub signer_name: Option<String>,
    /// Signing time from the signature dictionary's `/M` entry, if available.
    pub signing_time: Option<String>,
    /// Whether the signature is cryptographically valid: the `/ByteRange` covers the
    /// whole file except `/Contents`, its SHA-256 digest matches the signed
    /// `messageDigest`, and the RSA PKCS#1 v1.5 signature verifies against the
    /// certificate embedded in the CMS blob.
    ///
    /// The certificate itself is **not** checked against any trust anchor,
    /// revocation list or validity period; callers that need signer trust must
    /// validate the certificate chain separately.
    pub is_valid: bool,
    /// Reason for signing, from the `/Reason` field if present.
    pub reason: Option<String>,
}

/// One signature's coverage, as returned by
/// [`Document::verify_signature_revisions`].
///
/// A document signed several times with
/// [`Document::sign_document_incremental`] has one revision per signature:
/// earlier signatures still verify for the bytes they signed, but no longer
/// cover the whole file, so [`SignatureInfo::is_valid`] is `false` for them.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct SignatureRevision {
    /// The signature field name (from `/T`).
    pub field_name: String,
    /// Whether the signature is cryptographically valid for the revision it
    /// signs: its `/ByteRange` starts at the beginning of the file and ends at
    /// an `%%EOF` marker (or the end of the file), and the digest and RSA
    /// signature verify. Always `false` without the `digital-signature`
    /// feature.
    pub signed_revision_valid: bool,
    /// Whether the signed bytes reach the end of the file, i.e. nothing was
    /// appended after this signature.
    pub covers_whole_file: bool,
    /// Length of the signed revision in bytes (end of the `/ByteRange`).
    pub signed_length: usize,
}

impl Document {
    /// Reports, for every signature, whether it is valid for the revision it
    /// signed and whether that revision is the whole file.
    ///
    /// Use it with multiply signed or incrementally updated documents, where
    /// [`verify_signatures`](Document::verify_signatures) marks every
    /// signature but the last as invalid because later bytes were appended.
    ///
    /// # Errors
    /// Returns an error if the PDF structure is malformed or unreadable.
    pub fn verify_signature_revisions(&self, pdf_bytes: &[u8]) -> Result<Vec<SignatureRevision>> {
        Ok(self
            .signature_fields(pdf_bytes)?
            .into_iter()
            .map(|(info, v, end)| SignatureRevision {
                field_name: info.field_name,
                signed_revision_valid: v.as_ref().is_some_and(|v| v.is_valid),
                covers_whole_file: v.as_ref().is_some_and(|v| v.covers_whole_file),
                signed_length: end,
            })
            .collect())
    }
}

impl Document {
    /// Verifies all signatures in the PDF document.
    ///
    /// # Arguments
    ///
    /// * `pdf_bytes` — The raw PDF file bytes. Required for byte-range validation.
    ///
    /// # Returns
    ///
    /// A vector of signature information objects. Returns an empty vector if
    /// the document has no signature fields.
    ///
    /// # Errors
    ///
    /// Returns an error if the PDF structure is malformed or unreadable.
    ///
    /// # Example
    ///
    /// ```no_run
    /// # use harumi::Document;
    /// # fn main() -> harumi::Result<()> {
    /// let pdf_bytes = std::fs::read("signed.pdf")?;
    /// let doc = Document::from_bytes(&pdf_bytes)?;
    /// let signatures = doc.verify_signatures(&pdf_bytes)?;
    ///
    /// for sig in signatures {
    ///     if sig.is_valid {
    ///         println!("✓ Valid signature: {}", sig.field_name);
    ///     } else {
    ///         println!("✗ Invalid signature: {}", sig.field_name);
    ///     }
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub fn verify_signatures(&self, pdf_bytes: &[u8]) -> Result<Vec<SignatureInfo>> {
        Ok(self
            .signature_fields(pdf_bytes)?
            .into_iter()
            .map(|(info, _, _)| info)
            .collect())
    }

    /// Every signature field with its verification and signed length.
    fn signature_fields(
        &self,
        pdf_bytes: &[u8],
    ) -> Result<Vec<(SignatureInfo, Option<CmsVerification>, usize)>> {
        let mut signatures = Vec::new();

        // Locate the AcroForm in the document catalog
        let root_ref = self.inner.trailer.get(b"Root")?.as_reference()?;

        let catalog = self.inner.get_object(root_ref)?.as_dict()?;

        // Get the AcroForm dictionary (indirect, or held directly in the catalog)
        let acroform = match catalog.get(b"AcroForm") {
            Ok(Object::Reference(id)) => match self.inner.get_object(*id).and_then(|o| o.as_dict())
            {
                Ok(dict) => dict,
                Err(_) => return Ok(signatures),
            },
            Ok(Object::Dictionary(dict)) => dict,
            _ => return Ok(signatures), // No AcroForm = no forms/signatures
        };

        // Get the Fields array
        let fields_array = match acroform.get(b"Fields") {
            Ok(Object::Array(arr)) => arr,
            Ok(Object::Reference(id)) => {
                match self.inner.get_object(*id).and_then(|o| o.as_array()) {
                    Ok(arr) => arr,
                    Err(_) => return Ok(signatures),
                }
            }
            _ => return Ok(signatures),
        };

        // Process each field and its kids, looking for signature fields
        let mut pending: Vec<(&Object, String, bool)> = fields_array
            .iter()
            .rev()
            .map(|f| (f, String::new(), false))
            .collect();
        let mut seen = std::collections::HashSet::new();
        while let Some((field_obj, parent, inherited_sig)) = pending.pop() {
            let Object::Reference(field_id) = field_obj else {
                continue;
            };
            if !seen.insert(*field_id) {
                continue;
            }
            let Ok(field) = self.inner.get_object(*field_id).and_then(Object::as_dict) else {
                continue;
            };
            let partial = dict_string(field, b"T");
            let name = match &partial {
                Some(t) if parent.is_empty() => t.clone(),
                // A very deep tree must not build ever longer names.
                Some(t) if parent.len() < 4096 => format!("{parent}.{t}"),
                _ => parent.clone(),
            };
            let is_sig = match field.get(b"FT").and_then(Object::as_name) {
                Ok(kind) => kind == b"Sig",
                Err(_) => inherited_sig,
            };
            if let Ok((_, Object::Array(kids))) =
                field.get(b"Kids").and_then(|k| self.inner.dereference(k))
            {
                pending.extend(kids.iter().rev().map(|k| (k, name.clone(), is_sig)));
            }
            if is_sig && let Some(sig_info) = self.extract_signature_info(field, name, pdf_bytes) {
                signatures.push(sig_info);
            }
        }

        Ok(signatures)
    }

    /// Extracts signature information from a signature field dictionary.
    fn extract_signature_info(
        &self,
        field: &Dictionary,
        field_name: String,
        pdf_bytes: &[u8],
    ) -> Option<(SignatureInfo, Option<CmsVerification>, usize)> {
        let field_name = if field_name.is_empty() {
            "unknown".to_string()
        } else {
            field_name
        };

        // Resolve the signature dictionary in /V. A field without one is
        // unsigned; a broken one is reported as an invalid signature.
        let value = field.get(b"V").ok()?;
        let sig_dict = self.inner.dereference(value).ok()?.1.as_dict().ok()?;

        let reason = dict_string(sig_dict, b"Reason").or_else(|| dict_string(field, b"Reason"));
        let signing_time = dict_string(sig_dict, b"M");

        // lopdf has already decoded the hex string into raw DER bytes.
        let contents = match sig_dict.get(b"Contents") {
            Ok(Object::String(bytes, _)) => Some(bytes.as_slice()),
            _ => None,
        };
        let byte_range = match sig_dict.get(b"ByteRange") {
            Ok(Object::Array(arr)) if arr.len() == 4 => {
                let mut values = arr.iter().map(|o| usize::try_from(o.as_i64().ok()?).ok());
                let mut out = [0usize; 4];
                out.iter_mut()
                    .all(|slot| values.next().flatten().map(|v| *slot = v).is_some())
                    .then_some(out)
            }
            _ => None,
        };

        let verification = contents
            .zip(byte_range)
            .and_then(|(c, r)| verify_cms(c, r, pdf_bytes));
        let signer_name = dict_string(sig_dict, b"Name")
            .or_else(|| verification.as_ref().and_then(|v| v.signer_name.clone()));

        let info = SignatureInfo {
            field_name,
            signer_name,
            signing_time,
            is_valid: verification
                .as_ref()
                .is_some_and(|v| v.is_valid && v.covers_whole_file),
            reason,
        };
        let end = byte_range.map_or(0, |r| r[2].saturating_add(r[3]));
        Some((info, verification, end))
    }
}

/// Outcome of checking one CMS signature.
struct CmsVerification {
    /// The signature verifies over its byte ranges, which cover one whole
    /// revision (from the file start to an `%%EOF`) except `/Contents`.
    is_valid: bool,
    /// The byte ranges reach the end of the file.
    covers_whole_file: bool,
    signer_name: Option<String>,
}

#[cfg(not(feature = "digital-signature"))]
fn verify_cms(_contents: &[u8], _byte_range: [usize; 4], _pdf: &[u8]) -> Option<CmsVerification> {
    None
}

/// Verify a detached CMS `SignedData` against the PDF bytes covered by `byte_range`.
///
/// Returns `None` when the blob cannot be parsed at all.
#[cfg(feature = "digital-signature")]
fn verify_cms(contents: &[u8], byte_range: [usize; 4], pdf: &[u8]) -> Option<CmsVerification> {
    use crate::signature_create::inner::{
        OID_MESSAGE_DIGEST, OID_SHA256, digest_byte_range, rsa_public_key_from_cert,
        subject_common_name,
    };
    use cms::cert::CertificateChoices;
    use cms::content_info::ContentInfo;
    use cms::signed_data::{SignedData, SignerIdentifier};
    use der::{Decode, Encode, SliceReader};
    use rsa::Pkcs1v15Sign;
    use sha2::{Digest, Sha256};

    // /Contents is zero-padded after the DER value: decode exactly one value.
    let mut reader = SliceReader::new(contents).ok()?;
    let content_info = ContentInfo::decode(&mut reader).ok()?;
    let signed_data: SignedData = content_info.content.decode_as().ok()?;
    let signer = signed_data.signer_infos.0.iter().next()?;

    let certificate = signed_data
        .certificates
        .as_ref()?
        .0
        .iter()
        .filter_map(|c| match c {
            CertificateChoices::Certificate(cert) => Some(cert),
            _ => None,
        })
        .find(|cert| match &signer.sid {
            SignerIdentifier::IssuerAndSerialNumber(ias) => {
                cert.tbs_certificate.issuer == ias.issuer
                    && cert.tbs_certificate.serial_number == ias.serial_number
            }
            SignerIdentifier::SubjectKeyIdentifier(_) => true,
        })?;
    let signer_name = subject_common_name(certificate);
    let [s1, l1, s2, l2] = byte_range;
    let end = s2.checked_add(l2);
    let covers_whole_file = end == Some(pdf.len());
    let invalid = || {
        Some(CmsVerification {
            is_valid: false,
            covers_whole_file,
            signer_name: signer_name.clone(),
        })
    };

    // The signed ranges must be in order and cover one whole revision except
    // /Contents: from the start of the file to the `%%EOF` that ends it.
    // Whether anything was appended later is reported as `covers_whole_file`.
    let Some(end) = end.filter(|&e| e <= pdf.len()) else {
        return invalid();
    };
    if s1 != 0 || l1 > s2 || s2 > end || (!covers_whole_file && !ends_revision(&pdf[..end])) {
        return invalid();
    }
    // The unsigned gap must be the `/Contents` hex string and nothing else,
    // or content could be smuggled in after signing.
    if !is_hex_string_of(&pdf[l1..s2], contents) {
        return invalid();
    }
    if signer.digest_alg.oid != OID_SHA256 {
        return invalid();
    }
    let Some(content_digest) = digest_byte_range(pdf, byte_range) else {
        return invalid();
    };
    let Some(public_key) = rsa_public_key_from_cert(certificate) else {
        return invalid();
    };

    let signed_digest = match &signer.signed_attrs {
        Some(attrs) => {
            let message_digest = attrs
                .iter()
                .find(|a| a.oid == OID_MESSAGE_DIGEST)
                .and_then(|a| a.values.iter().next())
                .and_then(|v| v.decode_as::<der::asn1::OctetString>().ok());
            if message_digest.as_ref().map(|d| d.as_bytes()) != Some(content_digest.as_slice()) {
                return invalid();
            }
            let Ok(attrs_der) = attrs.to_der() else {
                return invalid();
            };
            Sha256::digest(&attrs_der).to_vec()
        }
        None => content_digest,
    };

    let is_valid = public_key
        .verify(
            Pkcs1v15Sign::new::<Sha256>(),
            &signed_digest,
            signer.signature.as_bytes(),
        )
        .is_ok();
    Some(CmsVerification {
        is_valid,
        covers_whole_file,
        signer_name,
    })
}

/// Whether `gap` is one `<...>` hex string that decodes to `contents`.
#[cfg(feature = "digital-signature")]
fn is_hex_string_of(gap: &[u8], contents: &[u8]) -> bool {
    let Some(hex) = gap.strip_prefix(b"<").and_then(|g| g.strip_suffix(b">")) else {
        return false;
    };
    let nibble = |b: u8| (b as char).to_digit(16);
    hex.len() == contents.len() * 2
        && hex
            .as_chunks::<2>()
            .0
            .iter()
            .zip(contents)
            .all(|(pair, &byte)| {
                matches!((nibble(pair[0]), nibble(pair[1])),
                (Some(h), Some(l)) if h * 16 + l == u32::from(byte))
            })
}

/// Whether `prefix` ends with an `%%EOF` marker (optionally followed by an
/// end-of-line), i.e. is a complete revision of the file.
#[cfg(feature = "digital-signature")]
fn ends_revision(prefix: &[u8]) -> bool {
    let mut end = prefix.len();
    while end > 0 && matches!(prefix[end - 1], b'\r' | b'\n' | b' ' | b'\t' | 0) {
        end -= 1;
    }
    prefix[..end].ends_with(b"%%EOF")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verify_signatures_returns_empty_for_unsigned_doc() {
        let mut doc = Document::new((100.0, 100.0)).unwrap();
        let pdf_bytes = doc.save_to_bytes().unwrap();
        let signatures = doc.verify_signatures(&pdf_bytes).unwrap();
        assert_eq!(
            signatures.len(),
            0,
            "unsigned document should have no signatures"
        );
    }
}
