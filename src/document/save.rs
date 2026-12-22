//! Saving, encrypting on write and signing.

use std::path::Path;

use crate::error::{Error, Result};
#[cfg(feature = "digital-signature")]
use lopdf::{Dictionary, Object, ObjectId, StringFormat};

#[cfg(feature = "digital-signature")]
use super::helpers::ensure_acroform;
use super::helpers::generate_file_id;
#[cfg(feature = "digital-signature")]
use super::helpers::{find_unique, pdf_date, signing_time_now};
use super::types::Document;
use super::types::EncAlgorithm;

impl Document {
    /// Finalizes the document (subsets fonts, embeds them, writes content streams)
    /// and saves to a file.
    ///
    /// The original PDF structure is preserved; harumi only appends new objects
    /// and content streams.
    ///
    /// # Errors
    /// Propagates font subsetting, PDF mutation, or I/O errors.
    pub fn save(&mut self, path: impl AsRef<Path>) -> Result<()> {
        self.finalize()?;
        self.apply_pending_encryption()?;
        self.inner.save(path)?;
        Ok(())
    }

    /// Signs the document with a digital signature (requires `digital-signature` feature).
    ///
    /// The signature is embedded into the specified signature field. The field must have been
    /// added previously with [`add_signature_field`](Document::add_signature_field).
    ///
    /// # Arguments
    ///
    /// * `context` — [`SigningContext`](crate::SigningContext) containing certificate and private key
    /// * `field_name` — Name of the signature field to sign into
    ///
    /// # Returns
    ///
    /// Signed PDF bytes as a `Vec<u8>`. The signature is a detached CMS (PKCS#7)
    /// `SignedData` with RSA PKCS#1 v1.5 / SHA-256 over the `/ByteRange`, and can
    /// be checked with [`verify_signatures`](Document::verify_signatures).
    ///
    /// The whole document is written out (not as an incremental update), so any
    /// signature already present in a loaded PDF is invalidated; use
    /// [`sign_document_incremental`](Document::sign_document_incremental) to
    /// keep them. Like
    /// [`save`](Document::save), this finalizes the document.
    ///
    /// # Errors
    ///
    /// - [`Error::InvalidInput`] if no signature field named `field_name` exists,
    ///   the document was already saved, or encryption is pending.
    /// - [`Error::SignatureFailed`] if signing fails or the CMS blob exceeds the
    ///   space reserved in `/Contents` (8 KiB).
    ///
    /// # Example
    /// ```no_run
    /// # #[cfg(feature = "digital-signature")] {
    /// # use harumi::{Document, SignatureFieldOptions, SigningContext, CertificateInput, PrivateKeyInput};
    /// # fn main() -> harumi::Result<()> {
    /// let mut doc = Document::new((612.0, 792.0))?;
    /// let options = SignatureFieldOptions {
    ///     field_name: "Sig1".into(),
    ///     reason: Some("Approval".into()),
    ///     contact_info: None,
    ///     lock_permissions: false,
    /// };
    /// doc.add_signature_field(1, [50.0, 600.0, 200.0, 50.0], &options)?;
    ///
    /// let cert_bytes = std::fs::read("cert.der")?;
    /// let key_bytes = std::fs::read("key.der")?;
    /// let ctx = SigningContext::from_cert_and_key(
    ///     CertificateInput::Der(cert_bytes),
    ///     PrivateKeyInput::Der(key_bytes),
    /// )?;
    ///
    /// let signed_pdf = doc.sign_document(&ctx, "Sig1")?;
    /// std::fs::write("signed.pdf", signed_pdf)?;
    /// # Ok(())
    /// # }
    /// # }
    /// ```
    #[cfg(feature = "digital-signature")]
    pub fn sign_document(
        &mut self,
        context: &crate::SigningContext,
        field_name: &str,
    ) -> Result<Vec<u8>> {
        self.sign_document_impl(context, field_name, None)
    }

