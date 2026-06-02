//! ZuzuBunny AI Agent 模块（重构版）。
//!
//! 架构：
//! - `types.rs`     —— 新数据结构（Session/Message/AgentAction…）
//! - `session.rs`   —— Session CRUD + 持久化
//! - `runtime.rs`   —— Agent 主循环
//! - `context.rs`   —— 上下文组装
//! - `memory.rs`    —— 消息历史裁剪
//! - `parser.rs`    —— LLM JSON 解析
//! - `prompt.rs`    —— Prompt 模板
//! - `client.rs`    —— OpenAI 客户端（非流式 + 流式 + Vision）
//! - `tools/`       —— 工具集（file / shell / image / converter）
//!
//! 向后兼容：保留旧的 AgentPlan/AgentRequest/AgentSettings 等类型，
//! 原有的 agent_plan / agent_execute / agent_repair 命令继续可用。

pub mod client;
pub mod context;
pub mod memory;
pub mod parser;
pub mod prompt;
pub mod prober;
pub mod runner;
pub mod runtime;
pub mod session;
pub mod tools;
pub mod types;

use std::path::PathBuf;
use std::sync::Arc;

use serde::{Deserialize, Deserializer, Serialize};
use tauri::{ipc::Channel, State};

use crate::converter::{ConversionOutput, ConverterContext, FnReporter, ProgressUpdate};
use crate::manager::{PluginManager};

// ── 新类型重导出 ─────────────────────────────────────────────────────

pub use types::{
    AgentAction, AgentChatRequest, AgentChatResult, AgentError, AgentSession,
    AgentSessionSummary, AgentSettings, AgentStreamEvent, AttachedFile, FileType,
    Message, MessageRole, ToolCall, ToolContext, ToolResult,
};

// ── 旧类型保留（向后兼容） ───────────────────────────────────────────

/// 让 `null` 当作 `T::default()` 反序列化。
fn null_as_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    let opt = Option::<T>::deserialize(deserializer)?;
    Ok(opt.unwrap_or_default())
}

/// 前端发起 `agent_plan` 调用时的入参（旧接口）。
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentRequest {
    pub goal: String,
    #[serde(default)]
    pub attachments: Vec<PathBuf>,
    #[serde(default)]
    pub target_format: Option<String>,
    #[serde(default)]
    pub output_dir: Option<PathBuf>,
}

/// LLM 必须返回的结构化决策（旧接口）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentPlan {
    #[serde(alias = "selected_tool", alias = "tool")]
    pub selected_tool: String,
    #[serde(
        default,
        deserialize_with = "null_as_default",
        alias = "executable_args",
        alias = "args"
    )]
    pub executable_args: Vec<String>,
    #[serde(
        default,
        deserialize_with = "null_as_default",
        alias = "hardware_acceleration"
    )]
    pub hardware_acceleration: HardwareAccelerationDecision,
    #[serde(
        default,
        deserialize_with = "null_as_default",
        alias = "risk_assessment"
    )]
    pub risk_assessment: RiskAssessment,
    #[serde(default, deserialize_with = "null_as_default")]
    pub explanation: String,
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

/// 执行失败的现场信息（旧接口）。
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

/// LLM 对失败现场的修复响应（旧接口）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepairResponse {
    #[serde(default, deserialize_with = "null_as_default")]
    pub explanation: String,
    #[serde(default, alias = "repaired_plan", alias = "plan")]
    pub repaired_plan: Option<AgentPlan>,
}

/// 白名单及工具路由（沿用旧逻辑）。
const FORBIDDEN_TOKENS: &[&str] = &[
    "|", "&", "&&", "||", ";", ">", ">>", "<", "<<", "`", "$(", "${",
];

const CORE_TOOLS: &[&str] = &["ffmpeg", "magick", "7z"];
const PLUGIN_TOOLS: &[&str] = &["pandoc", "ebook-convert", "soffice"];

pub fn build_allowed_tools(available_plugins: &[&str]) -> Vec<String> {
    let mut tools: Vec<String> = CORE_TOOLS.iter().map(|s| s.to_string()).collect();
    for p in PLUGIN_TOOLS {
        if available_plugins.contains(p) {
            tools.push(p.to_string());
        }
    }
    tools
}

