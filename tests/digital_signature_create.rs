#![cfg(feature = "digital-signature")]

use harumi::{CertificateInput, Document, PrivateKeyInput, SignatureFieldOptions, SigningContext};

/// Load stable test certificate and private key from fixtures.
fn generate_test_cert_and_key() -> (Vec<u8>, Vec<u8>) {
    let cert_der = std::fs::read("tests/fixtures/test_rsa_2048.crt")
        .expect("Failed to read test_rsa_2048.crt fixture");
    let key_der = std::fs::read("tests/fixtures/test_rsa_2048.der")
        .expect("Failed to read test_rsa_2048.der fixture");

    (cert_der, key_der)
}

#[test]
fn test_add_signature_field() {
    let mut doc = Document::new((612.0, 792.0)).expect("Create document");

    let options = SignatureFieldOptions {
        field_name: "Signature1".into(),
        reason: Some("Testing".into()),
        contact_info: Some("test@example.com".into()),
        lock_permissions: false,
    };

    doc.add_signature_field(1, [50.0, 600.0, 200.0, 50.0], &options)
        .expect("Add signature field");

    // Test passed if no error
}

#[test]
fn test_signing_context_creation() {
    let (cert_der, key_der) = generate_test_cert_and_key();

    let ctx = SigningContext::from_cert_and_key(
        CertificateInput::Der(cert_der),
        PrivateKeyInput::Der(key_der),
    )
    .expect("Create signing context");

    // Check that signer name was extracted
    assert!(!ctx.signer_name().is_empty());
}

#[test]
fn test_sign_document_basic() {
    let mut doc = Document::new((612.0, 792.0)).expect("Create document");

    let options = SignatureFieldOptions {
        field_name: "Sig1".into(),
        reason: Some("Approval".into()),
        contact_info: None,
        lock_permissions: false,
    };

    doc.add_signature_field(1, [50.0, 600.0, 200.0, 50.0], &options)
        .expect("Add signature field");

    let (cert_der, key_der) = generate_test_cert_and_key();

    let ctx = SigningContext::from_cert_and_key(
        CertificateInput::Der(cert_der),
        PrivateKeyInput::Der(key_der),
    )
    .expect("Create signing context");

    let signed_bytes = doc.sign_document(&ctx, "Sig1").expect("Sign document");

    // Check that we got valid PDF bytes back
    assert!(!signed_bytes.is_empty());
    assert!(signed_bytes.starts_with(b"%PDF"));
}

#[test]
fn test_sign_document_with_content() {
    let mut doc = Document::new((612.0, 792.0)).expect("Create document");
    let font_bytes = include_bytes!("fixtures/NotoSansJP-Regular.ttf");
    let font = doc.embed_font(font_bytes).expect("Embed font");

    doc.page(1)
        .expect("Get page")
        .add_text("Test Document", font, [72.0, 700.0], 18.0, [0.0, 0.0, 0.0])
        .expect("Add text");

    let options = SignatureFieldOptions {
        field_name: "DocSig".into(),
        reason: Some("Document approval".into()),
        contact_info: None,
        lock_permissions: true,
    };

    doc.add_signature_field(1, [72.0, 600.0, 300.0, 50.0], &options)
        .expect("Add signature field");

    let (cert_der, key_der) = generate_test_cert_and_key();
    let ctx = SigningContext::from_cert_and_key(
        CertificateInput::Der(cert_der),
        PrivateKeyInput::Der(key_der),
    )
    .expect("Create signing context");

    let signed_bytes = doc.sign_document(&ctx, "DocSig").expect("Sign document");

    assert!(signed_bytes.len() > 1000); // Should have substantial content
    assert!(signed_bytes.starts_with(b"%PDF"));
}

fn sign_simple(field: &str) -> Vec<u8> {
    let mut doc = Document::new((612.0, 792.0)).expect("Create document");
    let options = SignatureFieldOptions {
        field_name: field.into(),
        reason: Some("Approval".into()),
        contact_info: None,
        lock_permissions: false,
    };
    doc.add_signature_field(1, [50.0, 600.0, 200.0, 50.0], &options)
        .expect("Add signature field");
    let (cert_der, key_der) = generate_test_cert_and_key();
    let ctx = SigningContext::from_cert_and_key(
        CertificateInput::Der(cert_der),
        PrivateKeyInput::Der(key_der),
    )
    .expect("Create signing context");
    doc.sign_document(&ctx, field).expect("Sign document")
}

#[test]
fn signed_document_keeps_pages_and_verifies() {
    let signed = sign_simple("Sig1");

    let doc = Document::from_bytes(&signed).expect("Reopen signed PDF");
    assert_eq!(doc.page_count(), 1, "signing must not break the page tree");

    let sigs = doc.verify_signatures(&signed).expect("Verify");
    assert_eq!(sigs.len(), 1);
    assert_eq!(sigs[0].field_name, "Sig1");
    assert_eq!(sigs[0].reason.as_deref(), Some("Approval"));
    assert!(sigs[0].signer_name.is_some());
    assert!(sigs[0].signing_time.is_some());
    assert!(sigs[0].is_valid, "freshly signed PDF must verify");
}

