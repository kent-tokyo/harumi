//! Tool result payloads.

use serde_json::json;

pub(super) fn error_response(code: &str, message: &str) -> serde_json::Value {
    json!({
        "success": false,
        "error": message,
        "code": code
    })
}

pub(super) fn success_response(data: serde_json::Value) -> serde_json::Value {
    json!({
        "success": true,
        "result": data
    })
}