    /// Like [`sign_document`](Document::sign_document), but writes the
    /// signature as an incremental update of `original` (the bytes this
    /// document was loaded from), like
    /// [`save_incremental`](Document::save_incremental). Signatures already
    /// in `original` stay valid for the revision they signed (see
    /// [`verify_signature_revisions`](Document::verify_signature_revisions)),
    /// so a document can be signed by several people in turn.
    ///
    /// # Errors
    /// As for [`sign_document`](Document::sign_document) and
    /// [`save_incremental`](Document::save_incremental).
    #[cfg(feature = "digital-signature")]
    pub fn sign_document_incremental(
        &mut self,
        context: &crate::SigningContext,
        field_name: &str,
        original: &[u8],
    ) -> Result<Vec<u8>> {
        self.sign_document_impl(context, field_name, Some(original))
    }

    #[cfg(feature = "digital-signature")]
    pub(super) fn sign_document_impl(
        &mut self,
        context: &crate::SigningContext,
        field_name: &str,
        original: Option<&[u8]>,
    ) -> Result<Vec<u8>> {
        use crate::signature_create::inner::{build_cms_signed_data, digest_byte_range};

        /// Bytes reserved for the DER CMS blob inside `/Contents`.
        const CONTENTS_CAPACITY: usize = 8192;
        /// Placeholder ByteRange value; wide enough for any offset harumi can write.
        const BYTE_RANGE_PLACEHOLDER: i64 = 9_999_999_999;

        self.ensure_not_finalized("sign_document() called after save()")?;
        if self.pending_encryption.is_some() {
            return Err(Error::InvalidInput(
                "sign_document() cannot be combined with encryption".into(),
            ));
        }

        let sig_id = self.find_signature_value_id(field_name)?;
        let signing_time = signing_time_now();

        {
            let sig = self.inner.get_object_mut(sig_id)?.as_dict_mut()?;
            sig.set("Type", Object::Name(b"Sig".to_vec()));
            sig.set("Filter", Object::Name(b"Adobe.PPKLite".to_vec()));
            sig.set("SubFilter", Object::Name(b"adbe.pkcs7.detached".to_vec()));
            sig.set(
                "ByteRange",
                Object::Array(vec![Object::Integer(BYTE_RANGE_PLACEHOLDER); 4]),
            );
            sig.set(
                "Contents",
                Object::String(vec![0u8; CONTENTS_CAPACITY], StringFormat::Hexadecimal),
            );
            sig.set(
                "Name",
                Object::String(
                    context.signer_name().as_bytes().to_vec(),
                    StringFormat::Literal,
                ),
            );
            if let Some(dt) = signing_time {
                sig.set(
                    "M",
                    Object::String(pdf_date(&dt).into_bytes(), StringFormat::Literal),
                );
            }
        }
        // SigFlags: SignaturesExist (1) | AppendOnly (2).
        let acroform_id = ensure_acroform(&mut self.inner)?;
        self.inner
            .get_object_mut(acroform_id)?
            .as_dict_mut()?
            .set("SigFlags", Object::Integer(3));

        let mut pdf = match original {
            Some(original) => self.save_incremental(original)?,
            None => self.save_to_bytes()?,
        };

        // Locate the placeholders written by lopdf.
        let contents_hex = format!("<{}>", "00".repeat(CONTENTS_CAPACITY));
        let contents_start = find_unique(&pdf, contents_hex.as_bytes()).ok_or_else(|| {
            Error::SignatureFailed("signature /Contents placeholder not found".into())
        })?;
        let contents_end = contents_start + contents_hex.len();
        let range_placeholder = format!("[{0} {0} {0} {0}]", BYTE_RANGE_PLACEHOLDER);
        let range_start = find_unique(&pdf, range_placeholder.as_bytes()).ok_or_else(|| {
            Error::SignatureFailed("signature /ByteRange placeholder not found".into())
        })?;

        let byte_range = [0, contents_start, contents_end, pdf.len() - contents_end];
        let mut range_text = format!(
            "[{} {} {} {}]",
            byte_range[0], byte_range[1], byte_range[2], byte_range[3]
        );
        // Pad inside the brackets so every following byte offset stays the same.
        let pad = range_placeholder.len() - range_text.len();
        range_text.insert_str(range_text.len() - 1, &" ".repeat(pad));
        pdf[range_start..range_start + range_placeholder.len()]
            .copy_from_slice(range_text.as_bytes());

        let digest = digest_byte_range(&pdf, byte_range)
            .ok_or_else(|| Error::SignatureFailed("ByteRange outside the PDF".into()))?;
        let cms = build_cms_signed_data(context, &digest, signing_time)?;
        if cms.len() > CONTENTS_CAPACITY {
            return Err(Error::SignatureFailed(format!(
                "CMS signature is {} bytes; at most {} bytes fit in /Contents",
                cms.len(),
                CONTENTS_CAPACITY
            )));
        }
        let hex: String = cms.iter().map(|b| format!("{b:02X}")).collect();
        let hex_start = contents_start + 1;
        pdf[hex_start..hex_start + hex.len()].copy_from_slice(hex.as_bytes());

        Ok(pdf)
    }

