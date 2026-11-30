//! OpenAI-compatible chat completions.
//!
//! Used for three things: OpenAI itself, OpenRouter, and the local llama.cpp
//! server. All three speak the same shape, so the only differences are the base
//! URL and whether an `Authorization` header is sent.

use super::local_tools::Protocol;
use super::{local_tools, ChatRequest, SseBuffer, StreamEvent};
use anyhow::Context;
use futures_util::StreamExt;
use serde_json::json;

pub async fn stream(
    req: ChatRequest,
    api_key: &str,
    base_url: &str,
    tx: tokio::sync::mpsc::UnboundedSender<StreamEvent>,
) -> anyhow::Result<()> {
    let mut messages: Vec<serde_json::Value> = Vec::new();
    if let Some(system) = &req.system {
        if !system.trim().is_empty() {
            messages.push(json!({ "role": "system", "content": system }));
        }
    }
    for m in &req.messages {
        messages.push(json!({ "role": m.role, "content": m.content }));
    }

    let mut body = json!({
        "model": req.model,
        "messages": messages,
        "stream": true,
        "temperature": req.temperature,
        "max_tokens": req.max_tokens,
    });

    let is_local = !base_url.contains("api.openai.com") && !base_url.contains("openrouter.ai");

    // For the local runner, tools are enforced with a GBNF grammar rather than
    // requested in the prompt. Mote-Code was never trained on tool calls, so
    // asking nicely produces a sentence describing a call; the grammar makes
    // anything that is not a well-formed call structurally impossible.
    let grammar = if is_local {
        local_tools::build(&req.tools)
    } else {
        None
    };

    if is_local {
        // The local runner renders Mote's chat template itself, and that
        // template branches on `enable_thinking`. Grammar-constrained decoding
        // and a reasoning preamble do not mix: the grammar would be applied to
        // the thinking text as well, which either breaks the parse or empties
        // the answer. So reasoning is off whenever a grammar is in play.
        let thinking = req.thinking && grammar.is_none();
        body["chat_template_kwargs"] = json!({ "enable_thinking": thinking });
        if let Some(grammar) = &grammar {
            body["grammar"] = json!(grammar);
        }
    }

    // llama.cpp rejects a request carrying both, with "Cannot use custom grammar
    // constraints with tools". That is reasonable: the grammar already
    // enumerates the tool names, so the `tools` array would be a second,
    // redundant declaration that the server cannot reconcile. A grammar implies
    // the tool list; it never accompanies one.
    if grammar.is_none() && !req.tools.is_empty() {
        body["tools"] = json!(req
            .tools
            .iter()
            .map(|t| json!({
                "type": "function",
                "function": {
                    "name": t.name,
                    "description": t.description,
                    "parameters": t.parameters,
                }
            }))
            .collect::<Vec<_>>());
    }

    let url = format!("{}/chat/completions", base_url.trim_end_matches('/'));
    let mut request = reqwest::Client::new()
        .post(&url)
        .header("Content-Type", "application/json")
        .json(&body);

    // The local server takes no key. Sending "Bearer " would be a 401 on some
    // builds and a lint error on the rest.
    if !api_key.is_empty() {
        request = request.header("Authorization", format!("Bearer {api_key}"));
    }
    if base_url.contains("openrouter.ai") {
        // OpenRouter attributes traffic with these; they are optional but the
        // dashboard is empty without them.
        request = request
            .header("HTTP-Referer", "https://syrune.com")
            .header("X-Title", "Syrune");
    }

    let response = request
        .send()
        .await
        .context("request failed before any response")?;

    if !response.status().is_success() {
        let status = response.status();
        let text = response.text().await.unwrap_or_default();
        let _ = tx.send(StreamEvent::Error {
            message: friendly_error(status.as_u16(), &text),
        });
        return Ok(());
    }

    let mut sse = SseBuffer::default();
    let mut stream = response.bytes_stream();
    // Tool calls arrive spread across frames keyed by index; the id and name
    // come once and the arguments accumulate as a string fragment stream.
    let mut tool_calls: std::collections::BTreeMap<u64, (String, String, String)> =
        std::collections::BTreeMap::new();

    // With a grammar the reply is one of two tagged frames, and the tags can be
    // split across chunks, so it needs an incremental parser rather than a
    // straight pass-through.
    let mut protocol = Protocol::default();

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
            if frame.0 == "[DONE]" {
                continue;
            }
            let Ok(value) = serde_json::from_str::<serde_json::Value>(&frame.0) else {
                continue;
            };
            let Some(choice) = value.get("choices").and_then(|c| c.get(0)) else {
                continue;
            };
            let delta = choice.get("delta").cloned().unwrap_or(json!({}));

            // Reasoning shows up under different keys depending on the backend:
            // `reasoning` on OpenRouter, `reasoning_content` on several
            // self-hosted servers.
            for key in ["reasoning", "reasoning_content"] {
                if let Some(thought) = delta.get(key).and_then(|v| v.as_str()) {
                    if !thought.is_empty() {
                        let _ = tx.send(StreamEvent::Thinking {
                            text: thought.to_string(),
                        });
                    }
                }
            }

            if let Some(text) = delta.get("content").and_then(|v| v.as_str()) {
                if !text.is_empty() {
                    if grammar.is_some() {
                        let parsed = protocol.push(text);
                        if !parsed.text.is_empty() {
                            let _ = tx.send(StreamEvent::Delta { text: parsed.text });
                        }
                        if let Some(call) = parsed.call {
                            let _ = tx.send(local_tools::into_event(call));
                        }
                        if parsed.malformed {
                            let _ = tx.send(StreamEvent::Error {
                                message: "The model started a tool call but the arguments \
                                          were not valid JSON. Nothing was run."
                                    .to_string(),
                            });
                        }
                    } else {
                        let _ = tx.send(StreamEvent::Delta {
                            text: text.to_string(),
                        });
                    }
                }
            }

            if let Some(calls) = delta.get("tool_calls").and_then(|v| v.as_array()) {
                for call in calls {
                    let index = call.get("index").and_then(|v| v.as_u64()).unwrap_or(0);
                    let entry = tool_calls.entry(index).or_default();
                    if let Some(id) = call.get("id").and_then(|v| v.as_str()) {
                        entry.0 = id.to_string();
                    }
                    if let Some(function) = call.get("function") {
                        if let Some(name) = function.get("name").and_then(|v| v.as_str()) {
                            entry.1.push_str(name);
                        }
                        if let Some(args) = function.get("arguments").and_then(|v| v.as_str()) {
                            entry.2.push_str(args);
                        }
                    }
                }
            }

            if let Some(usage) = value.get("usage") {
                let input = usage
                    .get("prompt_tokens")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0);
                let output = usage
                    .get("completion_tokens")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0);
                if input > 0 || output > 0 {
                    let _ = tx.send(StreamEvent::Usage {
                        input_tokens: input,
                        output_tokens: output,
                    });
                }
            }
        }
    }

    // Flush anything the protocol parser was still holding, so a call whose
    // closing tag arrived in the last chunk is not dropped.
    if grammar.is_some() {
        let tail = protocol.finish();
        if !tail.text.is_empty() {
            let _ = tx.send(StreamEvent::Delta { text: tail.text });
        }
        if let Some(call) = tail.call {
            let _ = tx.send(local_tools::into_event(call));
        }
    }

    for (_index, (id, name, arguments)) in tool_calls {
        if !name.is_empty() {
            let _ = tx.send(StreamEvent::ToolCall {
                id: if id.is_empty() {
                    format!("call_{}", uuid::Uuid::new_v4())
                } else {
                    id
                },
                name,
                arguments,
            });
        }
    }

    let _ = tx.send(StreamEvent::Done);
    Ok(())
}

/// Turn a provider error body into something a person can act on.
///
/// Anthropic returns `{"error":{"message":...}}`, OpenAI the same, and some
/// gateways return a bare string. Printing the raw JSON is what makes these
/// errors unreadable in most clients.
pub fn friendly_error(status: u16, body: &str) -> String {
    let detail = serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|v| {
            v.get("error")
                .and_then(|e| e.get("message"))
                .or_else(|| v.get("message"))
                .and_then(|m| m.as_str().map(|s| s.to_string()))
        })
        .unwrap_or_else(|| body.chars().take(300).collect());

    match status {
        401 | 403 => format!("Authentication failed ({status}). Check the API key in Settings.\n\n{detail}"),
        404 => format!("Model or endpoint not found ({status}). The model id may have changed.\n\n{detail}"),
        429 => format!("Rate limited ({status}). Wait a moment and try again.\n\n{detail}"),
        500..=599 => format!("The provider had a server error ({status}). This is not your configuration.\n\n{detail}"),
        _ => format!("Request failed ({status}).\n\n{detail}"),
    }
}
