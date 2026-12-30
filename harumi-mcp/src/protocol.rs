//! JSON-RPC and MCP message handling.

use super::*;
use serde::{Deserialize, Serialize};
use serde_json::json;

/// MCP protocol revisions this server speaks; the first is preferred.
pub(super) const SUPPORTED_PROTOCOL_VERSIONS: &[&str] = &["2025-06-18", "2025-03-26", "2024-11-05"];

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct JsonRpcRequest {
    #[serde(default)]
    pub(super) jsonrpc: String,
    #[serde(default)]
    pub(super) id: Option<serde_json::Value>,
    pub(super) method: String,
    pub(super) params: Option<serde_json::Value>,
}

// JSON-RPC 2.0 error codes.
pub(super) const PARSE_ERROR: i64 = -32700;

pub(super) const INVALID_REQUEST: i64 = -32600;

pub(super) const METHOD_NOT_FOUND: i64 = -32601;

pub(super) const INVALID_PARAMS: i64 = -32602;

pub(super) fn rpc_result(id: serde_json::Value, result: serde_json::Value) -> serde_json::Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

pub(super) fn rpc_error(id: serde_json::Value, code: i64, message: &str) -> serde_json::Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

/// Wrap a tool's JSON payload as an MCP `tools/call` result.
///
/// The payload keeps the documented `success` / `result` / `error` / `code`
/// shape and is delivered as a text content block; `isError` mirrors failure.
pub(super) fn tool_call_result(payload: serde_json::Value) -> serde_json::Value {
    let is_error = payload.get("success") != Some(&serde_json::Value::Bool(true));
    json!({
        "content": [{"type": "text", "text": payload.to_string()}],
        "isError": is_error
    })
}

pub(super) fn initialize_result(params: Option<&serde_json::Value>) -> serde_json::Value {
    let requested = params
        .and_then(|p| p.get("protocolVersion"))
        .and_then(|v| v.as_str());
    let version = requested
        .filter(|v| SUPPORTED_PROTOCOL_VERSIONS.contains(v))
        .unwrap_or(SUPPORTED_PROTOCOL_VERSIONS[0]);
    json!({
        "protocolVersion": version,
        "capabilities": {"tools": {}},
        "instructions": "File paths are relative to the server's working folder, for example \"report.pdf\" or \"invoices/may.pdf\". Absolute paths and \"..\" are rejected.",
        "serverInfo": {
            "name": "harumi-mcp",
            "version": env!("CARGO_PKG_VERSION")
        }
    })
}

/// Handle one line of input. Returns `None` for notifications, which get no reply.
pub(super) fn handle_line(line: &str) -> Option<serde_json::Value> {
    let value: serde_json::Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(e) => {
            return Some(rpc_error(
                serde_json::Value::Null,
                PARSE_ERROR,
                &format!("Parse error: {e}"),
            ));
        }
    };
    let req: JsonRpcRequest = match serde_json::from_value(value) {
        Ok(r) => r,
        Err(e) => {
            return Some(rpc_error(
                serde_json::Value::Null,
                INVALID_REQUEST,
                &format!("Invalid request: {e}"),
            ));
        }
    };
    // JSON-RPC notifications (no id), e.g. `notifications/initialized`.
    let id = req.id?;

    Some(match req.method.as_str() {
        "initialize" => rpc_result(id, initialize_result(req.params.as_ref())),
        "ping" => rpc_result(id, json!({})),
        "tools/list" => rpc_result(id, json!({"tools": list_tools()})),
        "tools/call" => {
            let params = req.params.as_ref();
            let Some(tool_name) = params.and_then(|p| p.get("name")).and_then(|n| n.as_str())
            else {
                return Some(rpc_error(id, INVALID_PARAMS, "Missing tool name"));
            };
            let args = params.and_then(|p| p.get("arguments")).cloned();
            // A panic on one malformed input must not take the server down.
            let called =
                std::panic::catch_unwind(|| call_tool(tool_name, args)).unwrap_or_else(|_| {
                    Some(error_response(
                        "INTERNAL_ERROR",
                        "the tool failed on this input",
                    ))
                });
            match called {
                Some(payload) => rpc_result(id, tool_call_result(payload)),
                None => rpc_error(id, INVALID_PARAMS, &format!("Unknown tool: {tool_name}")),
            }
        }
        other => rpc_error(id, METHOD_NOT_FOUND, &format!("Method not found: {other}")),
    })
}
