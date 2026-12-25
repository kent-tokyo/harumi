//! Writing values into form fields and giving their widgets appearances.

use std::collections::{BTreeMap, HashMap, HashSet};

use lopdf::{Dictionary, Object, ObjectId};

use super::form_appearance::{self as ap, Shown, TextFont};
use super::form_tree::{self, FF_PUSH, Field, dict, inherited, resolve};
use super::helpers::{ensure_acroform, pdf_text_string};
use super::types::{Document, FieldType};
use crate::error::Result;
use crate::font::{FontHandle, face::Face};

/// Most "on" states read from one widget: many widgets may share a large
/// `/AP /N` dictionary.
const MAX_STATES: usize = 16;
/// Longest state name kept (the PDF limit for names).
const MAX_STATE_NAME: usize = 127;
/// Most bytes of shown text and appearance content one call produces.
const APPEARANCE_BUDGET: usize = 32 << 20;
/// What a widget costs at least, which also bounds how many are drawn.
const WIDGET_COST: usize = 4096;

/// Whether a font written directly into `/DR` is small enough to copy.
fn small_font(font: &Object) -> bool {
    let plain = |o: &Object| match o {
        Object::Name(n) => n.len() <= MAX_STATE_NAME,
        Object::Integer(_) | Object::Real(_) | Object::Reference(_) => true,
        _ => false,
    };
    font.as_dict().is_ok_and(|d| {
        d.len() <= 16
            && d.iter().all(|(_, v)| match v {
                Object::Array(a) => a.len() <= 256 && a.iter().all(plain),
                other => plain(other),
            })
    })
}

/// A text or choice field waiting for its appearances.
struct Pending {
    field: Field,
    shown: Shown,
}

/// The names of a button widget's "on" appearance states.
fn on_states(doc: &lopdf::Document, widget: &Dictionary) -> Vec<Vec<u8>> {
    let normal = widget
        .get(b"AP")
        .ok()
        .and_then(|o| resolve(doc, o))
        .and_then(|o| o.as_dict().ok())
        .and_then(|ap| ap.get(b"N").ok())
        .and_then(|o| resolve(doc, o));
    match normal {
        Some(Object::Dictionary(states)) => states
            .iter()
            .map(|(name, _)| name)
            .filter(|name| name.as_slice() != b"Off" && name.len() <= MAX_STATE_NAME)
            .take(MAX_STATES)
            .cloned()
            .collect(),
        _ => Vec::new(),
    }
}

/// The state `value` selects among the widgets' states, `None` for off.
fn choose_state(
    doc: &lopdf::Document,
    field: &Field,
    states: &[Vec<u8>],
    value: &str,
) -> Option<Vec<u8>> {
    if let Some(s) = states.iter().find(|s| s.as_slice() == value.as_bytes()) {
        return Some(s.clone());
    }
    if let Some(d) = dict(doc, field.id)
        && let Some(i) = ap::options(doc, d)
            .iter()
            .position(|(export, _)| export == value)
        && let Some(s) = states.get(i)
    {
        return Some(s.clone());
    }
    if matches!(
        value.to_ascii_lowercase().as_str(),
        "true" | "yes" | "on" | "1"
    ) {
        return states.first().cloned();
    }
    None
}

