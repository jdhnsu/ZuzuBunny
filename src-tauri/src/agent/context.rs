//! 对话上下文组装。
//!
//! 在每轮 LLM 调用前，从 Session 中提取关键信息作为上下文注入 Prompt。

use super::types::{AgentSession, AttachedFile, Message, MessageRole};

/// 上下文摘要：从 Session 中提取供 LLM 参考的浓缩信息。
#[derive(Debug, Clone)]
pub struct ContextSummary {
    /// 已附加文件的描述列表（含绝对路径）。
    pub files_summary: String,
    /// 工作区绝对路径。
    pub workspace_path: String,
    /// 输出目录绝对路径（zuzu_out/）。
    pub outputs_dir: String,
    /// 用户指定的目标格式（如果有）。
    pub target_format: Option<String>,
    /// Prober 探测结果（ffprobe 媒体元数据 JSON，如果有）。
    pub probe_results: Option<String>,
    /// 最近工具执行的简短历史（最多 3 条）。
    pub recent_tool_history: String,
    /// 上一步是否失败、失败原因。
    pub last_error: Option<String>,
    /// 当前步数 / 总步数上限。
    pub step_info: String,
}

/// 从 Session 构建上下文摘要。
pub fn build_context(session: &AgentSession) -> ContextSummary {
    let files_summary = build_files_summary(&session.attached_files);
    let workspace_path = session.workspace_path.display().to_string();
    let outputs_dir = session
        .workspace_path
        .join("zuzu_out")
        .display()
        .to_string();
    let target_format = session.target_format.clone();
    let probe_results = session.probe_results.clone();
    let recent_tool_history = build_recent_tool_history(&session.messages);
    let last_error = extract_last_error(&session.messages);
    let urgency = match session.step_count {
        0..=2 => "",
        3..=5 => " ⚠ 已过半，请精简步骤",
        6..=8 => " 🔴 即将超限！请尽快完成",
        _ => " 🔴 最后一步！必须调用 finish",
    };
    let step_info = format!("当前第 {} 步（最多 10 步）{urgency}", session.step_count + 1);

    ContextSummary {
        files_summary,
        workspace_path,
        outputs_dir,
        target_format,
        probe_results,
        recent_tool_history,
        last_error,
        step_info,
    }
}

/// 构建已附加文件的摘要文本（含绝对路径、主文件标记、推荐输出路径）。
fn build_files_summary(files: &[AttachedFile]) -> String {
    if files.is_empty() {
        return "（暂无已上传文件）".to_string();
    }

    let mut lines = Vec::new();

    // 分组：用户上传 vs 工具生成
    let user_files: Vec<_> = files
        .iter()
        .filter(|f| f.source == super::types::FileSource::UserUpload)
        .collect();
    let generated_files: Vec<_> = files
        .iter()
        .filter(|f| f.source == super::types::FileSource::ToolGenerated)
        .collect();

    if !user_files.is_empty() {
        lines.push("【输入文件】".to_string());
        for (i, file) in user_files.iter().enumerate() {
            let marker = if i == 0 { "★ 主输入" } else { "  附加" };
            let file_line = format_file_line(file, marker);
            lines.push(file_line);
        }
    }

    if !generated_files.is_empty() {
        lines.push("【已生成的输出文件】".to_string());
        for file in &generated_files {
            let file_line = format_file_line(file, "  输出");
            lines.push(file_line);
        }
    }

    // fallback：全部文件都是旧格式（无 source 字段）
    if user_files.is_empty() && generated_files.is_empty() {
        lines.push("已上传文件列表：".to_string());
        for (i, file) in files.iter().enumerate() {
            let marker = if i == 0 { "★ 主输入" } else { "  附加" };
            let file_line = format_file_line(file, marker);
            lines.push(file_line);
        }
    }

    lines.join("\n")
}

/// 格式化单条文件信息（含推荐输出路径）。
fn format_file_line(file: &AttachedFile, marker: &str) -> String {
    let full_path = file.path.display().to_string();
    let basename = file
        .path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("unknown");
    let size_mb = file.size_bytes as f64 / (1024.0 * 1024.0);
    let size_str = if size_mb >= 1.0 {
        format!("{size_mb:.1} MB")
    } else {
        format!("{} KB", file.size_bytes / 1024)
    };
    let summary = file
        .summary
        .as_deref()
        .map(|s| format!(" → {s}"))
        .unwrap_or_default();

    let stem = file
        .path
        .file_stem()
        .and_then(|n| n.to_str())
        .unwrap_or("output");
    let parent_dir = file
        .path
        .parent()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| ".".to_string());
    let out_suggestion =
        format!("{parent_dir}/zuzu_out/{stem}.<目标扩展名>");

    format!(
        "  {marker} `{full_path}`\n     文件名: {basename}  类型: {}  大小: {size_str}{summary}\n     建议输出: {out_suggestion}",
        file.file_type.label(),
    )
}

