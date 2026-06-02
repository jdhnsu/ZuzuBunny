//! 文件操作工具：read_file / write_file / list_files。
//!
//! 安全约束：
//! - 所有读写限制在 session workspace 内（路径逃逸检查）。
//! - 文本文件返回前 8KB，二进制文件返回十六进制摘要。
//! - write_file 写入到 workspace/outputs/。

use std::{fs, path::PathBuf};

use serde_json::Value;

use super::super::types::{ToolContext, ToolResult};
use super::Tool;

/// 去掉 Windows 的 `\\?\` 扩展路径前缀，统一比较基准。
fn normalize_windows_path(path: &PathBuf) -> PathBuf {
    let s = path.to_string_lossy();
    if s.starts_with("\\\\?\\") {
        PathBuf::from(&s[4..])
    } else {
        path.clone()
    }
}

/// 安全解析路径：如果为相对路径则基于 workspace，否则检查是否在 workspace 内。
fn resolve_safe_path(requested: &str, ctx: &ToolContext) -> Result<PathBuf, String> {
    let path = PathBuf::from(requested);
    let workspace = &ctx.workspace;

    // 确保 workspace 本身规范化（去掉 \\?\ 前缀）
    let workspace_canonical = workspace
        .canonicalize()
        .unwrap_or_else(|_| workspace.clone());
    let workspace_normalized = normalize_windows_path(&workspace_canonical);

    let resolved = if path.is_absolute() {
        // 先尝试规范化（文件存在时），失败则用原始路径（write_file 场景）
        let canonical = path.canonicalize().ok();
        let check_path = canonical.as_ref().unwrap_or(&path);
        let normalized = normalize_windows_path(check_path);
        if !normalized.starts_with(&workspace_normalized) {
            return Err(format!(
                "路径逃逸：{} 不在工作区 {} 内",
                normalized.display(),
                workspace_normalized.display()
            ));
        }
        canonical.unwrap_or_else(|| path.clone())
    } else {
        let full = workspace.join(&path);
        if full.exists() {
            full.canonicalize().map_err(|e| format!("路径解析失败：{e}"))?
        } else {
            let full_normalized = normalize_windows_path(&full);
            if !full_normalized.starts_with(&workspace_normalized) {
                return Err(format!(
                    "路径逃逸：{} 不在工作区 {} 内",
                    full_normalized.display(),
                    workspace_normalized.display()
                ));
            }
            full
        }
    };

    Ok(resolved)
}

// ── read_file ────────────────────────────────────────────────────────

pub struct ReadFileTool;

impl Tool for ReadFileTool {
    fn name(&self) -> &'static str {
        "read_file"
    }

    fn description(&self) -> &'static str {
        "读取工作区中指定文件的内容（文本返回前8KB，二进制返回十六进制摘要）"
    }

    fn input_schema(&self) -> Value {
        serde_json::json!({
            "type": "object",
            "properties": {
                "path": {
                    "type": "string",
                    "description": "要读取的文件路径（绝对路径或相对于工作区的路径）"
                }
            },
            "required": ["path"]
        })
    }

    fn execute(&self, input: &Value, ctx: &ToolContext) -> ToolResult {
        let path_str = match input.get("path").and_then(|v| v.as_str()) {
            Some(s) => s,
            None => return ToolResult::fail("", "缺少 path 参数", 0),
        };

        let start = std::time::Instant::now();
        let resolved = match resolve_safe_path(path_str, ctx) {
            Ok(p) => p,
            Err(e) => return ToolResult::fail("", e, start.elapsed().as_millis()),
        };

        if !resolved.exists() {
            return ToolResult::fail(
                format!("文件不存在：{}", resolved.display()),
                "文件不存在",
                start.elapsed().as_millis(),
            );
        }

        let metadata = match fs::metadata(&resolved) {
            Ok(m) => m,
            Err(e) => {
                return ToolResult::fail("", format!("读取元数据失败：{e}"), start.elapsed().as_millis())
            }
        };

        if metadata.is_dir() {
            return ToolResult::fail(
                format!("{} 是一个目录，请使用 list_files", resolved.display()),
                "目标是目录",
                start.elapsed().as_millis(),
            );
        }

        let content = match fs::read(&resolved) {
            Ok(c) => c,
            Err(e) => {
                return ToolResult::fail("", format!("读取文件失败：{e}"), start.elapsed().as_millis())
            }
        };

        let is_text = is_text_file(&resolved, &content);

        if is_text {
            let text = String::from_utf8_lossy(&content);
            let display = if text.len() > 8000 {
                format!(
                    "文件：{}\n大小：{} 字节\n内容（前 8KB）：\n{}…\n（已截断，完整文件 {} 字节）",
                    resolved.display(),
                    content.len(),
                    &text[..8000],
                    content.len()
                )
            } else {
                format!(
                    "文件：{}\n大小：{} 字节\n内容：\n{}",
                    resolved.display(),
                    content.len(),
                    text
                )
            };
            ToolResult::ok(display, start.elapsed().as_millis())
        } else {
            let hex = hex_summary(&content);
            ToolResult::ok(
                format!(
                    "文件：{}\n类型：二进制\n大小：{} 字节\n十六进制前 256 字节：\n{hex}",
                    resolved.display(),
                    content.len(),
                ),
                start.elapsed().as_millis(),
            )
        }
    }
}

