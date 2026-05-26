//! OpenAI 兼容协议的极简 HTTP 客户端。
//!
//! 只覆盖 `POST {base_url}/chat/completions` 的 non-streaming 调用。
//! 设计上对 Ollama / vLLM / DashScope / OpenAI 这几种常见 endpoint 都通用。

use std::fmt;
use std::time::Duration;

use serde::{Deserialize, Serialize};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(120);

/// Chat 消息的角色。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    System,
    User,
    Assistant,
}

impl Role {
    fn as_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::User => "user",
            Self::Assistant => "assistant",
        }
    }
}

/// 单条 chat 消息。`Serialize`/`Deserialize` 让前端可以把历史轮次塞过来。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: Role,
    pub content: String,
}

impl ChatMessage {
    pub fn system(content: impl Into<String>) -> Self {
        Self {
            role: Role::System,
            content: content.into(),
        }
    }

    pub fn user(content: impl Into<String>) -> Self {
        Self {
            role: Role::User,
            content: content.into(),
        }
    }

    #[allow(dead_code)]
    pub fn assistant(content: impl Into<String>) -> Self {
        Self {
            role: Role::Assistant,
            content: content.into(),
        }
    }
}

#[derive(Debug, Serialize)]
struct WireMessage<'a> {
    role: &'a str,
    content: &'a str,
}

#[derive(Debug, Serialize)]
struct ChatRequest<'a> {
    model: &'a str,
    messages: Vec<WireMessage<'a>>,
    temperature: f32,
    /// 当 `response_format = json_object` 时，OpenAI 系会强制返回合法 JSON 文本。
    /// 其他兼容实现若不支持会忽略此字段；我们仍依赖 prompt 中的「只输出 JSON」约束兜底。
    #[serde(skip_serializing_if = "Option::is_none")]
    response_format: Option<ResponseFormat<'a>>,
}

#[derive(Debug, Serialize)]
struct ResponseFormat<'a> {
    #[serde(rename = "type")]
    kind: &'a str,
}

#[derive(Debug, Deserialize)]
struct ChatResponse {
    #[serde(default)]
    choices: Vec<ChatChoice>,
    #[serde(default)]
    error: Option<ApiError>,
}

#[derive(Debug, Deserialize)]
struct ChatChoice {
    #[serde(default)]
    message: Option<ChatChoiceMessage>,
}

#[derive(Debug, Deserialize)]
struct ChatChoiceMessage {
    #[serde(default)]
    content: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ApiError {
    #[serde(default)]
    message: String,
    #[serde(default, rename = "type")]
    kind: String,
}

/// HTTP 客户端的最薄封装。
#[derive(Debug, Clone)]
pub struct OpenAiClient {
    base_url: String,
    api_key: String,
    model: String,
    temperature: f32,
    request_json_object: bool,
}

impl OpenAiClient {
    pub fn new(base_url: &str, api_key: &str, model: &str) -> Self {
        Self {
            base_url: trim_trailing_slash(base_url).to_string(),
            api_key: api_key.to_string(),
            model: model.to_string(),
            temperature: 0.15,
            request_json_object: true,
        }
    }

    pub fn with_temperature(mut self, temperature: f32) -> Self {
        self.temperature = temperature;
        self
    }

    #[allow(dead_code)]
    pub fn without_response_format(mut self) -> Self {
        self.request_json_object = false;
        self
    }

    /// 调用 chat/completions，强约束返回 JSON 文本。
    pub async fn chat_json(&self, messages: Vec<ChatMessage>) -> Result<String, ClientError> {
        self.chat(messages, self.request_json_object).await
    }

    async fn chat(
        &self,
        messages: Vec<ChatMessage>,
        want_json: bool,
    ) -> Result<String, ClientError> {
        let endpoint = format!("{}/chat/completions", self.base_url);
        let wire: Vec<WireMessage> = messages
            .iter()
            .map(|m| WireMessage {
                role: m.role.as_str(),
                content: &m.content,
            })
            .collect();
        let body = ChatRequest {
            model: &self.model,
            messages: wire,
            temperature: self.temperature,
            response_format: want_json.then_some(ResponseFormat { kind: "json_object" }),
        };

        let client = reqwest::Client::builder()
            .timeout(REQUEST_TIMEOUT)
            .build()
            .map_err(|err| ClientError::Transport(err.to_string()))?;

        let mut req = client.post(&endpoint).json(&body);
        if !self.api_key.is_empty() {
            req = req.bearer_auth(&self.api_key);
        }

        let resp = req
            .send()
            .await
            .map_err(|err| ClientError::Transport(err.to_string()))?;

        let status = resp.status();
        let text = resp
            .text()
            .await
            .map_err(|err| ClientError::Transport(err.to_string()))?;

        if !status.is_success() {
            return Err(ClientError::Http {
                status: status.as_u16(),
                body: truncate(&text, 800),
            });
        }

        let parsed: ChatResponse = serde_json::from_str(&text).map_err(|err| {
            ClientError::Decode {
                message: err.to_string(),
                body: truncate(&text, 800),
            }
        })?;

        if let Some(err) = parsed.error {
            return Err(ClientError::Api {
                kind: err.kind,
                message: err.message,
            });
        }

        let content = parsed
            .choices
            .into_iter()
            .next()
            .and_then(|choice| choice.message)
            .and_then(|message| message.content)
            .ok_or(ClientError::EmptyResponse)?;

        Ok(content)
    }
}

fn trim_trailing_slash(input: &str) -> &str {
    input.trim_end_matches('/')
}

fn truncate(text: &str, limit: usize) -> String {
    if text.len() <= limit {
        return text.to_string();
    }
    let mut cut = limit;
    while !text.is_char_boundary(cut) && cut > 0 {
        cut -= 1;
    }
    format!("{}…", &text[..cut])
}

/// 客户端层错误。`AgentError::Llm` 会包它。
#[derive(Debug)]
pub enum ClientError {
    Transport(String),
    Http { status: u16, body: String },
    Api { kind: String, message: String },
    Decode { message: String, body: String },
    EmptyResponse,
}

impl fmt::Display for ClientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Transport(msg) => write!(f, "网络/传输错误：{msg}"),
            Self::Http { status, body } => write!(f, "HTTP {status}：{body}"),
            Self::Api { kind, message } => write!(f, "API 错误（{kind}）：{message}"),
            Self::Decode { message, body } => write!(f, "响应解析失败：{message}（原文：{body}）"),
            Self::EmptyResponse => write!(f, "LLM 返回为空"),
        }
    }
}

impl std::error::Error for ClientError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trim_trailing_slash_works() {
        assert_eq!(trim_trailing_slash("https://api.openai.com/v1/"), "https://api.openai.com/v1");
        assert_eq!(trim_trailing_slash("http://localhost:11434/v1"), "http://localhost:11434/v1");
    }

    #[test]
    fn truncate_respects_char_boundary() {
        let s = "中文测试abc";
        let out = truncate(s, 4);
        assert!(out.ends_with('…'));
        assert!(out.len() <= s.len() + "…".len());
    }

    #[test]
    fn builder_with_temperature() {
        let client = OpenAiClient::new("https://api.openai.com/v1/", "sk-x", "gpt-4o-mini")
            .with_temperature(0.2);
        assert_eq!(client.base_url, "https://api.openai.com/v1");
        assert_eq!(client.temperature, 0.2);
        assert_eq!(client.model, "gpt-4o-mini");
        assert!(client.request_json_object);
    }
}
