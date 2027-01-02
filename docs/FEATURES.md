# harumi — Full Feature List

> Selection guide: choose harumi for existing-PDF, position-aware CJK text
> write-back and Pure Rust/WASM document automation. Use the [PDF ecosystem
> comparison](PDF_ECOSYSTEM.md) to select or combine it with renderers,
> new-document generators, low-level editors, and bulk readers.

- [Extraction and search](#extraction-and-search)
- [Replacing and translating text](#replacing-and-translating-text)
- [Flow and HTML generation](#flow-and-html-generation)
- [Forms, annotations, links and outlines](#forms-annotations-links-and-outlines)
- [Pages, structure and saving](#pages-structure-and-saving)
- [Security](#security)
- [Drawing and overlays](#drawing-and-overlays)
- [Rendering](#rendering)

## Extraction and search

| Need | harumi |
|---|---|
| Need to extract text positions from an existing PDF | `extract_text_runs` decodes CID fonts and standard simple fonts (Type1, TrueType, Type3, WinAnsi, etc.) |
| Need per-glyph boxes (highlight, hit testing, redaction) | `doc.extract_text_chars(page)` returns one `TextChar` per glyph with `origin`, `advance`, and `bbox` |
| Need to find a word or phrase and where it is | `doc.find_text(page, query, &SearchOptions::default())` returns each match with one box per line; also across line breaks, hyphenation, ligatures, full-width forms and right-to-left text; `find_text_all` searches every page, `text_page` reads a page once |
| Need page text in reading order | `doc.extract_text_ordered(page)` returns lines with word spacing, multi-column blocks, vertical CJK columns (right to left), and RTL lines in logical order |
| Need the displayed page size | `doc.page_size(page)` returns the CropBox size with `/Rotate` and `/UserUnit` applied |
| Need to open a large or remote PDF without reading all of it | `LazyDocument::open(source)` + `load_page(n)` fetch only the objects a page uses; `ChunkedSource` reports the byte ranges still missing |
| Need to extract an embedded image from a scanned PDF | `extract_page_images` returns each image a page draws as JPEG or PNG bytes with its position (`image` feature; add `jbig2` / `jpx` for those codecs) |
| Need bold/italic/font-family from extracted text | `TextFragment::is_bold`, `is_italic`, `font_family`, `base_font` are parsed from `/BaseFont` |
| Need to detect column layout from extracted text | `detect_text_columns(&frags, page_width)` returns `Vec<ColumnZone>` by gap detection |
| Need to group extracted fragments into lines or paragraphs | `group_text_fragments(&frags, GroupingStrategy::Paragraph)` returns `TextGroup`s |
| Need page Markdown for RAG or LLM input | `doc.extract_as_markdown(page)` gives reading order, paragraphs, headings and tables ([measured](BENCHMARKS.md#markdown-extraction)); complex or unruled tables can come out as text |
| Need bulk semantic extraction across a PDF | `extract_all_text_chunks()` preserves 1-based page numbers and empty pages; `extract_all_as_markdown()` emits deterministic `<!-- page: N -->` markers |
| Need page-local diagnostics during bulk extraction | `extract_all_text_runs_verbose()` returns `PageTextExtraction` records with fragments and `ExtractionWarning`s grouped by 1-based page |
| Need a stable JSON handoff for bulk extraction | Enable the optional `json` feature and call `extract_all_text_runs_json()`; output uses the `harumi-extraction-v1` envelope |
| Need bounded or resumable bulk extraction | `for_each_text_runs_verbose_batch()` emits one owned page batch at a time; `extract_text_runs_verbose_page_range()` retries an inclusive page range |
| Need to check whether a font file covers a given character | `font_covers_char(font_bytes, ch) -> bool` queries the font cmap |
| Need to extract text from a PDF table cell by cell | `extract_table_cells(&frags, page_width, page_height)` returns heuristic row/column/text/bbox cells |
| Need to extract PDF table borders (vector rules) | `doc.extract_vector_rules(page) -> Vec<VectorRule>` |
| Need to preserve 90°/270° text direction during overlay | `TextFragment::rotation_degrees` is propagated by `harumi-ai` for common vertical lines |
| Need basic CJK vertical extraction | Type0 `/Identity-V` with `/DW2`/`/W2` metrics and common 90°/270° placement; complex mixed composition remains best-effort |
| Need source text opacity in extraction | `TextFragment::opacity` from page or directly processed Form XObject `/ExtGState /ca` |

## Replacing and translating text

| Need | harumi |
|---|---|
| Need to replace text in an existing PDF (new font) | `page.replace_text(old, new, font)` rewrites the content stream in-place; returns the match count as `usize`; automatic font-switching and width compensation |
| Need to replace text using the original font | `page.replace_text_preserve_font(old, new)` — no `FontHandle` needed; returns match count; validates glyphs eagerly (not at `save()`) |
| Need replaced text to keep the line layout | `ReplaceOptions::fit_to_original_width = true` with `replace_text_preserve_font_opts` compresses (`Tz`) and then shrinks a longer replacement into the original width; text after it on the same line does not move. `fit_width_factor` allows extra room; `replace_text_resubset_opts` with `wrap_to_original_width` wraps instead |
| Need to check replaceability without modifying | `page.can_replace_text(old, new)` — pure read-only scan; returns match count or `Err(FontCharNotMapped)` |
| Need to replace text spanning multiple Tj operators or font runs | `replace_text` / `replace_text_preserve_font` — cross-operator **and** cross-Tf matching supported |
| Need to plan text layout in a fixed rectangle | `doc.fit_text_to_box(text, font, rect, font_size, opts) -> FitResult` |
| Need to detect overlaps between planned text boxes | `detect_collisions(boxes) -> Vec<Collision>` |
| Need layout regions for translation | `extract_layout_regions(&frags, page_w, page_h, opts) -> Vec<LayoutRegion>` |
| Need to batch-plan translated text into layout cells | `doc.plan_text_for_regions(regions, replacements, font, opts) -> Vec<RegionFitPlan>` |
| Need a page-level layout quality gate | `doc.assess_page_layout_quality(page, &plans) -> PageLayoutQuality` |
| Need font-size normalization for translation | `ReplaceOptions::font_size_override` / `char_spacing` |

## Flow and HTML generation

| Need | harumi |
|---|---|
| Need page numbers / running headers–footers on every page | `FlowOptions { header: Some(hf), footer: Some(hf), .. }` with `HeaderFooter` (`flow` feature); `{{page}}` / `{{total}}` substituted at render |
| Need headings to auto-generate outline entries | `FlowOptions { auto_bookmarks: true, .. }` (default) — every `push_heading` creates a bookmark |
| Need a named bookmark at a Flow position | `FlowDocument::push_bookmark(title, level)` records a deterministic outline destination at the current page position |
| Need a generated table of contents | `FlowDocument::push_table_of_contents(title)` appends a trailing TOC page from bookmarks collected so far |
| Need page footnotes | `FlowDocument::push_footnote(text)` reserves the current page's bottom band and renders a numbered note; automatic reference insertion and endnotes are not included |
| Need CSS page breaks | HTML supports legacy `page-break-before/after` and modern `break-before/after: page` forms, plus page-break classes |
| Need an HTML paragraph kept together | `style="break-inside: avoid"` or `page-break-inside: avoid` uses Flow's measured keep-together behavior when the paragraph fits on one page |
| Need mixed Latin/CJK or symbol-heavy body text | `FlowOptions { fallback_font_bytes: Some(bytes), .. }` selects the fallback per missing glyph while preserving run advances |
| Need stronger paragraph page-boundary control | `FlowOptions { paragraph_min_lines: 3, .. }` keeps at least three lines together at widow/orphan boundaries |
| Need headings to avoid page-bottom isolation | `FlowOptions { keep_headings_with_next: true, .. }` reserves the first following body line when it fits |
| Need a paragraph to start as one block | `FlowDocument::push_paragraph_keep_together(...)` moves a fitting paragraph to the next page; paragraphs taller than one page paginate normally |
| Need different headers/footers by section | `FlowDocument::push_section(header, footer)` starts a new page and applies the new template to that page and later pages |
| Need different body margins by section | `FlowDocument::push_section_with_margins(header, footer, margins)` starts a new page with independent content geometry |
| Need first/odd/even page templates | `PageTemplateVariants` with `set_page_template_variants` selects independent header/footer, margins, and decoration by page class |
| Need body content protected from small header/footer margins | Flow geometry automatically reserves the excess header/footer height when the configured margin is smaller than the template |
| Need page backgrounds or borders by section | `PageDecoration` with `set_page_decoration` or `push_section_with_decoration` applies bounded background and border templates |
| Need tables to avoid page-bottom isolation | `FlowDocument::push_table_cells_keep_together(...)` keeps a fitting table together; `TableOptions { keep_with_next: true, .. }` also reserves the first following body line |
| Need a measured table inside a report cell | `FlowDocument::push_table_blocks(...)` draws one nested level; HTML `<table>` nesting is drawn to 8 levels (deeper text is flowed) and splits across pages between text lines |
| Need control of HTML column widths | `<col width>`, or `width` on `<col>`, `<td>` or `<th>`, in `%`, `px` or `pt` |
| Need stable paragraph alignment | `FlowOptions { body_alignment: FlowTextAlignment::Center, .. }` aligns measured normal and styled lines |

## Forms, annotations, links and outlines

| Need | harumi |
|---|---|
| Need to list, remove or flatten annotations and forms | `annotations(page)`, `remove_annotations(page, predicate)`, `flatten_annotations(page)`, `flatten_form()` |
| Need clickable URL links in a PDF | `add_link_url([x, y, w, h], url)` — invisible URI annotation; click opens the URL in any viewer |
| Need internal navigation links (TOC) | `add_link_internal([x, y, w, h], target_page)` — jumps to a page within the same document |
| Need to read existing links | `doc.links(page)` returns `Link { rect, quad_points, target }` with `LinkTarget::Uri` or `LinkTarget::Page` |
| Need a bookmarks / navigation outline | `add_bookmark(title, page, y)` — flat PDF outline entries; CJK titles stored as UTF-16BE automatically |
| Need to read an existing outline | `doc.outline()` returns a tree of `OutlineItem { title, page, y, children }` |
| Need to highlight / underline / strike through text | `add_highlight` / `add_underline` / `add_strikeout` / `add_squiggly` with color — standard PDF markup annotations with QuadPoints |
| Need to add a sticky-note comment to a page | `add_sticky_note([x, y], "note text")` — Text annotation, Unicode contents |
| Need to read PDF form field values | `doc.form_fields()` — returns `Vec<FormField>` with name, type, and current value |
| Need to fill in a PDF form programmatically | `doc.fill_form(&[("FieldName", "value")])` — sets values and writes appearances; `fill_form_with_font` for Japanese and other scripts |
| Need to remove all bookmarks / TOC | `doc.clear_outline()` removes both pending bookmarks and any existing `/Outlines` tree in a loaded PDF |

## Pages, structure and saving

| Need | harumi |
|---|---|
| Need to preserve existing page content | Overlay mode appends new content; replacement modes rewrite only targeted content streams |
| Need page labels or to drop an attachment | `doc.set_page_labels(&labels)` / `doc.page_labels()`; `doc.remove_attachment(name)` |
| Need to run in WASM / Lambda / cross-compile | [Pure Rust](../README.md#pure-rust) — zero C/C++ dependencies with any feature, checked in CI |
| Need in-memory output for Tauri / WASM | `save_to_bytes()` returns a `Vec<u8>` directly |
| Need to rotate, remove, or reorder pages | `rotate_page` / `remove_page` / `insert_blank_page` / `reorder_pages` (no feature gate) |
| Need to merge two PDFs into one | `merge_from` appends all pages from another document (`insert_pages_from` at any position); content, inherited resources and form fields preserved |
| Need to save a small edit without rewriting the file (or keep signatures valid) | `save_incremental(&original)` appends only changed objects; `sign_document_incremental` adds another signature |
| Need a smaller output file | `save_to_bytes_with_options(SaveOptions::compact())` drops unused objects, compresses streams and uses object streams |
| Need to edit any PDF object directly | `as_lopdf()` / `as_lopdf_mut()` expose the underlying `lopdf::Document` (`harumi::lopdf`) |
| Need to create a PDF from scratch (no existing file) | `Document::new(size)` creates a blank 1-page PDF; add pages with `insert_blank_page` |
| Need to split a PDF into separate files | `extract_pages` returns a new `Document` with the specified pages in any order |
| Need to read or write PDF metadata (title, author…) | `doc.metadata()` reads `/Info`; `doc.set_metadata(&meta)` writes it |
| Need to set/read page crop or print boxes | `page.crop_box()` / `set_crop_box(rect)` / `trim_box()` / `bleed_box()` — all box types in `[x,y,w,h]` format |
| Need to scale page content (e.g. A4 → A3) | `page.scale_page_content(sx, sy)` inserts a `cm` matrix before existing content; `resize_page_with_content(w, h)` scales + resizes MediaBox in one call |
| Need to overlay one PDF on top of another | `doc.overlay_from(other)` stamps each page of `other` onto the matching page of `self` as a Form XObject; fonts, images, and opacity are preserved |
| Need to attach files to a PDF | `doc.attach_file(name, data, mime)` embeds any file as a PDF attachment; `doc.list_attachments()` returns `Vec<AttachmentInfo>` |
| Need to audit common structural mutations | `audit_structure()` captures bounded object-graph categories and `mutation_report()` lists changed fields across high-level operations |
| Need bounded repair of a malformed page | `repair_page_contents()` handles only missing/invalid top-level `/Contents`, preserves valid direct/indirect forms, and returns explicit warnings |
| Need bounded repair of malformed page resources | `repair_page_resources()` handles only missing/invalid top-level `/Resources`, preserves valid dictionaries, and returns explicit warnings |

## Security

| Need | harumi |
|---|---|
| Need to remove content, not just cover it | `page.redact_content(&rects)` deletes glyphs, images, contained paths, annotations and form text inside rectangles, then paints them black; it refuses pages whose glyph positions it cannot compute |
| Need to strip hidden data before sharing | `doc.sanitize()` removes scripts, embedded files, metadata, thumbnails and private data |
| Need to load a password-protected PDF | `Document::from_file_with_password(path, pw)` / `from_bytes_with_password(bytes, pw)` — decrypts on load; both user and owner passwords accepted |
| Need to save a PDF with password protection | `doc.set_encryption(user_pw, owner_pw)` — encrypts at `save()` time with 128-bit RC4 |
| Need to check if a PDF was originally encrypted | `doc.is_encrypted()` — `true` even after successful decryption |
| Need to verify digital signatures on a PDF | `doc.verify_signatures(&pdf_bytes)` (`digital-signature` feature) |
| Need to create and sign a PDF digitally | `add_signature_field` + `SigningContext` + `sign_document` (`digital-signature` feature) |

## Drawing and overlays

| Need | harumi |
|---|---|
| CJK font subsetting is complex | One `embed_font()` call — only used glyphs are included, GIDs correctly remapped; GSUB/GPOS/variable-font tables stripped for macOS Preview and PSPDFKit compatibility |
| Need OCR text at specific coordinates | `add_invisible_text` / batch `add_invisible_text_runs` |
| Need to stamp a watermark on PDFs | `add_text(color)` overlays visible text in any RGB color |
| Need to position text relative to page size | `page.size()` reads the MediaBox |
| Need to draw highlight rectangles or lines | `add_rect` / `add_line` (`draw` feature, no extra deps) |
| Need to draw a box border or polygon (callout) | `add_rect_stroke` / `add_polygon` (`draw` feature) |
| Need multi-line wrapped text in a box | `add_text_box` (no feature gate needed) |
| Need to embed JPEG / PNG images | `add_image` / `add_image_with_opacity` (`image` feature) |
| Need PNG transparency (signatures, watermarks) | Transparent PNGs use PDF SMask automatically — no white background |
| Need to draw an ellipse or circle | `add_ellipse(rect, color, opacity, filled, stroke_width)` (`draw` feature) |
| Need fill + stroke on same shape | pass `filled=true` and `stroke_width>0` to `add_ellipse` / `add_polygon` / `add_path` — uses PDF `B` operator |
| Need open or closed path (polyline + polygon unified) | `add_path(points, closed, color, filled, stroke_width, opacity)` (`draw` feature) |
| Need rotated text (watermarks, stamps at an angle) | `add_text_with_rotation(text, font, pos, size, color, opacity, degrees)` |
| Need to use CMYK colors (print workflow) | `Color::Cmyk([c, m, y, k])` |

## Rendering

| Need | harumi |
|---|---|
| Need page previews or thumbnails | `doc.render_page(n, &RenderOptions::new().with_fit(w, h))` returns RGBA8 (`render` feature); tiles via `with_region`, shared `RenderCache` across renders and threads |
| Need full-fidelity rasterization (JPEG 2000, JBIG2, non-embedded standard fonts) | `render-full` feature (`render` + `jpx` + `jbig2` + `standard-fonts`; needs Rust 1.92). Agreement with Pdfium and Poppler is measured on 705 real PDFs ([report](fixtures/real-pdf-render-compare.json)) |
| Need to know which system fonts a page needs for rendering | `doc.fallback_families(page)` / `fallback_families_all()` (`render` feature) list the non-embedded font families to supply through `FontFallbacks`, with separate Japanese, Simplified Chinese, Traditional Chinese and Korean families |
