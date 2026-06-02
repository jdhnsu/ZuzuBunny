//! 桥接现有 converter 工具（ffmpeg / magick / 7z / pandoc / ebook-convert / soffice）。
//!
//! 将 AgentAction 的 input 映射为 ConversionRequest，复用现有的 RunnerRegistry 执行。
//! 这样做的好处是不重写已经很成熟的 tool runner 逻辑。

use std::path::PathBuf;
use std::time::Instant;

use serde_json::Value;

use super::super::types::{ToolContext, ToolResult};
use super::Tool;

use crate::agent::runner::RunnerRegistry;
use crate::agent::validate_args;
use crate::agent::{AgentError, AgentPlan};
use crate::converter::{ConverterContext, NoopReporter};

/// 所有桥接 converter 的工具名。
pub const CONVERTER_TOOLS: &[&str] = &[
    "ffmpeg",
    "magick",
    "7z",
    "pandoc",
    "ebook-convert",
    "soffice",
    "libreoffice",
];

/// 创建所有 converter 桥接工具。
pub fn create_converter_tools(ctx: &ConverterContext) -> Vec<Box<dyn Tool>> {
    vec![
        Box::new(ConverterTool::new("ffmpeg", "视频/音频转码", ctx.clone())),
        Box::new(ConverterTool::new("magick", "图片/PDF 栅格化转换（基于 ImageMagick）", ctx.clone())),
        Box::new(ConverterTool::new("7z", "文件压缩/打包（基于 7-Zip）", ctx.clone())),
        Box::new(ConverterTool::new("pandoc", "文本族文档互转（md/html/rst/tex/ipynb/epub/docx 等）", ctx.clone())),
        Box::new(ConverterTool::new("ebook-convert", "电子书互转（Calibre，支持 PDF↔EPUB/MOBI/AZW3 等）", ctx.clone())),
        Box::new(ConverterTool::new("soffice", "Office 文档转换（LibreOffice，支持 doc/pdf/xlsx/pptx 等）", ctx.clone())),
    ]
}

/// 桥接 converter 的工具实现。
///
/// 将 AgentAction.input 解析为 `executable_args`（参数数组），
/// 然后构造 `AgentPlan` 并委托给 `RunnerRegistry::dispatch` 执行。
pub struct ConverterTool {
    name: &'static str,
    description: &'static str,
    ctx: ConverterContext,
}

impl ConverterTool {
    pub fn new(name: &'static str, description: &'static str, ctx: ConverterContext) -> Self {
        Self {
            name,
            description,
            ctx,
        }
    }
}