    /// Resolve the `/V` signature dictionary of the signature field named `field_name`,
    /// creating an empty one when the field has none.
    #[cfg(feature = "digital-signature")]
    pub(super) fn find_signature_value_id(&mut self, field_name: &str) -> Result<ObjectId> {
        let fields: Vec<ObjectId> = self
            .inner
            .catalog()
            .ok()
            .and_then(|c| c.get(b"AcroForm").ok())
            .and_then(|a| self.inner.dereference(a).ok())
            .and_then(|(_, a)| a.as_dict().ok())
            .and_then(|a| a.get(b"Fields").ok())
            .and_then(|f| f.as_array().ok())
            .map(|arr| arr.iter().filter_map(|o| o.as_reference().ok()).collect())
            .unwrap_or_default();

        for field_id in fields {
            let Ok(field) = self.inner.get_dictionary(field_id) else {
                continue;
            };
            let is_sig = matches!(field.get(b"FT"), Ok(Object::Name(n)) if n == b"Sig");
            let name_matches =
                matches!(field.get(b"T"), Ok(Object::String(t, _)) if t == field_name.as_bytes());
            if !(is_sig && name_matches) {
                continue;
            }
            if let Ok(Object::Reference(id)) = field.get(b"V") {
                return Ok(*id);
            }
            let sig_id = self.inner.add_object(Dictionary::new());
            self.inner
                .get_object_mut(field_id)?
                .as_dict_mut()?
                .set("V", Object::Reference(sig_id));
            return Ok(sig_id);
        }
        Err(Error::InvalidInput(format!(
            "signature field '{field_name}' not found; call add_signature_field() first"
        )))
    }

    /// Finalizes and returns the document as an in-memory `Vec<u8>`.
    ///
    /// Equivalent to calling [`save_to_writer`](Document::save_to_writer) with a
    /// `Vec<u8>` buffer. Useful in Tauri commands or any context where writing to
    /// a file is inconvenient.
    ///
    /// # Example
    /// ```no_run
    /// # use harumi::Document;
    /// # fn main() -> harumi::Result<()> {
    /// let mut doc = Document::from_file("input.pdf")?;
    /// let bytes = doc.save_to_bytes()?;
    /// // e.g. return bytes from a Tauri command or HTTP handler
    /// # Ok(())
    /// # }
    /// ```
    pub fn save_to_bytes(&mut self) -> Result<Vec<u8>> {
        let mut buf = Vec::new();
        self.save_to_writer(&mut buf)?;
        Ok(buf)
    }

