//! Provider layer.
//!
//! Four cloud providers and one local runtime, behind a single request type and
//! a single event stream. The frontend never sees a request shape difference
//! between them — that is the whole point of this module.
//!
//! Two of them are OpenAI-shaped (OpenAI itself, OpenRouter, and the local
//! llama.cpp server), so they share one implementation with a different base
//! URL. Anthropic and Gemini are different enough to deserve their own files.

pub mod anthropic;
pub mod gemini;
pub mod local_tools;
pub mod openai;

use serde::{Deserialize, Serialize};

/// A message in the conversation history.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Msg {
    pub role: String,
    pub content: String,
    /// Native tool calls from an earlier assistant turn, replayed verbatim.
    #[serde(default)]
    pub tool_calls: Option<serde_json::Value>,
    /// The call a "tool" message answers, where the provider uses ids.
    #[serde(default)]
    pub tool_call_id: Option<String>,
}

/// A tool the model is allowed to call, in JSON Schema form.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    /// JSON Schema object for the arguments.
    pub parameters: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatRequest {
    /// "openai" | "anthropic" | "gemini" | "openrouter" | "local"
    pub provider: String,
    pub model: String,
    pub messages: Vec<Msg>,
    pub system: Option<String>,
    #[serde(default = "default_temperature")]
    pub temperature: f32,
    #[serde(default = "default_max_tokens")]
    pub max_tokens: u32,
    /// Ask the provider for its reasoning, where the provider supports it.
    #[serde(default)]
    pub thinking: bool,
    #[serde(default)]
    pub tools: Vec<ToolSpec>,
    /// For "local", the base URL of the running llama.cpp server.
    #[serde(default)]
    pub base_url: Option<String>,
}

fn default_temperature() -> f32 {
    0.7
}
fn default_max_tokens() -> u32 {
    4096
}

/// One item in the reply stream.
///
/// `Thinking` is separate from `Delta` on purpose. Reasoning is often long,
/// frequently wrong, and never the answer; folding it into the same channel is
/// how you get a chat app that looks like it is rambling.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum StreamEvent {
    Delta {
        text: String,
    },
    Thinking {
        text: String,
    },
    ToolCall {
        id: String,
        name: String,
        arguments: String,
    },
    Usage {
        input_tokens: u64,
        output_tokens: u64,
    },
    Done,
    Error {
        message: String,
    },
}

/// A single SSE frame's payload, already trimmed of the `data:` prefix.
pub struct SseFrame(pub String);

/// Accumulates raw bytes and yields complete SSE frames.
///
/// SSE frames are separated by a blank line. A network read can split anywhere,
/// including mid-frame and mid-UTF-8-character, so the buffer is kept as bytes
/// and only decoded once a full frame is in hand. Decoding each chunk
/// separately is what produces the classic "Ã©" corruption.
#[derive(Default)]
pub struct SseBuffer {
    buf: Vec<u8>,
}

impl SseBuffer {
    pub fn push(&mut self, chunk: &[u8]) -> Vec<SseFrame> {
        self.buf.extend_from_slice(chunk);
        let mut frames = Vec::new();
        // Frames end with \n\n or \r\n\r\n, and the separator itself can be
        // split across two reads.
        while let Some((idx, sep_len)) = find_separator(&self.buf) {
            let raw: Vec<u8> = self.buf.drain(..idx + sep_len).collect();
            let text = String::from_utf8_lossy(&raw[..idx]).to_string();
            for line in text.lines() {
                let line = line.trim_start();
                if let Some(rest) = line.strip_prefix("data:") {
                    frames.push(SseFrame(rest.trim_start().to_string()));
                }
            }
        }
        frames
    }
}

fn find_separator(buf: &[u8]) -> Option<(usize, usize)> {
    for i in 0..buf.len() {
        if buf[i] == b'\n' && buf.get(i + 1) == Some(&b'\n') {
            return Some((i, 2));
        }
        if buf[i] == b'\r'
            && buf.get(i + 1) == Some(&b'\n')
            && buf.get(i + 2) == Some(&b'\r')
            && buf.get(i + 3) == Some(&b'\n')
        {
            return Some((i, 4));
        }
    }
    None
}

pub const SYSTEM_HINT: &str = "You are a coding assistant running inside a desktop app.";

