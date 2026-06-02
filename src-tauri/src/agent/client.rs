//! OpenAI 兼容协议的 HTTP 客户端。
//!
//! 支持：
//! - 非流式 `POST {base_url}/chat/completions`
//! - 流式 SSE `POST {base_url}/chat/completions` (stream: true)
//! - Vision 图片分析
//! 兼容 Ollama / vLLM / DashScope / OpenAI 等 endpoint。

use std::fmt;
use std::time::Duration;

use futures_util::StreamExt;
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

    /// 流式 chat completion（SSE）。
    ///
    /// `on_token` 每收到一个 token 时调用一次。返回完整的累积文本。
    pub async fn chat_stream(
        &self,
        messages: Vec<ChatMessage>,
        mut on_token: impl FnMut(&str) + Send,
    ) -> Result<String, ClientError> {
        let endpoint = format!("{}/chat/completions", self.base_url);
        let wire: Vec<WireMessage> = messages
            .iter()
            .map(|m| WireMessage {
                role: m.role.as_str(),
                content: &m.content,
            })
            .collect();

        let mut body = serde_json::json!({
            "model": &self.model,
            "messages": wire,
            "temperature": self.temperature,
            "stream": true
        });
        if self.request_json_object {
            body["response_format"] = serde_json::json!({"type": "json_object"});
        }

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
        if !status.is_success() {
            let text = resp
                .text()
                .await
                .unwrap_or_else(|_| "(无法读取响应体)".to_string());
            return Err(ClientError::Http {
                status: status.as_u16(),
                body: truncate(&text, 800),
            });
        }

        // 解析 SSE 流
        let mut stream = resp.bytes_stream();
        let mut full_text = String::new();
        let mut buffer = String::new();

        while let Some(chunk_result) = stream.next().await {
            let chunk = chunk_result.map_err(|e| ClientError::Transport(e.to_string()))?;
            let chunk_str = String::from_utf8_lossy(&chunk);
            buffer.push_str(&chunk_str);

            // 处理 buffer 中的完整 SSE 行
            while let Some(line_end) = buffer.find('\n') {
                let line = buffer[..line_end].trim().to_string();
                buffer = buffer[line_end + 1..].to_string();

                if line.is_empty() || line.starts_with(':') {
                    continue;
                }

                if let Some(data) = line.strip_prefix("data: ") {
                    if data == "[DONE]" {
                        break;
                    }

                    // 解析 JSON delta
                    if let Ok(parsed) = serde_json::from_str::<serde_json::Value>(data) {
                        if let Some(content) = parsed["choices"][0]["delta"]["content"].as_str() {
                            full_text.push_str(content);
                            on_token(content);
                        }
                        // 处理 Ollama 格式（非标准 SSE）
                        if let Some(content) = parsed["message"]["content"].as_str() {
                            if !full_text.contains(content) {
                                let new_part = content.strip_prefix(&full_text).unwrap_or(content);
                                if !new_part.is_empty() {
                                    full_text.push_str(new_part);
                                    on_token(new_part);
                                }
                            }
                        }
                    }
                }
            }
        }

        if full_text.is_empty() {
            return Err(ClientError::EmptyResponse);
        }

        Ok(full_text)
    }

    /// Vision 调用：发送图片 + 文本给 LLM 进行分析。
    ///
    /// `image_base64` 是图片的 base64 编码（不含 data URI 前缀）。
    /// `mime_type` 如 `image/png`。
    pub async fn chat_with_image(
        &self,
        system_prompt: &str,
        user_text: &str,
        image_base64: &str,
        mime_type: &str,
    ) -> Result<String, ClientError> {
        let endpoint = format!("{}/chat/completions", self.base_url);

        let messages = serde_json::json!([
            {
                "role": "system",
                "content": system_prompt
            },
            {
                "role": "user",
                "content": [
                    { "type": "text", "text": user_text },
                    {
                        "type": "image_url",
                        "image_url": {
                            "url": format!("data:{mime_type};base64,{image_base64}")
                        }
                    }
                ]
            }
        ]);

        let body = serde_json::json!({
            "model": &self.model,
            "messages": messages,
            "temperature": self.temperature,
            "max_tokens": 2000
        });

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

    /// 判断当前模型是否可能支持 vision。
    pub fn supports_vision(&self) -> bool {
        let model_lower = self.model.to_lowercase();
        model_lower.contains("gpt-4o")
            || model_lower.contains("gpt-4-turbo")
            || model_lower.contains("claude")
            || model_lower.contains("gemini")
            || model_lower.contains("vision")
            || model_lower.contains("vl")
            || model_lower.contains("llava")
            || model_lower.contains("bakllava")
            || model_lower.contains("minicpm")
            || model_lower.contains("qwen2-vl")
            || model_lower.contains("qwen-vl")
    }

    /// 获取模型名（用于判断能力）。
    pub fn model_name(&self) -> &str {
        &self.model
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