impl Document {
    fn fill_button(&mut self, field: &Field, value: &str) -> Result<bool> {
        let doc = &self.inner;
        // One state per widget, and whether the widget still needs drawing.
        let mut widgets: Vec<(ObjectId, Vec<Vec<u8>>, bool)> = Vec::new();
        for &id in &field.widgets {
            let Some(d) = dict(doc, id) else {
                continue;
            };
            let mut states = on_states(doc, d);
            let bare = states.is_empty();
            if bare {
                // harumi's radio buttons name their state in `/V`.
                let own = (id != field.id)
                    .then(|| d.get(b"V").and_then(Object::as_name).ok())
                    .flatten()
                    .filter(|n| n.len() <= MAX_STATE_NAME);
                states.push(own.unwrap_or(b"Yes").to_vec());
            }
            widgets.push((id, states, bare));
        }
        // One entry per widget first, so that `/Opt` indices line up.
        let mut states: Vec<Vec<u8>> = widgets.iter().map(|w| w.1[0].clone()).collect();
        states.extend(widgets.iter().flat_map(|w| w.1.iter().skip(1).cloned()));
        let chosen = choose_state(doc, field, &states, value);
        let radio = field.kind == FieldType::Radio;

        for (id, states, bare) in widgets {
            let state = chosen
                .as_ref()
                .filter(|c| states.contains(c))
                .cloned()
                .unwrap_or_else(|| b"Off".to_vec());
            let drawn = if bare {
                dict(&self.inner, id).and_then(|d| {
                    Some((
                        ap::button_appearance(&self.inner, d, radio, true)?,
                        ap::button_appearance(&self.inner, d, radio, false)?,
                    ))
                })
            } else {
                None
            };
            let appearance = drawn.map(|(on, off)| {
                let mut normal = Dictionary::new();
                normal.set(
                    states[0].clone(),
                    Object::Reference(self.inner.add_object(on)),
                );
                normal.set("Off", Object::Reference(self.inner.add_object(off)));
                let mut appearance = Dictionary::new();
                appearance.set("N", Object::Dictionary(normal));
                appearance
            });
            let d = self.inner.get_object_mut(id)?.as_dict_mut()?;
            d.set("AS", Object::Name(state));
            if let Some(a) = appearance {
                d.set("AP", Object::Dictionary(a));
            }
        }
        let d = self.inner.get_object_mut(field.id)?.as_dict_mut()?;
        d.set("V", Object::Name(chosen.unwrap_or_else(|| b"Off".to_vec())));
        Ok(true)
    }

    /// Sets `/V` and, if `draw`, returns what the field's widgets should show.
    fn set_text_value(&mut self, field: &Field, value: &str, draw: bool) -> Result<Option<Shown>> {
        let choice = field.kind == FieldType::Choice;
        let Some(d) = dict(&self.inner, field.id) else {
            return Ok(None);
        };
        let mut stored = value.to_owned();
        let mut index = None;
        if choice && draw {
            let opts = ap::options(&self.inner, d);
            index = opts
                .iter()
                .position(|(export, _)| export == value)
                .or_else(|| opts.iter().position(|(_, display)| display == value));
            if let Some(i) = index {
                stored.clone_from(&opts[i].0);
            }
        }
        let shown = draw.then(|| ap::shown_value(&self.inner, d, choice, field.flags, &stored));
        let d = self.inner.get_object_mut(field.id)?.as_dict_mut()?;
        d.set("V", pdf_text_string(&stored));
        // A stale rich text value or selection would override the new one.
        d.remove(b"RV");
        d.remove(b"I");
        if let Some(i) = index {
            d.set("I", Object::Array(vec![Object::Integer(i as i64)]));
        }
        Ok(shown)
    }

    /// Embeds the characters of `pending` that `font` has glyphs for.
    fn embed_form_font(
        &mut self,
        font: FontHandle,
        pending: &[Pending],
    ) -> Result<Option<TextFont>> {
        let raw = self
            .raw_fonts
            .get(font.0 as usize)
            .ok_or(crate::error::Error::InvalidFont(font.0))?;
        let face = Face::parse(&raw.ttf_bytes, 0)
            .map_err(|e| crate::error::Error::FontParse(e.to_string()))?;
        let mut chars: Vec<char> = pending
            .iter()
            .flat_map(|p| p.shown.texts())
            .flat_map(str::chars)
            .filter(|&c| !c.is_control() && face.glyph_index(c).is_some())
            .collect();
        chars.sort_unstable();
        chars.dedup();
        if chars.is_empty() {
            return Ok(None);
        }
        let Some(state) = self
            .embed_pending_fonts(&HashMap::from([(font.0, chars)]))?
            .remove(&font.0)
        else {
            return Ok(None);
        };
        let upm = f32::from(state.units_per_em.max(1));
        let glyphs: BTreeMap<char, (u16, f32)> = state
            .char_to_gid
            .iter()
            .map(|(&c, &gid)| {
                let advance = state.gid_to_advance.get(&gid).copied().unwrap_or(0);
                (c, (gid, f32::from(advance) * 1000.0 / upm))
            })
            .collect();
        Ok(Some(TextFont {
            name: state.ef.pdf_name,
            id: state.ef.type0_id,
            glyphs,
            two_byte: true,
        }))
    }

