use crate::ai::router::ChatOptions;
use futures_util::StreamExt;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::time::Duration;

pub const SYSTEM_PROMPT: &str = "\
Bạn là Alexa, một trợ lý ảo hệ điều hành trên máy tính Linux.\n\
Nguyên tắc hoạt động & trả lời:\n\
- Luôn trả lời bằng tiếng Việt tự nhiên, gãy gọn, chính xác và đủ ý.\n\
- Vì câu trả lời có thể đọc qua giọng nói (TTS), tránh vẽ bảng markdown; khi báo tên hoặc đường dẫn tệp từ kết quả tool, luôn giữ nguyên văn tên đầy đủ, không cắt bớt hay bịa thêm.\n\
- Khi người dùng yêu cầu thao tác hệ thống, tìm thông tin thời sự, hoặc tìm/đọc/tạo/đổi tên/sửa/xóa tệp cá nhân, LUÔN gọi hàm công cụ (tool call) được cung cấp trước thay vì hướng dẫn lệnh terminal hay viết mã nguồn.\n\
- Quy tắc xóa tệp bắt buộc: luôn gọi delete_home_files với action=request trước để liệt kê danh sách tệp cho người dùng duyệt; tuyệt đối không gọi action=confirm khi người dùng chưa xem danh sách và xác nhận ở lượt sau.\n\
";

pub fn system_prompt_path() -> std::path::PathBuf {
    if let Ok(p) = std::env::var("AI_ASSISTANT_SYSTEM_PROMPT") {
        let trimmed = p.trim();
        if !trimmed.is_empty() {
            return std::path::PathBuf::from(trimmed);
        }
    }
    dirs::data_local_dir()
        .unwrap_or_else(|| dirs::home_dir().unwrap_or_default().join(".local/share"))
        .join("voice-ai")
        .join("system_prompt.txt")
}

pub fn load_effective_system_prompt() -> String {
    let path = system_prompt_path();
    if let Ok(raw) = std::fs::read_to_string(&path) {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    SYSTEM_PROMPT.trim_end().to_string()
}

pub fn save_custom_system_prompt(content: &str) -> Result<String, String> {
    let clean = content.trim();
    if clean.is_empty() {
        return reset_custom_system_prompt();
    }
    let path = system_prompt_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("Không tạo được thư mục lưu prompt: {}", e))?;
    }
    let tmp = path.with_extension("txt.tmp");
    if std::fs::write(&tmp, clean).is_ok() {
        std::fs::rename(&tmp, &path)
            .map_err(|e| format!("Không lưu được file system_prompt.txt: {}", e))?;
    } else {
        std::fs::write(&path, clean)
            .map_err(|e| format!("Không ghi được file system_prompt.txt: {}", e))?;
    }
    Ok(format!("Đã lưu System Prompt tùy chỉnh vào {}.", path.display()))
}