// ── write_file ───────────────────────────────────────────────────────

pub struct WriteFileTool;

impl Tool for WriteFileTool {
    fn name(&self) -> &'static str {
        "write_file"
    }

    fn description(&self) -> &'static str {
        "将内容写入工作区中的文件（自动创建父目录，写入到 outputs/ 目录）"
    }

    fn input_schema(&self) -> Value {
        serde_json::json!({
            "type": "object",
            "properties": {
                "path": {
                    "type": "string",
                    "description": "目标文件路径（相对于工作区。如不指定目录，默认写入 outputs/ 下）"
                },
                "content": {
                    "type": "string",
                    "description": "要写入的文本内容"
                }
            },
            "required": ["path", "content"]
        })
    }

    fn execute(&self, input: &Value, ctx: &ToolContext) -> ToolResult {
        let path_str = match input.get("path").and_then(|v| v.as_str()) {
            Some(s) => s,
            None => return ToolResult::fail("", "缺少 path 参数", 0),
        };
        let content = match input.get("content").and_then(|v| v.as_str()) {
            Some(s) => s,
            None => return ToolResult::fail("", "缺少 content 参数", 0),
        };

        let start = std::time::Instant::now();
        let resolved = match resolve_safe_path(path_str, ctx) {
            Ok(p) => p,
            Err(e) => return ToolResult::fail("", e, start.elapsed().as_millis()),
        };

        if let Some(parent) = resolved.parent() {
            if !parent.exists() {
                if let Err(e) = fs::create_dir_all(parent) {
                    return ToolResult::fail(
                        "",
                        format!("创建目录失败：{e}"),
                        start.elapsed().as_millis(),
                    );
                }
            }
        }

        match fs::write(&resolved, content) {
            Ok(()) => ToolResult::ok(
                format!(
                    "成功写入文件：{}\n大小：{} 字节",
                    resolved.display(),
                    content.len()
                ),
                start.elapsed().as_millis(),
            ),
            Err(e) => ToolResult::fail("", format!("写入失败：{e}"), start.elapsed().as_millis()),
        }
    }
}

// ── list_files ───────────────────────────────────────────────────────

pub struct ListFilesTool;

impl Tool for ListFilesTool {
    fn name(&self) -> &'static str {
        "list_files"
    }

    fn description(&self) -> &'static str {
        "列出工作区中指定目录下的所有文件和子目录"
    }

    fn input_schema(&self) -> Value {
        serde_json::json!({
            "type": "object",
            "properties": {
                "path": {
                    "type": "string",
                    "description": "要列出的目录路径（绝对或相对于工作区，默认列出工作区根目录）"
                }
            },
            "required": []
        })
    }

    fn execute(&self, input: &Value, ctx: &ToolContext) -> ToolResult {
        let path_str = input
            .get("path")
            .and_then(|v| v.as_str())
            .unwrap_or(".");

        let start = std::time::Instant::now();
        let dir = match resolve_safe_path(path_str, ctx) {
            Ok(p) => p,
            Err(e) => return ToolResult::fail("", e, start.elapsed().as_millis()),
        };

        if !dir.exists() {
            return ToolResult::fail(
                format!("目录不存在：{}", dir.display()),
                "目录不存在",
                start.elapsed().as_millis(),
            );
        }

        if !dir.is_dir() {
            return ToolResult::fail(
                format!("{} 不是目录", dir.display()),
                "不是目录",
                start.elapsed().as_millis(),
            );
        }

        let mut entries = Vec::new();
        match fs::read_dir(&dir) {
            Ok(iter) => {
                for entry in iter.flatten() {
                    let file_type = entry.file_type().ok();
                    let is_dir = file_type.map(|t| t.is_dir()).unwrap_or(false);
                    let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
                    let type_str = if is_dir { "[目录]" } else { "[文件]" };
                    let size_str = if is_dir {
                        String::new()
                    } else if size >= 1024 * 1024 {
                        format!(" {} MB", size / (1024 * 1024))
                    } else if size >= 1024 {
                        format!(" {} KB", size / 1024)
                    } else {
                        format!(" {} B", size)
                    };
                    entries.push(format!(
                        "  {} {}{}",
                        type_str,
                        entry.file_name().to_string_lossy(),
                        size_str
                    ));
                }
            }
            Err(e) => {
                return ToolResult::fail(
                    "",
                    format!("读取目录失败：{e}"),
                    start.elapsed().as_millis(),
                );
            }
        }

        entries.sort();
        let output = format!(
            "目录：{}\n共 {} 项：\n{}",
            dir.display(),
            entries.len(),
            entries.join("\n")
        );

        ToolResult::ok(output, start.elapsed().as_millis())
    }
}

// ── 辅助函数 ─────────────────────────────────────────────────────────