    /// The font named by the widget's `/DA` when it can show `shown`, else
    /// Helvetica. `None` when neither can.
    fn widget_font(
        &mut self,
        widget: ObjectId,
        shown: &Shown,
        helvetica: &mut Option<ObjectId>,
    ) -> Result<Option<TextFont>> {
        let covers = |font: &TextFont| shown.texts().iter().all(|t| font.covers(t));
        let own = dict(&self.inner, widget).and_then(|d| {
            let name = ap::default_appearance(&self.inner, d).0?;
            // The name is written into a content stream unescaped.
            if !name
                .iter()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.+,".contains(b))
            {
                return None;
            }
            let object = ap::resource_font(&self.inner, d, &name)?;
            let font = resolve(&self.inner, object)?.as_dict().ok()?;
            let glyphs = ap::simple_font_glyphs(&self.inner, font)?;
            Some((name, object.clone(), glyphs))
        });
        if let Some((name, object, glyphs)) = own {
            let mut font = TextFont {
                name,
                id: (0, 0),
                glyphs,
                two_byte: false,
            };
            let copyable = matches!(object, Object::Reference(_)) || small_font(&object);
            if copyable && covers(&font) {
                font.id = match object {
                    Object::Reference(id) => id,
                    direct => self.inner.add_object(direct),
                };
                return Ok(Some(font));
            }
        }
        let mut d = Dictionary::new();
        d.set("Type", Object::Name(b"Font".to_vec()));
        d.set("Subtype", Object::Name(b"Type1".to_vec()));
        d.set("BaseFont", Object::Name(b"Helvetica".to_vec()));
        d.set("Encoding", Object::Name(b"WinAnsiEncoding".to_vec()));
        let Some(glyphs) = ap::simple_font_glyphs(&self.inner, &d) else {
            return Ok(None);
        };
        let mut font = TextFont {
            name: b"HrmHelv".to_vec(),
            id: (0, 0),
            glyphs,
            two_byte: false,
        };
        if !covers(&font) {
            return Ok(None);
        }
        font.id = *helvetica.get_or_insert_with(|| self.inner.add_object(d));
        Ok(Some(font))
    }

