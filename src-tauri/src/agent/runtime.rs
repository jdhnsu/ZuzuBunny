//! Agent 主循环 —— 轻量循环 Agent Runtime。
//!
//! 核心流程：
//! 1. 从 Session 加载上下文
//! 2. 裁剪消息历史（滑动窗口）
//! 3. for step in 0..MAX_STEPS:
//!    a. 构建 Prompt
//!    b. 调用 LLM 流式生成 → 收集文本
//!    c. 解析 AgentAction
//!    d. 如果 action.tool == "finish" → 生成总结，break
//!    e. 执行 Tool → 写入 ToolResult
//!    f. 如果失败 → 错误注入下轮 prompt，重试
//!    g. 连续失败 ≥ MAX_FAILURES → 强制 terminate
//! 4. 保存 Session → 返回结果

use std::time::Instant;

use uuid::Uuid;

use super::{
    client::{ChatMessage, OpenAiClient, Role},
    context::build_repair_hint,
    memory::trim_messages,
    parser, prompt, session,
    tools::ToolRegistry,
    types::{
        AgentChatResult, AgentError, AgentSession, AgentSettings, AgentStreamEvent,
        AttachedFile, FileSource, FileType, Message, MessageRole, ToolCall, ToolContext,
    },
};

/// Agent 最大步数（防止无限循环）。
const MAX_STEPS: u32 = 10;

/// 最大连续失败次数。
const MAX_CONSECUTIVE_FAILURES: u32 = 5;

/// 历史消息最大 token 数估算（用于滑动窗口）。
const MAX_HISTORY_TOKENS: usize = 6_000;

/// Agent 运行时。持有所有执行所需的依赖。
pub struct AgentRuntime {
    /// 工具注册表（内置 + converter 桥接）。
    registry: ToolRegistry,
}

impl AgentRuntime {
    /// 创建运行时。
    pub fn new(registry: ToolRegistry) -> Self {
        Self { registry }
    }

