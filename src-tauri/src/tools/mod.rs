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
///
/// The security property is "the resolved path is inside the root" — not
/// "the path is relative". An earlier version rejected every absolute path
/// outright, which broke the most ordinary thing a model does: echo back the
/// full path it was shown. `/root/AI_Projects/Syrune/index.html` is inside
/// `/root`, and refusing it was a bug, not a defence.
///
/// The check that actually matters is the canonicalised prefix test at the end.
/// `..` components, symlinks and absolute paths all resolve through the same
/// step, so they cannot slip past it.
pub fn resolve_in_root(root: &Path, candidate: &str) -> Result<PathBuf, ToolError> {
    if candidate.trim().is_empty() {
        return Err(ToolError::Io("empty path".into()));
    }

    let root = root
        .canonicalize()
        .map_err(|e| ToolError::Io(format!("project folder is not reachable: {e}")))?;

    let joined = if Path::new(candidate).is_absolute() {
        PathBuf::from(candidate)
    } else {
        root.join(candidate)
    };

    // Canonicalising resolves `..` and follows symlinks, so a path that only
    // appears to be inside — via a symlink pointing out, or enough `..` to
    // climb above the root — is caught by the prefix test below rather than
    // by a string check that can be fooled.
    //
    // A file that does not exist yet (a write) has no canonical form, so the
    // deepest existing ancestor is canonicalised and the remainder re-attached.
    let resolved = canonicalise_existing_prefix(&joined);

    if !resolved.starts_with(&root) {
        return Err(ToolError::OutsideRoot(format!(
            "{} is outside the project folder ({})",
            candidate,
            root.display()
        )));
    }
    Ok(resolved)
}