#[test]
fn byte_range_excludes_exactly_the_contents_string() {
    let signed = sign_simple("Sig1");
    let doc = lopdf::Document::load_mem(&signed).expect("load");
    let range: Vec<usize> = doc
        .objects
        .values()
        .filter_map(|o| o.as_dict().ok())
        .find_map(|d| d.get(b"ByteRange").ok())
        .and_then(|r| r.as_array().ok())
        .expect("ByteRange")
        .iter()
        .map(|o| o.as_i64().unwrap() as usize)
        .collect();
    assert_eq!(range[0], 0);
    assert_eq!(signed[range[1]], b'<');
    assert_eq!(signed[range[2] - 1], b'>');
    assert_eq!(range[2] + range[3], signed.len());
}

#[test]
fn tampered_document_fails_verification() {
    let mut signed = sign_simple("Sig1");
    // Flip a byte inside the signed range (the PDF header comment).
    signed[5] = if signed[5] == b'1' { b'2' } else { b'1' };
    let doc = Document::from_bytes(&signed).expect("Reopen");
    let sigs = doc.verify_signatures(&signed).expect("Verify");
    assert_eq!(sigs.len(), 1);
    assert!(
        !sigs[0].is_valid,
        "modified bytes must invalidate the signature"
    );
}

#[test]
fn appended_bytes_fail_verification() {
    let mut signed = sign_simple("Sig1");
    signed.extend_from_slice(b"\n% appended after signing\n");
    let doc = Document::from_bytes(&signed).expect("Reopen");
    let sigs = doc.verify_signatures(&signed).expect("Verify");
    assert!(
        !sigs[0].is_valid,
        "bytes outside the ByteRange must be detected"
    );
}

#[test]
fn signing_unknown_field_is_an_error() {
    let mut doc = Document::new((612.0, 792.0)).expect("Create document");
    let (cert_der, key_der) = generate_test_cert_and_key();
    let ctx = SigningContext::from_cert_and_key(
        CertificateInput::Der(cert_der),
        PrivateKeyInput::Der(key_der),
    )
    .expect("Create signing context");
    assert!(doc.sign_document(&ctx, "Missing").is_err());
}

#[test]
fn signed_pdf_written_for_external_check() {
    if let Ok(path) = std::env::var("HARUMI_SIGNED_PDF_OUT") {
        std::fs::write(path, sign_simple("Sig1")).unwrap();
    }
}

#[test]
fn test_second_signature_keeps_first_valid() {
    let first = sign_simple("Author");
    let s0 = Document::from_bytes(&first)
        .unwrap()
        .verify_signatures(&first)
        .unwrap();
    assert!(s0[0].is_valid, "first alone");
    let mut doc = Document::from_bytes(&first).expect("Reload signed PDF");
    let options = SignatureFieldOptions {
        field_name: "Reviewer".into(),
        reason: Some("Review".into()),
        contact_info: None,
        lock_permissions: false,
    };
    doc.add_signature_field(1, [50.0, 500.0, 200.0, 50.0], &options)
        .expect("Add second field");
    let (cert_der, key_der) = generate_test_cert_and_key();
    let ctx = SigningContext::from_cert_and_key(
        CertificateInput::Der(cert_der),
        PrivateKeyInput::Der(key_der),
    )
    .expect("Create signing context");
    let both = doc
        .sign_document_incremental(&ctx, "Reviewer", &first)
        .expect("Sign incrementally");
    assert!(both.starts_with(&first));

    let reloaded = Document::from_bytes(&both).expect("Reload");
    let mut valid: Vec<(String, bool)> = reloaded
        .verify_signatures(&both)
        .expect("Verify")
        .into_iter()
        .map(|s| (s.field_name, s.is_valid))
        .collect();
    valid.sort();
    // The first signature no longer covers the whole file.
    assert_eq!(
        valid,
        [
            ("Author".to_string(), false),
            ("Reviewer".to_string(), true)
        ]
    );
    let mut revisions = reloaded.verify_signature_revisions(&both).unwrap();
    revisions.sort_by(|a, b| a.field_name.cmp(&b.field_name));
    assert_eq!(revisions[0].field_name, "Author");
    assert!(revisions[0].signed_revision_valid);
    assert!(!revisions[0].covers_whole_file);
    assert_eq!(revisions[0].signed_length, first.len());
    assert!(revisions[1].signed_revision_valid && revisions[1].covers_whole_file);

    // A full rewrite, by contrast, breaks the first signature.
    let mut doc = Document::from_bytes(&first).expect("Reload signed PDF");
    let rewritten = doc.save_to_bytes().expect("Rewrite");
    let sigs = Document::from_bytes(&rewritten)
        .unwrap()
        .verify_signatures(&rewritten)
        .unwrap();
    assert!(!sigs[0].is_valid);
    let revs = Document::from_bytes(&rewritten)
        .unwrap()
        .verify_signature_revisions(&rewritten)
        .unwrap();
    assert!(!revs[0].signed_revision_valid);
}

