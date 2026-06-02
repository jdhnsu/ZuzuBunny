//! 统一数据结构 —— Agent 模块所有类型定义。
//!
//! 设计原则：
//! - Session 持久化到磁盘，所有字段均可序列化。
//! - 工具调用与结果内嵌在 Message 中，保持历史可追溯。
//! - 所有 Serde 使用 camelCase，与前端 JS 对齐。

use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::PathBuf;

// ── Session ──────────────────────────────────────────────────────────

/// 一次对话会话。每个 Session 对应一个 workspace 目录，
/// 保存上传的文件、生成的输出和历史记录。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentSession {
    /// UUID v4 会话 ID。
    pub id: String,
    /// 完整的对话历史（system / user / assistant / tool）。
    pub messages: Vec<Message>,
    /// 工作目录：`%APPDATA%/zuzubunny/sessions/{id}/`
    pub workspace_path: PathBuf,
    /// 用户已上传或工具生成后附加的文件。
    pub attached_files: Vec<AttachedFile>,
    /// 创建时间。
    pub created_at: String,
    /// 最后更新时间。
    pub updated_at: String,
    /// 本轮连续失败计数（用于死循环检测）。
    #[serde(default)]
    pub consecutive_failures: u32,
    /// 已执行步数。
    #[serde(default)]
    pub step_count: u32,
    /// Prober 探测结果 JSON（ffprobe 媒体元数据 + 硬件加速能力）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probe_results: Option<String>,
    /// 用户指定的目标格式（如 mp4、webp、docx）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_format: Option<String>,
}

impl AgentSession {
    /// 当前时间戳（ISO 8601）。
    fn now_iso() -> String {
        Utc::now().to_rfc3339()
    }

    /// 创建新 session。
    pub fn new(id: String, workspace_path: PathBuf) -> Self {
        Self {
            id,
            messages: Vec::new(),
            workspace_path,
            attached_files: Vec::new(),
            created_at: Self::now_iso(),
            updated_at: Self::now_iso(),
            consecutive_failures: 0,
            step_count: 0,
            probe_results: None,
            target_format: None,
        }
    }

    /// 更新时间戳。
    pub fn touch(&mut self) {
        self.updated_at = Self::now_iso();
    }

    /// 添加消息并更新时间戳。
    pub fn push_message(&mut self, msg: Message) {
        self.messages.push(msg);
        self.touch();
    }

    /// 列出所有已附加的文件。
    pub fn list_files(&self) -> &[AttachedFile] {
        &self.attached_files
    }

    /// 按 ID 查找已附加文件。
    pub fn find_file(&self, file_id: &str) -> Option<&AttachedFile> {
        self.attached_files.iter().find(|f| f.id == file_id)
    }

    /// 按原始路径查找已附加文件。
    pub fn find_file_by_path(&self, path: &PathBuf) -> Option<&AttachedFile> {
        self.attached_files.iter().find(|f| &f.path == path)
    }
}

/// 前端列出 session 时的摘要（不返回完整消息历史）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentSessionSummary {
    pub id: String,
    /// 第一条用户消息的前 100 字符。
    pub title: String,
    pub file_count: usize,
    pub message_count: usize,
    pub created_at: String,
    pub updated_at: String,
}

// ── 文件来源 ────────────────────────────────────────────────────────

/// 文件的来源（用户上传 vs 工具生成）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FileSource {
    /// 用户通过文件选择器上传。
    #[serde(alias = "userUpload", alias = "user_upload")]
    UserUpload,
    /// 工具执行后生成的输出文件。
    #[serde(alias = "toolGenerated", alias = "tool_generated")]
    ToolGenerated,
}

impl Default for FileSource {
    fn default() -> Self {
        Self::UserUpload
    }
}

// ── 文件 ────────────────────────────────────────────────────────────

/// 会话中附加的文件。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachedFile {
    /// 文件 UUID。
    pub id: String,
    /// 用户上传时的原始路径（或工具生成时的源路径）。
    pub path: PathBuf,
    /// 文件类型分类。
    pub file_type: FileType,
    /// 文件来源（用户上传 / 工具生成）。
    #[serde(default)]
    pub source: FileSource,
    /// LLM 分析后生成的文件摘要（可选）。
    #[serde(default)]
    pub summary: Option<String>,
    /// 文件元数据（大小、ffprobe 结果等）。
    #[serde(default)]
    pub metadata: Option<Value>,
    /// 文件大小（字节）。
    #[serde(default)]
    pub size_bytes: u64,
}