pub fn is_plugin_tool(tool: &str) -> bool {
    PLUGIN_TOOLS.contains(&tool)
}

pub fn validate_args(args: &[String]) -> Result<(), AgentError> {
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

// ── 辅助函数 ─────────────────────────────────────────────────────────

/// 取文本尾部 N 字节。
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

// ═══════════════════════════════════════════════════════════════════
// 新的 Tauri Commands（推荐使用）
// ═══════════════════════════════════════════════════════════════════

/// 创建新的 Agent Session（Tauri 命令包装）。
pub fn agent_create_session() -> Result<AgentSession, AgentError> {
    session::create_session()
}

/// 获取 Session 详情（Tauri 命令包装）。
pub fn agent_get_session(session_id: String) -> Result<AgentSession, AgentError> {
    session::load_session(&session_id)
}

/// 列出所有 Session（Tauri 命令包装）。
pub fn agent_list_sessions() -> Result<Vec<AgentSessionSummary>, AgentError> {
    session::list_sessions()
}

/// 删除 Session（Tauri 命令包装）。
pub fn agent_delete_session(session_id: String) -> Result<(), AgentError> {
    session::delete_session(&session_id)
}

/// 统一的 Agent 聊天入口（流式，Tauri 命令包装）。
pub async fn agent_chat(
    app: tauri::AppHandle,
    session_id: String,
    message: String,
    attachments: Vec<PathBuf>,
    target_format: Option<String>,
    settings: AgentSettings,
    on_event: Channel<AgentStreamEvent>,
    plugin_manager: State<'_, Arc<PluginManager>>,
) -> Result<AgentChatResult, AgentError> {
    // 加载 session（不自动创建）
    let mut session = session::load_session(&session_id)?;

    // 存储用户指定的目标格式
    session.target_format = target_format.clone();

    // 注册附件（不复制文件）
    if !attachments.is_empty() {
        session::attach_files(&mut session, &attachments)?;
        // 以第一个附件的父目录作为 workspace
        if let Some(first) = attachments.first() {
            if let Some(parent) = first.parent() {
                session.workspace_path = parent.to_path_buf();
            }
        }
    }

    // 确保 zuzu_out/ 输出目录存在
    let out_dir = session.workspace_path.join("zuzu_out");
    std::fs::create_dir_all(&out_dir).ok();

    // 构建 ConverterContext（用于 converter 工具和 Prober）
    let converter_ctx = ConverterContext::from_app(&app)
        .map_err(|e| AgentError::Execution { message: e.to_string() })?
        .with_plugins(plugin_manager.plugins_root().to_path_buf());

    // ── 运行 Prober：探测媒体文件元数据 + 硬件加速能力 ──
    // 构造临时 AgentRequest 供 Prober 使用
    let probe_request = AgentRequest {
        goal: message.clone(),
        attachments: attachments.clone(),
        target_format: target_format.clone(),
        output_dir: Some(out_dir.clone()),
    };
    match prober::Prober::new(&converter_ctx).probe(&probe_request) {
        Ok(report) => {
            if !report.inputs.is_empty() {
                // 提取有意义的媒体元信息
                let media_inputs: Vec<&prober::InputProbe> = report
                    .inputs
                    .iter()
                    .filter(|inp| inp.media.is_some())
                    .collect();
                if !media_inputs.is_empty() {
                    if let Ok(json) = serde_json::to_string_pretty(&media_inputs) {
                        session.probe_results = Some(json);
                    }
                }
                // 硬件加速能力（精简格式，直接给出可用编码器名）
                let hw_encoders: Vec<_> = report
                    .hardware
                    .encoders
                    .iter()
                    .filter(|e| e.hardware)
                    .collect();
                if !hw_encoders.is_empty() {
                    // 按 GPU 厂商分组
                    let mut by_vendor: std::collections::BTreeMap<&str, Vec<String>> =
                        std::collections::BTreeMap::new();
                    for enc in &hw_encoders {
                        by_vendor
                            .entry(&enc.vendor)
                            .or_default()
                            .push(format!("{} ({})", enc.name, enc.codec.to_uppercase()));
                    }
                    let mut hw_lines = vec!["【硬件加速能力】".to_string()];
                    for (vendor, encs) in &by_vendor {
                        hw_lines.push(format!("  {vendor}: {}", encs.join(", ")));
                    }
                    hw_lines.push(format!(
                        "  CPU 线程: {}",
                        report.hardware.cpu_threads
                    ));
                    let hw_info = hw_lines.join("\n");

                    let existing = session.probe_results.take();
                    session.probe_results = Some(match existing {
                        Some(prev) => format!("{prev}\n\n{hw_info}"),
                        None => hw_info,
                    });
                }
            }
        }
        Err(e) => {
            // Prober 失败不阻断流程，仅输出到 stderr
            eprintln!("[ZuzuBunny Agent] Prober 探测失败：{e}");
        }
    }

    // 构建完整工具注册表
    let mut registry = tools::ToolRegistry::new();
    for converter_tool in tools::converter::create_converter_tools(&converter_ctx) {
        registry.add(converter_tool);
    }

    // 创建 runtime 并运行
    let runtime = runtime::AgentRuntime::new(registry);

    let on_event_fn = move |event: AgentStreamEvent| {
        let _ = on_event.send(event);
    };

    runtime.run(&mut session, &message, &settings, &on_event_fn).await
}

// ═══════════════════════════════════════════════════════════════════
// 旧的 Tauri Commands（向后兼容）
// ═══════════════════════════════════════════════════════════════════

/// 旧接口：agent_plan（计划阶段）—— 公共函数版本。
pub async fn agent_plan_fn(
    app: tauri::AppHandle,
    args: AgentPlanArgs,
    plugin_manager: State<'_, Arc<PluginManager>>,
) -> Result<AgentPlan, AgentError> {
    use client::OpenAiClient;

    let ctx = ConverterContext::from_app(&app)
        .map_err(|e| AgentError::Execution { message: e.to_string() })?
        .with_plugins(plugin_manager.plugins_root().to_path_buf());

    let available_plugins: Vec<String> = plugin_manager
        .all_statuses()
        .into_iter()
        .filter(|p| p.is_installed())
        .map(|p| p.tool)
        .collect();
    let plugin_refs: Vec<&str> = available_plugins.iter().map(String::as_str).collect();
    let allowed_tools = build_allowed_tools(&plugin_refs);

    // 保留原有 plan_with_history 逻辑
    use prober::Prober;
    let probe = Prober::new(&ctx)
        .probe(&args.request)
        .map_err(|err| AgentError::Execution {
            message: err.to_string(),
        })?;

    let system_prompt = build_repair_system_prompt_fallback(&probe, &allowed_tools);
    let user_prompt = build_legacy_user_prompt(&args.request, &probe);

    let client = OpenAiClient::new(&args.settings.base_url, &args.settings.api_key, &args.settings.model)
        .with_temperature(args.settings.temperature);

    let mut messages = Vec::with_capacity(args.history.len() + 2);
    messages.push(client::ChatMessage::system(system_prompt));
    messages.extend(args.history.iter().cloned());
    messages.push(client::ChatMessage::user(user_prompt));

    let raw = client.chat_json(messages).await.map_err(|err| AgentError::Llm {
        message: err.to_string(),
    })?;

    let plan: AgentPlan = serde_json::from_str(&raw).map_err(|err| AgentError::Parse {
        message: err.to_string(),
        raw: Some(raw.clone()),
    })?;

    Ok(plan)
}

/// 旧接口：agent_execute（执行阶段）—— 公共函数版本。
pub fn agent_execute_fn(
    app: tauri::AppHandle,
    args: AgentExecuteArgs,
    on_progress: Channel<ProgressUpdate>,
    plugin_manager: State<'_, Arc<PluginManager>>,
) -> Result<ConversionOutput, AgentError> {
    let ctx = ConverterContext::from_app(&app)
        .map_err(|e| AgentError::Execution { message: e.to_string() })?
        .with_plugins(plugin_manager.plugins_root().to_path_buf());

    let reporter = FnReporter(move |update: ProgressUpdate| {
        let _ = on_progress.send(update);
    });

    validate_args(&args.plan.executable_args)?;
    runner::RunnerRegistry::default()
        .dispatch(&ctx, &args.plan, &reporter)
}

/// 旧接口：agent_repair（修复阶段）—— 公共函数版本。
pub async fn agent_repair_fn(
    app: tauri::AppHandle,
    args: AgentRepairArgs,
    plugin_manager: State<'_, Arc<PluginManager>>,
) -> Result<RepairResponse, AgentError> {
    use client::OpenAiClient;

    let ctx = ConverterContext::from_app(&app)
        .map_err(|e| AgentError::Execution { message: e.to_string() })?
        .with_plugins(plugin_manager.plugins_root().to_path_buf());

    let available_plugins: Vec<String> = plugin_manager
        .all_statuses()
        .into_iter()
        .filter(|p| p.is_installed())
        .map(|p| p.tool)
        .collect();
    let plugin_refs: Vec<&str> = available_plugins.iter().map(String::as_str).collect();
    let allowed_tools = build_allowed_tools(&plugin_refs);

    use prober::Prober;
    let probe = Prober::new(&ctx)
        .probe(&args.request)
        .map_err(|err| AgentError::Execution {
            message: err.to_string(),
        })?;

    let system_prompt = build_repair_system_prompt_fallback(&probe, &allowed_tools);
    let user_prompt = build_legacy_repair_user_prompt(&args.request, &args.failure, &probe);

    let client = OpenAiClient::new(&args.settings.base_url, &args.settings.api_key, &args.settings.model)
        .with_temperature(args.settings.temperature);

    let mut messages = Vec::with_capacity(args.history.len() + 2);
    messages.push(client::ChatMessage::system(system_prompt));
    messages.extend(args.history.iter().cloned());
    messages.push(client::ChatMessage::user(user_prompt));

    let raw = client.chat_json(messages).await.map_err(|err| AgentError::Llm {
        message: err.to_string(),
    })?;

    let response: RepairResponse = serde_json::from_str(&raw).map_err(|err| AgentError::Parse {
        message: err.to_string(),
        raw: Some(raw.clone()),
    })?;

    if let Some(plan) = &response.repaired_plan {
        validate_args(&plan.executable_args)?;
        if !runner::RunnerRegistry::default().supports_tool(&plan.selected_tool) {
            return Err(AgentError::UnsupportedTool {
                tool: plan.selected_tool.clone(),
            });
        }
        if !allowed_tools.iter().any(|t| t == &plan.selected_tool) {
            return Err(AgentError::UnsupportedTool {
                tool: plan.selected_tool.clone(),
            });
        }
    }

    Ok(response)
}

// ── 旧接口的辅助结构和函数 ───────────────────────────────────────────

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentPlanArgs {
    request: AgentRequest,
    settings: AgentSettings,
    #[serde(default)]
    history: Vec<client::ChatMessage>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentExecuteArgs {
    plan: AgentPlan,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentRepairArgs {
    request: AgentRequest,
    failure: ExecutionFailure,
    settings: AgentSettings,
    #[serde(default)]
    history: Vec<client::ChatMessage>,
}

/// Fallback: 使用原有的 prompt 模板格式（兼容旧 agent_plan 路径）。
fn build_legacy_user_prompt(request: &AgentRequest, probe: &prober::ProbeReport) -> String {
    let attachments_json =
        serde_json::to_string_pretty(&probe.inputs).unwrap_or_else(|_| "[]".to_string());
    let target = request
        .target_format
        .clone()
        .unwrap_or_else(|| "（用户未指定，自行判断）".to_string());
    let output_dir = request
        .output_dir
        .as_ref()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "（与输入同目录）".to_string());

    format!(
        "用户的需求：\n{goal}\n\n目标格式：{target}\n输出目录：{output_dir}\n\n输入文件元数据：\n{attachments}\n\n请直接给出 JSON。",
        goal = request.goal.trim(),
        target = target,
        output_dir = output_dir,
        attachments = attachments_json,
    )
}

fn build_legacy_repair_user_prompt(
    request: &AgentRequest,
    failure: &ExecutionFailure,
    probe: &prober::ProbeReport,
) -> String {
    let attachments_json =
        serde_json::to_string_pretty(&probe.inputs).unwrap_or_else(|_| "[]".to_string());
    let target = request
        .target_format
        .clone()
        .unwrap_or_else(|| "（用户未指定）".to_string());
    let failure_json =
        serde_json::to_string_pretty(failure).unwrap_or_else(|_| "{}".to_string());

    format!(
        "用户原始需求：\n{goal}\n\n目标格式：{target}\n\n输入文件元数据：\n{attachments}\n\n上一次执行失败的现场：\n{failure}\n\n请按 system 中规定的 schema 输出 JSON。",
        goal = request.goal.trim(),
        target = target,
        attachments = attachments_json,
        failure = failure_json,
    )
}

// ── prompt 模块的旧接口扩展 ──────────────────────────────────────────

/// 为旧 agent_plan 路径提供 system prompt。
/// 这是 prompt.rs 中 build_repair_system_prompt 的别名，
/// 用于向后兼容。
fn build_repair_system_prompt_fallback(
    probe: &prober::ProbeReport,
    allowed_tools: &[String],
) -> String {
    // 沿用原有 prompt 模板的核心结构
    use serde_json::json;
    let tools_list = allowed_tools.join("、");

    let hardware_json = serde_json::to_string_pretty(&probe.hardware)
        .unwrap_or_else(|_| "{}".to_string());

    let schema_example = serde_json::to_string_pretty(&json!({
        "selectedTool": "ffmpeg",
        "executableArgs": ["-y", "-i", "input.mp4", "-c:v", "h264_nvenc", "output.mp4"],
        "hardwareAcceleration": { "enabled": true, "type": "NVIDIA_NVENC" },
        "riskAssessment": { "level": "low", "reason": "" },
        "explanation": "已启用 NVIDIA 显卡加速",
        "outputPath": "C:/Users/you/Videos/output.mp4"
    })).unwrap_or_default();

    format!(
        r#"你是 ZuzuBunny 的转换规划器。你只输出一个 JSON 对象，禁止任何解释性文字或 Markdown 围栏。
当前可用工具：{tools_list}。你必须从中选 ONE 个填入 selectedTool。
所有字段名都必须使用 camelCase：selectedTool / executableArgs / hardwareAcceleration / riskAssessment / explanation / outputPath。
你不能输出包含 shell 元字符（| & ; > < ` $( ${{}}）的参数。
executableArgs 是一个数组，不包含可执行文件本身。
outputPath 必须是最终生成文件的绝对路径。

允许的工具白名单：{tools}

当前机器的硬件能力：
{hardware}

你必须输出的 JSON 结构示例：
{schema}"#,
        tools_list = tools_list,
        tools = allowed_tools.join(", "),
        hardware = hardware_json,
        schema = schema_example,
    )
}

// ═══════════════════════════════════════════════════════════════════
// 公开的旧接口函数（保留原 API 签名）
// ═══════════════════════════════════════════════════════════════════

/// 旧 API：plan_with_history（计划阶段，多轮版）。
#[deprecated(note = "使用 agent_chat 新接口代替")]
pub async fn plan_with_history(
    ctx: &ConverterContext,
    request: &AgentRequest,
    settings: &AgentSettings,
    history: &[client::ChatMessage],
    allowed_tools: &[String],
) -> Result<AgentPlan, AgentError> {
    use client::OpenAiClient;
    use prober::Prober;

    let probe = Prober::new(ctx)
        .probe(request)
        .map_err(|err| AgentError::Execution {
            message: err.to_string(),
        })?;

    let system_prompt = build_repair_system_prompt_fallback(&probe, allowed_tools);
    let user_prompt = build_legacy_user_prompt(request, &probe);

    let client = OpenAiClient::new(&settings.base_url, &settings.api_key, &settings.model)
        .with_temperature(settings.temperature);

    let mut messages = Vec::with_capacity(history.len() + 2);
    messages.push(client::ChatMessage::system(system_prompt));
    messages.extend(history.iter().cloned());
    messages.push(client::ChatMessage::user(user_prompt));

    let raw = client.chat_json(messages).await.map_err(|err| AgentError::Llm {
        message: err.to_string(),
    })?;

    serde_json::from_str(&raw).map_err(|err| AgentError::Parse {
        message: err.to_string(),
        raw: Some(raw.clone()),
    })
}

/// 旧 API：repair（修复阶段）。
#[deprecated(note = "使用 agent_chat 新接口代替")]
pub async fn repair(
    ctx: &ConverterContext,
    request: &AgentRequest,
    failure: &ExecutionFailure,
    settings: &AgentSettings,
    history: &[client::ChatMessage],
    allowed_tools: &[String],
) -> Result<RepairResponse, AgentError> {
    use client::OpenAiClient;
    use prober::Prober;

    let probe = Prober::new(ctx)
        .probe(request)
        .map_err(|err| AgentError::Execution {
            message: err.to_string(),
        })?;

    let system_prompt = build_repair_system_prompt_fallback(&probe, allowed_tools);
    let user_prompt = build_legacy_repair_user_prompt(request, failure, &probe);

    let client = OpenAiClient::new(&settings.base_url, &settings.api_key, &settings.model)
        .with_temperature(settings.temperature);

    let mut messages = Vec::with_capacity(history.len() + 2);
    messages.push(client::ChatMessage::system(system_prompt));
    messages.extend(history.iter().cloned());
    messages.push(client::ChatMessage::user(user_prompt));

    let raw = client.chat_json(messages).await.map_err(|err| AgentError::Llm {
        message: err.to_string(),
    })?;

    let response: RepairResponse = serde_json::from_str(&raw).map_err(|err| AgentError::Parse {
        message: err.to_string(),
        raw: Some(raw.clone()),
    })?;

    if let Some(plan) = &response.repaired_plan {
        validate_args(&plan.executable_args)?;
        if !runner::RunnerRegistry::default().supports_tool(&plan.selected_tool) {
            return Err(AgentError::UnsupportedTool {
                tool: plan.selected_tool.clone(),
            });
        }
        if !allowed_tools.iter().any(|t| t == &plan.selected_tool) {
            return Err(AgentError::UnsupportedTool {
                tool: plan.selected_tool.clone(),
            });
        }
    }

    Ok(response)
}

/// 旧 API：执行计划。
#[deprecated(note = "使用 agent_chat 新接口代替")]
pub fn execute_plan(
    ctx: &ConverterContext,
    plan: &AgentPlan,
    progress: &dyn crate::converter::ProgressReporter,
) -> Result<ConversionOutput, AgentError> {
    validate_args(&plan.executable_args)?;
    runner::RunnerRegistry::default()
        .dispatch(ctx, plan, progress)
}

// ── 重新导出（供 lib.rs 使用） ────────────────────────────────────


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_types_deserialize() {
        let raw = r#"{
            "selectedTool": "ffmpeg",
            "executableArgs": ["-y", "-i", "in.mp4", "out.mp4"],
            "hardwareAcceleration": { "enabled": false, "type": null },
            "riskAssessment": { "level": null, "reason": null },
            "explanation": null
        }"#;
        let plan: AgentPlan = serde_json::from_str(raw).expect("deserialize");
        assert_eq!(plan.selected_tool, "ffmpeg");
        assert_eq!(plan.risk_assessment.level, "low");
    }

    #[test]
    fn validate_args_rejects_pipe() {
        let args = vec!["-i".to_string(), "in.mp4".to_string(), "|".to_string(), "rm".to_string()];
        let err = validate_args(&args).unwrap_err();
        assert!(matches!(err, AgentError::UnsafeArg { .. }));
    }

    #[test]
    fn validate_args_accepts_normal() {
        let args = vec!["-y".to_string(), "-i".to_string(), "in.mp4".to_string(), "out.mp4".to_string()];
        assert!(validate_args(&args).is_ok());
    }

    #[test]
    fn new_types_work() {
        let session = types::AgentSession::new("test".into(), PathBuf::from("/tmp"));
        assert_eq!(session.id, "test");
        assert!(session.messages.is_empty());
    }

    #[test]
    fn agent_error_display() {
        let err = AgentError::MaxStepsExceeded { steps: 10 };
        assert!(err.to_string().contains("10"));
    }
}