    /// 运行 Agent Loop。
    ///
    /// # 参数
    /// - `session`: 可变引用到当前会话。
    /// - `user_message`: 用户本轮输入。
    /// - `settings`: LLM 配置。
    /// - `on_event`: 流式事件回调（推送到前端 Channel）。
    ///
    /// # 返回
    /// `AgentChatResult`：摘要 + 总步数 + 输出文件列表。
    pub async fn run(
        &self,
        session: &mut AgentSession,
        user_message: &str,
        settings: &AgentSettings,
        on_event: &(impl Fn(AgentStreamEvent) + Send + Sync),
    ) -> Result<AgentChatResult, AgentError> {
        // 0. 初始化
        session.step_count = 0;
        session.consecutive_failures = 0;

        // 添加用户消息
        session.push_message(Message::user(user_message));

        // 构建 LLM 客户端
        let client = OpenAiClient::new(&settings.base_url, &settings.api_key, &settings.model)
            .with_temperature(settings.temperature)
            .without_response_format(); // Agent Loop 不强制 json_object（部分模型不支持）

        // 注入初始 system message（如果还没有）
        if !session
            .messages
            .iter()
            .any(|m| m.role == MessageRole::System)
        {
            let sys_prompt = prompt::build_initial_system_prompt(session, &self.registry);
            session.messages.insert(0, Message::system(sys_prompt));
        } else {
            // 更新 system message（工具列表可能已变化）
            let sys_prompt = prompt::build_system_prompt(session, &self.registry);
            if let Some(sys_msg) = session
                .messages
                .iter_mut()
                .find(|m| m.role == MessageRole::System)
            {
                sys_msg.content = sys_prompt;
            }
        }

        // ── 主循环 ──
        let mut prev_action_key: Option<(String, String)> = None; // (tool, serialized_input)
        loop {
            // 检查步数限制
            if session.step_count >= MAX_STEPS {
                let summary = format!(
                    "已达到最大步数限制（{MAX_STEPS} 步）。当前会话已执行了 {} 步操作。",
                    session.step_count
                );
                self.finish_with_summary(session, &summary, on_event)?;
                break;
            }

            // 检查连续失败次数
            if session.consecutive_failures >= MAX_CONSECUTIVE_FAILURES {
                let summary = format!(
                    "连续失败 {} 次，已达到最大重试次数。建议检查工具配置或手动排查问题。",
                    session.consecutive_failures
                );
                self.finish_with_summary(session, &summary, on_event)?;
                break;
            }

            // 构建 chat messages
            let chat_messages = self.build_chat_messages(session);

            // 调用 LLM 流式生成
            let mut thinking = String::new();
            on_event(AgentStreamEvent::Thinking(String::new())); // 通知开始思考

            let raw_response = match client
                .chat_stream(chat_messages, |token| {
                    thinking.push_str(token);
                    // 发送 thinking 增量
                    on_event(AgentStreamEvent::Thinking(token.to_string()));
                })
                .await
            {
                Ok(text) => text,
                Err(e) => {
                    let err_msg = format!("LLM 调用失败：{e}");
                    on_event(AgentStreamEvent::Error {
                        message: err_msg.clone(),
                    });
                    return Err(AgentError::Llm { message: err_msg });
                }
            };

            // 解析 AgentAction
            let action = match parser::parse_action(&raw_response) {
                Ok(a) => a,
                Err(e) => {
                    // JSON 解析失败 → 渐进式修复指引
                    let fail_count = session.consecutive_failures + 1;
                    let retries_left = MAX_CONSECUTIVE_FAILURES.saturating_sub(fail_count);

                    // 根据剩余重试次数切换紧迫度
                    let urgency = match retries_left {
                        0 => "🔴 最后一次机会！再失败将终止对话！".to_string(),
                        1..=2 => format!("⚠ 只剩 {retries_left} 次重试机会！"),
                        _ => format!("第 {fail_count} 次格式错误"),
                    };

                    // 显示更多原始输出帮助 LLM 排查
                    let full_raw = truncate_str(&raw_response, 800);

                    // 附上可用工具速查
                    let tool_list = self.registry.names().join("、");

                    let hint = format!(
                        "【格式错误 - {urgency}】\n\
                         错误详情：{e}\n\n\
                         你的原始输出：\n---\n{full_raw}\n---\n\n\
                         你必须按以下格式输出纯 JSON 对象（禁止 Markdown 围栏、禁止解释性文字）：\n\
                         {{\"thought\":\"你的分析思路\",\"tool\":\"工具名\",\"input\":{{…参数…}}}}\n\n\
                         当前可用工具：{tool_list}"
                    );
                    session.messages.push(Message::user(hint));
                    session.consecutive_failures += 1;
                    session.step_count += 1;
                    on_event(AgentStreamEvent::Error {
                        message: format!("LLM 输出格式错误（{fail_count}/{}），重试中…", MAX_CONSECUTIVE_FAILURES),
                    });
                    continue;
                }
            };

            // ── 重复性检测：如果连续两次输出相同的 (tool, input)，说明陷入循环 ──
            let current_key = (
                action.tool.clone(),
                serde_json::to_string(&action.input).unwrap_or_default(),
            );
            if let Some(ref prev) = prev_action_key {
                if prev == &current_key {
                    let loop_warning = format!(
                        "⚠ 检测到重复操作！你刚才已经用 `{}` 执行过完全相同的参数，结果不会不同。请换一种方式，或者检查 input 参数是否需要调整。",
                        action.tool
                    );
                    session.messages.push(Message::user(loop_warning));
                    // 不增加 consecutive_failures（这不是工具失败，是策略选择问题）
                }
            }
            prev_action_key = Some(current_key);

            // 发送 action 事件
            on_event(AgentStreamEvent::Action(action.clone()));

            // 检查 finish
            if parser::is_finish(&action) {
                // 如果用户指定了目标格式但 zuzu_out/ 中没有输出文件，拒绝 finish
                let needs_output = session.target_format.is_some();
                let out_dir = session.workspace_path.join("zuzu_out");
                let has_output = out_dir
                    .read_dir()
                    .ok()
                    .map(|mut entries| entries.any(|e| e.map(|en| en.file_type().map(|t| t.is_file()).unwrap_or(false)).unwrap_or(false)))
                    .unwrap_or(false);

                if needs_output && !has_output && session.step_count < 3 {
                    // LLM 试图在没做任何事情时 finish — 推回去
                    let reject = format!(
                        "任务尚未完成！用户要求转换为 `{}` 格式，但输出目录 `{}` 中没有任何文件。请先调用转换工具生成输出文件，然后再调用 finish。",
                        session.target_format.as_deref().unwrap_or("?"),
                        out_dir.display(),
                    );
                    session.messages.push(Message::user(reject));
                    session.consecutive_failures += 1;
                    session.step_count += 1;
                    on_event(AgentStreamEvent::Error {
                        message: "任务未完成：输出目录为空，要求 LLM 继续执行…".to_string(),
                    });
                    continue;
                }

                let summary = parser::extract_summary(&action);
                // 将 finish action 作为 assistant 消息记录
                session.push_message(Message::assistant(format!("任务完成：{summary}")));
                on_event(AgentStreamEvent::Summary(summary.clone()));
                self.finish_with_summary(session, &summary, on_event)?;
                break;
            }

            // 检查工具是否可用
            if self.registry.find(&action.tool).is_none() {
                let err_msg = format!("未知工具：{}", action.tool);
                session.messages.push(Message::tool(err_msg));
                session.consecutive_failures += 1;
                session.step_count += 1;
                on_event(AgentStreamEvent::Error {
                    message: format!("未知工具 `{}`，等待 LLM 重新选择…", action.tool),
                });
                continue;
            }

            // ── 执行工具 ──
            let tool_ctx = ToolContext::from_session(session, session.step_count);
            let call_id = Uuid::new_v4().to_string();

            on_event(AgentStreamEvent::ToolStart {
                tool: action.tool.clone(),
            });

            let started = Instant::now();
            let result = self
                .registry
                .execute(&action.tool, &action.input, &tool_ctx);
            let duration = started.elapsed().as_millis();

            // 发送工具结果事件
            let result_clone = result.clone();
            on_event(AgentStreamEvent::ToolEnd(result_clone));

            // 记录工具调用到 session
            let tool_call = ToolCall {
                id: call_id,
                tool: action.tool.clone(),
                input: action.input.clone(),
                result: Some(result.clone()),
            };

            // 构建 assistant 消息（含工具调用）
            let assistant_msg = Message::assistant_with_tools(
                format!("使用工具：{}", action.tool),
                vec![tool_call],
            );
            session.push_message(assistant_msg);

            // 构建 tool 消息（执行结果）
            let tool_msg_content = if result.success {
                let mut msg = format!(
                    "工具 `{}` 执行成功（{} ms）\n{}",
                    action.tool, duration, result.output
                );
                if !result.output_files.is_empty() {
                    let files_str: Vec<String> = result
                        .output_files
                        .iter()
                        .map(|p| format!("输出文件：{}", p.display()))
                        .collect();
                    msg.push_str(&format!("\n{}", files_str.join("\n")));
                }
                msg
            } else {
                let kind_info = result
                    .error_kind
                    .as_deref()
                    .map(|k| format!("\n错误分类：{k}"))
                    .unwrap_or_default();
                let fix_hint = result
                    .suggested_fix
                    .as_deref()
                    .map(|f| format!("\n修复建议：{f}"))
                    .unwrap_or_default();
                format!(
                    "工具 `{}` 执行失败（{} ms）\n错误：{}{kind_info}{fix_hint}\n输出：{}",
                    action.tool,
                    duration,
                    result.error.as_deref().unwrap_or("未知错误"),
                    result.output
                )
            };
            session.push_message(Message::tool(tool_msg_content));

            // 更新计数器
            if result.success {
                session.consecutive_failures = 0;

                // 将工具生成的输出文件注册到 session（标记为 ToolGenerated）
                for out_file in &result.output_files {
                    if out_file.is_file() {
                        // 去重
                        if session.find_file_by_path(out_file).is_none() {
                            let metadata = std::fs::metadata(out_file).ok();
                            let ext = out_file
                                .extension()
                                .and_then(|e| e.to_str())
                                .unwrap_or("");
                            let file_type = FileType::from_extension(ext);
                            session.attached_files.push(AttachedFile {
                                id: Uuid::new_v4().to_string(),
                                path: out_file.clone(),
                                file_type,
                                source: FileSource::ToolGenerated,
                                summary: None,
                                metadata: None,
                                size_bytes: metadata.as_ref().map(|m| m.len()).unwrap_or(0),
                            });
                        }
                    }
                }
            } else {
                session.consecutive_failures += 1;
            }
            session.step_count += 1;
            session.touch();
        }

        // 保存 session
        session::save_session(session)?;

        // 收集输出文件：从 structured ToolResult.output_files + zuzu_out/ 目录
        let out_dir = session.workspace_path.join("zuzu_out");
        let mut outputs = std::collections::HashSet::new();

        // 优先从 ToolCall.result.output_files 收集（结构化路径）
        for msg in &session.messages {
            if let Some(ref calls) = msg.tool_calls {
                for call in calls {
                    if let Some(ref result) = call.result {
                        for f in &result.output_files {
                            if f.is_file() {
                                outputs.insert(f.clone());
                            }
                        }
                    }
                }
            }
        }

        // 补充：列出 zuzu_out/ 中的文件（兜底）
        if let Ok(entries) = std::fs::read_dir(&out_dir) {
            for entry in entries.flatten() {
                if entry.file_type().map(|t| t.is_file()).unwrap_or(false) {
                    outputs.insert(entry.path());
                }
            }
        }
        let outputs: Vec<_> = outputs.into_iter().collect();

        let summary = session
            .messages
            .iter()
            .rev()
            .find(|m| m.role == MessageRole::Assistant && m.content.starts_with("任务完成"))
            .map(|m| m.content.clone())
            .unwrap_or_else(|| "任务已处理".to_string());

        Ok(AgentChatResult {
            session_id: session.id.clone(),
            summary,
            total_steps: session.step_count,
            all_success: session.consecutive_failures == 0,
            outputs,
        })
    }