/// 文件类型分类。用于 Prompt 和工具路由。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FileType {
    /// 图片：png, jpg, webp, gif, bmp, svg …
    Image,
    /// 视频：mp4, mkv, webm, mov, avi …
    Video,
    /// 文档：pdf, docx, md, html, txt, epub …
    Document,
    /// 归档：zip, 7z, tar, rar …
    Archive,
    /// 其他：无法自动归类的文件。
    Other,
}

impl FileType {
    /// 根据扩展名推断文件类型。
    pub fn from_extension(ext: &str) -> Self {
        let ext = ext.trim_start_matches('.').to_ascii_lowercase();
        match ext.as_str() {
            "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "svg" | "ico" | "tiff"
            | "heic" | "heif" | "avif" => Self::Image,
            "mp4" | "mkv" | "webm" | "mov" | "avi" | "wmv" | "flv" | "m4v" | "mpg"
            | "mpeg" | "ts" => Self::Video,
            "pdf" | "docx" | "doc" | "md" | "markdown" | "txt" | "html" | "htm"
            | "rtf" | "odt" | "epub" | "mobi" | "azw3" | "fb2" | "pptx" | "ppt"
            | "xlsx" | "xls" | "csv" | "ods" | "tex" | "latex" | "rst" | "ipynb" => {
                Self::Document
            }
            "zip" | "7z" | "tar" | "gz" | "bz2" | "xz" | "rar" | "tgz" => Self::Archive,
            _ => Self::Other,
        }
    }

    /// 中文描述。
    pub fn label(&self) -> &'static str {
        match self {
            Self::Image => "图片",
            Self::Video => "视频",
            Self::Document => "文档",
            Self::Archive => "归档",
            Self::Other => "其他文件",
        }
    }
}

// ── 消息 ────────────────────────────────────────────────────────────

/// 单条对话消息。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Message {
    /// 消息角色。
    pub role: MessageRole,
    /// 消息正文。
    pub content: String,
    /// assistant 消息中的工具调用（可选）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<Vec<ToolCall>>,
    /// 消息时间戳。
    #[serde(default = "Message::default_timestamp")]
    pub timestamp: String,
}

impl Message {
    fn default_timestamp() -> String {
        Utc::now().to_rfc3339()
    }

    pub fn system(content: impl Into<String>) -> Self {
        Self {
            role: MessageRole::System,
            content: content.into(),
            tool_calls: None,
            timestamp: Utc::now().to_rfc3339(),
        }
    }

    pub fn user(content: impl Into<String>) -> Self {
        Self {
            role: MessageRole::User,
            content: content.into(),
            tool_calls: None,
            timestamp: Utc::now().to_rfc3339(),
        }
    }

    pub fn assistant(content: impl Into<String>) -> Self {
        Self {
            role: MessageRole::Assistant,
            content: content.into(),
            tool_calls: None,
            timestamp: Utc::now().to_rfc3339(),
        }
    }

    /// 创建带有工具调用的 assistant 消息。
    pub fn assistant_with_tools(content: impl Into<String>, calls: Vec<ToolCall>) -> Self {
        Self {
            role: MessageRole::Assistant,
            content: content.into(),
            tool_calls: Some(calls),
            timestamp: Utc::now().to_rfc3339(),
        }
    }

    pub fn tool(content: impl Into<String>) -> Self {
        Self {
            role: MessageRole::Tool,
            content: content.into(),
            tool_calls: None,
            timestamp: Utc::now().to_rfc3339(),
        }
    }
}

/// 消息角色。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MessageRole {
    System,
    User,
    Assistant,
    Tool,
}

impl MessageRole {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::System => "system",
            Self::User => "user",
            Self::Assistant => "assistant",
            Self::Tool => "tool",
        }
    }
}

// ── 工具调用与结果 ──────────────────────────────────────────────────

/// 一次工具调用。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolCall {
    /// 调用 ID（UUID v4，用于关联 Tool 角色消息）。
    pub id: String,
    /// 工具名。
    pub tool: String,
    /// 工具输入参数。
    pub input: Value,
    /// 执行结果（后填）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<ToolResult>,
}

/// 工具执行结果。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolResult {
    /// 执行是否成功。
    pub success: bool,
    /// 主要输出内容（截断后）。
    pub output: String,
    /// 失败原因（成功时为空）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// 结构化的错误分类（如 UnsupportedFormat、ToolMissing 等），便于 LLM 精确判断。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_kind: Option<String>,
    /// 建议的修复方案（如 "将 -c:v copy 替换为 -c:v libx264"），由工具填充。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggested_fix: Option<String>,
    /// 执行耗时（毫秒）。
    pub duration_ms: u128,
    /// 工具执行后产生的输出文件绝对路径列表。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub output_files: Vec<PathBuf>,
}

