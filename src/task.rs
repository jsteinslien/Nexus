use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

use crate::items::{Entity, Link, TASKS_DIR};

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
#[serde(transparent)]
pub struct TaskStatus(pub String);

impl Default for TaskStatus {
    fn default() -> Self {
        Self::new(Self::TODO)
    }
}

impl TaskStatus {
    pub const TODO: &'static str = "todo";
    pub const IN_PROGRESS: &'static str = "in_progress";
    pub const DONE: &'static str = "done";
    // Other values (blocked, deferred, ...) are allowed: status is a free string.

    pub fn new(s: &str) -> Self {
        Self(s.to_string())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct TaskAnchor {
    pub file_path: String,
    // Preserve anchor metadata across different language and format versions.
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

fn default_kind() -> String {
    "task".to_string()
}

fn null_as_default_kind<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Ok(Option::<String>::deserialize(d)?.unwrap_or_else(default_kind))
}

/// A work item: a task, issue, bug or TODO (see `kind`). Stored as
/// `.nexus/tasks/<id>.json`. Only `id` and `title` are required on read.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct Task {
    pub id: String,
    pub title: String,
    #[serde(default, deserialize_with = "crate::items::nulls::or_default")]
    pub status: TaskStatus,
    /// Primary code anchor. Additional code references go in `links`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<TaskAnchor>,
    #[serde(default, deserialize_with = "crate::items::nulls::or_default")]
    pub created_at: String, // ISO 8601 timestamp
    #[serde(default, deserialize_with = "crate::items::nulls::or_default")]
    pub updated_at: String, // ISO 8601 timestamp
    #[serde(default, deserialize_with = "crate::items::nulls::or_default")]
    pub body: String, // Free-text notes or Markdown
    #[serde(default, deserialize_with = "crate::items::nulls::or_default", skip_serializing_if = "std::ops::Not::not")]
    pub marked: bool, // Preserved for compatibility with marked task files.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty", deserialize_with = "crate::items::nulls::or_default")]
    pub blocks: Vec<String>,
    /// task | issue | bug | todo (free string; default "task").
    #[serde(default = "default_kind", deserialize_with = "null_as_default_kind")]
    pub kind: String,
    /// Free string. Suggested: p0, p1, p2, p3.
    #[serde(default, skip_serializing_if = "String::is_empty", deserialize_with = "crate::items::nulls::or_default")]
    pub priority: String,
    /// One-line description shown in lists.
    #[serde(default, skip_serializing_if = "String::is_empty", deserialize_with = "crate::items::nulls::or_default")]
    pub summary: String,
    /// Feature this work item belongs to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feature_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty", deserialize_with = "crate::items::nulls::or_default")]
    pub labels: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty", deserialize_with = "crate::items::nulls::or_default")]
    pub links: Vec<Link>,
    /// Extra key/value metadata (string values only).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty", deserialize_with = "crate::items::nulls::or_default")]
    pub fields: BTreeMap<String, String>,
    /// Keys this version of Nexus does not know (added by an agent, a script or
    /// a newer Nexus). Kept as-is so saving a task never deletes them.
    #[serde(flatten, default)]
    pub extra: BTreeMap<String, Value>,
}

impl Default for Task {
    /// Blank task with serde-equivalent defaults (notably `kind = "task"`).
    fn default() -> Self {
        Self {
            id: String::new(),
            title: String::new(),
            status: TaskStatus::default(),
            anchor: None,
            created_at: String::new(),
            updated_at: String::new(),
            body: String::new(),
            marked: false,
            parent_id: None,
            blocks: Vec::new(),
            kind: default_kind(),
            priority: String::new(),
            summary: String::new(),
            feature_id: None,
            labels: Vec::new(),
            links: Vec::new(),
            fields: BTreeMap::new(),
            extra: BTreeMap::new(),
        }
    }
}

impl Entity for Task {
    const DIR: &'static str = TASKS_DIR;
    const LABEL: &'static str = "task";
    fn id(&self) -> &str {
        &self.id
    }
    fn updated_at(&self) -> &str {
        &self.updated_at
    }
    fn touch(&mut self, now: &str) {
        if self.created_at.is_empty() {
            self.created_at = now.to_string();
        }
        self.updated_at = now.to_string();
    }
}

impl Task {
    /// Reads a task from a JSON file.
    pub fn read_from_file<P: AsRef<std::path::Path>>(path: P) -> Result<Self, String> {
        let content = std::fs::read_to_string(path)
            .map_err(|e| format!("Failed to read task file: {}", e))?;
        let task: Self = serde_json::from_str(&content)
            .map_err(|e| format!("Failed to deserialize task JSON: {}", e))?;
        Ok(task)
    }