    /// 构建发送给 LLM 的 chat messages（从 session 历史转换 + 裁剪）。
    /// 如果上一步执行失败，会在末尾注入修复提示。
    fn build_chat_messages(&self, session: &AgentSession) -> Vec<ChatMessage> {
        // 裁剪历史
        let trimmed = trim_messages(&session.messages, Some(MAX_HISTORY_TOKENS));

        let mut chat_msgs: Vec<ChatMessage> =
            trimmed.iter().map(|msg| convert_message(msg)).collect();

        // 如果上一步失败，注入修复提示
        let ctx = super::context::build_context(session);
        if let Some(hint) = build_repair_hint(&ctx) {
            chat_msgs.push(ChatMessage {
                role: Role::User,
                content: hint,
            });
        }

        chat_msgs
    }

    /// 强制结束并生成总结。
    fn finish_with_summary(
        &self,
        session: &mut AgentSession,
        _summary: &str,
        on_event: &(impl Fn(AgentStreamEvent) + Send + Sync),
    ) -> Result<(), AgentError> {
        on_event(AgentStreamEvent::Done {
            session_id: session.id.clone(),
        });
        session::save_session(session)?;
        Ok(())
    }
}

/// 将内部 Message 类型转换为 client::ChatMessage。
fn convert_message(msg: &Message) -> ChatMessage {
    let role = match msg.role {
        MessageRole::System => Role::System,
        MessageRole::User => Role::User,
        MessageRole::Assistant => Role::Assistant,
        MessageRole::Tool => Role::User, // Tool 消息作为 user 角色发送（含执行结果）
    };

    // 对于 tool 消息，在内容前加上标记
    let content = if msg.role == MessageRole::Tool {
        format!("[工具执行结果]\n{}", msg.content)
    } else {
        msg.content.clone()
    };

    ChatMessage { role, content }
}