impl ToolResult {
    /// 创建成功结果。
    pub fn ok(output: impl Into<String>, duration_ms: u128) -> Self {
        Self {
            success: true,
            output: output.into(),
            error: None,
            error_kind: None,
            suggested_fix: None,
            duration_ms,
            output_files: Vec::new(),
        }
    }

    /// 创建成功结果并附带输出文件列表。
    pub fn ok_with_files(output: impl Into<String>, duration_ms: u128, files: Vec<PathBuf>) -> Self {
        Self {
            success: true,
            output: output.into(),
            error: None,
            error_kind: None,
            suggested_fix: None,
            duration_ms,
            output_files: files,
        }
    }

    /// 创建失败结果。
    pub fn fail(output: impl Into<String>, error: impl Into<String>, duration_ms: u128) -> Self {
        Self {
            success: false,
            output: output.into(),
            error: Some(error.into()),
            error_kind: None,
            suggested_fix: None,
            duration_ms,
            output_files: Vec::new(),
        }
    }

    /// 创建带结构化错误分类的失败结果。
    pub fn fail_with_kind(
        output: impl Into<String>,
        error: impl Into<String>,
        error_kind: impl Into<String>,
        duration_ms: u128,
    ) -> Self {
        Self {
            success: false,
            output: output.into(),
            error: Some(error.into()),
            error_kind: Some(error_kind.into()),
            suggested_fix: None,
            duration_ms,
            output_files: Vec::new(),
        }
    }

    /// 创建带结构化错误分类和建议修复方案的失败结果。
    pub fn fail_with_fix(
        output: impl Into<String>,
        error: impl Into<String>,
        error_kind: impl Into<String>,
        suggested_fix: impl Into<String>,
        duration_ms: u128,
    ) -> Self {
        Self {
            success: false,
            output: output.into(),
            error: Some(error.into()),
            error_kind: Some(error_kind.into()),
            suggested_fix: Some(suggested_fix.into()),
            duration_ms,
            output_files: Vec::new(),
        }
    }
}

// ── Agent Action（LLM 输出的 JSON 结构） ─────────────────────────────

/// LLM 每一步输出的结构化行动指令。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentAction {
    /// 当前分析思路。
    pub thought: String,
    /// 要调用的工具名。
    /// 特殊值：`finish` 表示任务完成。
    pub tool: String,
    /// 工具输入参数。
    pub input: Value,
}

// ── 流式事件（前端 Channel 推送） ───────────────────────────────────

/// Agent 运行时推送给前端的流式事件。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", content = "data", rename_all = "camelCase")]
pub enum AgentStreamEvent {
    /// 思考过程文本增量。
    Thinking(String),
    /// 已解析出的完整 Action。
    Action(AgentAction),
    /// 工具开始执行。
    ToolStart { tool: String },
    /// 工具执行进度。
    ToolProgress { percent: f32, message: String },
    /// 工具执行完成。
    ToolEnd(ToolResult),
    /// 最终总结文本（finish 时生成）。
    Summary(String),
    /// 错误事件。
    Error { message: String },
    /// 会话完成标记。
    Done { session_id: String },
}

// ── Agent 配置 ──────────────────────────────────────────────────────

/// 前端「设置」面板里的 LLM 配置（沿用现有结构）。
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentSettings {
    /// OpenAI 兼容 API base URL。
    pub base_url: String,
    /// API Key（本地模型可留空）。
    #[serde(default)]
    pub api_key: String,
    /// 模型名。
    pub model: String,
    /// 采样温度。
    #[serde(default = "default_temperature")]
    pub temperature: f32,
}

fn default_temperature() -> f32 {
    0.2
}

// ── Agent 请求 / 响应 ───────────────────────────────────────────────

/// `agent_chat` 命令的入参。
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentChatRequest {
    pub session_id: String,
    pub message: String,
    #[serde(default)]
    pub attachments: Vec<PathBuf>,
    pub settings: AgentSettings,
}

/// Agent 运行完成后的摘要响应。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentChatResult {
    pub session_id: String,
    /// 最终总结。
    pub summary: String,
    /// 总步数。
    pub total_steps: u32,
    /// 是否全部成功。
    pub all_success: bool,
    /// 生成的输出文件路径列表。
    pub outputs: Vec<PathBuf>,
}

