//! Syrune — Tauri command surface.
//!
//! The frontend is a renderer: it holds no keys, touches no files, and runs no
//! commands. Everything crosses this boundary as an intent, and the calls below
//! decide whether the intent is allowed.
//!
//! The agent loop lives in the frontend on purpose. A tool call has to be shown
//! to the user before it runs, and threading "ask a human, wait for a click"
//! through Rust means modelling a UI state machine in two languages at once.
//! Rust does the parts that must not be skipped: path confinement, the shell
//! blocklist, key storage, and the actual network calls.

pub mod local;
pub mod providers;
pub mod secrets;
pub mod store;
pub mod tools;

use providers::{ChatRequest, StreamEvent};
use serde::Serialize;
use std::collections::HashSet;
use std::sync::Mutex;
use tauri::{Emitter, Manager, State};

#[derive(Default)]
struct AppState {
    /// Streams the user has cancelled, checked between chunks.
    cancelled: Mutex<HashSet<String>>,
    local: local::LocalState,
}

#[derive(Serialize, Clone)]
struct ChatEvent {
    stream_id: String,
    #[serde(flatten)]
    event: StreamEvent,
}

// ---------------------------------------------------------------- providers --

#[tauri::command]
fn list_providers() -> Vec<providers::ProviderInfo> {
    providers::catalogue()
}

#[tauri::command]
fn tool_specs() -> Vec<providers::ToolSpec> {
    tools::specs()
}

// ------------------------------------------------------------------ secrets --

#[tauri::command]
fn set_api_key(provider: String, key: String) -> Result<(), String> {
    secrets::set(&provider, &key)
}

#[tauri::command]
fn delete_api_key(provider: String) -> Result<(), String> {
    secrets::delete(&provider)
}

#[tauri::command]
fn key_status() -> Vec<KeyStatus> {
    providers::catalogue()
        .into_iter()
        .map(|p| KeyStatus {
            provider: p.id.to_string(),
            has_key: secrets::has(p.id),
            masked: secrets::masked(p.id),
        })
        .collect()
}

#[derive(Serialize)]
struct KeyStatus {
    provider: String,
    has_key: bool,
    masked: Option<String>,
}

// ----------------------------------------------------------------- settings --

#[tauri::command]
fn get_settings() -> store::Settings {
    store::load_settings()
}

#[tauri::command]
fn set_settings(settings: store::Settings) -> Result<(), String> {
    // A project root that no longer exists would make every tool call fail with
    // a confusing message later; catch it at the point the user set it.
    if let Some(root) = &settings.project_root {
        if !root.is_empty() {
            store::validate_project_root(root)?;
        }
    }
    store::save_settings(&settings)
}

#[tauri::command]
fn validate_project_root(path: String) -> Result<String, String> {
    store::validate_project_root(&path)
}

// ------------------------------------------------------------ conversations --

#[tauri::command]
fn list_conversations() -> Result<Vec<store::Conversation>, String> {
    store::list_conversations()
}

#[tauri::command]
fn load_conversation(id: String) -> Result<store::Conversation, String> {
    store::load_conversation(&id)
}

#[tauri::command]
fn save_conversation(conversation: store::Conversation) -> Result<(), String> {
    store::save_conversation(&conversation)
}

#[tauri::command]
fn delete_conversation(id: String) -> Result<(), String> {
    store::delete_conversation(&id)
}

#[tauri::command]
fn search_conversations(query: String) -> Result<Vec<store::Conversation>, String> {
    store::search_conversations(&query)
}

// -------------------------------------------------------------------- chat --