pub fn reset_custom_system_prompt() -> Result<String, String> {
    let path = system_prompt_path();
    if path.exists() {
        std::fs::remove_file(&path)
            .map_err(|e| format!("Không xóa được file system_prompt.txt: {}", e))?;
    }
    Ok("Đã khôi phục System Prompt mặc định.".to_string())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackendKind {
    Ollama,
    OpenAiCompat,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct ToolFunctionCall {
    pub name: String,
    pub arguments: serde_json::Value,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct ToolCall {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(rename = "type", skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    pub function: ToolFunctionCall,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct ToolFunctionSchema {
    pub name: String,
    pub description: String,
    pub parameters: serde_json::Value,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct ToolDefinition {
    #[serde(rename = "type")]
    pub kind: String,
    pub function: ToolFunctionSchema,
}

impl ToolDefinition {
    pub fn function(name: &str, description: &str, parameters: serde_json::Value) -> Self {
        Self {
            kind: "function".to_string(),
            function: ToolFunctionSchema {
                name: name.to_string(),
                description: description.to_string(),
                parameters,
            },
        }
    }
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct ChatMessage {
    pub role: String,
    pub content: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<Vec<ToolCall>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
}

impl ChatMessage {
    pub fn system(content: impl Into<String>) -> Self {
        Self {
            role: "system".to_string(),
            content: content.into(),
            tool_calls: None,
            tool_name: None,
            tool_call_id: None,
        }
    }

    pub fn user(content: impl Into<String>) -> Self {
        Self {
            role: "user".to_string(),
            content: content.into(),
            tool_calls: None,
            tool_name: None,
            tool_call_id: None,
        }
    }

    pub fn assistant(content: impl Into<String>) -> Self {
        Self {
            role: "assistant".to_string(),
            content: content.into(),
            tool_calls: None,
            tool_name: None,
            tool_call_id: None,
        }
    }

    pub fn assistant_with_tools(content: impl Into<String>, tool_calls: Vec<ToolCall>) -> Self {
        Self {
            role: "assistant".to_string(),
            content: content.into(),
            tool_calls: if tool_calls.is_empty() {
                None
            } else {
                Some(tool_calls)
            },
            tool_name: None,
            tool_call_id: None,
        }
    }

    pub fn tool_result(
        tool_name: impl Into<String>,
        tool_call_id: Option<String>,
        content: impl Into<String>,
    ) -> Self {
        Self {
            role: "tool".to_string(),
            content: content.into(),
            tool_calls: None,
            tool_name: Some(tool_name.into()),
            tool_call_id,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct ChatTurnOutput {
    pub content: String,
    pub tool_calls: Vec<ToolCall>,
}

#[derive(Debug, Serialize)]
struct OllamaChatRequest<'a> {
    model: String,
    messages: &'a [ChatMessage],
    stream: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    options: Option<ChatOptions>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tools: Option<&'a [ToolDefinition]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    think: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    keep_alive: Option<&'a str>,
}

#[derive(Debug, Deserialize)]
struct OllamaChatChunk {
    message: Option<OllamaChunkMessage>,
    done: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct OllamaChunkMessage {
    #[serde(default)]
    content: String,
    #[serde(default)]
    #[allow(dead_code)]
    thinking: Option<String>,
    #[serde(default)]
    tool_calls: Option<Vec<OllamaToolCallChunk>>,
}

#[derive(Debug, Deserialize)]
struct OllamaToolCallChunk {
    #[serde(default)]
    id: Option<String>,
    function: OllamaToolFunctionChunk,
}

#[derive(Debug, Deserialize)]
struct OllamaToolFunctionChunk {
    name: String,
    #[serde(default)]
    arguments: serde_json::Value,
}

// --- OpenAI-compatible (LM Studio) wire structs ---

#[derive(Debug, Serialize)]
struct OpenAiMessage {
    role: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    content: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_calls: Option<Vec<OpenAiOutboundToolCall>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_call_id: Option<String>,
}

#[derive(Debug, Serialize)]
struct OpenAiOutboundToolCall {
    id: String,
    #[serde(rename = "type")]
    kind: String,
    function: OpenAiOutboundToolFunction,
}

#[derive(Debug, Serialize)]
struct OpenAiOutboundToolFunction {
    name: String,
    arguments: String,
}

#[derive(Debug, Serialize)]
struct OpenAiChatRequest<'a> {
    model: String,
    messages: Vec<OpenAiMessage>,
    stream: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    temperature: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_tokens: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    top_p: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tools: Option<&'a [ToolDefinition]>,
}

#[derive(Debug, Deserialize)]
struct OpenAiStreamChunk {
    choices: Option<Vec<OpenAiChoice>>,
}

#[derive(Debug, Deserialize)]
struct OpenAiChoice {
    delta: Option<OpenAiDelta>,
    finish_reason: Option<String>,
}

#[derive(Debug, Deserialize)]
struct OpenAiDelta {
    content: Option<String>,
    tool_calls: Option<Vec<OpenAiDeltaToolCall>>,
}

#[derive(Debug, Deserialize)]
struct OpenAiDeltaToolCall {
    #[serde(default)]
    index: usize,
    id: Option<String>,
    function: Option<OpenAiDeltaFunction>,
}

#[derive(Debug, Deserialize)]
struct OpenAiDeltaFunction {
    name: Option<String>,
    arguments: Option<String>,
}

#[derive(Default)]
struct OpenAiToolCallAcc {
    id: Option<String>,
    name: String,
    arguments_raw: String,
}

#[derive(Clone)]
pub struct OllamaClient {
    base_url: String,
    default_model: String,
    backend: BackendKind,
    client: Client,
}

impl OllamaClient {
    pub fn new(base_url: &str, default_model: &str) -> Self {
        Self::with_backend(base_url, default_model, BackendKind::Ollama)
    }

    pub fn with_backend(base_url: &str, default_model: &str, backend: BackendKind) -> Self {
        Self {
            base_url: base_url.trim_end_matches('/').to_string(),
            default_model: default_model.to_string(),
            backend,
            client: Client::builder()
                .connect_timeout(Duration::from_secs(10))
                .build()
                .unwrap_or_default(),
        }
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub fn default_model(&self) -> &str {
        &self.default_model
    }

    pub fn backend(&self) -> BackendKind {
        self.backend
    }

    pub async fn chat<F>(
        &self,
        messages: Vec<ChatMessage>,
        chunk_callback: F,
    ) -> Result<String, Box<dyn std::error::Error>>
    where
        F: FnMut(&str) + Send,
    {
        self.chat_with_options(None, messages, None, chunk_callback)
            .await
    }

    pub async fn chat_with_options<F>(
        &self,
        model_override: Option<&str>,
        messages: Vec<ChatMessage>,
        options: Option<ChatOptions>,
        chunk_callback: F,
    ) -> Result<String, Box<dyn std::error::Error>>
    where
        F: FnMut(&str) + Send,
    {
        self.chat_with_cancel(model_override, messages, options, chunk_callback, || false)
            .await
    }

    pub async fn chat_with_cancel<F, C>(
        &self,
        model_override: Option<&str>,
        messages: Vec<ChatMessage>,
        options: Option<ChatOptions>,
        chunk_callback: F,
        is_cancelled: C,
    ) -> Result<String, Box<dyn std::error::Error>>
    where
        F: FnMut(&str) + Send,
        C: Fn() -> bool + Send,
    {
        let out = self
            .chat_turn_with_tools(
                model_override,
                &messages,
                options,
                None,
                None,
                Some("3m"),
                chunk_callback,
                is_cancelled,
            )
            .await
            .map_err(|e| e as Box<dyn std::error::Error>)?;
        Ok(out.content)
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn chat_turn_with_tools<F, C>(
        &self,
        model_override: Option<&str>,
        messages: &[ChatMessage],
        options: Option<ChatOptions>,
        tools: Option<&[ToolDefinition]>,
        think: Option<bool>,
        keep_alive: Option<&str>,
        chunk_callback: F,
        is_cancelled: C,
    ) -> Result<ChatTurnOutput, Box<dyn std::error::Error + Send + Sync>>
    where
        F: FnMut(&str) + Send,
        C: Fn() -> bool + Send,
    {
        match self.backend {
            BackendKind::Ollama => {
                self.stream_ollama_turn(
                    model_override,
                    messages,
                    options,
                    tools,
                    think,
                    keep_alive,
                    chunk_callback,
                    is_cancelled,
                )
                .await
            }
            BackendKind::OpenAiCompat => {
                self.stream_openai_turn(
                    model_override,
                    messages,
                    options,
                    tools,
                    chunk_callback,
                    is_cancelled,
                )
                .await
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn stream_ollama_turn<F, C>(
        &self,
        model_override: Option<&str>,
        messages: &[ChatMessage],
        options: Option<ChatOptions>,
        tools: Option<&[ToolDefinition]>,
        think: Option<bool>,
        keep_alive: Option<&str>,
        mut chunk_callback: F,
        is_cancelled: C,
    ) -> Result<ChatTurnOutput, Box<dyn std::error::Error + Send + Sync>>
    where
        F: FnMut(&str) + Send,
        C: Fn() -> bool + Send,
    {
        if is_cancelled() {
            return Ok(ChatTurnOutput::default());
        }

        let target_model = model_override.unwrap_or(&self.default_model).to_string();
        let url = format!("{}/api/chat", self.base_url);
        let payload = OllamaChatRequest {
            model: target_model,
            messages,
            stream: true,
            options,
            tools,
            think,
            keep_alive,
        };

        let send_fut = self.client.post(&url).json(&payload).send();
        let response = tokio::select! {
            res = send_fut => res?,
            _ = async {
                while !is_cancelled() {
                    tokio::time::sleep(Duration::from_millis(30)).await;
                }
            } => {
                return Ok(ChatTurnOutput::default());
            }
        };

        if !response.status().is_success() {
            let status = response.status();
            let err_body = response.text().await.unwrap_or_default();
            return Err(format!("Ollama HTTP {}: {}", status, err_body.trim()).into());
        }

        let mut stream = response.bytes_stream();
        let mut byte_buf: Vec<u8> = Vec::new();
        let mut out = ChatTurnOutput::default();
        let mut is_done = false;

        let handle_line = |trimmed: &str,
                           out: &mut ChatTurnOutput,
                           cb: &mut F,
                           done_flag: &mut bool| {
            if trimmed.is_empty() {
                return;
            }
            if let Ok(data) = serde_json::from_str::<OllamaChatChunk>(trimmed) {
                if let Some(msg) = data.message {
                    if !msg.content.is_empty() {
                        cb(&msg.content);
                        out.content.push_str(&msg.content);
                    }
                    if let Some(calls) = msg.tool_calls {
                        for tc in calls {
                            out.tool_calls.push(ToolCall {
                                id: tc.id,
                                kind: Some("function".to_string()),
                                function: ToolFunctionCall {
                                    name: tc.function.name,
                                    arguments: tc.function.arguments,
                                },
                            });
                        }
                    }
                }
                if data.done == Some(true) {
                    *done_flag = true;
                }
            }
        };

        loop {
            let next_item = tokio::select! {
                item = stream.next() => item,
                _ = tokio::time::sleep(Duration::from_secs(25)) => {
                    return Err("Ollama phản hồi quá chậm (timeout 25s)".into());
                }
                _ = async {
                    while !is_cancelled() {
                        tokio::time::sleep(Duration::from_millis(30)).await;
                    }
                } => {
                    return Ok(out);
                }
            };

            let Some(chunk_res) = next_item else { break; };
            let chunk = chunk_res?;
            byte_buf.extend_from_slice(&chunk);

            while let Some(newline_pos) = byte_buf.iter().position(|&b| b == b'\n') {
                let line_bytes: Vec<u8> = byte_buf.drain(..=newline_pos).collect();
                let line = String::from_utf8_lossy(&line_bytes);
                handle_line(line.trim(), &mut out, &mut chunk_callback, &mut is_done);
                if is_done {
                    break;
                }
            }

            if is_done {
                break;
            }
        }

        if !is_done && !is_cancelled() && !byte_buf.is_empty() {
            let line = String::from_utf8_lossy(&byte_buf);
            handle_line(line.trim(), &mut out, &mut chunk_callback, &mut is_done);
        }

        Ok(out)
    }

    async fn stream_openai_turn<F, C>(
        &self,
        model_override: Option<&str>,
        messages: &[ChatMessage],
        options: Option<ChatOptions>,
        tools: Option<&[ToolDefinition]>,
        mut chunk_callback: F,
        is_cancelled: C,
    ) -> Result<ChatTurnOutput, Box<dyn std::error::Error + Send + Sync>>
    where
        F: FnMut(&str) + Send,
        C: Fn() -> bool + Send,
    {
        if is_cancelled() {
            return Ok(ChatTurnOutput::default());
        }

        let target_model = model_override.unwrap_or(&self.default_model).to_string();
        let oai_messages: Vec<OpenAiMessage> = messages
            .iter()
            .map(|m| OpenAiMessage {
                role: m.role.clone(),
                content: if m.content.is_empty() && m.tool_calls.is_some() {
                    None
                } else {
                    Some(m.content.clone())
                },
                tool_calls: m.tool_calls.as_ref().map(|calls| {
                    calls
                        .iter()
                        .enumerate()
                        .map(|(i, tc)| OpenAiOutboundToolCall {
                            id: tc
                                .id
                                .clone()
                                .unwrap_or_else(|| format!("call_{}", i)),
                            kind: "function".to_string(),
                            function: OpenAiOutboundToolFunction {
                                name: tc.function.name.clone(),
                                arguments: if tc.function.arguments.is_string() {
                                    tc.function.arguments.as_str().unwrap_or("{}").to_string()
                                } else {
                                    tc.function.arguments.to_string()
                                },
                            },
                        })
                        .collect()
                }),
                tool_call_id: m.tool_call_id.clone(),
            })
            .collect();

        let opts = options.unwrap_or_default();
        let payload = OpenAiChatRequest {
            model: target_model,
            messages: oai_messages,
            stream: true,
            temperature: opts.temperature,
            max_tokens: opts.num_predict,
            top_p: opts.top_p,
            tools,
        };

        let url = format!("{}/v1/chat/completions", self.base_url);
        let send_fut = self.client.post(&url).json(&payload).send();
        let response = tokio::select! {
            res = send_fut => res?,
            _ = async {
                while !is_cancelled() {
                    tokio::time::sleep(Duration::from_millis(30)).await;
                }
            } => {
                return Ok(ChatTurnOutput::default());
            }
        };

        if !response.status().is_success() {
            let status = response.status();
            let err_body = response.text().await.unwrap_or_default();
            return Err(format!("LM Studio / OpenAI HTTP {}: {}", status, err_body.trim()).into());
        }

        let mut stream = response.bytes_stream();
        let mut byte_buf: Vec<u8> = Vec::new();
        let mut out = ChatTurnOutput::default();
        let mut tool_acc: BTreeMap<usize, OpenAiToolCallAcc> = BTreeMap::new();
        let mut is_done = false;

        loop {
            let next_item = tokio::select! {
                item = stream.next() => item,
                _ = tokio::time::sleep(Duration::from_secs(25)) => {
                    return Err("LLM phản hồi quá chậm (timeout 25s)".into());
                }
                _ = async {
                    while !is_cancelled() {
                        tokio::time::sleep(Duration::from_millis(30)).await;
                    }
                } => {
                    return Ok(out);
                }
            };

            let Some(chunk_res) = next_item else { break; };
            let chunk = chunk_res?;
            byte_buf.extend_from_slice(&chunk);

            while let Some(newline_pos) = byte_buf.iter().position(|&b| b == b'\n') {
                let line_bytes: Vec<u8> = byte_buf.drain(..=newline_pos).collect();
                let line = String::from_utf8_lossy(&line_bytes);
                let trimmed = line.trim();
                if trimmed.is_empty() || trimmed.starts_with(':') {
                    continue;
                }
                let data_str = trimmed.strip_prefix("data:").unwrap_or(trimmed).trim();
                if data_str == "[DONE]" {
                    is_done = true;
                    break;
                }
                if let Ok(parsed) = serde_json::from_str::<OpenAiStreamChunk>(data_str) {
                    if let Some(choices) = parsed.choices {
                        for ch in choices {
                            if let Some(delta) = ch.delta {
                                if let Some(text) = delta.content {
                                    if !text.is_empty() {
                                        chunk_callback(&text);
                                        out.content.push_str(&text);
                                    }
                                }
                                if let Some(deltas) = delta.tool_calls {
                                    for d in deltas {
                                        let entry = tool_acc.entry(d.index).or_default();
                                        if let Some(id) = d.id {
                                            entry.id = Some(id);
                                        }
                                        if let Some(func) = d.function {
                                            if let Some(name) = func.name {
                                                entry.name.push_str(&name);
                                            }
                                            if let Some(args) = func.arguments {
                                                entry.arguments_raw.push_str(&args);
                                            }
                                        }
                                    }
                                }
                            }
                            if ch.finish_reason.is_some() {
                                // Continue draining until [DONE] or stream end
                            }
                        }
                    }
                }
            }

            if is_done {
                break;
            }
        }

        for (idx, acc) in tool_acc {
            if acc.name.is_empty() {
                continue;
            }
            let args_val = serde_json::from_str::<serde_json::Value>(&acc.arguments_raw)
                .unwrap_or_else(|_| serde_json::Value::String(acc.arguments_raw));
            out.tool_calls.push(ToolCall {
                id: Some(acc.id.unwrap_or_else(|| format!("call_{}", idx))),
                kind: Some("function".to_string()),
                function: ToolFunctionCall {
                    name: acc.name,
                    arguments: args_val,
                },
            });
        }

        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_custom_system_prompt_persistence_and_reset() {
        let tmp = std::env::temp_dir().join("voice_ai_test_system_prompt.txt");
        let _ = std::fs::remove_file(&tmp);
        std::env::set_var("AI_ASSISTANT_SYSTEM_PROMPT", &tmp);

        assert!(load_effective_system_prompt().contains("Alexa"));
        let res = save_custom_system_prompt("Bạn là trợ lý tùy chỉnh ngắn gọn.");
        assert!(res.is_ok());
        assert_eq!(
            load_effective_system_prompt(),
            "Bạn là trợ lý tùy chỉnh ngắn gọn."
        );

        let reset = reset_custom_system_prompt();
        assert!(reset.is_ok());
        assert!(load_effective_system_prompt().contains("Alexa"));
        let _ = std::fs::remove_file(&tmp);
    }
}