// ── 错误类型 ────────────────────────────────────────────────────────

/// Agent 全流程错误（沿用现有结构并扩展）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", content = "detail", rename_all = "camelCase")]
pub enum AgentError {
    /// LLM 调用层。
    Llm { message: String },
    /// LLM 返回的 JSON 解析失败。
    Parse { message: String, raw: Option<String> },
    /// 参数含危险 token。
    UnsafeArg { token: String },
    /// 工具名不在白名单内。
    UnsupportedTool { tool: String },
    /// 执行层错误（包 converter 错误）。
    Execution { message: String },
    /// Session 不存在。
    SessionNotFound { session_id: String },
    /// Session 操作失败。
    SessionError { message: String },
    /// 超过最大步数。
    MaxStepsExceeded { steps: u32 },
    /// 连续失败过多。
    TooManyFailures { count: u32 },
    /// IO 错误。
    Io { message: String },
}

impl std::fmt::Display for AgentError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Llm { message } => write!(f, "LLM 调用失败：{message}"),
            Self::Parse { message, .. } => write!(f, "JSON 解析失败：{message}"),
            Self::UnsafeArg { token } => write!(f, "参数含危险 token：{token}"),
            Self::UnsupportedTool { tool } => write!(f, "不支持的工具：{tool}"),
            Self::Execution { message } => write!(f, "执行失败：{message}"),
            Self::SessionNotFound { session_id } => {
                write!(f, "会话不存在：{session_id}")
            }
            Self::SessionError { message } => write!(f, "会话错误：{message}"),
            Self::MaxStepsExceeded { steps } => write!(f, "超过最大步数({steps})"),
            Self::TooManyFailures { count } => write!(f, "连续失败 {count} 次，中止"),
            Self::Io { message } => write!(f, "IO 错误：{message}"),
        }
    }
}

impl std::error::Error for AgentError {}

impl From<std::io::Error> for AgentError {
    fn from(e: std::io::Error) -> Self {
        Self::Io {
            message: e.to_string(),
        }
    }
}

impl From<crate::converter::ConversionError> for AgentError {
    fn from(e: crate::converter::ConversionError) -> Self {
        Self::Execution {
            message: e.to_string(),
        }
    }
}

// ── 工具上下文 ──────────────────────────────────────────────────────

/// 工具执行时获得的运行时上下文。
pub struct ToolContext {
    /// Session workspace 路径。
    pub workspace: PathBuf,
    /// Session 中已附加的文件列表。
    pub attached_files: Vec<AttachedFile>,
    /// 当前步数（0-based）。
    pub step_index: u32,
}

impl ToolContext {
    pub fn new(workspace: PathBuf, attached_files: Vec<AttachedFile>, step_index: u32) -> Self {
        Self {
            workspace,
            attached_files,
            step_index,
        }
    }
}

// ── 测试 ────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_type_from_extension() {
        assert_eq!(FileType::from_extension("png"), FileType::Image);
        assert_eq!(FileType::from_extension(".PNG"), FileType::Image);
        assert_eq!(FileType::from_extension("mp4"), FileType::Video);
        assert_eq!(FileType::from_extension("pdf"), FileType::Document);
        assert_eq!(FileType::from_extension("zip"), FileType::Archive);
        assert_eq!(FileType::from_extension("xyz"), FileType::Other);
    }

    #[test]
    fn message_tool_calls_serialize() {
        let msg = Message::assistant_with_tools(
            "调用工具",
            vec![ToolCall {
                id: "call-1".into(),
                tool: "read_file".into(),
                input: serde_json::json!({"path": "/tmp/test.txt"}),
                result: None,
            }],
        );
        let json = serde_json::to_string(&msg).unwrap();
        assert!(json.contains("toolCalls"));
        let back: Message = serde_json::from_str(&json).unwrap();
        assert!(back.tool_calls.is_some());
    }

    #[test]
    fn agent_action_deserialize() {
        let raw = r#"{"thought":"读文件","tool":"read_file","input":{"path":"/tmp/a.txt"}}"#;
        let action: AgentAction = serde_json::from_str(raw).unwrap();
        assert_eq!(action.tool, "read_file");
        assert_eq!(action.thought, "读文件");
    }

    #[test]
    fn tool_result_fail_includes_error() {
        let r = ToolResult::fail("stdout...", "exit code 1", 100);
        assert!(!r.success);
        assert_eq!(r.error, Some("exit code 1".into()));
        let json = serde_json::to_string(&r).unwrap();
        assert!(json.contains("error"));
    }
}
