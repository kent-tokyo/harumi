//! The tool list and dispatch.

use super::*;
use serde::Serialize;
use serde_json::json;

#[derive(Debug, Serialize)]
pub(super) struct Tool {
    pub(super) name: String,
    pub(super) description: String,
    #[serde(rename = "inputSchema")]
    pub(super) input_schema: serde_json::Value,
}

pub(super) fn list_tools() -> Vec<Tool> {
    vec![
        Tool {
            name: "pdf_to_markdown".to_string(),
            description: "Convert a whole PDF to Markdown (reading order, headings, tables) for reading or summarizing it. Pages are marked with <!-- page: N -->. Supports Japanese, Chinese and Korean. No OCR.".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "pdf_path": {"type": "string", "description": "Path to the PDF file"}
                },
                "required": ["pdf_path"]
            }),
        },
        Tool {
            name: "pdf_extract_text".to_string(),
            description: "Extract text with x,y positions from a PDF page. Supports CJK fonts.".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "pdf_path": {"type": "string", "description": "Path to the PDF file"},
                    "page": {"type": "integer", "description": "1-indexed page number"}
                },
                "required": ["pdf_path", "page"]
            }),
        },
        Tool {
            name: "pdf_extract_all_pages".to_string(),
            description: "Extract text from all pages with x,y positions and page numbers. Efficiently handles multi-page PDFs.".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "pdf_path": {"type": "string", "description": "Path to the PDF file"}
                },
                "required": ["pdf_path"]
            }),
        },
        Tool {
            name: "pdf_extract_text_structured".to_string(),
            description: "Extract text with semantic structure (headings vs paragraphs). Groups fragments by font size and position.".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "pdf_path": {"type": "string", "description": "Path to the PDF file"},
                    "page": {"type": "integer", "description": "1-indexed page number"},
                    "markdown": {"type": "boolean", "description": "Output as Markdown (optional, default: false)"}
                },
                "required": ["pdf_path", "page"]
            }),
        },
        Tool {
            name: "pdf_add_invisible_text".to_string(),
            description: "Add invisible OCR text layer to a PDF page. Text is searchable but not visible.".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "pdf_path": {"type": "string", "description": "Path to input PDF file"},
                    "output_path": {"type": "string", "description": "Path to output PDF file"},
                    "font_path": {"type": "string", "description": "Path to TTF font file"},
                    "page": {"type": "integer", "description": "1-indexed page number"},
                    "text": {"type": "string", "description": "Text to add (supports CJK)"},
                    "x": {"type": "number", "description": "X position in PDF points"},
                    "y": {"type": "number", "description": "Y position in PDF points"},
                    "size": {"type": "number", "description": "Font size in points"}
                },
                "required": ["pdf_path", "output_path", "font_path", "page", "text", "x", "y", "size"]
            }),
        },
        Tool {
            name: "pdf_replace_text".to_string(),
            description: "Replace text in a PDF while preserving layout via automatic font subsetting. Supports multiple replacements across pages.".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "pdf_path": {"type": "string", "description": "Path to input PDF file"},
                    "output_path": {"type": "string", "description": "Path to output PDF file"},
                    "replacements": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "old_text": {"type": "string", "description": "Text to find"},
                                "new_text": {"type": "string", "description": "Text to replace with"}
                            },
                            "required": ["old_text", "new_text"]
                        },
                        "description": "Array of text replacements"
                    },
                    "pages": {
                        "type": "array",
                        "items": {"type": "integer"},
                        "description": "List of 1-indexed page numbers to apply replacements to (optional, default: all pages)"
                    },
                    "font_path": {"type": "string", "description": "Path to TTF font file (required for all modes except 'preserve')"},
                    "mode": {
                        "type": "string",
                        "enum": ["resubset", "preserve", "new_font", "wrap"],
                        "description": "'resubset' (default): rebuild font subset with new chars; 'preserve': keep existing font (fails if chars missing); 'new_font': switch to new font; 'wrap': like resubset but wraps long text to multiple lines"
                    },
                    "strict": {
                        "type": "boolean",
                        "description": "If true, fail without writing output when any replacement error occurs. Default: false."
                    }
                },
                "required": ["pdf_path", "output_path", "replacements"]
            }),
        },
        Tool {
            name: "pdf_rotate_page".to_string(),
            description: "Rotate a PDF page by 90, 180, or 270 degrees.".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "pdf_path": {"type": "string", "description": "Path to input PDF file"},
                    "output_path": {"type": "string", "description": "Path to output PDF file"},
                    "page": {"type": "integer", "description": "1-indexed page number"},
                    "degrees": {
                        "type": "integer",
                        "enum": [90, 180, 270, -90, -180, -270],
                        "description": "Rotation angle in degrees"
                    }
                },
                "required": ["pdf_path", "output_path", "page", "degrees"]
            }),
        },
        Tool {
            name: "pdf_html_to_pdf".to_string(),
            description: "Convert HTML to PDF. Pure Rust, zero C dependencies. Supports CJK fonts.".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "html": {"type": "string", "description": "HTML source code"},
                    "output_path": {"type": "string", "description": "Output PDF path"},
                    "title": {"type": "string", "description": "Optional title for PDF metadata"}
                },
                "required": ["html", "output_path"]
            }),
        },
        Tool {
            name: "pdf_merge".to_string(),
            description: "Merge two PDF files into one, appending pages from the second to the first.".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "pdf1_path": {"type": "string", "description": "Path to first PDF"},
                    "pdf2_path": {"type": "string", "description": "Path to second PDF"},
                    "output_path": {"type": "string", "description": "Path to save merged PDF"}
                },
                "required": ["pdf1_path", "pdf2_path", "output_path"]
            }),
        },
        Tool {
            name: "pdf_page_info".to_string(),
            description: "Get page count and dimensions (width/height in points) of a PDF.".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "pdf_path": {"type": "string", "description": "Path to PDF file"}
                },
                "required": ["pdf_path"]
            }),
        },
    ]
}

pub(super) fn call_tool(name: &str, args: Option<serde_json::Value>) -> Option<serde_json::Value> {
    Some(match name {
        "pdf_to_markdown" => to_markdown(args),
        "pdf_extract_text" => extract_text(args),
        "pdf_extract_all_pages" => extract_all_pages(args),
        "pdf_extract_text_structured" => extract_text_structured(args),
        "pdf_replace_text" => replace_text(args),
        "pdf_rotate_page" => rotate_page(args),
        "pdf_add_invisible_text" => add_invisible_text(args),
        "pdf_html_to_pdf" => html_to_pdf(args),
        "pdf_merge" => merge_pdfs(args),
        "pdf_page_info" => page_info(args),
        _ => return None,
    })
}
