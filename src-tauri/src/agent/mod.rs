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

/// 喂给 LLM 之前对 stderr/stdout 的截断上限。Calibre / soffice / ffmpeg 偶尔
/// 会把异常吐成几十 KB 的 traceback，全部塞进 prompt 既浪费 token 又会撑爆窗口。
/// 留尾部是因为错误信息几乎都在最后几屏。
pub const STDERR_TAIL_LIMIT: usize = 4 * 1024;
pub const STDOUT_TAIL_LIMIT: usize = 1 * 1024;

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

/// 上一轮执行失败的结构化现场。前端在调用 `agent_repair` 时把它带回来，
/// LLM 会基于它判断「能不能在白名单内改一改参数 / 换一个工具」。
///
/// 字段全部由前端拼装：
/// - `tool` / `args` / `attempted_output_path` 取自失败的 `AgentPlan`；
/// - `exit_code` / `stdout_tail` / `stderr_tail` 取自 `AgentError::Conversion` 包的 `ProcessFailed`；
/// - `error_kind` 是 `AgentError` 的 tag（`conversion` / `unsafeArg` / ...）或 `ConversionError` 的 tag。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecutionFailure {
    pub tool: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub exit_code: Option<i32>,
    #[serde(default)]
    pub stdout_tail: String,
    #[serde(default)]
    pub stderr_tail: String,
    #[serde(default)]
    pub attempted_output_path: String,
    #[serde(default)]
    pub error_kind: String,
}

/// LLM 对失败现场的修复响应。
///
/// - `explanation` 必填：给用户看的中文说明（哪里出了问题、建议方向）。
/// - `repaired_plan` 可选：能给出安全修复就给一个完整 plan；
///   给不出就只回 explanation，**不要硬塞**——避免连续踩同一个坑。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepairResponse {
    #[serde(default, deserialize_with = "null_as_default")]
    pub explanation: String,
    #[serde(default, alias = "repaired_plan", alias = "plan")]
    pub repaired_plan: Option<AgentPlan>,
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
///
/// 插件工具由运行时根据 PluginManager 动态追加。
const CORE_TOOLS: &[&str] = &["ffmpeg", "magick", "7z"];
const PLUGIN_TOOLS: &[&str] = &["pandoc", "ebook-convert", "soffice"];

/// 构建当前可用的工具白名单：核心工具 + 已安装的插件工具。
pub fn build_allowed_tools(available_plugins: &[&str]) -> Vec<String> {
    let mut tools: Vec<String> = CORE_TOOLS.iter().map(|s| s.to_string()).collect();
    for p in PLUGIN_TOOLS {
        if available_plugins.contains(p) {
            tools.push(p.to_string());
        }
    }
    tools
}

/// 把工具名映射到 `resources/` 下的相对路径。
/// 注意：插件工具的路径需要由 ConverterContext.tool_path_or_plugin() 解析，
/// 核心工具仍走旧路径。
pub fn tool_relative_path(tool: &str) -> Option<&'static str> {
    match tool {
        "ffmpeg" => Some("ffmpeg/bin/ffmpeg.exe"),
        "magick" => Some("ImageMagick/magick.exe"),
        "pandoc" => Some("pandoc/pandoc.exe"),
        "ebook-convert" | "calibre" => Some("Calibre/Calibre/ebook-convert.exe"),
        "soffice" | "libreoffice" => Some("LibreOfficePortable/App/libreoffice/program/soffice.com"),
        "7z" => Some("7zip/7z.exe"),
        _ => None,
    }
}

/// 判断一个工具是否为插件（需要通过 tool_path_or_plugin 查找）。
pub fn is_plugin_tool(tool: &str) -> bool {
    PLUGIN_TOOLS.contains(&tool)
}

/// 计划阶段：探针 + Prompt + LLM 调用。无历史轮次。
pub async fn plan(
    ctx: &ConverterContext,
    request: &AgentRequest,
    settings: &AgentSettings,
    allowed_tools: &[String],
) -> AgentResult<AgentPlan> {
    plan_with_history(ctx, request, settings, &[], allowed_tools).await
}