/// 截断字符串。
fn truncate_str(s: &str, max_len: usize) -> String {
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

// ── 简易运行（无流式） ───────────────────────────────────────────────

/// 同步运行 Agent（不使用流式，适合测试和旧接口兼容）。
///
/// 返回 AgentChatResult。
pub async fn run_simple(
    session: &mut AgentSession,
    user_message: &str,
    settings: &AgentSettings,
    registry: &ToolRegistry,
) -> Result<AgentChatResult, AgentError> {
    let rt = AgentRuntime::new_with_registry(registry);
    rt.run(session, user_message, settings, &|_| {}).await
}

impl AgentRuntime {
    /// 使用外部提供的 ToolRegistry 创建。
    pub fn new_with_registry(_registry: &ToolRegistry) -> Self {
        AgentRuntime {
            registry: ToolRegistry::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::types::AgentSession;

    fn make_session() -> AgentSession {
        AgentSession::new(
            "test-rt-1".into(),
            std::env::temp_dir().join("zuzu_test_rt"),
        )
    }

    #[test]
    fn convert_message_maps_roles() {
        let sys = Message::system("system prompt");
        let chat = convert_message(&sys);
        assert!(matches!(chat.role, Role::System));

        let user = Message::user("hello");
        let chat = convert_message(&user);
        assert!(matches!(chat.role, Role::User));

        let tool = Message::tool("result");
        let chat = convert_message(&tool);
        assert!(matches!(chat.role, Role::User));
        assert!(chat.content.contains("[工具执行结果]"));
    }

    #[test]
    fn truncate_str_basic() {
        assert_eq!(truncate_str("hello", 10), "hello");
        assert_eq!(truncate_str("hello world", 5), "hello…");
    }
}