    /// Writes the task to a JSON file.
    pub fn write_to_file<P: AsRef<std::path::Path>>(&self, path: P) -> Result<(), String> {
        let content = serde_json::to_string_pretty(self)
            .map_err(|e| format!("Failed to serialize task to JSON: {}", e))?;
        crate::items::write_atomic(path.as_ref(), &format!("{}\n", content))
    }
}


/// Generates the JSON Schema for the Task structure.
pub fn get_schema() -> String {
    let schema = schemars::schema_for!(Task);
    serde_json::to_string_pretty(&schema).unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn complete_item_files_deserialize() {
        let task: Task = serde_json::from_str(
            r#"{"id":"x-1","title":"t","status":"todo","anchor":null,"created_at":"","updated_at":"",
                "body":"","marked":false,"kind":"task","feature_id":"f","links":[{"type":"item","item_id":"f"}],
                "fields":{"a":"b"},"labels":[],"blocks":[]}"#,
        )
        .unwrap();
        assert_eq!(task.feature_id.as_deref(), Some("f"));
        assert_eq!(task.links.len(), 1);

        let feature: crate::items::Feature = serde_json::from_str(
            r#"{"id":"f","title":"F","status":"planned","body":"","created_at":"","updated_at":"","roadmap_id":"r"}"#,
        )
        .unwrap();
        assert_eq!(feature.roadmap_id.as_deref(), Some("r"));

        let roadmap: crate::items::RoadmapItem = serde_json::from_str(
            r#"{"id":"r","title":"R","kind":"phase","status":"planned","order":10,"body":"","created_at":"","updated_at":""}"#,
        )
        .unwrap();
        assert_eq!(roadmap.order, 10);
    }

    #[test]
    fn task_schema_is_valid_json() {
        let schema = get_schema();
        let parsed: serde_json::Value =
            serde_json::from_str(&schema).expect("Generated task schema must be valid JSON");
        assert!(parsed.is_object());
    }

    #[test]
    fn test_task_serialization_roundtrip() {
        let temp_dir = std::env::temp_dir();
        let test_file_path = temp_dir.join("nexus_test_task.json");

        let mut extra_fields = BTreeMap::new();
        extra_fields.insert(
            "node_name".to_string(),
            Value::String("some_function".to_string()),
        );
        extra_fields.insert(
            "content_hash".to_string(),
            Value::String("abc123hash".to_string()),
        );

        let task = Task {
            id: "e5b0c442-98fc-11e3-8136-123456789abc".to_string(),
            title: "Test Task Serialization".to_string(),
            status: TaskStatus::new(TaskStatus::IN_PROGRESS),
            anchor: Some(TaskAnchor {
                file_path: "src/main.rs".to_string(),
                extra: extra_fields,
            }),
            created_at: "2026-07-16T00:17:52Z".to_string(),
            updated_at: "2026-07-16T00:18:00Z".to_string(),
            body: "This is a serialization test body.".to_string(),
            marked: false,
            parent_id: Some("parent-uuid-123".to_string()),
            blocks: vec!["blocked-child-uuid".to_string()],
            ..Default::default()
        };

        task.write_to_file(&test_file_path).unwrap();
        let loaded_task = Task::read_from_file(&test_file_path).unwrap();

        assert_eq!(task.id, loaded_task.id);
        assert_eq!(task.title, loaded_task.title);
        assert_eq!(task.status, loaded_task.status);
        assert_eq!(task.created_at, loaded_task.created_at);
        assert_eq!(task.updated_at, loaded_task.updated_at);
        assert_eq!(task.body, loaded_task.body);
        assert_eq!(task.parent_id, loaded_task.parent_id);
        assert_eq!(task.blocks, loaded_task.blocks);

        let anchor = task.anchor.as_ref().unwrap();
        let loaded_anchor = loaded_task.anchor.as_ref().unwrap();
        assert_eq!(anchor.file_path, loaded_anchor.file_path);
        assert_eq!(
            anchor.extra.get("node_name"),
            loaded_anchor.extra.get("node_name")
        );
        assert_eq!(
            anchor.extra.get("content_hash"),
            loaded_anchor.extra.get("content_hash")
        );

        let _ = fs::remove_file(test_file_path);
    }
}
