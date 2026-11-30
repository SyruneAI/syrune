//! Filesystem tools, confined to the project folder.
//!
//! Every path goes through `resolve_in_root` before it reaches the OS. Nothing
//! in this file touches the filesystem directly.

use super::{resolve_in_root, ToolError};
use std::path::Path;
use tokio::io::AsyncReadExt;

/// Refuse to read a file larger than this. A model that asks for a 200 MB log
/// should be told to narrow the request, not handed the log.
const MAX_READ_BYTES: u64 = 512 * 1024;

/// Walk guards, so a search on a huge tree cannot hang the app.
const MAX_SEARCH_FILES: usize = 4_000;
const MAX_SEARCH_HITS: usize = 200;
const MAX_LIST_ENTRIES: usize = 500;

pub async fn read(root: &Path, path: &str) -> Result<String, String> {
    let full = resolve_in_root(root, path).map_err(show)?;
    let meta = tokio::fs::metadata(&full)
        .await
        .map_err(|e| format!("cannot read {path}: {e}"))?;
    if meta.is_dir() {
        return Err(format!("{path} is a directory — use list_dir"));
    }

    let file = tokio::fs::File::open(&full)
        .await
        .map_err(|e| format!("cannot open {path}: {e}"))?;
    let mut buf = Vec::new();
    file.take(MAX_READ_BYTES)
        .read_to_end(&mut buf)
        .await
        .map_err(|e| format!("cannot read {path}: {e}"))?;

    let text = String::from_utf8_lossy(&buf).to_string();
    if meta.len() > MAX_READ_BYTES {
        Ok(format!(
            "{text}\n\n[truncated: file is {} bytes, showing the first {MAX_READ_BYTES}]",
            meta.len()
        ))
    } else {
        Ok(text)
    }
}

pub async fn write(root: &Path, path: &str, content: &str) -> Result<String, String> {
    let full = resolve_in_root(root, path).map_err(show)?;
    if let Some(parent) = full.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
    }
    tokio::fs::write(&full, content)
        .await
        .map_err(|e| format!("cannot write {path}: {e}"))?;
    Ok(format!(
        "wrote {path} ({} bytes, {} lines)",
        content.len(),
        content.lines().count()
    ))
}

pub async fn list(root: &Path, path: &str) -> Result<String, String> {
    let full = resolve_in_root(root, path).map_err(show)?;
    let mut entries = tokio::fs::read_dir(&full)
        .await
        .map_err(|e| format!("cannot list {path}: {e}"))?;

    let mut rows: Vec<String> = Vec::new();
    while let Some(entry) = entries.next_entry().await.map_err(|e| e.to_string())? {
        if rows.len() >= MAX_LIST_ENTRIES {
            rows.push(format!("[truncated at {MAX_LIST_ENTRIES} entries]"));
            break;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        // Dotfiles are noise in a listing; a model asking for `.git` explicitly
        // can still read it.
        if name.starts_with('.') && name != "." {
            continue;
        }
        let meta = entry.metadata().await.ok();
        let marker = if meta.as_ref().map(|m| m.is_dir()).unwrap_or(false) {
            "dir"
        } else {
            "file"
        };
        let size = meta.as_ref().map(|m| m.len()).unwrap_or(0);
        rows.push(format!("{marker:4}  {size:>9}  {name}"));
    }

    if rows.is_empty() {
        return Ok(format!("{path} is empty"));
    }
    rows.sort();
    Ok(rows.join("\n"))
}

pub async fn search(root: &Path, pattern: &str, glob: Option<&str>) -> Result<String, String> {
    let root = root
        .canonicalize()
        .map_err(|e| format!("project folder is not reachable: {e}"))?;
    if pattern.trim().is_empty() {
        return Err("pattern is empty".into());
    }
    // A model writes regexes; a bad one should come back as a sentence it can
    // act on, not a panic and not a silent zero-match.
    let regex = regex::RegexBuilder::new(pattern)
        .size_limit(1 << 20)
        .build()
        .map_err(|e| format!("bad regular expression: {e}"))?;

    let mut hits: Vec<String> = Vec::new();
    let mut files_seen = 0usize;
    let mut stack = vec![root.clone()];

    while let Some(dir) = stack.pop() {
        if files_seen >= MAX_SEARCH_FILES || hits.len() >= MAX_SEARCH_HITS {
            break;
        }
        let Ok(mut entries) = tokio::fs::read_dir(&dir).await else {
            continue;
        };
        while let Ok(Some(entry)) = entries.next_entry().await {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            // Skipping these is the difference between a search that returns in
            // a second and one that walks node_modules forever.
            if name.starts_with('.')
                || matches!(
                    name.as_str(),
                    "node_modules" | "target" | "dist" | "build" | "__pycache__" | ".venv"
                )
            {
                continue;
            }
            let Ok(meta) = entry.metadata().await else {
                continue;
            };
            if meta.is_dir() {
                stack.push(path);
                continue;
            }
            if meta.len() > 2 * 1024 * 1024 {
                continue;
            }
            if let Some(ext) = glob {
                if !name.ends_with(ext) {
                    continue;
                }
            }
            files_seen += 1;
            let Ok(text) = tokio::fs::read_to_string(&path).await else {
                continue;
            };
            for (number, line) in text.lines().enumerate() {
                if hits.len() >= MAX_SEARCH_HITS {
                    break;
                }
                if regex.is_match(line) {
                    let rel = path
                        .strip_prefix(&root)
                        .unwrap_or(&path)
                        .display()
                        .to_string();
                    let trimmed = line.trim();
                    let shown = if trimmed.chars().count() > 200 {
                        trimmed.chars().take(200).collect::<String>()
                    } else {
                        trimmed.to_string()
                    };
                    hits.push(format!("{rel}:{}: {shown}", number + 1));
                }
            }
        }
    }

    if hits.is_empty() {
        return Ok(format!("no matches for {pattern:?}"));
    }
    let mut out = hits.join("\n");
    if out.len() > 20_000 {
        out.truncate(20_000);
        out.push_str("\n[truncated]");
    }
    Ok(out)
}

fn show(e: ToolError) -> String {
    e.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn refuses_parent_directory_escapes() {
        let dir = std::env::temp_dir().join(format!("syrune-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        assert!(resolve_in_root(&dir, "../etc/passwd").is_err());
        assert!(resolve_in_root(&dir, "a/../../b").is_err());
        assert!(resolve_in_root(&dir, "/etc/passwd").is_err());
        assert!(resolve_in_root(&dir, "notes.txt").is_ok());
        fs::remove_dir_all(&dir).ok();
    }
}
