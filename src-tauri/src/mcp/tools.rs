use serde::Deserialize;
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use crate::manager::PluginManager;

#[derive(Debug, Deserialize)]
struct ToolCallParams {
    name: String,
    arguments: Value,
}

#[derive(Debug, Deserialize)]
struct ConvertMediaArgs {
    input: String,
    format: String,
    output: Option<String>,
    #[serde(default)]
    options: HashMap<String, String>,
}

pub fn list_tools(plugin_manager: &PluginManager) -> serde_json::Value {
    let plugins = plugin_manager.all_statuses();
    let plugins_str = plugins.iter()
        .map(|p| format!("{}: {:?}", p.tool, p.status))
        .collect::<Vec<String>>()
        .join(", ");

    serde_json::json!([
        {
            "name": "convert_media",
            "description": format!(
                "Convert media files (images, videos, documents, archives) from one format to another using local tools. Current plugin status: {}",
                plugins_str
            ),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "input": {
                        "type": "string",
                        "description": "Absolute path to the input file (e.g. D:/logo.png)"
                    },
                    "format": {
                        "type": "string",
                        "description": "Target format extension (e.g. webp, mp4, docx, pdf, zip)"
                    },
                    "output": {
                        "type": "string",
                        "description": "Optional absolute path to the output file. If omitted, generates in the same directory as the input file with the new extension."
                    },
                    "options": {
                        "type": "object",
                        "description": "Optional parameters for the conversion",
                        "additionalProperties": {
                            "type": "string"
                        }
                    }
                },
                "required": ["input", "format"]
            }
        }
    ])
}

pub async fn call_tool(
    params: Value,
    app_handle: &tauri::AppHandle,
    plugin_manager: &Arc<PluginManager>,
) -> Result<Value, String> {
    let call: ToolCallParams = serde_json::from_value(params)
        .map_err(|e| format!("Failed to parse tool call params: {}", e))?;

    match call.name.as_str() {
        "convert_media" => {
            let args: ConvertMediaArgs = serde_json::from_value(call.arguments)
                .map_err(|e| format!("Failed to parse convert_media arguments: {}", e))?;

            let input_path = PathBuf::from(&args.input);
            if !input_path.exists() {
                return Err(format!("Input file does not exist: {}", args.input));
            }
            if !input_path.is_file() {
                return Err(format!("Input path is not a file: {}", args.input));
            }

            let output_path = match &args.output {
                Some(out) => PathBuf::from(out),
                None => {
                    let parent = input_path.parent().unwrap_or_else(|| Path::new("."));
                    let stem = input_path.file_stem().unwrap_or_default();
                    let ext = args.format.trim().trim_start_matches('.');
                    parent.join(format!("{}.{}", stem.to_string_lossy(), ext))
                }
            };

            let ctx = crate::converter::ConverterContext::from_app(app_handle)
                .map_err(|e| format!("Failed to create converter context: {}", e))?
                .with_plugins(plugin_manager.plugins_root().to_path_buf());

            let request = crate::converter::ConversionRequest {
                input_path,
                output_path: output_path.clone(),
                target_format: args.format,
                options: args.options,
            };

            let ctx_clone = ctx.clone();
            let request_clone = request.clone();

            let run_result = tokio::task::spawn_blocking(move || {
                crate::converter::convert(&ctx_clone, &request_clone, &crate::converter::NoopReporter)
            })
            .await
            .map_err(|e| format!("Task execution thread panicked: {}", e))?;

            match run_result {
                Ok(_) => {
                    Ok(serde_json::json!({
                        "content": [
                            {
                                "type": "text",
                                "text": format!("转换成功，新文件已生成在 {}", output_path.to_string_lossy())
                            }
                        ],
                        "isError": false
                    }))
                }
                Err(e) => {
                    let err_msg = match &e {
                        crate::converter::ConversionError::ToolMissing { path } => {
                            format!(
                                "转换失败，缺失所需的本地工具或插件。\n路径: {}\n如果您在使用可安装插件（如 Pandoc、Calibre、LibreOffice），请先在 ZuzuBunny 客户端的【设置 -> 插件】中完成安装。",
                                path.display()
                            )
                        }
                        _ => format!("转换失败: {}", e)
                    };
                    Ok(serde_json::json!({
                        "content": [
                            {
                                "type": "text",
                                "text": err_msg
                            }
                        ],
                        "isError": true
                    }))
                }
            }
        }
        _ => Err(format!("Unknown tool: {}", call.name)),
    }
}