fn canonicalise_existing_prefix(path: &Path) -> PathBuf {
    // Work component by component. `Path::file_name()` returns None when a
    // path ends in `..`, which made an earlier version stop walking and return
    // the raw path — and `a/../../b` then slipped through the prefix check.
    let components: Vec<Component<'_>> = path.components().collect();
    let mut existing_len = components.len();
    while existing_len > 0 {
        let candidate: PathBuf = components[..existing_len].iter().collect();
        if candidate.exists() {
            let mut resolved = candidate.canonicalize().unwrap_or(candidate);
            for component in &components[existing_len..] {
                match component {
                    Component::Normal(part) => resolved.push(part),
                    Component::ParentDir => {
                        resolved.pop();
                    }
                    Component::CurDir | Component::RootDir | Component::Prefix(_) => {}
                }
            }
            return resolved;
        }
        existing_len -= 1;
    }
    path.to_path_buf()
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

/// Check arguments before any tool runs.
///
/// The model supplies JSON that is only as good as its last guess. Catching a
/// wrong type here produces "argument `url` must be a string" instead of a
/// confusing failure from deep inside a tool, and an unknown name lists the
/// names that do exist. Neither is a security boundary — the filesystem and
/// shell checks are — but both make the next attempt likelier to succeed.
fn validate_args(name: &str, args: &serde_json::Value) -> Result<(), String> {
    fn string(args: &serde_json::Value, key: &str, allow_empty: bool) -> Result<(), String> {
        match args.get(key) {
            Some(serde_json::Value::String(value)) => {
                if value.trim().is_empty() && !allow_empty {
                    Err(format!("argument `{key}` must not be empty"))
                } else {
                    Ok(())
                }
            }
            Some(_) => Err(format!("argument `{key}` must be a string")),
            None => Err(format!("missing required argument: `{key}`")),
        }
    }

    fn optional_string(args: &serde_json::Value, key: &str) -> Result<(), String> {
        match args.get(key) {
            None | Some(serde_json::Value::Null) => Ok(()),
            Some(serde_json::Value::String(_)) => Ok(()),
            Some(_) => Err(format!("argument `{key}` must be a string when present")),
        }
    }

    match name {
        "read_file" => string(args, "path", false),
        "write_file" => {
            string(args, "path", false)?;
            // An empty file is a legitimate write.
            string(args, "content", true)
        }
        "list_dir" => optional_string(args, "path"),
        "search_project" => {
            string(args, "pattern", false)?;
            optional_string(args, "glob")
        }
        "run_command" => {
            string(args, "program", false)?;
            match args.get("args") {
                None | Some(serde_json::Value::Null) => {}
                Some(serde_json::Value::Array(values)) => {
                    for (index, value) in values.iter().enumerate() {
                        if !value.is_string() {
                            return Err(format!(
                                "argument `args[{index}]` must be a string, got {}",
                                type_name(value)
                            ));
                        }
                    }
                }
                Some(_) => return Err("argument `args` must be an array of strings".into()),
            }
            match args.get("timeout_ms") {
                None | Some(serde_json::Value::Null) => Ok(()),
                Some(value) if value.as_u64().is_some() => Ok(()),
                Some(_) => Err("argument `timeout_ms` must be a non-negative integer".into()),
            }
        }
        "web_fetch" => string(args, "url", false),
        "web_search" => string(args, "query", false),
        other => Err(format!(
            "unknown tool: `{other}`. Available tools: {}",
            specs()
                .iter()
                .map(|spec| spec.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

fn type_name(value: &serde_json::Value) -> &'static str {
    match value {
        serde_json::Value::Null => "null",
        serde_json::Value::Bool(_) => "a boolean",
        serde_json::Value::Number(_) => "a number",
        serde_json::Value::String(_) => "a string",
        serde_json::Value::Array(_) => "an array",
        serde_json::Value::Object(_) => "an object",
    }
}

/// Run one tool call. `root` is the project folder; `None` means no folder is
/// configured, which only web tools survive.
pub async fn invoke(root: Option<&Path>, invocation: &ToolInvocation) -> ToolOutcome {
    if let Err(message) = validate_args(&invocation.name, &invocation.arguments) {
        return ToolOutcome {
            ok: false,
            output: message,
        };
    }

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

#[cfg(test)]
mod tests {
    use super::{invoke, resolve_in_root, ToolError, ToolInvocation};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static NEXT: AtomicUsize = AtomicUsize::new(0);

    /// A real directory under the system temp dir, unique per test.
    fn sandbox() -> PathBuf {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("syrune_sandbox_{}_{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// The exact case from the bug report: an absolute path that is *inside*
    /// the project folder must be accepted. Models echo back full paths; that
    /// is normal behaviour, not an escape attempt.
    #[test]
    fn absolute_path_inside_root_is_accepted() {
        let workspace = sandbox();
        let project = workspace.join("AI_Projects/Syrune");
        std::fs::create_dir_all(&project).unwrap();
        let file = project.join("index.html");
        std::fs::write(&file, "<html></html>").unwrap();

        let got = resolve_in_root(&workspace, file.to_str().unwrap()).unwrap();
        assert_eq!(got, file.canonicalize().unwrap());
    }

    /// A file that does not exist yet (the write case) must still resolve.
    #[test]
    fn absolute_path_to_new_file_inside_root_is_accepted() {
        let workspace = sandbox();
        let project = workspace.join("AI_Projects/Syrune");
        std::fs::create_dir_all(&project).unwrap();
        let file = project.join("not_created_yet.py");

        let got = resolve_in_root(&workspace, file.to_str().unwrap()).unwrap();
        // macOS canonicalises /var -> /private/var; compare like for like.
        let expected = file
            .parent()
            .unwrap()
            .canonicalize()
            .unwrap()
            .join(file.file_name().unwrap());
        assert_eq!(got, expected);
    }

    /// Accepting absolute paths must not weaken the actual security property.
    #[test]
    fn absolute_path_outside_root_is_rejected() {
        let workspace = sandbox();
        let outside = workspace.join("../../etc/passwd");
        let err = resolve_in_root(&workspace, outside.to_str().unwrap()).unwrap_err();
        assert!(matches!(err, ToolError::OutsideRoot(_)), "got {err}");
    }

    /// `..` still works as an escape even though it is no longer rejected by
    /// a string check — the canonicalised prefix test is what catches it.
    #[test]
    fn relative_parent_dir_escape_is_rejected() {
        let workspace = sandbox();
        let sub = workspace.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        let err = resolve_in_root(&sub, "../outside.txt").unwrap_err();
        assert!(matches!(err, ToolError::OutsideRoot(_)), "got {err}");
    }

    /// Symlinks are the case a string check cannot catch at all.
    #[tokio::test]
    async fn unknown_tool_lists_the_real_names() {
        let outcome = invoke(
            None,
            &ToolInvocation {
                name: "web_serch".into(),
                arguments: serde_json::json!({ "query": "rust" }),
            },
        )
        .await;
        assert!(!outcome.ok);
        assert!(
            outcome.output.contains("unknown tool"),
            "{}",
            outcome.output
        );
        assert!(outcome.output.contains("web_search"), "{}", outcome.output);
        assert!(outcome.output.contains("read_file"), "{}", outcome.output);
    }

    #[tokio::test]
    async fn wrong_argument_type_names_the_argument() {
        let outcome = invoke(
            None,
            &ToolInvocation {
                name: "web_fetch".into(),
                arguments: serde_json::json!({ "url": 42 }),
            },
        )
        .await;
        assert!(!outcome.ok);
        assert!(outcome.output.contains("`url`"), "{}", outcome.output);
        assert!(outcome.output.contains("string"), "{}", outcome.output);
    }

    #[tokio::test]
    async fn missing_argument_is_reported_before_the_tool_runs() {
        let outcome = invoke(
            None,
            &ToolInvocation {
                name: "web_search".into(),
                arguments: serde_json::json!({}),
            },
        )
        .await;
        assert!(!outcome.ok);
        assert!(outcome.output.contains("query"), "{}", outcome.output);
    }

    #[tokio::test]
    async fn command_arguments_must_be_strings() {
        let outcome = invoke(
            None,
            &ToolInvocation {
                name: "run_command".into(),
                arguments: serde_json::json!({ "program": "echo", "args": ["ok", 1] }),
            },
        )
        .await;
        assert!(!outcome.ok);
        assert!(outcome.output.contains("args[1]"), "{}", outcome.output);
    }

    #[test]
    fn symlink_pointing_outside_root_is_rejected() {
        let workspace = sandbox();
        let outside = sandbox();
        std::fs::write(outside.join("secret.txt"), "nope").unwrap();

        let link = workspace.join("link");
        if std::os::unix::fs::symlink(&outside, &link).is_err() {
            eprintln!("symlinks unavailable; skipping");
            return;
        }
        let candidate = link.join("secret.txt").to_string_lossy().to_string();
        let err = resolve_in_root(&workspace, &candidate).unwrap_err();
        assert!(matches!(err, ToolError::OutsideRoot(_)), "got {err}");
    }
}
