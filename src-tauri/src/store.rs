//! Conversations and settings, on disk.
//!
//! One JSON file per conversation under the app data directory, plus a small
//! `settings.json`. A file per conversation rather than one big database
//! because conversations are append-mostly, individually small, and trivial to
//! back up or delete by hand when someone wants a chat gone.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredMessage {
    pub role: String,
    pub content: String,
    /// Reasoning, kept separate from the answer so it can be collapsed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<StoredToolCall>,
    #[serde(default)]
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredToolCall {
    pub name: String,
    pub arguments: String,
    pub output: String,
    pub ok: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Conversation {
    pub id: String,
    pub title: String,
    pub provider: String,
    pub model: String,
    pub updated_at: String,
    pub messages: Vec<StoredMessage>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Settings {
    pub provider: String,
    pub model: String,
    /// The folder the file and shell tools are confined to.
    pub project_root: Option<String>,
    pub temperature: f32,
    pub max_tokens: u32,
    pub thinking: bool,
    /// Whether tools are offered at all.
    ///
    /// Defaults to false for a reason that was measured rather than assumed:
    /// Mote-Code calls a tool for essentially every message, including
    /// "Hello", and no system prompt wording changed that (five prompt variants
    /// tested, 5/5 greetings mishandled in each). With the grammar active, a
    /// greeting becomes a project search that the user then has to deny. Off by
    /// default means normal chat stays normal, and the toggle is there for when
    /// project work is actually wanted.
    #[serde(default)]
    pub tools_enabled: bool,
    /// Standing permission for tools. Empty means "always ask".
    #[serde(default)]
    pub auto_approve: Vec<String>,
    /// Tools hidden from the model entirely.
    ///
    /// [`tools_enabled`] is the master switch; this is the per-tool one. A
    /// blocked tool is removed from the request and from the local grammar, so
    /// the model cannot call it and cannot see that it exists.
    #[serde(default)]
    pub blocked_tools: Vec<String>,
    pub system_prompt: Option<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            provider: "local".into(),
            model: "mote-code-2-1.7b".into(),
            project_root: None,
            temperature: 0.7,
            max_tokens: 4096,
            thinking: false,
            tools_enabled: false,
            auto_approve: Vec::new(),
            blocked_tools: Vec::new(),
            system_prompt: None,
        }
    }
}

pub fn data_dir() -> Result<PathBuf, String> {
    let base =
        dirs::data_dir().ok_or_else(|| "cannot locate the app data directory".to_string())?;
    let dir = base.join("Syrune");
    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    Ok(dir)
}

fn conversations_dir() -> Result<PathBuf, String> {
    let dir = data_dir()?.join("conversations");
    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    Ok(dir)
}

/// Reject an id that is not a plain identifier.
///
/// The id comes from the frontend and is used to build a filename. Without this
/// check, a crafted id like `../../settings` escapes the conversations folder.
fn safe_id(id: &str) -> Result<&str, String> {
    let ok = !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if ok {
        Ok(id)
    } else {
        Err("invalid conversation id".into())
    }
}

pub fn save_conversation(conversation: &Conversation) -> Result<(), String> {
    let id = safe_id(&conversation.id)?;
    let path = conversations_dir()?.join(format!("{id}.json"));
    let json =
        serde_json::to_string_pretty(conversation).map_err(|e| format!("cannot encode: {e}"))?;
    std::fs::write(&path, json).map_err(|e| format!("cannot write {}: {e}", path.display()))
}

pub fn load_conversation(id: &str) -> Result<Conversation, String> {
    let id = safe_id(id)?;
    let path = conversations_dir()?.join(format!("{id}.json"));
    let text = std::fs::read_to_string(&path).map_err(|e| format!("cannot read {id}: {e}"))?;
    serde_json::from_str(&text).map_err(|e| format!("conversation {id} is corrupt: {e}"))
}