fn is_text_file(path: &PathBuf, content: &[u8]) -> bool {
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        let ext = ext.to_ascii_lowercase();
        if matches!(
            ext.as_str(),
            "txt" | "md" | "json" | "xml" | "html" | "htm" | "css" | "js" | "ts"
                | "py" | "rs" | "toml" | "yaml" | "yml" | "csv" | "log" | "ini" | "cfg"
                | "bat" | "ps1" | "sh"
        ) {
            return true;
        }
    }
    if content.is_empty() {
        return true;
    }
    if content.contains(&0) {
        return false;
    }
    let printable = content
        .iter()
        .filter(|&&b| b >= 0x20 || b == b'\n' || b == b'\r' || b == b'\t')
        .count();
    (printable as f64 / content.len() as f64) > 0.90
}

fn hex_summary(data: &[u8]) -> String {
    let limit = data.len().min(256);
    let mut lines = Vec::new();
    for (i, chunk) in data[..limit].chunks(16).enumerate() {
        let hex: String = chunk
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<Vec<_>>()
            .join(" ");
        let ascii: String = chunk
            .iter()
            .map(|&b| if b >= 0x20 && b < 0x7f { b as char } else { '.' })
            .collect();
        lines.push(format!("{:08x}  {:<48}  {ascii}", i * 16, hex));
    }
    if data.len() > 256 {
        lines.push(format!("…（已截断，共 {} 字节）", data.len()));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn make_ctx() -> ToolContext {
        let tmp = std::env::temp_dir().join("zuzu_test_file_tool");
        let _ = fs::create_dir_all(tmp.join("files"));
        let _ = fs::create_dir_all(tmp.join("outputs"));
        ToolContext::new(tmp, Vec::new(), 0)
    }

    fn make_ctx_with_workspace() -> (ToolContext, PathBuf) {
        let tmp = std::env::temp_dir().join("zuzu_test_file_tool_ws");
        let _ = fs::create_dir_all(tmp.join("files"));
        let _ = fs::create_dir_all(tmp.join("outputs"));
        let ctx = ToolContext::new(tmp.clone(), Vec::new(), 0);
        (ctx, tmp)
    }

    #[test]
    fn read_file_text() {
        let (ctx, ws) = make_ctx_with_workspace();
        let file_path = ws.join("files").join("test.txt");
        fs::write(&file_path, "Hello 世界!").unwrap();

        let tool = ReadFileTool;
        let result = tool.execute(
            &serde_json::json!({"path": file_path.to_string_lossy()}),
            &ctx,
        );
        assert!(result.success);
        assert!(result.output.contains("Hello 世界"));
    }

    #[test]
    fn read_file_missing() {
        let ctx = make_ctx();
        let tool = ReadFileTool;
        let result = tool.execute(
            &serde_json::json!({"path": "/nonexistent/file.txt"}),
            &ctx,
        );
        assert!(!result.success);
    }

    #[test]
    fn write_file() {
        let (ctx, ws) = make_ctx_with_workspace();
        let file_path = ws.join("outputs").join("result.txt");

        let tool = WriteFileTool;
        let result = tool.execute(
            &serde_json::json!({"path": file_path.to_string_lossy(), "content": "测试内容"}),
            &ctx,
        );
        assert!(result.success);
        assert!(file_path.exists());
        assert_eq!(fs::read_to_string(&file_path).unwrap(), "测试内容");
    }

    #[test]
    fn list_files() {
        let (ctx, ws) = make_ctx_with_workspace();
        fs::write(ws.join("files").join("a.txt"), b"a").unwrap();
        fs::write(ws.join("outputs").join("b.txt"), b"b").unwrap();

        let tool = ListFilesTool;
        let result = tool.execute(&serde_json::json!({"path": "."}), &ctx);
        assert!(result.success);
        assert!(result.output.contains("files"));
        assert!(result.output.contains("outputs"));
    }

    #[test]
    fn is_text_detection() {
        let p = PathBuf::from("test.json");
        assert!(is_text_file(&p, b"{\"key\": \"value\"}"));
        assert!(!is_text_file(&PathBuf::from("test.png"), &[0x89, 0x50, 0x4e, 0x47, 0x00, 0x0d]));
    }

    #[test]
    fn hex_summary_basic() {
        let data = b"Hello\0World";
        let hex = hex_summary(data);
        assert!(hex.contains("48 65 6c 6c 6f"));
        assert!(hex.contains("00"));
    }

    #[test]
    fn resolve_safe_path_blocks_escape() {
        let ctx = make_ctx();
        let result = resolve_safe_path("C:\\Windows", &ctx);
        assert!(result.is_err());
    }

    #[test]
    fn normalize_windows_path_strips_prefix() {
        let p = PathBuf::from("\\\\?\\C:\\Users\\test");
        let n = normalize_windows_path(&p);
        assert_eq!(n, PathBuf::from("C:\\Users\\test"));
    }

    #[test]
    fn normalize_windows_path_passthrough() {
        let p = PathBuf::from("C:\\Users\\test");
        let n = normalize_windows_path(&p);
        assert_eq!(n, p);
    }
}
