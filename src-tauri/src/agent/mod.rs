//! Zuzu AI 智能体模块。
//!
//! 职责：
//! - 收集用户的自然语言意图、待处理文件路径、目标格式；
//! - 调用 [`prober`] 动态探测媒体元数据与硬件能力；
//! - 调用 [`prompt`] 组装 system prompt + user prompt；
//! - 调用 [`client`] 与 OpenAI 兼容的 LLM 通信，要求其返回结构化 JSON `AgentPlan`；
//! - 提供 `execute_plan` 把 LLM 给出的 `executable_args` 路由回 `converter` 的工具去真正执行。
//!
//! 安全：任何来自 LLM 的命令在执行前都必须经过 [`validate_args`] 白名单过滤。

pub mod client;
pub mod prompt;
pub mod prober;

use std::{path::PathBuf, time::Instant};

use serde::{Deserialize, Deserializer, Serialize};

/// 让 `null` 当作 `T::default()` 反序列化。LLM 经常给 `"reason": null` 之类的值。
fn null_as_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    let opt = Option::<T>::deserialize(deserializer)?;
    Ok(opt.unwrap_or_default())
}

use crate::converter::{
    run_tool_with_progress, ConversionError, ConversionOutput, ConverterContext,
    ProgressReporter, ProgressUpdate,
};

use self::client::{ChatMessage, OpenAiClient};
use self::prober::Prober;

/// 前端发起 `agent_plan` 调用时的入参。
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentRequest {
    /// 用户的自然语言诉求。
    pub goal: String,
    /// 输入文件 / 文件夹路径（用于批量场景）。
    #[serde(default)]
    pub attachments: Vec<PathBuf>,
    /// 目标格式（可选，提示词里会带）。
    #[serde(default)]
    pub target_format: Option<String>,
    /// 输出目录（可选）。
    #[serde(default)]
    pub output_dir: Option<PathBuf>,
}

/// 前端在「设置」面板里维护的 LLM 配置。
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentSettings {
    /// OpenAI 兼容 API 的 base url（如 `https://api.openai.com/v1`、`http://localhost:11434/v1`）。
    pub base_url: String,
    /// API Key（Ollama 等本地推理可留空）。
    #[serde(default)]
    pub api_key: String,
    /// 模型名（如 `gpt-4o-mini`、`qwen2.5:7b-instruct`）。
    pub model: String,
    /// 采样温度。建议 0.1 ~ 0.2。
    #[serde(default = "default_temperature")]
    pub temperature: f32,
}

fn default_temperature() -> f32 {
    0.15
}