    pub(super) fn fill_form_impl(
        &mut self,
        values: &[(&str, &str)],
        font: Option<FontHandle>,
    ) -> Result<usize> {
        self.ensure_not_finalized("fill_form() called after save(); create a new Document")?;
        if values.is_empty() {
            return Ok(0);
        }
        let fields = form_tree::fields(&self.inner);
        let mut by_name: HashMap<&str, Vec<usize>> = HashMap::new();
        for (i, f) in fields.iter().enumerate() {
            by_name.entry(f.name.as_str()).or_default().push(i);
        }
        // The last value given for a field wins.
        let mut targets: BTreeMap<usize, &str> = BTreeMap::new();
        let mut updated = 0usize;
        for (name, value) in values {
            if let Some(found) = by_name.get(name) {
                updated += 1;
                targets.extend(found.iter().map(|&i| (i, *value)));
            }
        }

        if targets.is_empty() {
            return Ok(0);
        }
        let form_id = ensure_acroform(&mut self.inner)?;
        self.register_fields(form_id, targets.keys().map(|&i| fields[i].id).collect())?;

        let mut pending = Vec::new();
        let mut fields: Vec<Option<Field>> = fields.into_iter().map(Some).collect();
        let mut incomplete = false;
        let mut budget = APPEARANCE_BUDGET;
        for (i, value) in targets {
            let Some(field) = fields[i].take() else {
                continue;
            };
            match field.kind {
                FieldType::Checkbox | FieldType::Radio => {
                    if field.flags & FF_PUSH == 0 {
                        self.fill_button(&field, value)?;
                    }
                }
                FieldType::Text | FieldType::Choice => {
                    let shown = self.set_text_value(&field, value, budget > 0)?;
                    if let Some(shown) = shown {
                        let cost = shown.texts().iter().map(|t| t.len() + 32).sum::<usize>();
                        match budget.checked_sub(cost) {
                            Some(left) => budget = left,
                            None => budget = 0,
                        }
                        pending.push(Pending { field, shown });
                    } else {
                        // Over budget: the old appearance would be stale.
                        for &widget in &field.widgets {
                            if let Ok(d) = self.inner.get_object_mut(widget)?.as_dict_mut() {
                                d.remove(b"AP");
                            }
                        }
                        incomplete = true;
                    }
                }
                FieldType::Signature | FieldType::Unknown => {
                    let d = self.inner.get_object_mut(field.id)?.as_dict_mut()?;
                    d.set("V", pdf_text_string(value));
                    incomplete = true;
                }
            }
        }

        let embedded = match font {
            Some(handle) if !pending.is_empty() => self.embed_form_font(handle, &pending)?,
            _ => None,
        };
        let mut helvetica = None;
        for Pending { field, shown } in &pending {
            for &widget in &field.widgets {
                if budget == 0 {
                    if let Ok(d) = self.inner.get_object_mut(widget)?.as_dict_mut() {
                        d.remove(b"AP");
                        incomplete = true;
                    }
                    continue;
                }
                let chosen;
                let text_font = match (&font, &embedded) {
                    (Some(_), Some(f)) if shown.texts().iter().all(|t| f.covers(t)) => Some(f),
                    _ => {
                        chosen = self.widget_font(widget, shown, &mut helvetica)?;
                        chosen.as_ref()
                    }
                };
                let Some(d) = dict(&self.inner, widget) else {
                    continue;
                };
                let choice = field.kind == FieldType::Choice;
                let stream = text_font.and_then(|f| {
                    ap::text_appearance(&self.inner, d, f, shown, field.flags, choice)
                });
                let cost = stream.as_ref().map_or(0, |s| s.content.len());
                budget = budget.saturating_sub(cost.max(WIDGET_COST));
                // A widget without an area shows nothing anyway.
                incomplete |= text_font.is_none() && d.has(b"Rect");
                let normal = stream.map(|s| self.inner.add_object(s));
                let d = self.inner.get_object_mut(widget)?.as_dict_mut()?;
                match normal {
                    Some(id) => {
                        let mut appearance = Dictionary::new();
                        appearance.set("N", Object::Reference(id));
                        d.set("AP", Object::Dictionary(appearance));
                    }
                    // The old appearance would show the old value.
                    None => {
                        d.remove(b"AP");
                    }
                }
            }
        }

        if incomplete {
            let form = self.inner.get_object_mut(form_id)?.as_dict_mut()?;
            form.set("NeedAppearances", Object::Boolean(true));
        } else if updated > 0 && self.every_value_drawn() {
            let form = self.inner.get_object_mut(form_id)?.as_dict_mut()?;
            form.remove(b"NeedAppearances");
        }
        Ok(updated)
    }

    /// Lists in `/Fields` any of the fields found only through a page.
    fn register_fields(&mut self, form_id: ObjectId, ids: Vec<ObjectId>) -> Result<()> {
        let doc = &self.inner;
        let entry = dict(doc, form_id).and_then(|f| f.get(b"Fields").ok());
        let list_id = entry.and_then(|o| o.as_reference().ok());
        let mut list = entry
            .and_then(|o| resolve(doc, o))
            .and_then(|o| o.as_array().ok())
            .cloned()
            .unwrap_or_default();
        let mut known: HashSet<ObjectId> =
            list.iter().filter_map(|o| o.as_reference().ok()).collect();
        let before = list.len();
        for id in ids {
            let root = form_tree::root(doc, id);
            if known.insert(root) {
                list.push(Object::Reference(root));
            }
        }
        if list.len() == before {
            return Ok(());
        }
        match list_id {
            Some(id) => *self.inner.get_object_mut(id)? = Object::Array(list),
            None => self
                .inner
                .get_object_mut(form_id)?
                .as_dict_mut()?
                .set("Fields", Object::Array(list)),
        }
        Ok(())
    }

    /// Whether every text or choice widget that has a value also has an
    /// appearance, so that viewers need not build any.
    fn every_value_drawn(&self) -> bool {
        let doc = &self.inner;
        form_tree::fields(doc)
            .iter()
            .filter(|f| matches!(f.kind, FieldType::Text | FieldType::Choice))
            .all(|f| {
                let empty = dict(doc, f.id)
                    .and_then(|d| inherited(doc, d, b"V"))
                    .is_none_or(|v| v.as_str().is_ok_and(<[u8]>::is_empty));
                empty
                    || f.widgets
                        .iter()
                        .all(|&w| dict(doc, w).is_none_or(|d| d.has(b"AP")))
            })
    }
}
