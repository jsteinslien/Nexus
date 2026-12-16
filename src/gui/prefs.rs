//! Small user preferences kept between runs (`$XDG_CONFIG_HOME/nexus/prefs.json`)
//! and the session marker used to decide whether to reopen the last project
//! (`$XDG_DATA_HOME/nexus/session.json`). Unreadable files fall back to defaults.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    /// Command for "Open in editor". `{file}` (absolute path) and `{line}` are
    /// replaced; words are split on spaces. Unset: VS Code when `code` is on
    /// PATH, otherwise the system default application.
    pub editor_command: Option<String>,
    /// Issues filters last used, per project path.
    pub issue_filters: BTreeMap<String, SavedIssueFilters>,
    /// How Issues are laid out: "board" (the default) or "list".
    pub issues_layout: String,
    /// The sidebar is collapsed to the icon rail.
    pub sidebar_collapsed: bool,
}

/// The Issues filters worth remembering (the search text is not).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedIssueFilters {
    pub status: String,
    pub kind: String,
    pub priority: String,
    pub feature: String,
    pub label: String,
    pub sort: String,
}

fn config_dir() -> Option<PathBuf> {
    // Tests must never read or write the real user configuration.
    if cfg!(test) {
        return Some(std::env::temp_dir().join(format!("nexus_test_config_{}", std::process::id())));
    }
    dirs::config_dir().map(|d| d.join("nexus"))
}

fn data_dir() -> Option<PathBuf> {
    if cfg!(test) {
        return Some(std::env::temp_dir().join(format!("nexus_test_data_{}", std::process::id())));
    }
    dirs::data_dir().map(|d| d.join("nexus"))
}

fn read_json<T: for<'de> Deserialize<'de> + Default>(path: Option<PathBuf>) -> T {
    path.and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn write_json<T: Serialize>(path: Option<PathBuf>, value: &T) -> Result<(), String> {
    let path = path.ok_or_else(|| "No configuration folder available".to_string())?;
    let text = serde_json::to_string_pretty(value).map_err(|e| e.to_string())?;
    crate::items::write_atomic(&path, &format!("{text}\n"))
}

pub fn load() -> Prefs {
    read_json(config_dir().map(|d| d.join("prefs.json")))
}

/// Reads the current file, applies `change` and writes it back, so two
/// changes never undo each other.
pub fn update(change: impl FnOnce(&mut Prefs)) -> Result<(), String> {
    let mut prefs = load();
    change(&mut prefs);
    write_json(config_dir().map(|d| d.join("prefs.json")), &prefs)
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Session {
    /// True while Nexus runs; set back to false on a normal exit.
    running: bool,
}

fn session_file() -> Option<PathBuf> {
    data_dir().map(|d| d.join("session.json"))
}

/// Marks this session as running and returns whether the previous one ended
/// normally. After a crash the last project is not reopened automatically, so
/// a project that crashes Nexus on open cannot lock the user out.
pub fn begin_session() -> bool {
    let previous: Session = read_json(session_file());
    let _ = write_json(session_file(), &Session { running: true });
    !previous.running
}

/// Records a normal exit.
pub fn end_session() {
    let _ = write_json(session_file(), &Session { running: false });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefs_round_trip_and_tolerate_garbage() {
        update(|p| {
            p.editor_command = Some("zed {file}:{line}".into());
            p.issue_filters.insert("/p".into(), SavedIssueFilters { status: "all".into(), ..Default::default() });
        })
        .unwrap();
        let p = load();
        assert_eq!(p.editor_command.as_deref(), Some("zed {file}:{line}"));
        assert_eq!(p.issue_filters["/p"].status, "all");
        let parsed: Prefs = serde_json::from_str(r#"{"editor_command": 5, "x": 1}"#).unwrap_or_default();
        assert_eq!(parsed, Prefs::default());
    }
}
