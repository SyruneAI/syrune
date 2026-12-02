//! Running Mote-Code on this machine.
//!
//! Two things have to exist before the app can offer a local model: a quantised
//! weight file (GGUF) and an inference binary (`llama-server`). Neither is
//! bundled here. The binary is fetched from the llama.cpp release for the
//! current platform; the weights come from HuggingFace. Both downloads report
//! progress and can be cancelled.
//!
//! When the server is up it speaks the OpenAI chat-completions API, so the
//! provider layer treats it exactly like a cloud provider — with URL
//! `http://127.0.0.1:<port>/v1` and no API key.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use tokio::io::AsyncWriteExt;
use tokio::process::{Child, Command};
use tokio::sync::Mutex;

/// The quantised weights the app downloads by default.
///
/// Q4_K_M is the usual sweet spot: about a gigabyte for a 1.7B model, and
/// noticeably better than Q4_0 at the same size.
pub const MODEL_V16: &str = "mote-code-1.7b-Q4_K_M.gguf";
pub const MODEL_V5E: &str = "mote-code-v5e-1.7b-Q4_K_M.gguf";
pub const DEFAULT_MODEL: &str = "mote-code-v5e";

pub fn model_file(model: &str) -> &'static str {
    match model {
        "mote-code-v16" | "mote-code-1.7b" => MODEL_V16,
        _ => MODEL_V5E,
    }
}

/// v5e is local-only in this build; v16 has a public GGUF repository.
pub fn model_url(model: &str) -> Option<&'static str> {
    match model {
        "mote-code-v16" | "mote-code-1.7b" =>
            Some("https://huggingface.co/SyruneAi/mote-code-1.7b-GGUF/resolve/main/mote-code-1.7b-Q4_K_M.gguf"),
        _ => None,
    }
}

/// Port the local server binds to. Off the beaten path so it does not collide
/// with common dev servers.
pub const LOCAL_PORT: u16 = 8973;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalStatus {
    pub model_present: bool,
    pub model_path: Option<String>,
    pub model_bytes: u64,
    pub runner_present: bool,
    pub runner_path: Option<String>,
    pub running: bool,
    pub base_url: String,
    pub model_url: String,
    pub runner_hint: String,
}

fn bin_dir() -> Result<PathBuf, String> {
    let dir = super::store::data_dir()?.join("bin");
    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    Ok(dir)
}

fn models_dir() -> Result<PathBuf, String> {
    let dir = super::store::data_dir()?.join("models");
    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    Ok(dir)
}

pub fn model_path(model: &str) -> Result<PathBuf, String> {
    Ok(models_dir()?.join(model_file(model)))
}

/// Find a usable `llama-server`.
///
/// Order matters: a copy in our own bin directory wins over one on PATH, because
/// that is the one the app installed and knows the version of.
///
/// The extra directories are not redundant. An app launched from Finder or the
/// Start menu inherits a minimal PATH — on macOS that is `/usr/bin:/bin:/usr/sbin:/sbin`,
/// with no `/opt/homebrew/bin` — so `which` alone reports "not installed" for a
/// binary the user installed and can run from a terminal. This is the single
/// most common way a Tauri app fails to find a system tool.
pub fn find_runner() -> Option<PathBuf> {
    let name = if cfg!(windows) {
        "llama-server.exe"
    } else {
        "llama-server"
    };

    if let Ok(dir) = bin_dir() {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }

    if let Ok(found) = which::which(name) {
        return Some(found);
    }

    let mut candidates: Vec<PathBuf> = Vec::new();
    if cfg!(target_os = "macos") {
        candidates.push(PathBuf::from("/opt/homebrew/bin").join(name));
        candidates.push(PathBuf::from("/usr/local/bin").join(name));
    } else if cfg!(target_os = "linux") {
        candidates.push(PathBuf::from("/usr/local/bin").join(name));
        candidates.push(PathBuf::from("/usr/bin").join(name));
        candidates.push(PathBuf::from("/snap/bin").join(name));
    }
    if let Some(home) = dirs::home_dir() {
        candidates.push(home.join(".local/bin").join(name));
        candidates.push(home.join(".cargo/bin").join(name));
    }
    candidates.into_iter().find(|p| p.is_file())
}

pub async fn status(state: &LocalState, model: &str) -> Result<LocalStatus, String> {
    let path = model_path(model)?;
    let bytes = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    // A part-downloaded file is not a model. Anything under 100 MB is a stub.
    let present = path.is_file() && bytes > 100 * 1024 * 1024;
    let runner = find_runner();

    Ok(LocalStatus {
        model_present: present,
        model_path: present.then(|| path.display().to_string()),
        model_bytes: bytes,
        runner_present: runner.is_some(),
        runner_path: runner.map(|p| p.display().to_string()),
        running: state.child.lock().await.is_some(),
        base_url: format!("http://127.0.0.1:{LOCAL_PORT}/v1"),
        model_url: model_url(model).unwrap_or("").to_string(),
        runner_hint: runner_hint(),
    })
}