impl Tool for ConverterTool {
    fn name(&self) -> &'static str {
        self.name
    }

    fn description(&self) -> &'static str {
        self.description
    }

    fn input_schema(&self) -> Value {
        serde_json::json!({
            "type": "object",
            "properties": {
                "args": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "传递给工具的命令行参数（不含可执行文件本身）"
                },
                "inputPath": {
                    "type": "string",
                    "description": "输入文件路径"
                },
                "outputPath": {
                    "type": "string",
                    "description": "输出文件路径"
                },
                "targetFormat": {
                    "type": "string",
                    "description": "目标格式（如 mp4、webp、docx）"
                },
                "options": {
                    "type": "object",
                    "description": "额外的转换选项（可选）"
                }
            },
            "required": ["args"]
        })
    }

    fn execute(&self, input: &Value, ctx: &ToolContext) -> ToolResult {
        let start = Instant::now();

        // 1. 从 input 中提取参数
        let args: Vec<String> = match input.get("args").and_then(|v| v.as_array()) {
            Some(arr) => arr
                .iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect(),
            None => {
                return ToolResult::fail_with_kind(
                    "",
                    "缺少 args 参数（命令行参数数组）",
                    "MissingArgs",
                    start.elapsed().as_millis(),
                );
            }
        };

        if args.is_empty() {
            return ToolResult::fail_with_kind(
                "",
                "args 参数为空",
                "EmptyArgs",
                start.elapsed().as_millis(),
            );
        }

        // 2. 安全校验（白名单 + 黑名单）
        if let Err(e) = validate_args(&args) {
            return ToolResult::fail_with_kind(
                args.join(" "),
                e.to_string(),
                "UnsafeArgs",
                start.elapsed().as_millis(),
            );
        }

        // 3. 检查 args 中引用的文件路径是否有对应的 session 文件
        //    如果路径指向 session 外的文件，发出警告（但不阻断，因为输出路径可能尚不存在）
        let referenced_inputs = extract_input_paths_from_args(&args);
        let mut warnings = Vec::new();
        for ref_path in &referenced_inputs {
            let resolved = PathBuf::from(ref_path);
            if resolved.is_absolute() {
                let in_session = ctx
                    .attached_files
                    .iter()
                    .any(|f| f.path == resolved);
                let in_workspace = resolved.starts_with(&ctx.workspace);
                if !in_session && !in_workspace {
                    warnings.push(format!(
                        "⚠ 输入路径 `{ref_path}` 不在当前会话的文件列表中，可能无法访问"
                    ));
                }
            }
        }

        // 4. 构造 AgentPlan
        let output_path = input
            .get("outputPath")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();

        let plan = AgentPlan {
            selected_tool: self.name.to_string(),
            executable_args: args,
            hardware_acceleration: Default::default(),
            risk_assessment: Default::default(),
            explanation: String::new(),
            output_path: output_path.clone(),
        };

        // 5. 委托 RunnerRegistry 执行
        let registry = RunnerRegistry::default();

        match registry.dispatch(&self.ctx, &plan, &NoopReporter) {
            Ok(output) => {
                let mut summary = format!(
                    "{} 执行成功\n耗时：{} ms\n输出文件：{}\nstdout：{}",
                    self.name,
                    output.duration_ms,
                    output.output_path.display(),
                    truncate_for_tool(&output.stdout, 1000),
                );
                if !warnings.is_empty() {
                    summary.push_str(&format!("\n\n注意：\n{}", warnings.join("\n")));
                }

                // 收集输出文件
                let mut output_files = Vec::new();
                let out_p = output.output_path.clone();
                if !out_p.as_os_str().is_empty() && out_p.is_file() {
                    output_files.push(out_p);
                }
                // 也从 outputPath 和 args 中推断输出文件
                if !output_path.is_empty() {
                    let p = PathBuf::from(&output_path);
                    if p.is_file() && !output_files.contains(&p) {
                        output_files.push(p);
                    }
                }
                // 从 args 末尾推断输出（非 - 开头的最后一个参数）
                if output_files.is_empty() {
                    if let Some(last_arg) = plan
                        .executable_args
                        .iter()
                        .rev()
                        .find(|a| !a.starts_with('-') && a.contains('.'))
                    {
                        let p = PathBuf::from(last_arg);
                        if p.is_file() {
                            output_files.push(p);
                        }
                    }
                }

                ToolResult::ok_with_files(summary, start.elapsed().as_millis(), output_files)
            }
            Err(e) => {
                let error_kind = classify_agent_error(&e);
                let error_str = e.to_string();
                ToolResult::fail_with_kind(
                    format!("{} 执行失败：{error_str}", self.name),
                    error_str,
                    error_kind,
                    start.elapsed().as_millis(),
                )
            }
        }
    }
}

/// 截断文本（用于工具输出）。
fn truncate_for_tool(s: &str, max_len: usize) -> String {
    if s.len() <= max_len {
        s.to_string()
    } else {
        let mut cut = max_len;
        while cut > 0 && !s.is_char_boundary(cut) {
            cut -= 1;
        }
        format!("{}…", &s[..cut])
    }
}

/// 从 args 参数中提取看起来像输入文件的路径。
/// 规则：跳过以 - 开头的参数，返回其他包含扩展名的参数（排除输出路径风格的位置参数）。
fn extract_input_paths_from_args(args: &[String]) -> Vec<String> {
    args.iter()
        .filter(|a| !a.starts_with('-') && a.contains('.'))
        .cloned()
        .collect()
}

/// 将 AgentError 分类为结构化 error_kind 字符串。
fn classify_agent_error(error: &AgentError) -> String {
    match error {
        AgentError::UnsupportedTool { .. } => "UnsupportedTool",
        AgentError::UnsafeArg { .. } => "UnsafeArg",
        AgentError::Execution { .. } => "Execution",
        AgentError::Llm { .. } => "Llm",
        AgentError::Parse { .. } => "Parse",
        AgentError::MaxStepsExceeded { .. } => "MaxStepsExceeded",
        AgentError::TooManyFailures { .. } => "TooManyFailures",
        AgentError::SessionNotFound { .. } => "SessionNotFound",
        AgentError::SessionError { .. } => "SessionError",
        AgentError::Io { .. } => "Io",
    }
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converter_tools_list() {
        assert!(CONVERTER_TOOLS.contains(&"ffmpeg"));
        assert!(CONVERTER_TOOLS.contains(&"magick"));
        assert!(CONVERTER_TOOLS.contains(&"7z"));
        assert!(CONVERTER_TOOLS.contains(&"pandoc"));
        assert!(CONVERTER_TOOLS.contains(&"ebook-convert"));
        assert!(CONVERTER_TOOLS.contains(&"soffice"));
    }
}