/// Dispatch a request to the right provider implementation.
pub async fn stream_chat(
    req: ChatRequest,
    api_key: &str,
    tx: tokio::sync::mpsc::UnboundedSender<StreamEvent>,
) -> anyhow::Result<()> {
    match req.provider.as_str() {
        "anthropic" => anthropic::stream(req, api_key, tx).await,
        "gemini" => gemini::stream(req, api_key, tx).await,
        "openai" => openai::stream(req, api_key, "https://api.openai.com/v1", tx).await,
        "openrouter" => openai::stream(req, api_key, "https://openrouter.ai/api/v1", tx).await,
        "local" => {
            let base = req
                .base_url
                .clone()
                .unwrap_or_else(|| "http://127.0.0.1:8080/v1".to_string());
            openai::stream(req, "", &base, tx).await
        }
        other => {
            let _ = tx.send(StreamEvent::Error {
                message: format!("unknown provider: {other}"),
            });
            Ok(())
        }
    }
}

/// Providers and their models, for the settings screen.
#[derive(Serialize)]
pub struct ProviderInfo {
    pub id: &'static str,
    pub label: &'static str,
    pub needs_key: bool,
    pub key_url: &'static str,
    pub models: &'static [&'static str],
    pub supports_thinking: bool,
    pub supports_tools: bool,
}

pub fn catalogue() -> Vec<ProviderInfo> {
    vec![
        ProviderInfo {
            id: "openai",
            label: "OpenAI",
            needs_key: true,
            key_url: "https://platform.openai.com/api-keys",
            models: &["gpt-6.2-astra", "gpt-6.2-astra-pro", "gpt-6.2-sol"],
            supports_thinking: true,
            supports_tools: true,
        },
        ProviderInfo {
            id: "anthropic",
            label: "Claude",
            needs_key: true,
            key_url: "https://console.anthropic.com/settings/keys",
            models: &["claude-opus-5-5", "claude-sonnet-5-5", "claude-haiku-5-5"],
            supports_thinking: true,
            supports_tools: true,
        },
        ProviderInfo {
            id: "gemini",
            label: "Gemini",
            needs_key: true,
            key_url: "https://aistudio.google.com/apikey",
            models: &[
                "gemini-3.1-pro-preview",
                "gemini-3.8-flash",
                "gemini-3.5-flash-lite",
            ],
            supports_thinking: true,
            supports_tools: true,
        },
        ProviderInfo {
            id: "openrouter",
            label: "OpenRouter",
            needs_key: true,
            key_url: "https://openrouter.ai/keys",
            models: &[
                "anthropic/claude-opus-5.5",
                "openai/gpt-6.2-astra",
                "google/gemini-4-neon",
                "deepseek/deepseek-v4.1-flash",
            ],
            supports_thinking: true,
            supports_tools: true,
        },
        ProviderInfo {
            id: "local",
            label: "Mote-Code (local)",
            needs_key: false,
            key_url: "https://huggingface.co/SyruneAi/mote-code-1.7b",
            models: &["mote-code-1.7b"],
            // v2 uses the native template: thinking and tools can coexist.
            supports_thinking: true,
            // Tools are enforced by grammar, not requested in the prompt. See
            // providers/local_tools.rs.
            supports_tools: true,
        },
    ]
}

/// The full OpenRouter catalogue. It is fetched rather than hardcoded because
/// OpenRouter ships models weekly; a static list is stale by the next release.
pub async fn openrouter_models() -> Result<Vec<String>, String> {
    let response = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .map_err(|e| e.to_string())?
        .get("https://openrouter.ai/api/v1/models")
        .send()
        .await
        .map_err(|e| format!("could not reach OpenRouter: {e}"))?;
    if !response.status().is_success() {
        return Err(format!("OpenRouter returned {}", response.status()));
    }
    let value: serde_json::Value = response.json().await.map_err(|e| e.to_string())?;
    let mut models: Vec<String> = value
        .get("data")
        .and_then(|v| v.as_array())
        .into_iter()
        .flatten()
        .filter_map(|m| m.get("id").and_then(|v| v.as_str()).map(str::to_string))
        .filter(|id| !id.ends_with(":batch"))
        .collect();
    models.sort();
    models.dedup();
    if models.is_empty() {
        return Err("OpenRouter returned an empty catalogue".into());
    }
    Ok(models)
}