/// Start a streamed completion.
///
/// Returns immediately; the reply arrives as `chat:event` events carrying the
/// same `stream_id`, so several conversations can stream at once without their
/// tokens interleaving.
#[tauri::command]
async fn stream_chat(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    stream_id: String,
    request: ChatRequest,
) -> Result<(), String> {
    state.cancelled.lock().unwrap().remove(&stream_id);

    // The local provider needs no key; anything else needs one before we start,
    // so the failure is "add a key" rather than an empty stream.
    let key = if request.provider == "local" {
        String::new()
    } else {
        secrets::get(&request.provider)?
            .ok_or_else(|| format!("No API key saved for {}.", request.provider))?
    };

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<StreamEvent>();
    let app_for_task = app.clone();
    let id_for_task = stream_id.clone();

    tauri::async_runtime::spawn(async move {
        if let Err(error) = providers::stream_chat(request, &key, tx.clone()).await {
            // `{error}` on an anyhow::Error prints only the outermost context.
            // `{error:#}` prints the whole chain, so the underlying cause
            // ("tcp connect error: Connection refused") actually reaches the
            // screen instead of being swallowed.
            let _ = tx.send(StreamEvent::Error {
                message: format!("{error:#}"),
            });
        }

        while let Some(event) = rx.recv().await {
            let is_terminal = matches!(event, StreamEvent::Done | StreamEvent::Error { .. });
            let _ = app_for_task.emit(
                "chat:event",
                ChatEvent {
                    stream_id: id_for_task.clone(),
                    event,
                },
            );
            if is_terminal {
                break;
            }
        }
    });

    Ok(())
}

#[tauri::command]
fn cancel_stream(state: State<'_, AppState>, stream_id: String) {
    state.cancelled.lock().unwrap().insert(stream_id);
}

/// Execute one tool call. The frontend calls this only after the user has
/// approved the call, and passes the arguments the model produced.
#[tauri::command]
async fn run_tool(
    name: String,
    arguments: serde_json::Value,
) -> Result<tools::ToolOutcome, String> {
    let settings = store::load_settings();
    let root = settings
        .project_root
        .as_ref()
        .filter(|p| !p.is_empty())
        .map(std::path::PathBuf::from);

    let invocation = tools::ToolInvocation { name, arguments };
    Ok(tools::invoke(root.as_deref(), &invocation).await)
}

// ------------------------------------------------------------- local model --

#[tauri::command]
async fn local_status(
    state: State<'_, AppState>,
    model: String,
) -> Result<local::LocalStatus, String> {
    local::status(&state.local, &model).await
}

/// Download the GGUF weights, emitting `local:progress` as it goes.
#[tauri::command]
async fn local_download(app: tauri::AppHandle, model: String) -> Result<String, String> {
    let url = local::model_url(&model).ok_or_else(|| {
        "This model is local-only in this build; no download URL is available.".to_string()
    })?;
    let destination = local::model_path(&model)?;
    let app_for_task = app.clone();
    let total_written = local::download(url, &destination, move |written, total| {
        // Throttling is left to the frontend; the event is cheap and the
        // frontend coalesces with requestAnimationFrame.
        let _ = app_for_task.emit(
            "local:progress",
            serde_json::json!({ "written": written, "total": total }),
        );
    })
    .await?;
    Ok(format!("{total_written}"))
}

#[tauri::command]
async fn local_start(state: State<'_, AppState>, model: String) -> Result<String, String> {
    local::start(&state.local, &model).await
}

#[tauri::command]
async fn local_stop(state: State<'_, AppState>) -> Result<(), String> {
    local::stop(&state.local).await
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .manage(AppState::default())
        .invoke_handler(tauri::generate_handler![
            list_providers,
            tool_specs,
            set_api_key,
            delete_api_key,
            key_status,
            get_settings,
            set_settings,
            validate_project_root,
            list_conversations,
            load_conversation,
            save_conversation,
            delete_conversation,
            search_conversations,
            stream_chat,
            cancel_stream,
            run_tool,
            local_status,
            local_download,
            local_start,
            local_stop,
        ])
        .setup(|app| {
            // Close the local model server when the window goes away, or it
            // outlives the app and holds the port.
            let handle = app.handle().clone();
            if let Some(window) = app.get_webview_window("main") {
                window.on_window_event(move |event| {
                    if let tauri::WindowEvent::Destroyed = event {
                        let state = handle.state::<AppState>();
                        tauri::async_runtime::block_on(async {
                            let _ = local::stop(&state.local).await;
                        });
                    }
                });
            }
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running Syrune");
}
