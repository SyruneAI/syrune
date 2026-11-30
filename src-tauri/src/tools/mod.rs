//! Tools the model can call.
//!
//! This is the dangerous half of the app, so the rules are enforced here rather
//! than in the UI:
//!
//! 1. Every file path is resolved against a project root the user chose in
//!    Settings. The root is canonicalised once; a candidate path is rejected
//!    unless its canonical form is the root or sits under it.
//! 2. Paths are canonicalised, so `..`, symlinks and `~` are all resolved by
//!    the OS before the check. Comparing strings without canonicalising is the
//!    bug that lets `./../..` through.
//! 3. Commands run as a program plus argument vector, never through a shell, so
//!    `;`, `&&` and `$(...)` have no special meaning.
//! 4. Commands are killed after a timeout, and output is capped.
//!
//! The UI shows every call before it runs. These checks exist for when the user
//! clicks through too fast, not instead of asking.

pub mod fs;
pub mod shell;
pub mod web;

use serde::{Deserialize, Serialize};
use serde_json::json;
use std::path::{Component, Path, PathBuf};

#[derive(Debug, thiserror::Error)]
pub enum ToolError {
    #[error("path escapes the project folder: {0}")]
    OutsideRoot(String),
    #[error("no project folder is set")]
    NoRoot,
    #[error("{0}")]
    Io(String),
}

/// Resolve `candidate` inside `root`, refusing anything that escapes.
pub fn resolve_in_root(root: &Path, candidate: &str) -> Result<PathBuf, ToolError> {
    if candidate.trim().is_empty() {
        return Err(ToolError::Io("empty path".into()));
    }

    // Reject the obvious escapes before touching the filesystem, so the error
    // message names the actual problem rather than a confusing canonicalise
    // failure on a path that does not exist.
    if Path::new(candidate).is_absolute() {
        return Err(ToolError::OutsideRoot(candidate.to_string()));
    }
    for component in Path::new(candidate).components() {
        if matches!(component, Component::ParentDir) {
            return Err(ToolError::OutsideRoot(candidate.to_string()));
        }
    }

    let root = root
        .canonicalize()
        .map_err(|e| ToolError::Io(format!("project folder is not reachable: {e}")))?;
    let joined = root.join(candidate);

    // The file may not exist yet (a write). Canonicalise the deepest existing
    // ancestor and re-attach the remainder, which is what keeps symlinked paths
    // honest without refusing to create new files.
    let resolved = canonicalise_existing_prefix(&joined);

    if !resolved.starts_with(&root) {
        return Err(ToolError::OutsideRoot(candidate.to_string()));
    }
    Ok(resolved)
}

fn canonicalise_existing_prefix(path: &Path) -> PathBuf {
    let mut existing = path.to_path_buf();
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    loop {
        if existing.exists() {
            let mut base = existing.canonicalize().unwrap_or(existing.clone());
            for name in tail.iter().rev() {
                base.push(name);
            }
            return base;
        }
        match (existing.parent(), existing.file_name()) {
            (Some(parent), Some(name)) => {
                tail.push(name.to_os_string());
                existing = parent.to_path_buf();
            }
            _ => return path.to_path_buf(),
        }
    }
}

