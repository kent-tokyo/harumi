//! AcroForm fields.

use crate::error::{Error, Result};
use lopdf::{Dictionary, Object, StringFormat};

use super::form_tree;
use super::helpers::{
    self, append_annotation_to_page, check_finite, ensure_acroform, pdf_text_string,
};
use super::types::Document;
use super::*;
use crate::font::FontHandle;

impl Document {
    /// Returns all interactive form fields present in the document.
    ///
    /// Fields are collected recursively from the `/AcroForm` field tree,
    /// plus page widgets that the tree does not list. A field with several
    /// widgets (such as a radio group) is returned once per widget, each
    /// with the field's [`FieldType`] and current string value.
    /// Documents without form widgets return an empty `Vec`.
    ///
    /// # Errors
    /// Returns [`Error::Pdf`] only on structurally malformed AcroForm data.
    pub fn form_fields(&self) -> Result<Vec<FormField>> {
        let doc = &self.inner;
        let mut out = Vec::new();
        // Fields can inherit one huge `/V`, and widgets repeat it: bound the
        // bytes copied out. Values past the budget come back empty.
        let mut budget = 64_usize << 20;
        for f in form_tree::fields(doc) {
            let value = form_tree::dict(doc, f.id)
                .and_then(|d| form_tree::inherited(doc, d, b"V"))
                .filter(|v| {
                    let len = match v {
                        Object::Name(b) | Object::String(b, _) => b.len(),
                        _ => 0,
                    };
                    let cost = len.saturating_mul(f.widgets.len());
                    budget.checked_sub(cost).map(|left| budget = left).is_some()
                })
                .and_then(|v| match v {
                    Object::Name(n) => Some(String::from_utf8_lossy(n).into_owned()),
                    other => helpers::lopdf_string_to_rust(other),
                })
                .unwrap_or_default();
            out.extend(f.widgets.iter().map(|_| FormField {
                name: f.name.clone(),
                field_type: f.kind.clone(),
                value: value.clone(),
            }));
        }
        Ok(out)
    }

    /// Fills one or more form fields by name.
    ///
    /// `values` is a slice of `(field_name, value_string)` pairs.
    ///
    /// - **Text fields** take the string as-is.
    /// - **Check boxes and radio buttons** take the name of one of the
    ///   field's states (or its `/Opt` export value). The strings `"true"`,
    ///   `"yes"`, `"on"`, `"1"` (case-insensitive) pick the first state;
    ///   anything else turns the field off.
    /// - **Choice fields** take an export value or a displayed option.
    ///
    /// An appearance stream is written for every filled widget, so the value
    /// shows in viewers and printers. Text the field's own font cannot show
    /// (such as Japanese) gets no appearance; `/NeedAppearances` is then set
    /// so that the viewer builds one. Use
    /// [`fill_form_with_font`](Document::fill_form_with_font) for such text.
    ///
    /// Widgets that sit on a page but are missing from `/AcroForm /Fields`
    /// can be filled too, and are then listed there.
    ///
    /// Returns the number of fields that were updated.
    ///
    /// # Errors
    /// Returns [`Error::InvalidInput`] if called after [`save`](Document::save).
    pub fn fill_form(&mut self, values: &[(&str, &str)]) -> Result<usize> {
        self.fill_form_impl(values, None)
    }