/// LLM 必须返回的结构化决策。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentPlan {
    /// 决策选用的底层核心工具：ffmpeg / magick / 7z / pandoc。
    #[serde(alias = "selected_tool", alias = "tool")]
    pub selected_tool: String,
    /// 全量 CLI 参数数组（不含可执行文件本身）。
    #[serde(
        default,
        deserialize_with = "null_as_default",
        alias = "executable_args",
        alias = "args"
    )]
    pub executable_args: Vec<String>,
    /// 硬件加速决策。
    #[serde(
        default,
        deserialize_with = "null_as_default",
        alias = "hardware_acceleration"
    )]
    pub hardware_acceleration: HardwareAccelerationDecision,
    /// 风险评估。
    #[serde(
        default,
        deserialize_with = "null_as_default",
        alias = "risk_assessment"
    )]
    pub risk_assessment: RiskAssessment,
    /// 给用户看的中文解释。
    #[serde(default, deserialize_with = "null_as_default")]
    pub explanation: String,
    /// LLM 自报的输出文件路径。用于「打开所在文件夹」。
    /// 若为空，会由 `execute_plan` 退化为扫描 `executable_args` 的最后一个位置参数。
    #[serde(
        default,
        deserialize_with = "null_as_default",
        alias = "output_path",
        alias = "outputFile",
        alias = "output"
    )]
    pub output_path: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HardwareAccelerationDecision {
    #[serde(default, deserialize_with = "null_as_default")]
    pub enabled: bool,
    #[serde(default, deserialize_with = "null_as_default", rename = "type")]
    pub kind: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RiskAssessment {
    /// `low` / `medium` / `high`。
    #[serde(default = "default_risk_level", deserialize_with = "null_as_risk_level")]
    pub level: String,
    #[serde(default, deserialize_with = "null_as_default")]
    pub reason: String,
}

impl Default for RiskAssessment {
    fn default() -> Self {
        Self {
            level: default_risk_level(),
            reason: String::new(),
        }
    }
}

fn default_risk_level() -> String {
    "low".to_string()
}

/// `level` 字段的特殊处理：null/空串都回落到 "low"。
fn null_as_risk_level<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: Deserializer<'de>,
{
    let opt = Option::<String>::deserialize(deserializer)?;
    Ok(match opt {
        Some(s) if !s.is_empty() => s,
        _ => default_risk_level(),
    })
}

/// 全部 Agent 流程中的错误。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", content = "detail", rename_all = "camelCase")]
pub enum AgentError {
    /// LLM 调用层（网络、4xx/5xx、解析失败）。
    Llm { message: String },
    /// LLM 返回的 JSON 解析失败（包含原始内容用于排查）。
    PlanParse { message: String, raw: String },
    /// 计划里的参数没通过白名单（含具体被拒的 token）。
    UnsafeArg { token: String },
    /// 工具名不在白名单内。
    UnsupportedTool { tool: String },
    /// 探针错误。
    Probe { message: String },
    /// 实际执行阶段失败，复用 converter 的错误。
    Conversion { source: ConversionError },
}

impl std::fmt::Display for AgentError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Llm { message } => write!(f, "LLM 调用失败：{message}"),
            Self::PlanParse { message, .. } => write!(f, "LLM 返回的 JSON 无法解析：{message}"),
            Self::UnsafeArg { token } => write!(f, "Agent 给出的参数含危险 token：{token}"),
            Self::UnsupportedTool { tool } => write!(f, "Agent 选用了不被支持的工具：{tool}"),
            Self::Probe { message } => write!(f, "探针错误：{message}"),
            Self::Conversion { source } => write!(f, "执行失败：{source}"),
        }
    }
}

impl std::error::Error for AgentError {}

impl From<ConversionError> for AgentError {
    fn from(source: ConversionError) -> Self {
        Self::Conversion { source }
    }
}

pub type AgentResult<T> = Result<T, AgentError>;

/// LLM 给出的可执行参数里禁止出现的 token。任意一个命中即拒绝。
const FORBIDDEN_TOKENS: &[&str] = &[
    "|", "&", "&&", "||", ";", ">", ">>", "<", "<<", "`", "$(", "${",
];

/// 当前支持的核心工具。`selected_tool` 必须落在此集合内。
pub const ALLOWED_TOOLS: &[&str] =
    &["ffmpeg", "magick", "pandoc", "ebook-convert", "soffice", "7z"];

/// 把工具名映射到 `resources/` 下的相对路径。
pub fn tool_relative_path(tool: &str) -> Option<&'static str> {
    match tool {
        "ffmpeg" => Some("ffmpeg/bin/ffmpeg.exe"),
        "magick" => Some("imagemagick/magick.exe"),
        "pandoc" => Some("pandoc/pandoc.exe"),
        "ebook-convert" | "calibre" => {
            // Calibre Portable 的固定布局是 Calibre/Calibre/...，
            // 第一层是 Portable 容器目录，第二层是 Calibre 安装目录。
            Some("Calibre/Calibre/ebook-convert.exe")
        }
        "soffice" | "libreoffice" => {
            // 必须用 soffice.com（控制台版本），soffice.exe 在 Windows 上
            // 会脱离调用方的控制台导致 child.wait() 立刻返回但实际转换还没开始。
            Some("LibreOfficePortable/App/libreoffice/program/soffice.com")
        }
        "7z" => Some("7zip/7z.exe"),
        _ => None,
    }
}