pub fn list_conversations() -> Result<Vec<Conversation>, String> {
    let dir = conversations_dir()?;
    let mut out = Vec::new();
    let entries = std::fs::read_dir(&dir).map_err(|e| format!("cannot list {dir:?}: {e}"))?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        // One corrupt file should not empty the whole sidebar.
        if let Ok(text) = std::fs::read_to_string(&path) {
            if let Ok(conversation) = serde_json::from_str::<Conversation>(&text) {
                out.push(conversation);
            }
        }
    }
    out.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    Ok(out)
}

pub fn delete_conversation(id: &str) -> Result<(), String> {
    let id = safe_id(id)?;
    let path = conversations_dir()?.join(format!("{id}.json"));
    match std::fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("cannot delete {id}: {e}")),
    }
}

/// Substring search across saved conversations, for the sidebar.
pub fn search_conversations(query: &str) -> Result<Vec<Conversation>, String> {
    let needle = query.trim().to_lowercase();
    if needle.is_empty() {
        return list_conversations();
    }
    Ok(list_conversations()?
        .into_iter()
        .filter(|c| {
            c.title.to_lowercase().contains(&needle)
                || c.messages
                    .iter()
                    .any(|m| m.content.to_lowercase().contains(&needle))
        })
        .collect())
}

pub fn load_settings() -> Settings {
    settings_path()
        .ok()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

pub fn save_settings(settings: &Settings) -> Result<(), String> {
    let path = settings_path()?;
    let json = serde_json::to_string_pretty(settings).map_err(|e| format!("cannot encode: {e}"))?;
    std::fs::write(&path, json).map_err(|e| format!("cannot write {}: {e}", path.display()))
}

fn settings_path() -> Result<PathBuf, String> {
    Ok(data_dir()?.join("settings.json"))
}

/// Verify a project root is a real directory before it is stored.
pub fn validate_project_root(path: &str) -> Result<String, String> {
    let canonical = Path::new(path)
        .canonicalize()
        .map_err(|e| format!("{path} is not reachable: {e}"))?;
    if !canonical.is_dir() {
        return Err(format!("{path} is not a directory"));
    }
    Ok(canonical.display().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_path_traversal_in_ids() {
        assert!(safe_id("../../settings").is_err());
        assert!(safe_id("a/b").is_err());
        assert!(safe_id("").is_err());
        assert!(safe_id("abc-123_XY").is_ok());
    }
    #[test]
    fn conversations_round_trip_and_delete() {
        // The delete path had no test and no UI caller, which is how it stayed
        // broken without anyone noticing. This covers the whole lifecycle.
        let id = format!("test-{}", uuid::Uuid::new_v4());
        let conversation = Conversation {
            id: id.clone(),
            title: "Forget me".into(),
            provider: "local".into(),
            model: "mote-code-1.7b".into(),
            updated_at: chrono::Utc::now().to_rfc3339(),
            messages: vec![StoredMessage {
                role: "user".into(),
                content: "hello".into(),
                thinking: None,
                tool_calls: Vec::new(),
                created_at: chrono::Utc::now().to_rfc3339(),
            }],
        };

        save_conversation(&conversation).expect("save");
        let found = list_conversations().expect("list");
        assert!(
            found.iter().any(|c| c.id == id),
            "saved conversation not listed"
        );

        let loaded = load_conversation(&id).expect("load");
        assert_eq!(loaded.messages.len(), 1);

        delete_conversation(&id).expect("delete");
        let after = list_conversations().expect("list after delete");
        assert!(
            !after.iter().any(|c| c.id == id),
            "conversation survived deletion"
        );

        // Deleting twice is not an error: a stale UI holding an id should not
        // produce a scary message for something already gone.
        delete_conversation(&id).expect("second delete should be a no-op");
    }

    #[test]
    fn delete_refuses_a_traversing_id() {
        assert!(delete_conversation("../../settings").is_err());
        assert!(load_conversation("../settings").is_err());
    }
}