    /// Finalizes and writes the document to an arbitrary [`Write`](std::io::Write) sink.
    ///
    /// Useful for writing to an in-memory buffer or a network stream.
    ///
    /// # Example
    /// ```no_run
    /// # use harumi::Document;
    /// # fn main() -> harumi::Result<()> {
    /// let mut doc = Document::from_file("input.pdf")?;
    /// let font = doc.embed_font(include_bytes!("../../tests/fixtures/NotoSansJP-Regular.ttf"))?;
    /// doc.page(1)?.add_invisible_text("検索可能なテキスト", font, [72.0, 700.0], 12.0)?;
    ///
    /// let mut buf = Vec::new();
    /// doc.save_to_writer(&mut buf)?;
    /// // `buf` now contains the complete PDF bytes
    /// # Ok(())
    /// # }
    /// ```
    pub fn save_to_writer(&mut self, writer: &mut impl std::io::Write) -> Result<()> {
        self.finalize()?;
        self.apply_pending_encryption()?;
        self.inner.save_to(writer)?;
        Ok(())
    }

    /// Applies `pending_encryption` to the inner document if set.
    pub(super) fn apply_pending_encryption(&mut self) -> Result<()> {
        let Some((user_pw, owner_pw, algorithm)) = self.pending_encryption.take() else {
            return Ok(());
        };
        use lopdf::{EncryptionState, EncryptionVersion, Object, Permissions, StringFormat};

        // /ID is required for RC4 key derivation. V5/AES-256 doesn't need it but we set
        // it anyway for PDF spec compliance.
        if self.inner.trailer.get(b"ID").is_err() {
            let id = generate_file_id();
            self.inner.trailer.set(
                "ID",
                Object::Array(vec![
                    Object::String(id.to_vec(), StringFormat::Hexadecimal),
                    Object::String(id.to_vec(), StringFormat::Hexadecimal),
                ]),
            );
        }

        match algorithm {
            EncAlgorithm::Rc4_128 => {
                let version = EncryptionVersion::V2 {
                    document: &self.inner,
                    owner_password: &owner_pw,
                    user_password: &user_pw,
                    key_length: 128,
                    permissions: Permissions::all(),
                };
                let state = EncryptionState::try_from(version)
                    .map_err(|e| Error::InvalidInput(format!("encryption setup: {e}")))?;
                self.inner.encrypt(&state).map_err(Error::Pdf)?;
            }
            EncAlgorithm::Aes256 => {
                use lopdf::encryption::crypt_filters::Aes256CryptFilter;
                use std::collections::BTreeMap;
                use std::sync::Arc;

                // Generate a fresh 32-byte cryptographically secure random key.
                // getrandom::fill() uses the OS RNG (e.g. getrandom(2) / SecRandomCopyBytes).
                // Failure is propagated — we never fall back to a weaker source.
                let mut file_key = [0u8; 32];
                getrandom::fill(&mut file_key).map_err(|e| {
                    Error::InvalidInput(format!("AES-256 key generation failed: {e}"))
                })?;

                let crypt_filter: Arc<dyn lopdf::encryption::crypt_filters::CryptFilter> =
                    Arc::new(Aes256CryptFilter);

                let version = EncryptionVersion::V5 {
                    encrypt_metadata: true,
                    crypt_filters: BTreeMap::from([(b"StdCF".to_vec(), crypt_filter)]),
                    file_encryption_key: &file_key,
                    stream_filter: b"StdCF".to_vec(),
                    string_filter: b"StdCF".to_vec(),
                    owner_password: &owner_pw,
                    user_password: &user_pw,
                    permissions: Permissions::all(),
                };
                let state = EncryptionState::try_from(version)
                    .map_err(|e| Error::InvalidInput(format!("AES-256 encryption setup: {e}")))?;
                self.inner.encrypt(&state).map_err(Error::Pdf)?;
            }
        }
        Ok(())
    }
}
