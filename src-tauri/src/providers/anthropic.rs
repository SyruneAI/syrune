//! Anthropic Messages API.
//!
//! Different enough from OpenAI to be worth its own file: the system prompt is a
//! top-level field rather than a message, the auth header is `x-api-key`, and
//! extended thinking is a `thinking` block with its own token budget.

use super::{ChatRequest, SseBuffer, StreamEvent};
use futures_util::StreamExt;
use serde_json::json;

/// Named so the error message can say which endpoint failed.
const API_URL: &str = "https://api.anthropic.com/v1/messages";

pub async fn stream(
    req: ChatRequest,
    api_key: &str,
    tx: tokio::sync::mpsc::UnboundedSender<StreamEvent>,
) -> anyhow::Result<()> {
    let messages: Vec<serde_json::Value> = req
        .messages
        .iter()
        .filter(|m| m.role != "system")
        .map(|m| json!({ "role": m.role, "content": m.content }))
        .collect();

    let mut body = json!({
        "model": req.model,
        "messages": messages,
        "max_tokens": req.max_tokens,
        "stream": true,
        "temperature": req.temperature,
    });

    if let Some(system) = &req.system {
        if !system.trim().is_empty() {
            body["system"] = json!(system);
        }
    }

    if req.thinking {
        // Extended thinking requires a budget below max_tokens, and the API
        // rejects temperature != 1 while it is on.
        let budget = (req.max_tokens / 2).max(1024);
        body["thinking"] = json!({ "type": "enabled", "budget_tokens": budget });
        body["max_tokens"] = json!(req.max_tokens.max(budget + 1024));
        body.as_object_mut().unwrap().remove("temperature");
    }

    if !req.tools.is_empty() {
        body["tools"] = json!(req
            .tools
            .iter()
            .map(|t| json!({
                "name": t.name,
                "description": t.description,
                "input_schema": t.parameters,
            }))
            .collect::<Vec<_>>());
    }

    let response = reqwest::Client::new()
        .post(API_URL)
        .header("x-api-key", api_key)
        .header("anthropic-version", "2023-06-01")
        .header("Content-Type", "application/json")
        .json(&body)
        .send()
        .await
        .map_err(|e| anyhow::anyhow!(super::openai::transport_error(API_URL, e)))?;

    if !response.status().is_success() {
        let status = response.status();
        let text = response.text().await.unwrap_or_default();
        let _ = tx.send(StreamEvent::Error {
            message: super::openai::friendly_error(status.as_u16(), &text),
        });
        return Ok(());
    }

    let mut sse = SseBuffer::default();
    let mut stream = response.bytes_stream();
    // Tool input arrives as a partial JSON string stream keyed by block index.
    let mut tool_blocks: std::collections::BTreeMap<u64, (String, String, String)> =
        std::collections::BTreeMap::new();

    while let Some(chunk) = stream.next().await {
        let chunk = match chunk {
            Ok(c) => c,
            Err(e) => {
                let _ = tx.send(StreamEvent::Error {
                    message: format!("stream interrupted: {e}"),
                });
                break;
            }
        };
        for frame in sse.push(&chunk) {
            let Ok(value) = serde_json::from_str::<serde_json::Value>(&frame.0) else {
                continue;
            };
            let kind = value.get("type").and_then(|v| v.as_str()).unwrap_or("");

            match kind {
                "content_block_start" => {
                    let index = value.get("index").and_then(|v| v.as_u64()).unwrap_or(0);
                    if let Some(block) = value.get("content_block") {
                        if block.get("type").and_then(|v| v.as_str()) == Some("tool_use") {
                            let id = block
                                .get("id")
                                .and_then(|v| v.as_str())
                                .unwrap_or_default()
                                .to_string();
                            let name = block
                                .get("name")
                                .and_then(|v| v.as_str())
                                .unwrap_or_default()
                                .to_string();
                            tool_blocks.insert(index, (id, name, String::new()));
                        }
                    }
                }
                "content_block_delta" => {
                    let index = value.get("index").and_then(|v| v.as_u64()).unwrap_or(0);
                    let Some(delta) = value.get("delta") else {
                        continue;
                    };
                    match delta.get("type").and_then(|v| v.as_str()) {
                        Some("text_delta") => {
                            if let Some(text) = delta.get("text").and_then(|v| v.as_str()) {
                                let _ = tx.send(StreamEvent::Delta {
                                    text: text.to_string(),
                                });
                            }
                        }
                        Some("thinking_delta") => {
                            if let Some(text) = delta.get("thinking").and_then(|v| v.as_str()) {
                                let _ = tx.send(StreamEvent::Thinking {
                                    text: text.to_string(),
                                });
                            }
                        }
                        Some("input_json_delta") => {
                            if let Some(partial) =
                                delta.get("partial_json").and_then(|v| v.as_str())
                            {
                                if let Some(entry) = tool_blocks.get_mut(&index) {
                                    entry.2.push_str(partial);
                                }
                            }
                        }
                        _ => {}
                    }
                }
                "message_delta" => {
                    if let Some(usage) = value.get("usage") {
                        let output = usage
                            .get("output_tokens")
                            .and_then(|v| v.as_u64())
                            .unwrap_or(0);
                        if output > 0 {
                            let _ = tx.send(StreamEvent::Usage {
                                input_tokens: 0,
                                output_tokens: output,
                            });
                        }
                    }
                }
                "error" => {
                    let message = value
                        .get("error")
                        .and_then(|e| e.get("message"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("unknown error")
                        .to_string();
                    let _ = tx.send(StreamEvent::Error { message });
                }
                _ => {}
            }
        }
    }

    for (_index, (id, name, arguments)) in tool_blocks {
        if !name.is_empty() {
            let _ = tx.send(StreamEvent::ToolCall {
                id: if id.is_empty() {
                    format!("toolu_{}", uuid::Uuid::new_v4())
                } else {
                    id
                },
                name,
                arguments: if arguments.is_empty() {
                    "{}".to_string()
                } else {
                    arguments
                },
            });
        }
    }

    let _ = tx.send(StreamEvent::Done);
    Ok(())
}