/// Signature wrapping: keep every signed byte, but widen the unsigned gap and
/// hide a replacement cross-reference table and signature dictionary in it.
#[test]
fn content_smuggled_into_the_unsigned_gap_fails_verification() {
    let signed = sign_simple("Sig1");
    let doc = lopdf::Document::load_mem(&signed).expect("load");
    let (sig_id, sig) = doc
        .objects
        .iter()
        .find_map(|(id, o)| {
            let d = o.as_dict().ok()?;
            d.has(b"ByteRange").then_some((*id, d))
        })
        .expect("signature dictionary");
    let range: Vec<usize> = sig
        .get(b"ByteRange")
        .and_then(|r| r.as_array())
        .expect("ByteRange")
        .iter()
        .map(|o| o.as_i64().unwrap() as usize)
        .collect();
    let (before, after) = (&signed[..range[1]], &signed[range[2]..]);
    let hex = std::str::from_utf8(&signed[range[1] + 1..range[2] - 1]).unwrap();

    let text = String::from_utf8_lossy(&signed);
    let xref_at: usize = text
        .rsplit("startxref")
        .next()
        .and_then(|t| t.split_whitespace().next())
        .and_then(|n| n.parse().ok())
        .expect("startxref");
    let offset_of = |id: u32| {
        let needle = format!("\n{id} 0 obj");
        signed
            .windows(needle.len())
            .position(|w| w == needle.as_bytes())
            .map(|p| p + 1)
    };
    let root = doc.trailer.get(b"Root").unwrap().as_reference().unwrap().0;

    // The forged dictionary's offset and the new gap end depend on the
    // table's length, which does not depend on their values (fixed width).
    let build = |sig_at: usize, resume: usize| -> (Vec<u8>, usize) {
        let mut gap = b"<00> >>\nendobj\n".to_vec();
        gap.resize(xref_at - before.len(), b' ');
        gap.extend_from_slice(
            format!("xref\n0 {}\n0000000000 65535 f \n", doc.max_id + 1).as_bytes(),
        );
        for id in 1..=doc.max_id {
            let at = if id == sig_id.0 {
                Some(sig_at)
            } else {
                offset_of(id).map(|p| {
                    if p >= range[2] {
                        p - range[2] + resume
                    } else {
                        p
                    }
                })
            };
            let line = match at {
                Some(at) => format!("{at:010} 00000 n \n"),
                None => "0000000000 65535 f \n".to_string(),
            };
            gap.extend_from_slice(line.as_bytes());
        }
        gap.extend_from_slice(
            format!("trailer\n<</Size {}/Root {root} 0 R>>\n", doc.max_id + 1).as_bytes(),
        );
        let sig_at = before.len() + gap.len();
        gap.extend_from_slice(
            format!(
                "{} 0 obj\n<</Type/Sig/Filter/Adobe.PPKLite/SubFilter/adbe.pkcs7.detached\
                 /ByteRange[0 {} {resume:010} {}]/Contents <{hex}>>>\nendobj\n",
                sig_id.0,
                range[1],
                after.len()
            )
            .as_bytes(),
        );
        (gap, sig_at)
    };
    let (draft, sig_at) = build(0, 0);
    let (gap, _) = build(sig_at, before.len() + draft.len());
    let forged = [before, &gap, after].concat();

    let doc = Document::from_bytes(&forged).expect("Reopen forged PDF");
    let sigs = doc.verify_signatures(&forged).expect("Verify");
    assert_eq!(sigs.len(), 1, "the forged file must still show a signature");
    assert!(!sigs[0].is_valid, "smuggled content must not verify");
    let revisions = doc.verify_signature_revisions(&forged).expect("Verify");
    assert!(!revisions[0].signed_revision_valid);
}

#[test]
fn nested_and_broken_signatures_are_reported() {
    use harumi::lopdf::{self, Dictionary, Object};
    let mut pdf = lopdf::Document::load_mem(&sign_simple("Sig1")).unwrap();
    let form = pdf.catalog().unwrap().get(b"AcroForm").unwrap().clone();
    let form_id = form.as_reference().unwrap();
    let fields = pdf.get_dictionary(form_id).unwrap().get(b"Fields").unwrap();
    let field = fields.as_array().unwrap()[0].as_reference().unwrap();
    let value = pdf.get_dictionary(field).unwrap().get(b"V").unwrap();
    let value = value.as_reference().unwrap();
    pdf.get_dictionary_mut(value)
        .unwrap()
        .set("ByteRange", Object::Null);
    let mut parent = Dictionary::new();
    parent.set("T", Object::string_literal("p"));
    parent.set("Kids", vec![Object::Reference(field)]);
    let parent = pdf.add_object(parent);
    pdf.get_dictionary_mut(form_id)
        .unwrap()
        .set("Fields", vec![Object::Reference(parent)]);
    let mut bytes = Vec::new();
    pdf.save_to(&mut bytes).unwrap();

    let doc = Document::from_bytes(&bytes).unwrap();
    let signatures = doc.verify_signatures(&bytes).unwrap();
    assert_eq!(signatures.len(), 1);
    assert_eq!(signatures[0].field_name, "p.Sig1");
    assert!(!signatures[0].is_valid);
}