    /// Like [`fill_form`](Document::fill_form), but draws text and choice
    /// fields with a font from [`embed_font`](Document::embed_font), so that
    /// any script the font covers shows. The characters used are subset and
    /// embedded once per call.
    ///
    /// # Errors
    /// Returns [`Error::InvalidInput`] if called after [`save`](Document::save)
    /// and [`Error::InvalidFont`] if `font` is not from this document.
    ///
    /// # Example
    /// ```no_run
    /// # fn main() -> harumi::Result<()> {
    /// let mut doc = harumi::Document::from_file("form.pdf")?;
    /// let font = doc.embed_font(&std::fs::read("NotoSansJP-Regular.ttf")?)?;
    /// doc.fill_form_with_font(&[("name", "山田 太郎")], font)?;
    /// doc.save("filled.pdf")?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn fill_form_with_font(
        &mut self,
        values: &[(&str, &str)],
        font: FontHandle,
    ) -> Result<usize> {
        if self.raw_fonts.get(font.0 as usize).is_none() {
            return Err(Error::InvalidFont(font.0));
        }
        self.fill_form_impl(values, Some(font))
    }

    /// Creates a new text field on the specified page.
    ///
    /// The field is added to the document's `/AcroForm` if it doesn't exist,
    /// and registered in the page's `/Annots` array.
    ///
    /// The `rect` parameter is `[x, y, width, height]` in PDF points
    /// (origin: bottom-left of page).
    ///
    /// # Errors
    /// - [`Error::PageNotFound`] if the page number is invalid.
    /// - [`Error::InvalidInput`] if field creation fails.
    pub fn add_text_field(
        &mut self,
        page: u32,
        name: &str,
        rect: [f32; 4],
        options: &TextFieldOptions,
    ) -> Result<()> {
        self.ensure_not_finalized("add_text_field() called after save(); create a new Document")?;

        let page_id = *self
            .inner
            .get_pages()
            .get(&page)
            .ok_or(Error::PageNotFound(page))?;

        check_finite(&rect, "add_text_field rect")?;

        let acroform_id = ensure_acroform(&mut self.inner)?;

        // Build widget dictionary
        let mut widget_dict = Dictionary::new();
        widget_dict.set("Type", Object::Name(b"Annot".to_vec()));
        widget_dict.set("Subtype", Object::Name(b"Widget".to_vec()));
        widget_dict.set("FT", Object::Name(b"Tx".to_vec()));
        widget_dict.set(
            "T",
            Object::String(name.as_bytes().to_vec(), StringFormat::Literal),
        );
        widget_dict.set(
            "Rect",
            Object::Array(vec![
                crate::pdf_real(rect[0]),
                crate::pdf_real(rect[1]),
                crate::pdf_real(rect[0] + rect[2]),
                crate::pdf_real(rect[1] + rect[3]),
            ]),
        );
        widget_dict.set("P", Object::Reference(page_id));
        widget_dict.set(
            "DA",
            Object::String(b"/Helv 12 Tf 0 g".to_vec(), StringFormat::Literal),
        );

        // Set flags
        let mut flags = 0i64;
        if options.multiline {
            flags |= 1 << 12;
        }
        if options.read_only {
            flags |= 1;
        }
        if flags != 0 {
            widget_dict.set("Ff", Object::Integer(flags));
        }

        // Set default value
        if !options.default_value.is_empty() {
            widget_dict.set("V", pdf_text_string(&options.default_value));
        }

        let widget_id = self.inner.add_object(Object::Dictionary(widget_dict));

        // Add to AcroForm /Fields array
        let acroform_dict = self.inner.get_object_mut(acroform_id)?.as_dict_mut()?;
        let fields_arr = if let Ok(Object::Array(arr)) = acroform_dict.get(b"Fields") {
            let mut arr = arr.clone();
            arr.push(Object::Reference(widget_id));
            arr
        } else {
            vec![Object::Reference(widget_id)]
        };
        acroform_dict.set("Fields", Object::Array(fields_arr));

        // Add to page /Annots array
        append_annotation_to_page(&mut self.inner, page_id, widget_id)?;

        // Signal viewers to regenerate appearances
        if let Ok(d) = self.inner.get_object_mut(acroform_id)?.as_dict_mut() {
            d.set("NeedAppearances", Object::Boolean(true));
        }

        Ok(())
    }

    /// Creates a new checkbox field on the specified page.
    ///
    /// The `rect` parameter is `[x, y, width, height]` in PDF points.
    ///
    /// # Errors
    /// - [`Error::PageNotFound`] if the page number is invalid.
    /// - [`Error::InvalidInput`] if field creation fails.
    pub fn add_checkbox(
        &mut self,
        page: u32,
        name: &str,
        rect: [f32; 4],
        checked: bool,
    ) -> Result<()> {
        self.ensure_not_finalized("add_checkbox() called after save(); create a new Document")?;

        let page_id = *self
            .inner
            .get_pages()
            .get(&page)
            .ok_or(Error::PageNotFound(page))?;

        check_finite(&rect, "add_checkbox rect")?;

        let acroform_id = ensure_acroform(&mut self.inner)?;

        let state = if checked {
            b"Yes".as_ref()
        } else {
            b"Off".as_ref()
        };

        let mut widget_dict = Dictionary::new();
        widget_dict.set("Type", Object::Name(b"Annot".to_vec()));
        widget_dict.set("Subtype", Object::Name(b"Widget".to_vec()));
        widget_dict.set("FT", Object::Name(b"Btn".to_vec()));
        widget_dict.set(
            "T",
            Object::String(name.as_bytes().to_vec(), StringFormat::Literal),
        );
        widget_dict.set(
            "Rect",
            Object::Array(vec![
                crate::pdf_real(rect[0]),
                crate::pdf_real(rect[1]),
                crate::pdf_real(rect[0] + rect[2]),
                crate::pdf_real(rect[1] + rect[3]),
            ]),
        );
        widget_dict.set("P", Object::Reference(page_id));
        widget_dict.set("V", Object::Name(state.to_vec()));
        widget_dict.set("AS", Object::Name(state.to_vec()));
        widget_dict.set(
            "DA",
            Object::String(b"/Helv 12 Tf 0 g".to_vec(), StringFormat::Literal),
        );

        let widget_id = self.inner.add_object(Object::Dictionary(widget_dict));

        // Add to AcroForm /Fields array
        let acroform_dict = self.inner.get_object_mut(acroform_id)?.as_dict_mut()?;
        let fields_arr = if let Ok(Object::Array(arr)) = acroform_dict.get(b"Fields") {
            let mut arr = arr.clone();
            arr.push(Object::Reference(widget_id));
            arr
        } else {
            vec![Object::Reference(widget_id)]
        };
        acroform_dict.set("Fields", Object::Array(fields_arr));

        // Add to page /Annots array
        append_annotation_to_page(&mut self.inner, page_id, widget_id)?;

        // Signal viewers to regenerate appearances
        if let Ok(d) = self.inner.get_object_mut(acroform_id)?.as_dict_mut() {
            d.set("NeedAppearances", Object::Boolean(true));
        }

        Ok(())
    }

    /// Creates a new radio button group on the specified page.
    ///
    /// Each button in `buttons` is a `(value_name, rect)` pair where `rect` is
    /// `[x, y, width, height]` in PDF points.
    ///
    /// # Errors
    /// - [`Error::PageNotFound`] if the page number is invalid.
    /// - [`Error::InvalidInput`] if field creation fails or `buttons` is empty.
    pub fn add_radio_group(
        &mut self,
        page: u32,
        group_name: &str,
        buttons: &[(&str, [f32; 4])],
        selected: Option<&str>,
    ) -> Result<()> {
        self.ensure_not_finalized("add_radio_group() called after save(); create a new Document")?;

        if buttons.is_empty() {
            return Err(Error::InvalidInput(
                "radio group must have at least one button".into(),
            ));
        }

        let page_id = *self
            .inner
            .get_pages()
            .get(&page)
            .ok_or(Error::PageNotFound(page))?;

        let acroform_id = ensure_acroform(&mut self.inner)?;

        // Determine which button is selected
        let selected_value = selected.unwrap_or_else(|| buttons[0].0);

        // Create parent field dictionary (intermediate node, no /Subtype)
        let mut parent_dict = Dictionary::new();
        parent_dict.set("FT", Object::Name(b"Btn".to_vec()));
        parent_dict.set("Ff", Object::Integer(1 << 15)); // Radio flag
        parent_dict.set(
            "T",
            Object::String(group_name.as_bytes().to_vec(), StringFormat::Literal),
        );
        parent_dict.set("V", Object::Name(selected_value.as_bytes().to_vec()));

        let parent_id = self
            .inner
            .add_object(Object::Dictionary(parent_dict.clone()));

        let mut kids = Vec::new();
        for (value_name, rect) in buttons {
            check_finite(rect, "radio button rect")?;

            let is_selected = value_name == &selected_value;
            let state = if is_selected {
                b"Yes".as_ref()
            } else {
                b"Off".as_ref()
            };

            let mut button_dict = Dictionary::new();
            button_dict.set("Type", Object::Name(b"Annot".to_vec()));
            button_dict.set("Subtype", Object::Name(b"Widget".to_vec()));
            button_dict.set(
                "Rect",
                Object::Array(vec![
                    crate::pdf_real(rect[0]),
                    crate::pdf_real(rect[1]),
                    crate::pdf_real(rect[0] + rect[2]),
                    crate::pdf_real(rect[1] + rect[3]),
                ]),
            );
            button_dict.set("Parent", Object::Reference(parent_id));
            button_dict.set("P", Object::Reference(page_id));
            button_dict.set("AS", Object::Name(state.to_vec()));
            button_dict.set("V", Object::Name(value_name.as_bytes().to_vec()));
            button_dict.set(
                "DA",
                Object::String(b"/Helv 12 Tf 0 g".to_vec(), StringFormat::Literal),
            );

            let button_id = self.inner.add_object(Object::Dictionary(button_dict));
            kids.push(Object::Reference(button_id));

            // Add to page /Annots array
            append_annotation_to_page(&mut self.inner, page_id, button_id)?;
        }

        // Update parent dict with /Kids array
        let parent_dict_mut = self.inner.get_object_mut(parent_id)?.as_dict_mut()?;
        parent_dict_mut.set("Kids", Object::Array(kids));

        // Add to AcroForm /Fields array
        let acroform_dict = self.inner.get_object_mut(acroform_id)?.as_dict_mut()?;
        let fields_arr = if let Ok(Object::Array(arr)) = acroform_dict.get(b"Fields") {
            let mut arr = arr.clone();
            arr.push(Object::Reference(parent_id));
            arr
        } else {
            vec![Object::Reference(parent_id)]
        };
        acroform_dict.set("Fields", Object::Array(fields_arr));

        // Signal viewers to regenerate appearances
        if let Ok(d) = self.inner.get_object_mut(acroform_id)?.as_dict_mut() {
            d.set("NeedAppearances", Object::Boolean(true));
        }

        Ok(())
    }

    /// Adds a digital signature field to a page.
    ///
    /// The signature field is a widget annotation that will hold a digital signature.
    /// After calling this method, use [`sign_document`](Document::sign_document) to create
    /// the actual signature (requires the `digital-signature` feature).
    ///
    /// # Arguments
    ///
    /// * `page` — 1-indexed page number
    /// * `rect` — [x, y, width, height] of the signature field
    /// * `options` — [`SignatureFieldOptions`](crate::SignatureFieldOptions) with field metadata
    ///
    /// # Example
    /// ```no_run
    /// # #[cfg(feature = "digital-signature")] {
    /// # use harumi::{Document, SignatureFieldOptions};
    /// # fn main() -> harumi::Result<()> {
    /// let mut doc = Document::from_file("unsigned.pdf")?;
    /// let options = SignatureFieldOptions {
    ///     field_name: "Sig1".into(),
    ///     reason: Some("Approval".into()),
    ///     contact_info: None,
    ///     lock_permissions: false,
    /// };
    /// doc.add_signature_field(1, [50.0, 600.0, 200.0, 50.0], &options)?;
    /// # Ok(())
    /// # }
    /// # }
    /// ```
    #[cfg(feature = "digital-signature")]
    pub fn add_signature_field(
        &mut self,
        page: u32,
        rect: [f32; 4],
        options: &crate::SignatureFieldOptions,
    ) -> Result<()> {
        self.ensure_not_finalized("add_signature_field() called after save()")?;

        check_finite(&rect, "signature field rect")?;

        let page_id = *self
            .inner
            .get_pages()
            .get(&page)
            .ok_or(Error::PageNotFound(page))?;

        let acroform_id = ensure_acroform(&mut self.inner)?;

        let mut sig_dict = Dictionary::new();
        sig_dict.set("Type", Object::Name(b"Sig".to_vec()));
        sig_dict.set("Filter", Object::Name(b"Adobe.PPKLite".to_vec()));
        sig_dict.set("SubFilter", Object::Name(b"adbe.pkcs7.detached".to_vec()));

        if let Some(reason) = &options.reason {
            sig_dict.set(
                "Reason",
                Object::String(reason.as_bytes().to_vec(), StringFormat::Literal),
            );
        }

        if let Some(contact) = &options.contact_info {
            sig_dict.set(
                "ContactInfo",
                Object::String(contact.as_bytes().to_vec(), StringFormat::Literal),
            );
        }

        let sig_id = self.inner.add_object(Object::Dictionary(sig_dict));

        let mut field_dict = Dictionary::new();
        field_dict.set("Type", Object::Name(b"Annot".to_vec()));
        field_dict.set("Subtype", Object::Name(b"Widget".to_vec()));
        field_dict.set("FT", Object::Name(b"Sig".to_vec()));
        field_dict.set(
            "T",
            Object::String(
                options.field_name.as_bytes().to_vec(),
                StringFormat::Literal,
            ),
        );
        field_dict.set(
            "Rect",
            Object::Array(vec![
                crate::pdf_real(rect[0]),
                crate::pdf_real(rect[1]),
                crate::pdf_real(rect[0] + rect[2]),
                crate::pdf_real(rect[1] + rect[3]),
            ]),
        );
        field_dict.set("V", Object::Reference(sig_id));
        field_dict.set("P", Object::Reference(page_id));
        field_dict.set(
            "DA",
            Object::String(b"/Helv 12 Tf 0 g".to_vec(), StringFormat::Literal),
        );

        let field_id = self.inner.add_object(Object::Dictionary(field_dict));

        // Add to page /Annots array
        append_annotation_to_page(&mut self.inner, page_id, field_id)?;

        // Add to AcroForm /Fields array
        let acroform_dict = self.inner.get_object_mut(acroform_id)?.as_dict_mut()?;
        let fields_arr = if let Ok(Object::Array(arr)) = acroform_dict.get(b"Fields") {
            let mut arr = arr.clone();
            arr.push(Object::Reference(field_id));
            arr
        } else {
            vec![Object::Reference(field_id)]
        };
        acroform_dict.set("Fields", Object::Array(fields_arr));

        if let Ok(d) = self.inner.get_object_mut(acroform_id)?.as_dict_mut() {
            d.set("NeedAppearances", Object::Boolean(true));
        }

        Ok(())
    }
}