/// 从消息历史中提取最近 3 条工具执行结果。
fn build_recent_tool_history(messages: &[Message]) -> String {
    let tool_results: Vec<&str> = messages
        .iter()
        .filter(|m| m.role == MessageRole::Tool)
        .rev()
        .take(3)
        .map(|m| m.content.as_str())
        .collect();

    if tool_results.is_empty() {
        return "（尚无工具执行记录）".to_string();
    }

    let mut lines = vec!["最近工具执行结果：".to_string()];
    for (i, result) in tool_results.iter().rev().enumerate() {
        // 截断过长的结果
        let display = if result.len() > 500 {
            format!("{}…（已截断）", &result[..500])
        } else {
            result.to_string()
        };
        lines.push(format!("  [{i}] {display}"));
    }
    lines.join("\n")
}

/// 从消息历史中提取上一次工具执行的错误（如果有）。
fn extract_last_error(messages: &[Message]) -> Option<String> {
    // 找最近的 assistant 消息中的失败 tool call
    for msg in messages.iter().rev() {
        if let Some(ref calls) = msg.tool_calls {
            for call in calls.iter().rev() {
                if let Some(ref result) = call.result {
                    if !result.success {
                        let error_msg = result.error.as_deref().unwrap_or("未知错误");
                        let combined = format!(
                            "上一步工具 `{}` 执行失败：{error_msg}。输出：{}",
                            call.tool,
                            truncate_str(&result.output, 300)
                        );
                        return Some(combined);
                    }
                }
            }
        }
    }
    None
}

/// 构建错误修复提示（注入到 system prompt 后）。
pub fn build_repair_hint(context: &ContextSummary) -> Option<String> {
    context.last_error.as_ref().map(|err| {
        format!(
            "【重要】上一步执行失败了！\n错误信息：{err}\n请分析失败原因，换一种方式重试。如果无法修复，使用 finish 工具说明原因。"
        )
    })
}

/// 构建 Session 级提示（注入到 user prompt 前）。
pub fn build_user_context(context: &ContextSummary) -> String {
    let mut parts = Vec::new();

    // 工作区和输出目录
    parts.push(format!(
        "【工作区路径】\n工作区：{}\n输出目录：{}",
        context.workspace_path, context.outputs_dir
    ));

    // 目标格式
    if let Some(ref fmt) = context.target_format {
        parts.push(format!("【目标格式】{fmt}"));
    }

    // 文件列表
    parts.push(context.files_summary.clone());

    // 探针数据（媒体文件元信息）
    if let Some(ref probe) = context.probe_results {
        parts.push(format!("【输入文件媒体元数据】\n{probe}"));
    }

    // 步数信息
    parts.push(context.step_info.clone());

    // 最近工具执行历史
    if context.recent_tool_history != "（尚无工具执行记录）" {
        parts.push(context.recent_tool_history.clone());
    }

    parts.join("\n\n")
}

/// 截断字符串（按字符边界安全截断）。
fn truncate_str(s: &str, max_len: usize) -> String {
    if s.len() <= max_len {
        return s.to_string();
    }
    let mut end = max_len;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &s[..end])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::types::{AgentSession, AttachedFile, FileSource, FileType, Message, ToolCall, ToolResult};
    use std::path::PathBuf;

    fn make_session() -> AgentSession {
        AgentSession::new("test-1".into(), PathBuf::from("/tmp/test"))
    }

    #[test]
    fn files_summary_empty() {
        let summary = build_files_summary(&[]);
        assert!(summary.contains("暂无"));
    }

    #[test]
    fn files_summary_with_files() {
        let files = vec![AttachedFile {
            id: "1".into(),
            path: PathBuf::from("/tmp/photo.png"),
            file_type: FileType::Image,
            source: FileSource::UserUpload,
            summary: None,
            metadata: None,
            size_bytes: 2_400_000,
        }];
        let summary = build_files_summary(&files);
        assert!(summary.contains("photo.png"));
        assert!(summary.contains("图片"));
        assert!(summary.contains("/tmp/photo.png"), "应包含绝对路径");
        assert!(summary.contains("★ 主输入"), "应标记主输入文件");
        assert!(summary.contains("建议输出"), "应包含建议输出路径");
        assert!(summary.contains("zuzu_out"), "建议输出应在 zuzu_out 目录");
    }

    #[test]
    fn extract_last_error_from_tool_result() {
        let messages = vec![
            Message::assistant_with_tools(
                "test",
                vec![ToolCall {
                    id: "c1".into(),
                    tool: "cmd".into(),
                    input: serde_json::json!({"command": "bad"}),
                    result: Some(ToolResult::fail("out", "exit code 1", 100)),
                }],
            ),
        ];
        let err = extract_last_error(&messages);
        assert!(err.is_some());
        assert!(err.unwrap().contains("exit code 1"));
    }

    #[test]
    fn build_context_includes_step() {
        let s = make_session();
        let ctx = build_context(&s);
        assert!(ctx.step_info.contains("步"));
    }
}