fn runner_hint() -> String {
    if cfg!(target_os = "macos") {
        "brew install llama.cpp".to_string()
    } else if cfg!(target_os = "windows") {
        "winget install llama.cpp, or download a release from github.com/ggml-org/llama.cpp/releases"
            .to_string()
    } else {
        "download a release from github.com/ggml-org/llama.cpp/releases, or your distro's \
         llama.cpp package"
            .to_string()
    }
}

/// Downloads that are in flight, so the UI can show a bar and offer a cancel.
#[derive(Default)]
pub struct LocalState {
    pub child: Mutex<Option<Child>>,
    pub cancelled: Mutex<bool>,
}

/// Stream a URL to a file, reporting bytes as they arrive.
///
/// Writes to `<name>.part` and renames on success, so an interrupted download
/// never leaves a half file that later looks like a complete model.
pub async fn download<F>(url: &str, destination: &Path, mut on_progress: F) -> Result<u64, String>
where
    F: FnMut(u64, Option<u64>),
{
    let response = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(3600))
        .build()
        .map_err(|e| e.to_string())?
        .get(url)
        .send()
        .await
        .map_err(|e| format!("download failed: {e}"))?;

    if !response.status().is_success() {
        return Err(format!(
            "download failed: HTTP {} (the file may not be published yet)",
            response.status()
        ));
    }

    let total = response.content_length();
    let part = destination.with_extension("part");
    if let Some(parent) = part.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
    }

    let mut file = tokio::fs::File::create(&part)
        .await
        .map_err(|e| format!("cannot write {}: {e}", part.display()))?;

    let mut written: u64 = 0;
    let mut stream = response.bytes_stream();
    use futures_util::StreamExt;
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| format!("download interrupted: {e}"))?;
        file.write_all(&chunk)
            .await
            .map_err(|e| format!("cannot write to disk: {e}"))?;
        written += chunk.len() as u64;
        on_progress(written, total);
    }
    file.flush().await.map_err(|e| e.to_string())?;
    drop(file);

    tokio::fs::rename(&part, destination)
        .await
        .map_err(|e| format!("cannot finalise {}: {e}", destination.display()))?;
    Ok(written)
}

/// Start `llama-server` and wait until it answers.
///
/// The wait matters: llama-server binds its port before the weights finish
/// loading, so a client that connects on the first successful TCP handshake
/// gets a connection reset mid-request. `/health` returning 200 is the real
/// readiness signal.
pub async fn start(state: &LocalState, model: &str) -> Result<String, String> {
    let base = format!("http://127.0.0.1:{LOCAL_PORT}/v1");

    // If something is already serving on our port, use it. A user who started
    // llama-server themselves, or a previous run that did not clean up, would
    // otherwise get "started but never became ready" when the real problem is
    // that the port is taken.
    if server_is_up().await {
        return Ok(base);
    }

    if state.child.lock().await.is_some() {
        return Ok(base);
    }

    let runner = find_runner().ok_or_else(|| {
        format!(
            "llama-server was not found. Install it with: {}",
            runner_hint()
        )
    })?;
    let model = model_path(model)?;
    if !model.is_file() {
        return Err("the model has not been downloaded yet".into());
    }

    let child = Command::new(&runner)
        .arg("--model")
        .arg(&model)
        .arg("--port")
        .arg(LOCAL_PORT.to_string())
        .arg("--host")
        .arg("127.0.0.1")
        // One slot: this is a single-user desktop app, and more slots cost
        // memory the machine does not have to spare.
        // Native tool calls and the reasoning parser live behind --jinja. v2
        // sends `tools` instead of a GBNF grammar, so without this flag the
        // server ignores the tool list and the model narrates calls.
        .arg("--jinja")
        .arg("--n-predict")
        .arg("-1")
        .arg("--ctx-size")
        .arg("8192")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("could not start llama-server: {e}"))?;

    *state.child.lock().await = Some(child);

    for _ in 0..120 {
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        if server_is_up().await {
            return Ok(base);
        }
    }
    stop(state).await?;
    Err("llama-server started but never became ready — the weights may be corrupt".into())
}

/// Whether a chat-completions server is answering on our port.
///
/// `/health` returning 200 is the real readiness signal: llama-server binds its
/// port before the weights finish loading, so a client that connects on the
/// first successful TCP handshake gets a connection reset mid-request.
async fn server_is_up() -> bool {
    let health = format!("http://127.0.0.1:{LOCAL_PORT}/health");
    match reqwest::Client::new()
        .get(&health)
        .timeout(std::time::Duration::from_secs(3))
        .send()
        .await
    {
        Ok(response) => response.status().is_success(),
        Err(_) => false,
    }
}

pub async fn stop(state: &LocalState) -> Result<(), String> {
    let mut guard = state.child.lock().await;
    if let Some(mut child) = guard.take() {
        // kill_on_drop handles the rest if this fails.
        let _ = child.kill().await;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_urls_match_their_filenames() {
        assert!(model_url("mote-code-v16")
            .unwrap()
            .ends_with(model_file("mote-code-v16")));
        assert!(model_url("mote-code-v5e").is_none(), "v5e is local-only");
        assert!(model_file("mote-code-v5e").ends_with(".gguf"));
    }
}
