//! 消息历史管理与 token 估算裁剪。
//!
//! 策略：保留 system message + 最近 N 条消息，
//! 总 token 估算不超过指定上限，防止撑爆 LLM 上下文窗口。

use super::types::{Message, MessageRole};

/// 默认最大 token 数（≈ 8K tokens，对应大多数模型）。
const DEFAULT_MAX_TOKENS: usize = 8_000;

/// 裁剪消息历史，确保 token 估算不超过 `max_tokens`。
///
/// - 始终保留第一条 system message。
/// - 从末尾向前保留消息，直到估算 token 数接近上限。
/// - 如果被裁剪，在 system 后插入一条提示消息。
///
/// 返回裁剪后的消息列表（引用原消息）。
pub fn trim_messages(messages: &[Message], max_tokens: Option<usize>) -> Vec<&Message> {
    let max_tokens = max_tokens.unwrap_or(DEFAULT_MAX_TOKENS);

    if messages.is_empty() {
        return Vec::new();
    }

    // 找到 system message
    let system_idx = messages
        .iter()
        .position(|m| m.role == MessageRole::System)
        .unwrap_or(usize::MAX);

    let mut selected: Vec<&Message> = Vec::new();
    let mut token_count: usize = 0;

    // 总是保留 system message
    if system_idx < messages.len() {
        let sys = &messages[system_idx];
        token_count += estimate_tokens(&sys.content);
        selected.push(sys);
    }

    // 检查是否需要裁剪提示
    let need_truncate_hint = messages.len() > 20
        && estimate_total_tokens(messages) > max_tokens;

    // 从末尾反向遍历，累加 token 直到接近上限
    let mut tail_messages: Vec<&Message> = Vec::new();
    // 跳过 system message
    let start = if system_idx < messages.len() {
        system_idx + 1
    } else {
        0
    };

    for msg in messages.iter().skip(start).rev() {
        let tokens = estimate_message_tokens(msg);
        if token_count + tokens > max_tokens && !tail_messages.is_empty() {
            break;
        }
        token_count += tokens;
        tail_messages.push(msg);
    }

    // 反转恢复顺序
    tail_messages.reverse();

    // 如果被裁剪了，插入提示（构建时由调用方处理）
    if need_truncate_hint && start + tail_messages.len() < messages.len() {
        // 不在这里插入 Message，由 context.rs 处理
    }

    selected.extend(tail_messages);
    selected
}

/// 估算全部消息的 token 总数。
fn estimate_total_tokens(messages: &[Message]) -> usize {
    messages.iter().map(estimate_message_tokens).sum()
}

/// 估算单条消息占用的 token 数。
fn estimate_message_tokens(msg: &Message) -> usize {
    // 角色标记约 4 tokens
    let role_overhead: usize = 4;
    let content_tokens = estimate_tokens(&msg.content);

    // 工具调用额外开销
    let tool_overhead: usize = if let Some(ref calls) = msg.tool_calls {
        calls.iter().fold(0, |acc, call| {
            acc + estimate_tokens(&call.tool) + estimate_tokens(&call.input.to_string()) + 8
        })
    } else {
        0
    };

    role_overhead + content_tokens + tool_overhead
}

/// 简单 token 估算。
///
/// 规则（近似）：
/// - 英文：按空格分割单词，1 词 ≈ 1.3 token
/// - 中文：每个字符 ≈ 1.5 token
/// - 数字/标点：每个字符 ≈ 1 token
/// - 基础开销：每条消息 3 token
pub fn estimate_tokens(text: &str) -> usize {
    if text.is_empty() {
        return 0;
    }

    let mut tokens: f64 = 0.0;

    for ch in text.chars() {
        if ch.is_ascii_alphabetic() {
            // 英文单词中的字母
            continue; // 后面按词统计
        } else if ch == ' ' || ch == '\n' || ch == '\r' || ch == '\t' {
            // 分隔符，随后词边界
            continue;
        } else if ch.is_ascii_digit() || ch.is_ascii_punctuation() {
            tokens += 0.3;
        } else {
            // CJK 及其他多字节字符
            tokens += 1.5;
        }
    }

    // 英文词统计：按空白分词
    let english_words: Vec<&str> = text
        .split(|c: char| c.is_whitespace() || c.is_ascii_punctuation() && c != '\'')
        .filter(|w| {
            !w.is_empty()
                && w.chars()
                    .all(|c| c.is_ascii_alphabetic() || c == '\'')
        })
        .collect();
    tokens += english_words.len() as f64 * 1.3;

    // 每条消息的基础开销
    let result = tokens.ceil() as usize + 3;

    // 最小 1 token
    result.max(1)
}

/// 估算单条消息的 token 数。
pub fn estimate_message(msg: &Message) -> usize {
    estimate_message_tokens(msg)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::types::{Message, MessageRole};

    #[test]
    fn estimate_tokens_empty() {
        assert_eq!(estimate_tokens(""), 0);
    }

    #[test]
    fn estimate_tokens_english() {
        let tokens = estimate_tokens("Hello world this is a test");
        // 6 words * 1.3 ≈ 7.8 + 3 overhead = ~11
        assert!(tokens >= 8 && tokens <= 14);
    }

    #[test]
    fn estimate_tokens_chinese() {
        let tokens = estimate_tokens("你好世界这是一个测试");
        // 9 chars * 1.5 = 13.5 + 3 = ~17
        assert!(tokens >= 14 && tokens <= 20);
    }

    #[test]
    fn estimate_tokens_mixed() {
        let tokens = estimate_tokens("Hello 你好 world 世界");
        // 2 English words ≈ 2.6 + 4 Chinese chars ≈ 6.0 = 8.6 + 3 = ~12
        assert!(tokens >= 9 && tokens <= 15);
    }

    #[test]
    fn trim_preserves_system_and_recent() {
        let msgs = vec![
            Message::system("You are a helpful assistant."),
            Message::user("msg1"),
            Message::assistant("resp1"),
            Message::user("msg2"),
            Message::assistant("resp2"),
            Message::user("msg3"),
        ];
        let trimmed = trim_messages(&msgs, Some(200));
        assert_eq!(trimmed[0].role, MessageRole::System);
        // 应至少保留 system + 最后几条
        assert!(trimmed.len() >= 3);
        assert_eq!(trimmed.last().unwrap().content, "msg3");
    }

    #[test]
    fn trim_empty_returns_empty() {
        assert!(trim_messages(&[], None).is_empty());
    }

    #[test]
    fn estimate_message_includes_tool_calls() {
        let msg = Message::assistant_with_tools(
            "using tool",
            vec![crate::agent::types::ToolCall {
                id: "1".into(),
                tool: "read_file".into(),
                input: serde_json::json!({"path": "/tmp/x"}),
                result: None,
            }],
        );
        let tokens = estimate_message(&msg);
        assert!(tokens > estimate_tokens("using tool"));
    }
}
