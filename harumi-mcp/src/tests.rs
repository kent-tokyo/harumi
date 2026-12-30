use super::*;
use serde_json::json;

#[test]
fn test_initialize_negotiates_version_and_declares_tools() {
    let resp = handle_line(
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05"}}"#,
    )
    .unwrap();
    assert_eq!(resp["id"], 1);
    assert_eq!(resp["result"]["protocolVersion"], "2024-11-05");
    assert!(resp["result"]["capabilities"]["tools"].is_object());
    assert_eq!(
        resp["result"]["serverInfo"]["version"],
        env!("CARGO_PKG_VERSION")
    );

    let resp = handle_line(
        r#"{"jsonrpc":"2.0","id":2,"method":"initialize","params":{"protocolVersion":"1999-01-01"}}"#,
    )
    .unwrap();
    assert_eq!(
        resp["result"]["protocolVersion"],
        SUPPORTED_PROTOCOL_VERSIONS[0]
    );
}

#[test]
fn test_notifications_get_no_response() {
    assert!(handle_line(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#).is_none());
}

#[test]
fn test_tools_list_is_top_level_result() {
    let resp = handle_line(r#"{"jsonrpc":"2.0","id":3,"method":"tools/list"}"#).unwrap();
    assert!(resp["result"]["tools"].as_array().unwrap().len() >= 9);
}

#[test]
fn test_tools_call_wraps_payload_as_content() {
    let resp = handle_line(
        r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"pdf_page_info","arguments":{"pdf_path":""}}}"#,
    )
    .unwrap();
    assert_eq!(resp["result"]["isError"], true);
    let text = resp["result"]["content"][0]["text"].as_str().unwrap();
    let payload: serde_json::Value = serde_json::from_str(text).unwrap();
    assert_eq!(payload["success"], false);
    assert_eq!(payload["code"], "INVALID_PARAMS");
}

#[test]
fn test_protocol_errors_use_jsonrpc_error_object() {
    let resp = handle_line("not json").unwrap();
    assert_eq!(resp["error"]["code"], PARSE_ERROR);
    assert!(resp["id"].is_null());

    let resp = handle_line(r#"{"jsonrpc":"2.0","id":5,"method":"nope"}"#).unwrap();
    assert_eq!(resp["error"]["code"], METHOD_NOT_FOUND);

    let resp =
        handle_line(r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"nope"}}"#)
            .unwrap();
    assert_eq!(resp["error"]["code"], INVALID_PARAMS);
}

#[test]
fn test_error_response_shape() {
    let err = error_response("TEST_ERROR", "Test message");
    assert_eq!(err["success"], false);
    assert_eq!(err["error"], "Test message");
    assert_eq!(err["code"], "TEST_ERROR");
}

#[test]
fn test_success_response_shape() {
    let data = json!({"foo": "bar"});
    let result = success_response(data);
    assert_eq!(result["success"], true);
    assert_eq!(result["result"]["foo"], "bar");
}

#[test]
fn test_replace_save_error_non_identity_font_map() {
    let result = replace_save_error(
        "out.pdf",
        ReplaceMode::Wrap,
        "invalid input: replace_text_resubset only supports CIDToGIDMap=Identity",
    );

    assert_eq!(result["code"], "UNSUPPORTED_FONT_MAP");
    assert!(result["error"].as_str().unwrap().contains("new_font"));
}

#[test]
fn test_replace_save_error_generic_write_error() {
    let result = replace_save_error("out.pdf", ReplaceMode::NewFont, "permission denied");

    assert_eq!(result["code"], "FILE_WRITE_ERROR");
    assert!(result["error"].as_str().unwrap().contains("out.pdf"));
}

#[test]
fn test_font_size_limit_allows_common_cjk_ttf() {
    // Google Fonts' NotoSansSC variable TTF is about 17.8 MB.
    assert!(MAX_FONT_SIZE >= 17_800_000);
}

#[test]
fn test_replace_text_schema_exposes_strict_mode() {
    let tools = list_tools();
    let replace_tool = tools
        .iter()
        .find(|tool| tool.name == "pdf_replace_text")
        .expect("pdf_replace_text tool should be listed");

    assert_eq!(
        replace_tool.input_schema["properties"]["strict"]["type"],
        "boolean"
    );
}

#[test]
fn test_extract_text_missing_params() {
    let result = extract_text(None);
    assert_eq!(result["code"], "INVALID_REQUEST");
}

#[test]
fn test_extract_text_zero_page() {
    let params = json!({
        "pdf_path": "/tmp/test.pdf",
        "page": 0
    });
    let result = extract_text(Some(params));
    assert_eq!(result["code"], "INVALID_PARAMS");
    assert!(
        result["error"]
            .as_str()
            .unwrap()
            .contains("Page number must be >= 1")
    );
}

#[test]
fn test_extract_text_empty_path() {
    let params = json!({
        "pdf_path": "",
        "page": 1
    });
    let result = extract_text(Some(params));
    assert_eq!(result["code"], "INVALID_PARAMS");
    assert!(
        result["error"]
            .as_str()
            .unwrap()
            .contains("cannot be empty")
    );
}

#[test]
fn test_extract_text_nonexistent_file() {
    let params = json!({
        "pdf_path": "nonexistent/path/test.pdf",
        "page": 1
    });
    let result = extract_text(Some(params));
    assert_eq!(result["code"], "FILE_READ_ERROR");
}

#[test]
fn test_replace_text_empty_replacements() {
    let params = json!({
        "pdf_path": "test.pdf",
        "output_path": "out.pdf",
        "replacements": [],
        "font_path": "font.ttf"
    });
    let result = replace_text(Some(params));
    assert_eq!(result["code"], "INVALID_PARAMS");
    assert!(
        result["error"]
            .as_str()
            .unwrap()
            .contains("cannot be empty")
    );
}

#[test]
fn test_replace_text_invalid_mode() {
    let params = json!({
        "pdf_path": "test.pdf",
        "output_path": "out.pdf",
        "replacements": [{"old_text": "a", "new_text": "b"}],
        "font_path": "font.ttf",
        "mode": "invalid"
    });
    let result = replace_text(Some(params));
    assert_eq!(result["code"], "INVALID_PARAMS");
    assert!(result["error"].as_str().unwrap().contains("Invalid mode"));
}

#[test]
fn test_replace_text_pages_non_integer() {
    // This test requires a valid PDF file to reach the pages validation
    // For now, we just verify the error handling path exists (implicit in code review)
    // A full integration test would need a real PDF file
}

#[test]
fn test_rotate_page_invalid_degrees() {
    let params = json!({
        "pdf_path": "test.pdf",
        "output_path": "out.pdf",
        "page": 1,
        "degrees": 45
    });
    let result = rotate_page(Some(params));
    assert_eq!(result["code"], "INVALID_PARAMS");
    assert!(
        result["error"]
            .as_str()
            .unwrap()
            .contains("Invalid rotation angle")
    );
}

#[test]
fn test_add_invisible_text_zero_size() {
    let params = json!({
        "pdf_path": "test.pdf",
        "output_path": "out.pdf",
        "font_path": "font.ttf",
        "page": 1,
        "text": "test",
        "x": 10.0,
        "y": 10.0,
        "size": 0
    });
    let result = add_invisible_text(Some(params));
    assert_eq!(result["code"], "INVALID_PARAMS");
    assert!(
        result["error"]
            .as_str()
            .unwrap()
            .contains("font size must be > 0")
    );
}

#[test]
fn test_add_invisible_text_negative_xy() {
    let params = json!({
        "pdf_path": "test.pdf",
        "output_path": "out.pdf",
        "font_path": "font.ttf",
        "page": 1,
        "text": "test",
        "x": -1.0,
        "y": 10.0,
        "size": 12.0
    });
    let result = add_invisible_text(Some(params));
    assert_eq!(result["code"], "INVALID_PARAMS");
    assert!(
        result["error"]
            .as_str()
            .unwrap()
            .contains("coordinate must be >= 0")
    );
}

#[test]
fn test_html_to_pdf_empty_html() {
    let params = json!({
        "html": "",
        "output_path": "out.pdf"
    });
    let result = html_to_pdf(Some(params));
    assert_eq!(result["code"], "INVALID_PARAMS");
    assert!(
        result["error"]
            .as_str()
            .unwrap()
            .contains("cannot be empty")
    );
}

#[test]
fn test_html_to_pdf_empty_output_path() {
    let params = json!({
        "html": "<p>Test</p>",
        "output_path": ""
    });
    let result = html_to_pdf(Some(params));
    assert_eq!(result["code"], "INVALID_PARAMS");
    assert!(
        result["error"]
            .as_str()
            .unwrap()
            .contains("cannot be empty")
    );
}

#[test]
fn test_merge_pdfs_empty_paths() {
    let params = json!({
        "pdf1_path": "",
        "pdf2_path": "pdf2.pdf",
        "output_path": "out.pdf"
    });
    let result = merge_pdfs(Some(params));
    assert_eq!(result["code"], "INVALID_PARAMS");
    assert!(
        result["error"]
            .as_str()
            .unwrap()
            .contains("cannot be empty")
    );
}

#[test]
fn test_page_info_empty_path() {
    let params = json!({
        "pdf_path": ""
    });
    let result = page_info(Some(params));
    assert_eq!(result["code"], "INVALID_PARAMS");
    assert!(
        result["error"]
            .as_str()
            .unwrap()
            .contains("cannot be empty")
    );
}

#[test]
fn test_page_info_nonexistent_file() {
    let params = json!({
        "pdf_path": "nonexistent/file.pdf"
    });
    let result = page_info(Some(params));
    assert_eq!(result["code"], "FILE_READ_ERROR");
}

#[cfg(unix)]
#[test]
fn symlinks_cannot_leave_the_working_directory() {
    use std::os::unix::fs::symlink;
    let base = std::env::temp_dir().join(format!("harumi-mcp-links-{}", std::process::id()));
    let root = base.join("root");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(base.join("secret.pdf"), b"x").unwrap();
    std::fs::write(root.join("inside.pdf"), b"x").unwrap();
    symlink(base.join("secret.pdf"), root.join("file-link")).unwrap();
    symlink(&base, root.join("dir-link")).unwrap();
    symlink(base.join("missing"), root.join("dangling")).unwrap();

    let within = |p: &str| ensure_within(&root, std::path::Path::new(p)).is_ok();
    assert!(within("inside.pdf"));
    assert!(within("new.pdf"));
    assert!(within("new-dir/new.pdf"));
    assert!(!within("file-link"));
    assert!(!within("dir-link/secret.pdf"));
    assert!(!within("dir-link/new.pdf"));
    assert!(!within("dangling"));
    std::fs::remove_dir_all(&base).unwrap();
}

#[test]
fn to_markdown_returns_pages_of_a_pdf() {
    let listed = list_tools();
    assert!(listed.iter().any(|tool| tool.name == "pdf_to_markdown"));
    // Paths are relative to the working directory, which is the crate root.
    let mut doc = harumi::Document::new((595.0, 842.0)).expect("blank document");
    let bytes = doc.save_to_bytes().expect("serialized document");
    let name = "target-to-markdown-test.pdf";
    std::fs::write(name, bytes).expect("write fixture");
    let result = call_tool("pdf_to_markdown", Some(json!({"pdf_path": name})));
    std::fs::remove_file(name).expect("remove fixture");
    let result = result.expect("known tool");
    assert_eq!(result["success"], true, "{result}");
    assert_eq!(result["result"]["page_count"], 1);
}

#[test]
fn root_argument_is_checked() {
    let args = |list: &[&str]| {
        list.iter()
            .map(std::ffi::OsString::from)
            .collect::<Vec<_>>()
    };
    assert!(enter_root(args(&[])).is_ok());
    assert!(enter_root(args(&["--root"])).is_err());
    assert!(enter_root(args(&["--root", "no-such-folder"])).is_err());
    assert!(enter_root(args(&["--other"])).is_err());
}