/// 计划阶段（多轮版）：与 [`plan`] 相同，额外把 `history` 中的轮次插在 system 与本轮 user 之间。
/// 前端在同一会话里发起 follow-up 需求时用这条。
pub async fn plan_with_history(
    ctx: &ConverterContext,
    request: &AgentRequest,
    settings: &AgentSettings,
    history: &[ChatMessage],
    allowed_tools: &[String],
) -> AgentResult<AgentPlan> {
    let probe = Prober::new(ctx)
        .probe(request)
        .map_err(|err| AgentError::Probe {
            message: err.to_string(),
        })?;

    let system_prompt = prompt::build_system_prompt(&probe, allowed_tools);
    let user_prompt = prompt::build_user_prompt(request, &probe, allowed_tools);

    let client = OpenAiClient::new(&settings.base_url, &settings.api_key, &settings.model)
        .with_temperature(settings.temperature);

    let mut messages = Vec::with_capacity(history.len() + 2);
    messages.push(ChatMessage::system(system_prompt));
    messages.extend(history.iter().cloned());
    messages.push(ChatMessage::user(user_prompt));

    let raw = client
        .chat_json(messages)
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

/// 修复阶段：拿着失败现场再问 LLM 一次，要求它要么解释为什么修不了、要么给出新的 plan。
///
/// 关键约束：
/// - 只发一次 LLM 请求（不分两段），让 LLM 在同一个 JSON 里同时返回 explanation + 可选 repairedPlan；
/// - 若 LLM 给了 plan，这里就**预先**跑一次 [`validate_args`] / 工具白名单校验，
///   把明显越权的 plan 直接挡掉；调用方再用 `execute_plan` 跑时会再过一次同样的校验，
///   形成纵深防御（defense in depth）。
pub async fn repair(
    ctx: &ConverterContext,
    request: &AgentRequest,
    failure: &ExecutionFailure,
    settings: &AgentSettings,
    history: &[ChatMessage],
    allowed_tools: &[String],
) -> AgentResult<RepairResponse> {
    let probe = Prober::new(ctx)
        .probe(request)
        .map_err(|err| AgentError::Probe {
            message: err.to_string(),
        })?;

    let system_prompt = prompt::build_repair_system_prompt(&probe, allowed_tools);
    let user_prompt = prompt::build_repair_user_prompt(request, failure, &probe, allowed_tools);

    let client = OpenAiClient::new(&settings.base_url, &settings.api_key, &settings.model)
        .with_temperature(settings.temperature);

    let mut messages = Vec::with_capacity(history.len() + 2);
    messages.push(ChatMessage::system(system_prompt));
    messages.extend(history.iter().cloned());
    messages.push(ChatMessage::user(user_prompt));

    let raw = client
        .chat_json(messages)
        .await
        .map_err(|err| AgentError::Llm {
            message: err.to_string(),
        })?;

    let response: RepairResponse =
        serde_json::from_str(&raw).map_err(|err| AgentError::PlanParse {
            message: err.to_string(),
            raw: raw.clone(),
        })?;

    if let Some(plan) = &response.repaired_plan {
        validate_args(&plan.executable_args)?;
        if tool_relative_path(&plan.selected_tool).is_none() {
            return Err(AgentError::UnsupportedTool {
                tool: plan.selected_tool.clone(),
            });
        }
        // also check it's in the current allowed list
        if !allowed_tools.iter().any(|t| t == &plan.selected_tool) {
            return Err(AgentError::UnsupportedTool {
                tool: plan.selected_tool.clone(),
            });
        }
    }

    Ok(response)
}

/// 取一段文本的尾部 N 字节。LLM 上下文里只关心错误尾巴，前面动辄几屏的初始化噪音可以丢。
/// 不在 char boundary 上截会让 `String::from_utf8` 报错，所以向后找到合法边界再截。
pub fn tail_text(text: &str, limit: usize) -> String {
    if text.len() <= limit {
        return text.to_string();
    }
    let mut start = text.len().saturating_sub(limit);
    while start < text.len() && !text.is_char_boundary(start) {
        start += 1;
    }
    let mut out = String::with_capacity(limit + 32);
    out.push_str("…[已截断前面的内容]\n");
    out.push_str(&text[start..]);
    out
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
    // 使用 tool_path_or_plugin：核心工具走 resources/，插件走 plugins_root
    let executable = ctx.tool_path_or_plugin(tool_rel)?;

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

/// 解析输出路径。
///
/// LLM 给的 `outputPath` 经常和工具真实落盘的位置对不上 —— 最典型的就是 soffice：
/// 它**永远**把输出写到 `<--outdir>/<input_basename>.<--convert-to>`，跟 LLM
/// 自己猜的输出名无关。直接信任 `outputPath` 会让前端"打开所在文件夹"报
/// path doesn't exist。
///
/// 策略：按优先级收集候选 →  先返回**确实存在的**那个 → 都不存在时回退到
/// LLM 偏好的第一候选（保留旧行为）。
fn resolve_output_path(plan: &AgentPlan) -> PathBuf {
    let mut candidates: Vec<PathBuf> = Vec::new();

    let trimmed = plan.output_path.trim();
    if !trimmed.is_empty() {
        candidates.push(PathBuf::from(trimmed));
    }

    if is_soffice_tool(&plan.selected_tool) {
        if let Some(derived) = derive_soffice_output(&plan.executable_args) {
            candidates.push(derived);
        }
    }

    if let Some(scanned) = plan
        .executable_args
        .iter()
        .rev()
        .find(|arg| looks_like_output_path(arg))
    {
        candidates.push(PathBuf::from(scanned));
    }

    for candidate in &candidates {
        if candidate.exists() {
            return candidate.clone();
        }
    }
    candidates.into_iter().next().unwrap_or_default()
}

fn is_soffice_tool(tool: &str) -> bool {
    let lower = tool.to_ascii_lowercase();
    lower == "soffice" || lower == "libreoffice"
}

/// soffice 的输出落盘规则是 `<--outdir>/<input_stem>.<target_ext>`，
/// 其中 `target_ext` 是 `--convert-to` 的第一段（`pdf:writer_pdf_Export` → `pdf`）。
fn derive_soffice_output(args: &[String]) -> Option<PathBuf> {
    let outdir = extract_flag_value(args, "--outdir")?;
    let convert_to = extract_flag_value(args, "--convert-to")?;
    let target_ext = convert_to.split(':').next()?.trim();
    if target_ext.is_empty() {
        return None;
    }
    let input = args
        .iter()
        .rev()
        .find(|arg| looks_like_output_path(arg))?;
    let stem = PathBuf::from(input).file_stem()?.to_string_lossy().to_string();
    let mut out = PathBuf::from(outdir);
    out.push(format!("{stem}.{target_ext}"));
    Some(out)
}

/// 取出 `--flag VALUE` 或 `--flag=VALUE` 形式的值。
fn extract_flag_value(args: &[String], flag: &str) -> Option<String> {
    let prefix = format!("{flag}=");
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if arg == flag {
            return iter.next().cloned();
        }
        if let Some(stripped) = arg.strip_prefix(&prefix) {
            return Some(stripped.to_string());
        }
    }
    None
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

    fn make_soffice_plan(args: &[&str], output_path: &str) -> AgentPlan {
        AgentPlan {
            selected_tool: "soffice".to_string(),
            executable_args: args.iter().map(|s| s.to_string()).collect(),
            hardware_acceleration: HardwareAccelerationDecision::default(),
            risk_assessment: RiskAssessment::default(),
            explanation: String::new(),
            output_path: output_path.to_string(),
        }
    }

    #[test]
    fn derive_soffice_output_handles_space_form() {
        let args: Vec<String> = vec![
            "--headless".into(),
            "--convert-to".into(),
            "pdf".into(),
            "--outdir".into(),
            "C:/out".into(),
            "C:/in/foo.docx".into(),
        ];
        let derived = derive_soffice_output(&args).unwrap();
        assert_eq!(derived, PathBuf::from("C:/out").join("foo.pdf"));
    }

    #[test]
    fn derive_soffice_output_handles_equals_form() {
        let args: Vec<String> = vec![
            "--headless".into(),
            "--convert-to=pdf".into(),
            "--outdir=C:/out".into(),
            "C:/in/foo.docx".into(),
        ];
        let derived = derive_soffice_output(&args).unwrap();
        assert_eq!(derived, PathBuf::from("C:/out").join("foo.pdf"));
    }

    #[test]
    fn derive_soffice_output_strips_convert_to_filter() {
        let args: Vec<String> = vec![
            "--headless".into(),
            "--convert-to".into(),
            "pdf:writer_pdf_Export".into(),
            "--outdir".into(),
            "C:/out".into(),
            "C:/in/foo.docx".into(),
        ];
        let derived = derive_soffice_output(&args).unwrap();
        assert_eq!(derived, PathBuf::from("C:/out").join("foo.pdf"));
    }

    #[test]
    fn derive_soffice_output_returns_none_when_outdir_missing() {
        let args: Vec<String> = vec![
            "--headless".into(),
            "--convert-to".into(),
            "pdf".into(),
            "C:/in/foo.docx".into(),
        ];
        assert!(derive_soffice_output(&args).is_none());
    }

    #[test]
    fn resolve_output_prefers_existing_file_over_llm_guess() {
        // LLM 给的路径不存在，soffice 推导出来的也不存在，最终回退到 LLM 偏好。
        let plan = make_soffice_plan(
            &[
                "--headless",
                "--convert-to",
                "pdf",
                "--outdir",
                "C:/this/path/never/exists/out",
                "C:/this/path/never/exists/in/foo.docx",
            ],
            "C:/llm/guessed/output.pdf",
        );
        assert_eq!(
            resolve_output_path(&plan),
            PathBuf::from("C:/llm/guessed/output.pdf"),
        );
    }

    #[test]
    fn resolve_output_uses_real_soffice_path_when_it_exists() {
        // 用一个**确实存在的**真实文件（当前 Cargo.toml）做 outdir+input 的合成，
        // 来证明 candidate 中存在的那个会被优先选中。
        let tmp = std::env::temp_dir();
        let stem = "zuzu_test_soffice_output";
        let real_path = tmp.join(format!("{stem}.pdf"));
        std::fs::write(&real_path, b"dummy").expect("create real file");

        let outdir_str = tmp.to_string_lossy().to_string();
        let input_str = tmp.join(format!("{stem}.docx")).to_string_lossy().to_string();

        let plan = make_soffice_plan(
            &[
                "--headless",
                "--convert-to",
                "pdf",
                "--outdir",
                &outdir_str,
                &input_str,
            ],
            "C:/llm/guessed/wrong.pdf",
        );
        assert_eq!(resolve_output_path(&plan), real_path);

        let _ = std::fs::remove_file(&real_path);
    }

    #[test]
    fn extract_flag_value_handles_both_forms() {
        let args: Vec<String> = vec!["--outdir".into(), "C:/a".into(), "--convert-to=pdf".into()];
        assert_eq!(extract_flag_value(&args, "--outdir"), Some("C:/a".into()));
        assert_eq!(extract_flag_value(&args, "--convert-to"), Some("pdf".into()));
        assert_eq!(extract_flag_value(&args, "--missing"), None);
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

    #[test]
    fn tail_text_keeps_short_unchanged() {
        let s = "short";
        assert_eq!(tail_text(s, 100), "short");
    }

    #[test]
    fn tail_text_returns_suffix_when_too_long() {
        let s = "a".repeat(8_000);
        let out = tail_text(&s, 1_000);
        assert!(out.contains("已截断"));
        assert!(out.ends_with(&"a".repeat(1_000)));
    }

    #[test]
    fn tail_text_respects_char_boundary() {
        // 「中」是 3 字节。如果 limit 落在中间字节，要向后调整到合法边界，不能 panic。
        let s = "前缀".to_string() + &"中".repeat(2_000);
        let _out = tail_text(&s, 1_001);
    }

    #[test]
    fn execution_failure_round_trips() {
        let f = ExecutionFailure {
            tool: "soffice".to_string(),
            args: vec!["--headless".to_string()],
            exit_code: Some(81),
            stdout_tail: "out".to_string(),
            stderr_tail: "err".to_string(),
            attempted_output_path: "C:/out/a.docx".to_string(),
            error_kind: "processFailed".to_string(),
        };
        let json = serde_json::to_string(&f).unwrap();
        // 字段应以 camelCase 落盘。
        assert!(json.contains("stderrTail"));
        assert!(json.contains("attemptedOutputPath"));
        assert!(json.contains("errorKind"));
        let back: ExecutionFailure = serde_json::from_str(&json).unwrap();
        assert_eq!(back.tool, "soffice");
        assert_eq!(back.exit_code, Some(81));
    }

    #[test]
    fn repair_response_accepts_missing_plan() {
        let raw = r#"{"explanation": "无法修复，建议改用 ebook-convert。"}"#;
        let parsed: RepairResponse = serde_json::from_str(raw).unwrap();
        assert!(!parsed.explanation.is_empty());
        assert!(parsed.repaired_plan.is_none());
    }

    #[test]
    fn repair_response_accepts_snake_case_plan_alias() {
        let raw = r#"{
            "explanation": "改一下",
            "repaired_plan": {
                "selectedTool": "ffmpeg",
                "executableArgs": ["-y", "-i", "in.mp4", "out.mp4"]
            }
        }"#;
        let parsed: RepairResponse = serde_json::from_str(raw).unwrap();
        assert!(parsed.repaired_plan.is_some());
        assert_eq!(parsed.repaired_plan.unwrap().selected_tool, "ffmpeg");
    }
}
