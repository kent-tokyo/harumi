# Benchmarks

harumi **v1.36.0** next to other PDF libraries, measured 2026-12-26 on one 4-core
Linux x86_64 VM, release builds, with Poppler 24.02 (text, Markdown, search, image and redaction rows re-run
2026-12-28 on the unreleased changes after 1.36.4). Compared with `pdf_oxide`
0.3.82 and `unpdf` 0.66.0 (0.3.81 in the form-filling and structure-editing
rows), `lopdf` 0.48.0 and Pdfium 8125.

These are results on fixed public corpora, not general claims of accuracy or
speed. Times are wall-clock on a shared VM, so read them as ratios.

## Summary

| Task | harumi | Best of the others | Ahead |
|---|---|---|---|
| [Text of 705 PDFs](#text-extraction) (word F1) | 0.870 | pdf_oxide 0.871 | **even** ([why](#text-extraction)) |
| [Reading order, 15 pages](#reading-order-word-spaces-and-line-breaks) (order / words / lines) | 1.000 / 0.998 / 0.991 | pdf_oxide 0.956 / 0.874 / 0.858 | harumi |
| [Markdown, 200 PDFs](#markdown-extraction) (overall) | 0.908 | unpdf 0.906 | harumi, narrowly |
| [Text search](#text-search) (found of 4,337 / extra) | 3,973 / 86 | pdf_oxide 3,712 / 199 | harumi |
| [Image extraction](#image-extraction) (of 499) | 487 | pdf_oxide 483 | harumi |
| [Form filling](#form-filling) (values shown, of 624) | 613 | pdf_oxide 468 | harumi |
| [Redaction](#redaction) (files redacted / text left behind) | 660 / 0 | pdf_oxide 309 / 0 | harumi |
| [Rendering](#rendering) (outlier pages / total time) | 9 / 8.6 s | Pdfium 12 / 11.6 s | harumi |
| [Structure editing](#structure-editing) (of 4,161 checks) | 4,088 | pdf_oxide 3,406 | harumi |

## Text extraction

`scripts/check-extract-corpus.py --compare` extracts the 705 pdf.js reference PDFs
and scores each file as the F1 of its words and Poppler's `pdftotext` (NFKC),
over the 182 files where Poppler reads at least 5 words
([report](fixtures/extract-corpus-compare.json)).

| Library | Mean word F1 | Files that fail |
|---|---:|---:|
| harumi (unreleased) | 0.870 | 1 |
| pdf_oxide 0.3.82 | 0.871 | 14 |
| unpdf 0.66.0 | 0.855 | 8 |

The means are close and no library wins every file. Poppler is one reader's
opinion, not ground truth: harumi's mean went down from 0.875 when it started
decoding a few Chinese, Czech and Polish files that Poppler garbles, so correct
text now scores near zero on them.

`scripts/check-real-pdf-extract-compare.sh` uses 16 PDFs (7 of them Japanese)
and compares non-whitespace characters with Poppler, 5 runs each
([report](fixtures/real-pdf-extract-compare.json)):

| Library | Char recall | Char precision | Errors | Total median time |
|---|---:|---:|---:|---:|
| harumi (unreleased) | 0.612 | 0.953 | 0 | 73 ms |
| pdf_oxide 0.3.82 | 0.602 | 0.953 | 0 | 255 ms |
| unpdf 0.66.0 | 0.610 | 0.977 | 0 | 196 ms |

Recall is low for all three mostly because of about 49k characters in
`TAMReview.pdf` that Poppler decodes from glyph names.

### Reading order, word spaces and line breaks

The same tool scores 15 pages against hand-checked text
([truth](fixtures/real-pdf-extract-truth.json)). The Latin truth comes from
Poppler, so it favours Poppler-like line handling.

| Library | Order | Words F1 | Lines F1 |
|---|---:|---:|---:|
| harumi (unreleased) | 1.000 | 0.998 | 0.991 |
| pdf_oxide 0.3.82 | 0.956 | 0.874 | 0.858 |
| unpdf 0.66.0 | 0.783 | 0.696 | 0.471 |

## Markdown extraction

`scripts/check-markdown-bench.sh` converts the 200 PDFs of
[opendataloader-bench](https://github.com/opendataloader-project/opendataloader-bench)
(pinned commit, mostly one-page English documents) and scores them with the
benchmark's own evaluator ([report](fixtures/markdown-bench.json)).

| Library | Overall | Reading order | Tables | Headings | Held out | 200 files |
|---|---:|---:|---:|---:|---:|---:|
| harumi (unreleased) | **0.908** | **0.933** | 0.833 | **0.866** | 0.906 | **0.7 s** |
| unpdf 0.66.0 | 0.906 | 0.930 | **0.878** | 0.849 | **0.914** | 1.2 s |
| pdf_oxide 0.3.82 | 0.773 | 0.917 | 0.534 | 0.461 | 0.798 | 1.5 s |

unpdf is still ahead on tables and on the held-out half. "Held out" is every
other document, which harumi's heuristics were not first tuned on; later tuning
did look at more of them, so expect lower scores on unseen layouts.

## Text search

`scripts/check-text-search-compare.py` takes words, two-word phrases (also
across line breaks) and CJK character pairs from the corpus, with Pdfium's
search as the reference ([report](fixtures/text-search-compare.json)).

| Library | Found (of 4,337) | Extra matches | Time, whole corpus |
|---|---:|---:|---:|
| harumi (unreleased) | 3,973 | 86 | 0.6 s |
| pdf_oxide 0.3.82 | 3,712 | 199 | 1.2 s |

Most of what harumi misses is text it cannot decode (some fonts without a
usable `/ToUnicode`), Form XObjects drawn repeatedly (read once)
and files built to stress one rendering feature.

## Image extraction

`scripts/check-image-extract-compare.py` compares extracted images with the ones
Pdfium decodes: same page, size and nearly the same pixels
([report](fixtures/image-extract-compare.json)).

| Library | Recovered (of 499) | Time, whole corpus |
|---|---:|---:|
| harumi (unreleased) | 487 | 2.1 s |
| pdf_oxide 0.3.82 | 483 | 5.7 s |

Known gaps: two-dimensional Group 3 fax data (`/K` > 0), and Lab palettes,
which harumi converts differently from Pdfium.

## Form filling

`scripts/check-form-fill-compare.py` fills every writable field and checks the
output with pypdf (stored) and Pdfium (visible on the flattened page)
([report](fixtures/form-fill-compare.json)).

| Library | Stored (of 624) | Shown (of 624) | Japanese shown (533 text fields) |
|---|---:|---:|---:|
| harumi 1.36.0 | 613 | 613 | 512 (`fill_form_with_font`) |
| pdf_oxide 0.3.81 | 470 | 468 | 0 (no font option) |

XFA forms, form JavaScript and FDF/XFDF are out of scope.

## Redaction

`scripts/check-redaction-compare.py` redacts the whole first page of each
corpus file, then reads that page with `pdftotext`
([report](fixtures/redaction-compare.json)); 696 files that both libraries open
unencrypted.

| Library | Redacted | Refused | Text left behind |
|---|---:|---:|---:|
| harumi (unreleased) | 660 | 36 | 0 |
| pdf_oxide 0.3.82 | 309 | 387 | 0 |

harumi 1.36.0 left two letters of `issue22489.pdf` extractable, inside the soft
mask groups of an `ExtGState`; 1.36.1 removes them. Text drawn by tiling
patterns is removed since the release after 1.36.4; this test does not show it
either way, because `pdftotext` skips patterns.

The libraries also make different choices: pdf_oxide blanks covered image pixels
and clips paths where it can; harumi removes a touched image whole and keeps
paths that only partly overlap. A text-only check says nothing about those.

## Rendering

`scripts/check-real-pdf-render-compare.sh` renders up to 3 pages of each of the
705 PDFs (748 pages) at scale 1.5 with harumi (`render-full`), Pdfium 8125
(`pdfium-render` 0.9.6, pinned to that build) and Poppler 24.02
([report](fixtures/real-pdf-render-compare.json)). An outlier page is one where
a renderer disagrees with the other two while they agree with each other. harumi
gets a CJK fallback font (WenQuanYi Zen Hei), as the others use system fonts.

| Renderer | Pages rendered | Failed | Blank | Outliers | Median | p90 | Total |
|---|---:|---:|---:|---:|---:|---:|---:|
| harumi 1.36.0 | 747 | 2 | 5 | 9 | 2.5 ms | 19.8 ms | 8.6 s |
| Pdfium 8125 | 742 | 14 | 5 | 12 | 5.1 ms | 21.3 ms | 11.6 s |
| Poppler 24.02 | 743 | 5 | 27 | 96 | 45 ms | 114 ms | 129 s |

Median SSIM of harumi against Pdfium is 0.988, and 641 of 742 pages score 0.92
or higher. This Poppler has no CJK data, which raises its outlier count.

## Structure editing

`scripts/check-structure-edit-compare.sh` (`CORPUS=render`) applies the same
edits with each library's public API to the 705 PDFs plus 3 synthetic form and
signature files. Poppler checks every output: no syntax errors, the expected page
count and rotation, the same text on every page, and for incremental saves the
original bytes as prefix ([report](fixtures/structure-edit-compare.json)).

| Operation | harumi 1.36.0 | lopdf 0.48.0 | pdf_oxide 0.3.81 |
|---|---:|---:|---:|
| Save unchanged | 681/688 | 681/688 | 676/688 |
| Delete first page | 32/33 | 31/33 | 32/33 |
| Reverse page order | 681/688 | no API | 677/688 |
| Append to itself | 678/688 | no API | 677/688 |
| Rotate page 1 | 669/688 | 669/688 | 668/688 |
| Compact save | 684/688 | 684/688 | 676/688 |
| Incremental save | 663/688 | 663/688 | 0/688 |
| **All** (no API counts as a failure) | **4,088/4,161** | 2,728/4,161 | 3,406/4,161 |
| Form fields kept (47 files) | 282/282 | 188/188 | 199/217 |
| Signatures kept (3 files) | 3/3 | 3/3 | not checked |

harumi's incremental save is slower than the others' (1.1 s for the corpus;
lopdf 0.8 s). The files harumi fails are mostly the ones lopdf also fails.

## Write-back round trip

`scripts/check-real-pdf-roundtrip.sh` replaces text in up to 3 pages of 16 PDFs
and re-reads and re-renders the result ([report](fixtures/real-pdf-roundtrip.json)).
CI fails when any count regresses.

| Metric (23 pages) | Existing font | Embedded font |
|---|---:|---:|
| Targets matched and re-extracted | 31/31 | 31/31 |
| Untouched fragments moved > 0.05 pt | 0/3,523 | 0/3,523 |
| Untouched fragments lost | 0 | 0 |
| Pages losing fonts, XObjects or annotations | 0 | 0 |

## Flow layout

`tools/flow-benchmark-check`, release build, one run:

| Pages | Time | Output size |
|---:|---:|---:|
| 100 | 15 ms | 94 KB |
| 1,000 | 86 ms | 900 KB |