/// 计划阶段：探针 + Prompt + LLM 调用。
pub async fn plan(
    ctx: &ConverterContext,
    request: &AgentRequest,
    settings: &AgentSettings,
) -> AgentResult<AgentPlan> {
    let probe = Prober::new(ctx)
        .probe(request)
        .map_err(|err| AgentError::Probe {
            message: err.to_string(),
        })?;

    let system_prompt = prompt::build_system_prompt(&probe);
    let user_prompt = prompt::build_user_prompt(request, &probe);

    let client = OpenAiClient::new(&settings.base_url, &settings.api_key, &settings.model)
        .with_temperature(settings.temperature);

    let raw = client
        .chat_json(vec![
            ChatMessage::system(system_prompt),
            ChatMessage::user(user_prompt),
        ])
        .await
        .map_err(|err| AgentError::Llm {
            message: err.to_string(),
        })?;

    let plan: AgentPlan = serde_json::from_str(&raw).map_err(|err| AgentError::PlanParse {
        message: err.to_string(),
        raw: raw.clone(),
    })?;

    Ok(plan)
}

/// 执行阶段：白名单校验 → 解析工具路径 → 流式调度。
pub fn execute_plan(
    ctx: &ConverterContext,
    plan: &AgentPlan,
    progress: &dyn ProgressReporter,
) -> AgentResult<ConversionOutput> {
    validate_args(&plan.executable_args)?;
    let tool_rel = tool_relative_path(&plan.selected_tool).ok_or_else(|| {
        AgentError::UnsupportedTool {
            tool: plan.selected_tool.clone(),
        }
    })?;
    let executable = ctx.tool_path(tool_rel)?;

    progress.report(ProgressUpdate::starting(format!(
        "{}: 执行 Agent 生成的命令",
        plan.selected_tool
    )));

    let started = Instant::now();
    let mut output = run_tool_with_progress(
        &executable,
        &plan.executable_args,
        None,
        |_| {},
        |line| {
            progress.report(ProgressUpdate::running(None, Some(line.to_string())));
        },
    )?;
    output.duration_ms = started.elapsed().as_millis();
    output.output_path = resolve_output_path(plan);
    progress.report(ProgressUpdate::finishing("完成"));
    Ok(output)
}

/// 解析输出路径。优先使用 LLM 显式给出的 `outputPath`；否则退化为扫描
/// `executable_args` 的最后一个看起来像「带扩展名的路径」的位置参数。
fn resolve_output_path(plan: &AgentPlan) -> PathBuf {
    let trimmed = plan.output_path.trim();
    if !trimmed.is_empty() {
        return PathBuf::from(trimmed);
    }

    plan.executable_args
        .iter()
        .rev()
        .find(|arg| looks_like_output_path(arg))
        .map(PathBuf::from)
        .unwrap_or_default()
}

fn looks_like_output_path(arg: &str) -> bool {
    if arg.is_empty() || arg.starts_with('-') {
        return false;
    }
    // 含扩展名（最后一段里有 `.`），且不是单独一个点。
    let last_segment = arg
        .rsplit(|c: char| c == '/' || c == '\\')
        .next()
        .unwrap_or(arg);
    let dot = last_segment.rfind('.');
    matches!(dot, Some(i) if i > 0 && i < last_segment.len() - 1)
}

