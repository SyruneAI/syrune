//! Google Gemini via `streamGenerateContent`.
//!
//! Gemini puts the key in the query string, nests text under
//! `candidates[0].content.parts[]`, and marks reasoning parts with
//! `"thought": true`. Function calls arrive whole rather than as a partial
//! string stream, which is why this file is shorter than the other two.

use super::{ChatRequest, SseBuffer, StreamEvent};
use futures_util::StreamExt;
use serde_json::json;

pub async fn stream(
    req: ChatRequest,
    api_key: &str,
    tx: tokio::sync::mpsc::UnboundedSender<StreamEvent>,
) -> anyhow::Result<()> {
    let contents: Vec<serde_json::Value> = req
        .messages
        .iter()
        .filter(|m| m.role != "system")
        .map(|m| {
            // Gemini only knows "user" and "model".
            let role = if m.role == "assistant" {
                "model"
            } else {
                "user"
            };
            json!({ "role": role, "parts": [{ "text": m.content }] })
        })
        .collect();

    let mut body = json!({
        "contents": contents,
        "generationConfig": {
            "temperature": req.temperature,
            "maxOutputTokens": req.max_tokens,
        },
    });

    if let Some(system) = &req.system {
        if !system.trim().is_empty() {
            body["systemInstruction"] = json!({ "parts": [{ "text": system }] });
        }
    }

    if !req.tools.is_empty() {
        body["tools"] = json!([{
            "functionDeclarations": req.tools.iter().map(|t| json!({
                "name": t.name,
                "description": t.description,
                "parameters": t.parameters,
            })).collect::<Vec<_>>()
        }]);
    }

    let url = format!(
        "https://generativelanguage.googleapis.com/v1beta/models/{}:streamGenerateContent?alt=sse&key={}",
        req.model,
        percent_encoding::utf8_percent_encode(api_key, percent_encoding::NON_ALPHANUMERIC)
    );

    let response = reqwest::Client::new()
        .post(&url)
        .header("Content-Type", "application/json")
        .json(&body)
        .send()
        .await
        .map_err(|e| anyhow::anyhow!(super::openai::transport_error(&url, e)))?;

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

            let Some(candidate) = value.get("candidates").and_then(|c| c.get(0)) else {
                continue;
            };

            if let Some(parts) = candidate
                .get("content")
                .and_then(|c| c.get("parts"))
                .and_then(|p| p.as_array())
            {
                for part in parts {
                    let is_thought = part
                        .get("thought")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    if let Some(text) = part.get("text").and_then(|v| v.as_str()) {
                        if !text.is_empty() {
                            if is_thought {
                                let _ = tx.send(StreamEvent::Thinking {
                                    text: text.to_string(),
                                });
                            } else {
                                let _ = tx.send(StreamEvent::Delta {
                                    text: text.to_string(),
                                });
                            }
                        }
                    }
                    if let Some(call) = part.get("functionCall") {
                        let name = call
                            .get("name")
                            .and_then(|v| v.as_str())
                            .unwrap_or_default()
                            .to_string();
                        if !name.is_empty() {
                            let args = call
                                .get("args")
                                .map(|a| a.to_string())
                                .unwrap_or_else(|| "{}".to_string());
                            let _ = tx.send(StreamEvent::ToolCall {
                                id: format!("call_{}", uuid::Uuid::new_v4()),
                                name,
                                arguments: args,
                            });
                        }
                    }
                }
            }

            if let Some(usage) = value.get("usageMetadata") {
                let input = usage
                    .get("promptTokenCount")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0);
                let output = usage
                    .get("candidatesTokenCount")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0);
                if input > 0 || output > 0 {
                    let _ = tx.send(StreamEvent::Usage {
                        input_tokens: input,
                        output_tokens: output,
                    });
                }
            }

            if let Some(reason) = candidate.get("finishReason").and_then(|v| v.as_str()) {
                if reason != "STOP" && reason != "FINISH_REASON_UNSPECIFIED" {
                    // SAFETY, RECITATION and friends are not fatal, but silence
                    // about them is how a truncated answer looks like a bug.
                    let _ = tx.send(StreamEvent::Thinking {
                        text: format!("\n[stopped: {reason}]"),
                    });
                }
            }
        }
    }

    let _ = tx.send(StreamEvent::Done);
    Ok(())
}