/// What the model is told it can do.
///
/// Tool descriptions are prompt engineering, not documentation. Each one says
/// when to use it and what it costs, because a model with a tool it does not
/// understand will call it constantly.
pub fn specs() -> Vec<super::providers::ToolSpec> {
    vec![
        super::providers::ToolSpec {
            name: "read_file".into(),
            description: "Read a UTF-8 text file from the project folder. Use this before editing \
                          a file so you are not guessing at its contents. Large files are \
                          truncated with a note."
                .into(),
            parameters: json!({
                "type": "object",
                "properties": { "path": { "type": "string", "description": "Path relative to the project folder." } },
                "required": ["path"]
            }),
        },
        super::providers::ToolSpec {
            name: "write_file".into(),
            description:
                "Create a file or replace its entire contents. This overwrites the file — \
                          read it first if you are making a small change, then write the full new \
                          contents. Prefer this over shell redirection."
                    .into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "content": { "type": "string" }
                },
                "required": ["path", "content"]
            }),
        },
        super::providers::ToolSpec {
            name: "list_dir".into(),
            description:
                "List the entries of a directory in the project folder. Use \".\" for the \
                          project root."
                    .into(),
            parameters: json!({
                "type": "object",
                "properties": { "path": { "type": "string" } },
                "required": ["path"]
            }),
        },
        super::providers::ToolSpec {
            name: "search_project".into(),
            description: "Search file contents in the project folder with a regular expression. \
                          Returns matching lines with file and line number. This is how you find \
                          where something is defined — prefer it over reading files one by one."
                .into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "pattern": { "type": "string", "description": "A regular expression." },
                    "glob": { "type": "string", "description": "Optional file extension filter, e.g. \".rs\"." }
                },
                "required": ["pattern"]
            }),
        },
        super::providers::ToolSpec {
            name: "run_command".into(),
            description: "Run a program in the project folder and return its output. There is no \
                          shell: pass the program and its arguments separately, so pipes and \
                          redirection do not work. Use it to build, test, or inspect the project."
                .into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "program": { "type": "string", "description": "Executable name, e.g. \"cargo\"." },
                    "args": { "type": "array", "items": { "type": "string" } },
                    "timeout_ms": { "type": "integer", "description": "Milliseconds, default 30000, max 300000." }
                },
                "required": ["program"]
            }),
        },
        super::providers::ToolSpec {
            name: "web_fetch".into(),
            description: "Fetch a URL and return its text with HTML stripped. Use it to read \
                          documentation for a library or API you are unsure about."
                .into(),
            parameters: json!({
                "type": "object",
                "properties": { "url": { "type": "string" } },
                "required": ["url"]
            }),
        },
        super::providers::ToolSpec {
            name: "web_search".into(),
            description: "Search the web and return result titles, URLs and snippets. Use it when \
                          you need current information, then web_fetch the most promising result."
                .into(),
            parameters: json!({
                "type": "object",
                "properties": { "query": { "type": "string" } },
                "required": ["query"]
            }),
        },
    ]
}

#[derive(Debug, Deserialize)]
pub struct ToolInvocation {
    pub name: String,
    #[serde(default)]
    pub arguments: serde_json::Value,
}

#[derive(Debug, Serialize)]
pub struct ToolOutcome {
    pub ok: bool,
    pub output: String,
}

/// Run one tool call. `root` is the project folder; `None` means no folder is
/// configured, which only web tools survive.
pub async fn invoke(root: Option<&Path>, invocation: &ToolInvocation) -> ToolOutcome {
    let args = &invocation.arguments;

    // Small helpers keep the match below readable: every arm wants a required
    // string, an optional string, or a list of strings, and each of those is
    // three lines of `get(..).and_then(..)` written out longhand.
    fn required(args: &serde_json::Value, key: &str) -> Result<String, String> {
        args.get(key)
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .ok_or_else(|| format!("missing required argument: {key}"))
    }

    fn root_of(root: Option<&Path>) -> Result<&Path, String> {
        root.ok_or_else(|| {
            "No project folder is set. Ask the user to choose one in Settings.".to_string()
        })
    }

    // Awkward but explicit: a missing project folder is a failure, not a panic.
    macro_rules! folder {
        () => {
            match root_of(root) {
                Ok(p) => p,
                Err(e) => {
                    return ToolOutcome {
                        ok: false,
                        output: e,
                    }
                }
            }
        };
    }
    macro_rules! arg {
        ($key:expr) => {
            match required(args, $key) {
                Ok(v) => v,
                Err(e) => {
                    return ToolOutcome {
                        ok: false,
                        output: e,
                    }
                }
            }
        };
    }

    let result: Result<String, String> = match invocation.name.as_str() {
        "read_file" => fs::read(folder!(), &arg!("path")).await,
        "write_file" => fs::write(folder!(), &arg!("path"), &arg!("content")).await,
        "list_dir" => {
            let path = args
                .get("path")
                .and_then(|v| v.as_str())
                .unwrap_or(".")
                .to_string();
            fs::list(folder!(), &path).await
        }
        "search_project" => {
            let glob = args.get("glob").and_then(|v| v.as_str());
            fs::search(folder!(), &arg!("pattern"), glob).await
        }
        "run_command" => {
            let argv: Vec<String> = args
                .get("args")
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(|s| s.to_string()))
                        .collect()
                })
                .unwrap_or_default();
            let timeout = args
                .get("timeout_ms")
                .and_then(|v| v.as_u64())
                .unwrap_or(30_000)
                .clamp(1_000, 300_000);
            shell::run(folder!(), &arg!("program"), &argv, timeout).await
        }
        "web_fetch" => web::fetch(&arg!("url")).await,
        "web_search" => web::search(&arg!("query")).await,
        other => Err(format!("unknown tool: {other}")),
    };

    match result {
        Ok(output) => ToolOutcome { ok: true, output },
        Err(message) => ToolOutcome {
            ok: false,
            output: message,
        },
    }
}
