//! Synthetic PDFs added to every corpus so form retention and signed
//! revisions are always exercised: a filled text field with the catalog's
//! `/AcroForm` held directly and by reference, and a signed document.

use std::path::{Path, PathBuf};

use lopdf::{Document, Object, Stream, dictionary};

/// One page showing `label` in Helvetica, plus (optionally) a filled text
/// field `name` = `Alice` with an appearance stream.
fn page_pdf(label: &str, form: Option<bool>) -> Document {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let font = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
        "Encoding" => "WinAnsiEncoding",
    });
    let content = format!("BT /F1 18 Tf 72 720 Td ({label}) Tj ET");
    let contents = doc.add_object(Stream::new(dictionary! {}, content.into_bytes()));
    let page_id = doc.new_object_id();
    let mut page = dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
        "Resources" => dictionary! { "Font" => dictionary! { "F1" => font } },
        "Contents" => contents,
    };
    let mut catalog = dictionary! { "Type" => "Catalog", "Pages" => pages_id };
    if let Some(direct) = form {
        let ap = doc.add_object(Stream::new(
            dictionary! {
                "Type" => "XObject", "Subtype" => "Form",
                "BBox" => vec![0.into(), 0.into(), 200.into(), 20.into()],
                "Resources" => dictionary! { "Font" => dictionary! { "Helv" => font } },
            },
            b"/Tx BMC BT /Helv 12 Tf 2 5 Td (Alice) Tj ET EMC".to_vec(),
        ));
        let field = doc.add_object(dictionary! {
            "Type" => "Annot", "Subtype" => "Widget", "FT" => "Tx",
            "T" => Object::string_literal("name"),
            "V" => Object::string_literal("Alice"),
            "DA" => Object::string_literal("/Helv 12 Tf 0 g"),
            "Rect" => vec![72.into(), 600.into(), 272.into(), 620.into()],
            "F" => 4, "P" => page_id,
            "AP" => dictionary! { "N" => ap },
        });
        page.set("Annots", vec![Object::Reference(field)]);
        let acroform = dictionary! {
            "Fields" => vec![Object::Reference(field)],
            "DA" => Object::string_literal("/Helv 0 Tf 0 g"),
            "DR" => dictionary! { "Font" => dictionary! { "Helv" => font } },
        };
        if direct {
            catalog.set("AcroForm", acroform);
        } else {
            catalog.set("AcroForm", doc.add_object(acroform));
        }
    }
    doc.objects.insert(page_id, Object::Dictionary(page));
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages", "Kids" => vec![Object::Reference(page_id)], "Count" => 1,
        }),
    );
    let catalog_id = doc.add_object(Object::Dictionary(catalog));
    doc.trailer.set("Root", catalog_id);
    doc
}

fn save(doc: &mut Document) -> Vec<u8> {
    let mut out = Vec::new();
    doc.save_to(&mut out).expect("save fixture");
    out
}

/// A document signed by harumi with the repository's test certificate.
fn signed_pdf() -> Vec<u8> {
    use harumi::{CertificateInput, PrivateKeyInput, SignatureFieldOptions, SigningContext};
    let original = save(&mut page_pdf("Signed document", None));
    let mut doc = harumi::Document::from_bytes(&original).expect("load fixture");
    let options = SignatureFieldOptions {
        field_name: "Sig1".into(),
        reason: Some("Structure-edit comparison".into()),
        contact_info: None,
        lock_permissions: false,
    };
    doc.add_signature_field(1, [72.0, 500.0, 200.0, 50.0], &options)
        .expect("signature field");
    let ctx = SigningContext::from_cert_and_key(
        CertificateInput::Der(include_bytes!("../../../tests/fixtures/test_rsa_2048.crt").to_vec()),
        PrivateKeyInput::Der(include_bytes!("../../../tests/fixtures/test_rsa_2048.der").to_vec()),
    )
    .expect("signing context");
    doc.sign_document(&ctx, "Sig1").expect("sign fixture")
}

/// Writes the synthetic PDFs to `dir` and returns their paths.
pub fn write(dir: &Path) -> Vec<PathBuf> {
    std::fs::create_dir_all(dir).expect("fixture dir");
    let files: [(&str, Vec<u8>); 3] = [
        (
            "synthetic-form-direct.pdf",
            save(&mut page_pdf("Form direct", Some(true))),
        ),
        (
            "synthetic-form-indirect.pdf",
            save(&mut page_pdf("Form indirect", Some(false))),
        ),
        ("synthetic-signed.pdf", signed_pdf()),
    ];
    files
        .into_iter()
        .map(|(name, bytes)| {
            let path = dir.join(name);
            std::fs::write(&path, bytes).expect("write fixture");
            path
        })
        .collect()
}
