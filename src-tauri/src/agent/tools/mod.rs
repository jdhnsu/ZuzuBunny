//! Tool trait 与 ToolRegistry——Agent 可调用的工具集。
//!
//! 工具分为两类：
//! - **内置工具**：file / shell / image（始终可用）
//! - **桥接工具**：ffmpeg / magick / 7z / pandoc / ebook-convert / soffice（依赖现有 converter）

pub mod converter;
pub mod file;
pub mod image;
pub mod shell;

use serde_json::Value;

use super::types::{FileType, ToolContext, ToolResult};

/// Agent 工具特征。
///
/// 每个工具实例负责：
/// - 声明自己的名称和参数 schema（供 prompt 使用）
/// - 执行实际的工具调用
pub trait Tool: Send + Sync {
    /// 工具名（如 `read_file`, `cmd`, `ffmpeg`）。
    fn name(&self) -> &'static str;

    /// 工具的中文描述，注入 system prompt。
    fn description(&self) -> &'static str;

    /// JSON Schema 描述工具的输入参数（供 LLM 参考）。
    fn input_schema(&self) -> Value;

    /// 执行工具。
    fn execute(&self, input: &Value, ctx: &ToolContext) -> ToolResult;
}

/// 工具注册表：按名称分发工具调用。
pub struct ToolRegistry {
    tools: Vec<Box<dyn Tool>>,
}

impl ToolRegistry {
    /// 创建新的注册表（先注入内置工具）。
    pub fn new() -> Self {
        let mut registry = Self { tools: Vec::new() };
        // 添加内置工具
        registry.add(Box::new(file::ReadFileTool));
        registry.add(Box::new(file::WriteFileTool));
        registry.add(Box::new(file::ListFilesTool));
        registry.add(Box::new(shell::CmdTool));
        registry.add(Box::new(shell::PowerShellTool));
        registry.add(Box::new(image::AnalyzeImageTool));
        registry
    }

    /// 添加一个工具。
    pub fn add(&mut self, tool: Box<dyn Tool>) {
        self.tools.push(tool);
    }

    /// 按名称查找工具。
    pub fn find(&self, name: &str) -> Option<&dyn Tool> {
        self.tools.iter().map(|t| t.as_ref()).find(|t| t.name() == name)
    }

    /// 列出所有已注册的工具名。
    pub fn names(&self) -> Vec<&str> {
        self.tools.iter().map(|t| t.name()).collect()
    }

    /// 生成所有工具的描述文本（用于 prompt）。
    pub fn describe_all(&self) -> String {
        let mut lines = Vec::new();
        for tool in &self.tools {
            lines.push(format!("- `{}`：{}", tool.name(), tool.description()));

            // 添加输入 schema 详情
            let schema = tool.input_schema();
            if let Some(props) = schema.get("properties") {
                if let Some(obj) = props.as_object() {
                    for (key, val) in obj {
                        let desc = val
                            .get("description")
                            .and_then(|v| v.as_str())
                            .unwrap_or("");
                        let required = schema
                            .get("required")
                            .and_then(|v| v.as_array())
                            .map(|a| a.iter().any(|r| r.as_str() == Some(key)))
                            .unwrap_or(false);
                        let req_marker = if required { "（必需）" } else { "" };
                        lines.push(format!("    - `{key}`{req_marker}：{desc}"));
                    }
                }
            }
        }
        lines.join("\n")
    }

    /// 按文件类型过滤工具描述。
    ///
    /// - 与 primary_type 匹配的 converter 工具：展开完整 schema
    /// - 不匹配的 converter 工具：仅名称 + 一行描述（紧凑）
    /// - 内置工具（file/shell/image）：始终精简描述
    pub fn describe_filtered(&self, primary_type: Option<&FileType>) -> String {
        // 确定哪些 converter 工具需要展开
        let expand_tools: &[&str] = match primary_type {
            Some(FileType::Video) => &["ffmpeg"],
            Some(FileType::Image) => &["magick"],
            Some(FileType::Document) => &["pandoc", "ebook-convert", "soffice"],
            Some(FileType::Archive) => &["7z"],
            Some(FileType::Other) | None => &[], // 全部紧凑
        };

        let builtin_names: &[&str] = &[
            "read_file", "write_file", "list_files", "cmd", "powershell", "analyze_image",
        ];

        let mut lines = Vec::new();

        // 展开匹配的工具
        for tool in &self.tools {
            let name = tool.name();
            if expand_tools.contains(&name) {
                lines.push(format!("\n【{}】{}", name, tool.description()));
                let schema = tool.input_schema();
                if let Some(props) = schema.get("properties") {
                    if let Some(obj) = props.as_object() {
                        for (key, val) in obj {
                            let desc = val
                                .get("description")
                                .and_then(|v| v.as_str())
                                .unwrap_or("");
                            let required = schema
                                .get("required")
                                .and_then(|v| v.as_array())
                                .map(|a| a.iter().any(|r| r.as_str() == Some(key)))
                                .unwrap_or(false);
                            let req = if required { "（必需）" } else { "" };
                            lines.push(format!("    - `{key}`{req}: {desc}"));
                        }
                    }
                }
            }
        }

        // 紧凑列出其余工具
        let mut compact = Vec::new();
        for tool in &self.tools {
            let name = tool.name();
            if !expand_tools.contains(&name) {
                if builtin_names.contains(&name) {
                    compact.push(format!("- `{name}`: {}", tool.description()));
                } else {
                    compact.push(format!("- `{name}`: {}", tool.description()));
                }
            }
        }
        if !compact.is_empty() {
            lines.push("\n【其他可用工具】".to_string());
            lines.extend(compact);
        }

        lines.join("\n")
    }

    /// 执行指定工具。
    pub fn execute(&self, tool_name: &str, input: &Value, ctx: &ToolContext) -> ToolResult {
        match self.find(tool_name) {
            Some(tool) => tool.execute(input, ctx),
            None => ToolResult::fail(
                String::new(),
                format!("未知工具：{tool_name}"),
                0,
            ),
        }
    }
}

impl Default for ToolRegistry {
    fn default() -> Self {
        Self::new()
    }
}

/// 工具执行上下文构造器（从 Session 提取 ToolContext）。
use super::types::AgentSession;

impl ToolContext {
    pub fn from_session(session: &AgentSession, step_index: u32) -> Self {
        Self {
            workspace: session.workspace_path.clone(),
            attached_files: session.attached_files.clone(),
            step_index,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn make_ctx() -> ToolContext {
        ToolContext::new(PathBuf::from("/tmp/ws"), Vec::new(), 0)
    }

    #[test]
    fn registry_has_builtin_tools() {
        let reg = ToolRegistry::new();
        assert!(reg.find("read_file").is_some());
        assert!(reg.find("write_file").is_some());
        assert!(reg.find("list_files").is_some());
        assert!(reg.find("cmd").is_some());
        assert!(reg.find("powershell").is_some());
        assert!(reg.find("analyze_image").is_some());
    }

    #[test]
    fn unknown_tool_returns_error() {
        let reg = ToolRegistry::new();
        let ctx = make_ctx();
        let result = reg.execute("nonexistent", &serde_json::json!({}), &ctx);
        assert!(!result.success);
        assert!(result.error.unwrap().contains("未知工具"));
    }

    #[test]
    fn describe_all_includes_tool_names() {
        let reg = ToolRegistry::new();
        let desc = reg.describe_all();
        assert!(desc.contains("read_file"));
        assert!(desc.contains("cmd"));
    }
}