/// 白名单校验。任何一个参数命中 [`FORBIDDEN_TOKENS`] 都会被拒。
pub fn validate_args(args: &[String]) -> AgentResult<()> {
    for arg in args {
        for token in FORBIDDEN_TOKENS {
            if arg.contains(token) {
                return Err(AgentError::UnsafeArg {
                    token: (*token).to_string(),
                });
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn validate(args: &[&str]) -> AgentResult<()> {
        let owned: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        validate_args(&owned)
    }

    #[test]
    fn rejects_pipe_token() {
        let err = validate(&["-i", "input.mp4", "|", "rm", "-rf"]).unwrap_err();
        assert!(matches!(err, AgentError::UnsafeArg { .. }));
    }

    #[test]
    fn rejects_command_substitution() {
        let err = validate(&["-i", "$(whoami).mp4"]).unwrap_err();
        assert!(matches!(err, AgentError::UnsafeArg { .. }));
    }

    #[test]
    fn accepts_normal_ffmpeg_args() {
        validate(&[
            "-y", "-i", "in.mp4", "-c:v", "h264_nvenc", "-b:v", "2000k", "out.mp4",
        ])
        .expect("normal ffmpeg args should pass");
    }

    #[test]
    fn unknown_tool_is_rejected() {
        assert!(tool_relative_path("rm").is_none());
        assert!(tool_relative_path("ffmpeg").is_some());
    }

    #[test]
    fn plan_accepts_null_string_fields() {
        let raw = r#"{
            "selectedTool": "ffmpeg",
            "executableArgs": ["-y", "-i", "in.mp4", "out.mp4"],
            "hardwareAcceleration": { "enabled": false, "type": null },
            "riskAssessment": { "level": null, "reason": null },
            "explanation": null
        }"#;
        let plan: AgentPlan = serde_json::from_str(raw).expect("null fields should deserialize");
        assert_eq!(plan.selected_tool, "ffmpeg");
        assert_eq!(plan.explanation, "");
        assert_eq!(plan.risk_assessment.level, "low");
        assert_eq!(plan.risk_assessment.reason, "");
        assert_eq!(plan.hardware_acceleration.kind, "");
    }

    #[test]
    fn plan_accepts_snake_case_keys() {
        let raw = r#"{
            "selected_tool": "ffmpeg",
            "executable_args": ["-y", "-i", "in.mp4", "out.mp4"],
            "hardware_acceleration": { "enabled": true, "type": "NVENC" },
            "risk_assessment": { "level": "low", "reason": "" },
            "explanation": "ok"
        }"#;
        let plan: AgentPlan = serde_json::from_str(raw)
            .expect("snake_case keys should be accepted via serde alias");
        assert_eq!(plan.selected_tool, "ffmpeg");
        assert_eq!(plan.executable_args.len(), 4);
        assert!(plan.hardware_acceleration.enabled);
    }

    fn make_plan(args: &[&str], output_path: &str) -> AgentPlan {
        AgentPlan {
            selected_tool: "ffmpeg".to_string(),
            executable_args: args.iter().map(|s| s.to_string()).collect(),
            hardware_acceleration: HardwareAccelerationDecision::default(),
            risk_assessment: RiskAssessment::default(),
            explanation: String::new(),
            output_path: output_path.to_string(),
        }
    }

    #[test]
    fn resolve_output_uses_explicit_field() {
        let plan = make_plan(&["-y", "-i", "in.mp4", "out.mp4"], "C:/tmp/explicit.mp4");
        assert_eq!(resolve_output_path(&plan), PathBuf::from("C:/tmp/explicit.mp4"));
    }

    #[test]
    fn resolve_output_falls_back_to_last_arg() {
        let plan = make_plan(&["-y", "-i", "in.mp4", "out.mp4"], "");
        assert_eq!(resolve_output_path(&plan), PathBuf::from("out.mp4"));
    }

    #[test]
    fn resolve_output_skips_flags_and_bare_numbers() {
        let plan = make_plan(
            &["-y", "-i", "in.mp4", "-b:v", "2000k", "out.mkv"],
            "",
        );
        assert_eq!(resolve_output_path(&plan), PathBuf::from("out.mkv"));
    }

    #[test]
    fn resolve_output_returns_empty_when_nothing_matches() {
        let plan = make_plan(&["-version"], "");
        assert_eq!(resolve_output_path(&plan), PathBuf::new());
    }

    #[test]
    fn plan_accepts_missing_optional_fields() {
        let raw = r#"{
            "selectedTool": "magick",
            "executableArgs": ["convert", "a.png", "a.webp"]
        }"#;
        let plan: AgentPlan = serde_json::from_str(raw).expect("missing fields should default");
        assert_eq!(plan.risk_assessment.level, "low");
        assert!(plan.explanation.is_empty());
    }
}
