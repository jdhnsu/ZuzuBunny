use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::Arc;
use crate::manager::PluginManager;

#[derive(Debug, Deserialize, Serialize, Clone)]
pub struct JsonRpcRequest {
    pub jsonrpc: String,
    pub id: Option<Value>,
    pub method: String,
    pub params: Option<Value>,
}

#[derive(Debug, Deserialize, Serialize, Clone)]
pub struct JsonRpcResponse {
    pub jsonrpc: String,
    pub id: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<JsonRpcError>,
}

#[derive(Debug, Deserialize, Serialize, Clone)]
pub struct JsonRpcError {
    pub code: i32,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

impl JsonRpcResponse {
    pub fn success(id: Option<Value>, result: Value) -> Self {
        Self {
            jsonrpc: "2.0".to_string(),
            id,
            result: Some(result),
            error: None,
        }
    }

    pub fn error(id: Option<Value>, code: i32, message: String) -> Self {
        Self {
            jsonrpc: "2.0".to_string(),
            id,
            result: None,
            error: Some(JsonRpcError {
                code,
                message,
                data: None,
            }),
        }
    }
}

pub async fn handle_request(
    req: JsonRpcRequest,
    app_handle: &tauri::AppHandle,
    plugin_manager: &Arc<PluginManager>,
) -> Option<JsonRpcResponse> {
    let id = req.id;
    let is_notification = id.is_none();

    let response = match req.method.as_str() {
        "initialize" => {
            let result = serde_json::json!({
                "protocolVersion": "2024-11-05",
                "capabilities": {
                    "tools": {}
                },
                "serverInfo": {
                    "name": "zuzubunny-mcp",
                    "version": "0.1.0"
                }
            });
            JsonRpcResponse::success(id, result)
        }
        "notifications/initialized" => {
            return None;
        }
        "ping" => {
            JsonRpcResponse::success(id, serde_json::json!({}))
        }
        "tools/list" => {
            let tools_list = super::tools::list_tools(plugin_manager);
            JsonRpcResponse::success(id, serde_json::json!({ "tools": tools_list }))
        }
        "tools/call" => {
            if let Some(params) = req.params {
                match super::tools::call_tool(params, app_handle, plugin_manager).await {
                    Ok(result) => JsonRpcResponse::success(id, result),
                    Err(e) => {
                        JsonRpcResponse::success(id, serde_json::json!({
                            "content": [
                                {
                                    "type": "text",
                                    "text": format!("执行出错: {}", e)
                                }
                            ],
                            "isError": true
                        }))
                    }
                }
            } else {
                JsonRpcResponse::error(id, -32602, "Invalid params".to_string())
            }
        }
        _ => {
            JsonRpcResponse::error(id, -32601, format!("Method not found: {}", req.method))
        }
    };

    if is_notification {
        None
    } else {
        Some(response)
    }
}
