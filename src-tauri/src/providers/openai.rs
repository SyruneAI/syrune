//! OpenAI-compatible chat completions.
//!
//! Used for three things: OpenAI itself, OpenRouter, and the local llama.cpp
//! server. All three speak the same shape, so the only differences are the base
//! URL and whether an `Authorization` header is sent.

use super::local_tools::Protocol;
use super::{local_tools, ChatRequest, SseBuffer, StreamEvent};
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
        let mut message = json!({ "role": m.role, "content": m.content });
        if let Some(calls) = &m.tool_calls {
            message["tool_calls"] = calls.clone();
        }
        if let Some(id) = &m.tool_call_id {
            message["tool_call_id"] = json!(id);
        }
        messages.push(message);
    }

    let mut body = json!({
        "model": req.model,
        "messages": messages,
        "stream": true,
        "temperature": req.temperature,
        "max_tokens": req.max_tokens,
    });

    let is_local = !base_url.contains("api.openai.com") && !base_url.contains("openrouter.ai");

    // v2 uses the template's native tool format, not a GBNF grammar.
    //
    // The grammar existed because v1 was never trained on tool calls: it made a
    // malformed call impossible by constraining every token. That constraint has
    // a cost — it also constrains reasoning, so thinking and tools could not be
    // used together. LFM3 was post-trained on both, and v2 keeps that ability,
    // so the grammar is no longer the right tool. `llama-server` needs `--jinja`
    // for this path (see local.rs).
    let grammar: Option<String> = None;

    if is_local {
        body["chat_template_kwargs"] = json!({ "enable_thinking": req.thinking });
    }

    if !req.tools.is_empty() {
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
        .map_err(|e| anyhow::anyhow!(transport_error(&url, e)))?;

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

            // llama.cpp's reasoning parser puts the trace in its own field.
            // Without this the model's thinking is dropped even though it was
            // paid for in tokens, and the UI's collapsible channel stays empty.
            if let Some(text) = delta
                .get("reasoning_content")
                .or_else(|| delta.get("reasoning"))
                .and_then(|v| v.as_str())
            {
                if !text.is_empty() {
                    let _ = tx.send(StreamEvent::Thinking {
                        text: text.to_string(),
                    });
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

/// Turn a transport failure into something a person can act on.
///
/// The first version of this was `.context("request failed before any response")`,
/// which is the least useful sentence in the app: it does not say which endpoint
/// was being called, what went wrong, or what to do. The reason it was so bare
/// is that `anyhow`'s `Display` prints only the outermost context — the actual
/// cause ("tcp connect error: Connection refused") sits in the chain and never
/// reached the screen.
///
/// The common case is worth naming outright: the local provider is the default,
/// and its server is a separate process the user has to start. "Nothing is
/// listening on 8973" is a start-up step, not a mystery.
/// A URL with its query string removed, safe to show or log.
///
/// Gemini puts the API key in the query string — `?alt=sse&key=AIza...` — so
/// any URL from that provider is a credential. `reqwest`'s own error Display
/// appends " for url ({url})", which is how a key reaches a screenshot.
///
/// Truncating at the `?` keeps the part that identifies the endpoint
/// (`/v1beta/models/gemini-2.5-pro:streamGenerateContent`) and drops everything
/// that could be a secret. Doing it here rather than at each call site means it
/// cannot be forgotten when a provider is added.
pub fn redact_url(url: &str) -> String {
    match url.split_once('?') {
        Some((base, _query)) => format!("{base}?…"),
        None => url.to_string(),
    }
}

pub fn transport_error(url: &str, error: reqwest::Error) -> String {
    let url = redact_url(url);
    let is_local = url.contains("127.0.0.1") || url.contains("localhost");
    let mut message = format!("Could not reach {url}\n\n");

    if error.is_connect() {
        if is_local {
            message.push_str(
                "Nothing is listening on that port. The local model runs as a separate \
                 process, so it has to be started before it can answer:\n\n  \
                 • Open Settings in the app and press Start, or\n  \
                 • run it yourself:\n\n      \
                 llama-server --model mote-code-1.7b-Q4_K_M.gguf --port 8973 --ctx-size 8192\n\n\
                 To use OpenAI, Claude, Gemini or OpenRouter instead, change the provider \
                 in Settings and add an API key.",
            );
        } else {
            message.push_str(
                "The connection was refused or the host did not resolve. Check your \
                 network connection, then your API key.",
            );
        }
    } else if error.is_timeout() {
        message.push_str(
            "The request timed out. The provider may be slow, or something on the \
             network is dropping it.",
        );
    } else if error.is_decode() {
        message.push_str("The reply could not be parsed. This is usually a provider-side change.");
    } else if error.is_body() {
        message.push_str("The connection dropped part-way through the reply.");
    } else {
        message.push_str("The request did not complete.");
    }

    // `without_url` strips the URL before display. reqwest's Display writes
    // " for url ({url})", and the Gemini endpoint carries the API key in its
    // query string — so printing the raw error would put the key on screen.
    // That matters here more than usual: the obvious next step after an error
    // is to screenshot it and ask someone, which is how a key escapes.
    message.push_str(&format!("\n\nUnderlying error: {}", error.without_url()));
    message
}

/// Turn a provider error *body* into something a person can act on.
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

#[cfg(test)]
mod error_message_tests {
    use super::redact_url;

    #[test]
    fn a_query_string_never_survives_redaction() {
        // The exact shape of the Gemini endpoint.
        let url = "https://generativelanguage.googleapis.com/v1beta/models/gemini-2.5-pro\
                   :streamGenerateContent?alt=sse&key=AIzaSyTHIS_IS_THE_SECRET";
        let safe = redact_url(url);
        assert!(
            !safe.contains("AIzaSyTHIS_IS_THE_SECRET"),
            "the API key survived redaction: {safe}"
        );
        assert!(
            safe.contains("gemini-2.5-pro"),
            "redaction removed too much to be useful: {safe}"
        );
    }

    #[test]
    fn a_url_without_a_query_is_unchanged() {
        let url = "https://api.openai.com/v1/chat/completions";
        assert_eq!(redact_url(url), url);
    }

    #[test]
    fn a_bare_host_with_a_port_survives() {
        // The local provider's URL must stay readable, since the error tells the
        // user which port is not listening.
        let url = "http://127.0.0.1:8973/v1/chat/completions";
        assert_eq!(redact_url(url), url);
    }
}
