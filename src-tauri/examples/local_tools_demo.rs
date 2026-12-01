//! End-to-end check of grammar-constrained tool calling.
//!
//! Runs the real provider code against a real llama-server: the same grammar
//! builder, the same SSE reader, the same protocol parser the app uses. If this
//! prints a `ToolCall`, the app will run a tool.
//!
//!   cargo run --example local_tools_demo
//!
//! Requires llama-server on 127.0.0.1:8973 with the Mote GGUF loaded. It is an
//! example rather than a test because it needs that process, and a unit test
//! that silently skips when a server is missing is a test that never runs.

use syrune_lib::providers::{self, ChatRequest, Msg, StreamEvent};

const SERVER: &str = "http://127.0.0.1:8973/v1";

fn request(question: &str) -> ChatRequest {
    ChatRequest {
        provider: "local".to_string(),
        model: "mote-code-2-1.7b".to_string(),
        messages: vec![Msg {
            role: "user".to_string(),
            content: question.to_string(),
            tool_calls: None,
            tool_call_id: None,
        }],
        system: Some(
            "You are Mote-Code, a coding assistant running locally. You have tools over one \
             project folder. Call a tool when it would tell you something you do not already know; \
             otherwise answer directly."
                .to_string(),
        ),
        temperature: 0.2,
        max_tokens: 300,
        thinking: false,
        tools: syrune_lib::tools::specs(),
        base_url: Some(SERVER.to_string()),
    }
}

async fn run(question: &str) -> (String, Vec<StreamEvent>) {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let req = request(question);
    tokio::spawn(async move {
        let _ = providers::stream_chat(req, "", tx).await;
    });

    let mut text = String::new();
    let mut events = Vec::new();
    while let Some(event) = rx.recv().await {
        match &event {
            StreamEvent::Delta { text: chunk } => text.push_str(chunk),
            StreamEvent::Done => break,
            other => events.push(other.clone()),
        }
    }
    (text, events)
}

#[tokio::main]
async fn main() {
    let cases = [
        ("read main.py and tell me what it does", "tool"),
        ("list the files in this folder", "tool"),
        (
            "explain what a database index is, in two sentences",
            "either",
        ),
        ("write a python function that reverses a word", "either"),
    ];

    let mut calls = 0;
    for (question, expected) in cases {
        let (text, events) = run(question).await;
        println!("\nQ: {question}   (expected: {expected})");

        let mut printed = false;
        for event in &events {
            if let StreamEvent::ToolCall {
                name, arguments, ..
            } = event
            {
                calls += 1;
                println!("   TOOL CALL  {name}({arguments})");
                printed = true;
            }
            if let StreamEvent::Error { message } = event {
                println!("   ERROR      {message}");
                printed = true;
            }
        }
        if !printed {
            let preview: String = text.chars().take(140).collect();
            println!("   answer     {}", preview.replace('\n', " "));
        }
        if !text.is_empty() && printed {
            let preview: String = text.chars().take(100).collect();
            println!("   + prose    {}", preview.replace('\n', " "));
        }
    }

    println!("\n{calls} tool call(s) surfaced as structured events.");
    if calls == 0 {
        println!("No structured calls — the app would have nothing to execute.");
        std::process::exit(1);
    }
}
