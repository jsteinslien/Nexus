//! Shared building blocks for everything stored as one JSON file per item
//! under `.nexus/`: work items (`tasks/`), features (`features/`) and roadmap
//! items (`roadmap/`).
//!
//! Each file requires `id` and `title`, and its name must match `<id>.json`.
//! Invalid files produce individual [`LoadError`]s. Atomic writes keep readers
//! from seeing partial JSON.

use schemars::JsonSchema;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::path::{Path, PathBuf};

use crate::task::TaskAnchor;

pub const NEXUS_DIR: &str = ".nexus";
pub const TASKS_DIR: &str = "tasks";
pub const FEATURES_DIR: &str = "features";
pub const ROADMAP_DIR: &str = "roadmap";
pub const SCHEMA_DIR: &str = "schema";

/// What a [`Link`] points at.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum LinkType {
    /// A source file (optionally a line range), repo-relative `path`.
    File,
    /// A Markdown/doc file (optionally `path#heading`), repo-relative.
    Doc,
    /// A tree-sitter anchored symbol; uses `anchor`.
    Code,
    /// Another Nexus item (task, feature or roadmap item); uses `item_id`.
    Item,
    /// An external URL; uses `url`.
    Url,
}

/// A typed reference from an item to code, docs, another item or the web.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct Link {
    #[serde(rename = "type")]
    pub link_type: LinkType,
    /// Repo-relative path for `file` and `doc` links. Docs may add `#heading`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// Optional 1-based line range for `file` links.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_line: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_line: Option<u32>,
    /// Tree-sitter anchor for `code` links (same shape as a task anchor).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<TaskAnchor>,
    /// Target id for `item` links.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_id: Option<String>,
    /// Target for `url` links.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Short human note about why this link exists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// Unknown keys, kept as-is (see `Feature::extra`).
    #[serde(flatten, default)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

fn default_feature_status() -> String {
    "planned".to_string()
}

fn default_roadmap_kind() -> String {
    "phase".to_string()
}

fn null_as_default_feature_status<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Ok(Option::<String>::deserialize(d)?.unwrap_or_else(default_feature_status))
}

fn null_as_default_roadmap_kind<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Ok(Option::<String>::deserialize(d)?.unwrap_or_else(default_roadmap_kind))
}

/// Agents (and many JSON tools) write `null` for "no value". `#[serde(default)]`
/// only covers a *missing* key, so without this an explicit `null` in any
/// optional field would make the whole item fail to load.
pub mod nulls {
    use serde::{Deserialize, Deserializer};

    /// `null` (or a missing key, together with `#[serde(default)]`) becomes `T::default()`.
    pub fn or_default<'de, D, T>(d: D) -> Result<T, D::Error>
    where
        D: Deserializer<'de>,
        T: Deserialize<'de> + Default,
    {
        Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
    }
}

/// A product feature or capability, optionally placed on the roadmap.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct Feature {
    pub id: String,
    pub title: String,
    /// Free string. Suggested: planned, in_progress, shipped, dropped, deferred.
    #[serde(default = "default_feature_status", deserialize_with = "null_as_default_feature_status")]
    pub status: String,
    /// Free string. Suggested: p0, p1, p2, p3.
    #[serde(default, skip_serializing_if = "String::is_empty", deserialize_with = "crate::items::nulls::or_default")]
    pub priority: String,
    /// One-line description shown in lists.
    #[serde(default, skip_serializing_if = "String::is_empty", deserialize_with = "crate::items::nulls::or_default")]
    pub summary: String,
    /// Long-form Markdown (specification, acceptance criteria, notes).
    #[serde(default, deserialize_with = "crate::items::nulls::or_default")]
    pub body: String,
    /// Roadmap item (phase/milestone/horizon) this feature belongs to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub roadmap_id: Option<String>,
    /// Ids of features that must land first.
    #[serde(default, skip_serializing_if = "Vec::is_empty", deserialize_with = "crate::items::nulls::or_default")]
    pub depends_on: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty", deserialize_with = "crate::items::nulls::or_default")]
    pub labels: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty", deserialize_with = "crate::items::nulls::or_default")]
    pub links: Vec<Link>,
    /// Extra key/value metadata (string values only).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty", deserialize_with = "crate::items::nulls::or_default")]
    pub fields: BTreeMap<String, String>,
    #[serde(default, deserialize_with = "crate::items::nulls::or_default")]
    pub created_at: String,
    #[serde(default, deserialize_with = "crate::items::nulls::or_default")]
    pub updated_at: String,
    /// Keys this version of Nexus does not know (added by an agent, a script or
    /// a newer Nexus). Kept as-is so saving an item never deletes them.
    #[serde(flatten, default)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

/// A phase, milestone or horizon on the roadmap.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct RoadmapItem {
    pub id: String,
    pub title: String,
    /// Free string. Suggested: phase, milestone, horizon.
    #[serde(default = "default_roadmap_kind", deserialize_with = "null_as_default_roadmap_kind")]
    pub kind: String,
    /// Free string. Suggested: planned, in_progress, done, deferred.
    #[serde(default = "default_feature_status", deserialize_with = "null_as_default_feature_status")]
    pub status: String,
    /// Sort position within the roadmap (ascending).
    #[serde(default, deserialize_with = "crate::items::nulls::or_default")]
    pub order: i64,
    #[serde(default, skip_serializing_if = "String::is_empty", deserialize_with = "crate::items::nulls::or_default")]
    pub summary: String,
    #[serde(default, deserialize_with = "crate::items::nulls::or_default")]
    pub body: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty", deserialize_with = "crate::items::nulls::or_default")]
    pub labels: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty", deserialize_with = "crate::items::nulls::or_default")]
    pub links: Vec<Link>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty", deserialize_with = "crate::items::nulls::or_default")]
    pub fields: BTreeMap<String, String>,
    #[serde(default, deserialize_with = "crate::items::nulls::or_default")]
    pub created_at: String,
    #[serde(default, deserialize_with = "crate::items::nulls::or_default")]
    pub updated_at: String,
    /// Keys this version of Nexus does not know (added by an agent, a script or
    /// a newer Nexus). Kept as-is so saving an item never deletes them.
    #[serde(flatten, default)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

/// Something stored as `.nexus/<DIR>/<id>.json`.
pub trait Entity: Serialize + DeserializeOwned {
    /// Directory under `.nexus/`.
    const DIR: &'static str;
    /// Singular name used in messages and validation reports.
    const LABEL: &'static str;
    fn id(&self) -> &str;
    fn updated_at(&self) -> &str;
    /// Stamp `updated_at` (and `created_at` when it was never set).
    fn touch(&mut self, now: &str);
}

impl Entity for Feature {
    const DIR: &'static str = FEATURES_DIR;
    const LABEL: &'static str = "feature";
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

impl Entity for RoadmapItem {
    const DIR: &'static str = ROADMAP_DIR;
    const LABEL: &'static str = "roadmap item";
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

/// A file that could not be loaded, with the reason. Shown to the user.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct LoadError {
    /// Path relative to the project root, e.g. `.nexus/features/x.json`.
    pub file: String,
    pub message: String,
}

#[derive(Debug)]
pub struct LoadResult<T> {
    pub items: Vec<T>,
    pub errors: Vec<LoadError>,
}

/// Ids become file names, so they must not be able to escape the directory.
pub fn validate_id(id: &str) -> Result<(), String> {
    let ok = !id.is_empty()
        && id.len() <= 120
        && !id.starts_with('.')
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.');
    if ok {
        Ok(())
    } else {
        Err(format!(
            "Invalid id {:?}: use letters, digits, '-', '_' or '.' (max 120 chars, no leading '.')",
            id
        ))
    }
}

/// True for a symbolic link (also a dangling one). `exists()` follows links,
/// so it is the wrong check before writing.
pub fn is_symlink(path: &Path) -> bool {
    std::fs::symlink_metadata(path).map(|m| m.file_type().is_symlink()).unwrap_or(false)
}

/// `.nexus/` content comes from the repository (a clone, a branch), so a
/// symlink in it could point anywhere: never read or write through one.
fn refuse_symlink(path: &Path) -> Result<(), String> {
    if is_symlink(path) {
        Err(format!("{} is a symbolic link; Nexus does not follow links inside .nexus/", path.display()))
    } else {
        Ok(())
    }
}

/// Fails if `.nexus/` or `.nexus/<DIR>/` is a symbolic link.
pub(crate) fn check_entity_dir<T: Entity>(project_root: &Path) -> Result<(), String> {
    refuse_symlink(&project_root.join(NEXUS_DIR))?;
    refuse_symlink(&entity_dir::<T>(project_root))
}

pub fn entity_dir<T: Entity>(project_root: &Path) -> PathBuf {
    project_root.join(NEXUS_DIR).join(T::DIR)
}

pub fn entity_path<T: Entity>(project_root: &Path, id: &str) -> Result<PathBuf, String> {
    validate_id(id)?;
    Ok(entity_dir::<T>(project_root).join(format!("{}.json", id)))
}

/// Counter that makes temp-file names unique inside this process, so two
/// threads saving the same file at once never share (and clobber) a temp file.
static TMP_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Write `contents` to `path` atomically (temp file in the same dir + rename).
pub fn write_atomic(path: &Path, contents: &str) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| format!("Invalid path: {}", path.display()))?;
    std::fs::create_dir_all(parent)
        .map_err(|e| format!("Failed to create {}: {}", parent.display(), e))?;
    let file_name = path
        .file_name()
        .ok_or_else(|| format!("Invalid path: {}", path.display()))?
        .to_string_lossy();
    // Dot-prefixed `.tmp` names are ignored by loaders and by the watcher.
    // Process id + counter: unique across processes and across threads.
    let n = TMP_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = parent.join(format!(".{}.{}-{}.tmp", file_name, std::process::id(), n));
    // Flush to disk before the rename, so a crash never leaves an empty file
    // in place of the old one. (The rename itself replaces a symlink at `path`
    // rather than writing through it.)
    let written = std::fs::File::create(&tmp).and_then(|mut f| {
        use std::io::Write;
        f.write_all(contents.as_bytes())?;
        f.sync_all()
    });
    if let Err(e) = written {
        // Don't leave a half-written temp file behind (e.g. disk full).
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("Failed to write {}: {}", tmp.display(), e));
    }
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("Failed to replace {}: {}", path.display(), e)
    })
}

pub fn read_entity<T: Entity>(project_root: &Path, id: &str) -> Result<T, String> {
    let path = entity_path::<T>(project_root, id)?;
    check_entity_dir::<T>(project_root)?;
    refuse_symlink(&path)?;
    let content = std::fs::read_to_string(&path)
        .map_err(|e| format!("Failed to read {} {}: {}", T::LABEL, id, e))?;
    serde_json::from_str(&content).map_err(|e| format!("Invalid {} file {}: {}", T::LABEL, id, e))
}

/// Stamps timestamps and writes the item atomically.
pub fn save_entity<T: Entity>(project_root: &Path, entity: &mut T) -> Result<(), String> {
    let now = chrono::Utc::now().to_rfc3339();
    entity.touch(&now);
    write_entity(project_root, entity)
}

/// Like [`save_entity`], but refuses to overwrite a file that changed on disk
/// (for example, edited by an agent) since the caller loaded it.
///
/// `expected` is the version the caller started editing from (its "base").
/// The whole on-disk item is compared with it, not just `updated_at`: agents
/// often edit a field without touching the timestamp. A file that was deleted
/// or no longer parses also counts as a conflict, so a half-written agent edit
/// is never overwritten. `None` skips the check (brand-new items).
///
/// Note: the check and the write are two separate filesystem steps, so an
/// edit that lands in the few microseconds between them can still be lost.
/// Closing that window would need file locking, which agents don't use.
pub fn save_entity_checked<T: Entity>(
    project_root: &Path,
    entity: &mut T,
    expected: Option<&T>,
) -> Result<(), String> {
    if let Some(expected) = expected {
        let path = entity_path::<T>(project_root, entity.id())?;
        if !path.exists() {
            return Err(format!(
                "This {} was deleted on disk since you opened it. Copy your changes elsewhere if you need them.",
                T::LABEL
            ));
        }
        let on_disk = read_entity::<T>(project_root, entity.id()).map_err(|e| {
            format!("Not saved: the file on disk cannot be read ({}). Fix or reload it first.", e)
        })?;
        // Compare as JSON values: field order and formatting don't matter.
        if serde_json::to_value(&on_disk).ok() != serde_json::to_value(expected).ok() {
            return Err(format!(
                "This {} was changed on disk since you opened it. Reload it before saving.",
                T::LABEL
            ));
        }
    }
    save_entity(project_root, entity)
}

/// Writes the item as-is (no timestamp changes).
pub fn write_entity<T: Entity>(project_root: &Path, entity: &T) -> Result<(), String> {
    let path = entity_path::<T>(project_root, entity.id())?;
    check_entity_dir::<T>(project_root)?;
    let json = serde_json::to_string_pretty(entity)
        .map_err(|e| format!("Failed to serialize {}: {}", T::LABEL, e))?;
    write_atomic(&path, &format!("{}\n", json))
}

pub fn delete_entity<T: Entity>(project_root: &Path, id: &str) -> Result<(), String> {
    let path = entity_path::<T>(project_root, id)?;
    check_entity_dir::<T>(project_root)?;
    std::fs::remove_file(&path).map_err(|e| format!("Failed to delete {} {}: {}", T::LABEL, id, e))
}

/// Loads every `*.json` item in the entity directory. A missing directory is
/// an empty result, not an error. Unreadable/invalid files, and files whose
/// `id` differs from the file name, are collected in `errors`.
pub fn list_entities<T: Entity>(project_root: &Path) -> LoadResult<T> {
    let dir = entity_dir::<T>(project_root);
    let mut items = Vec::new();
    let mut errors = Vec::new();
    if let Err(message) = check_entity_dir::<T>(project_root) {
        errors.push(LoadError { file: format!("{}/{}/", NEXUS_DIR, T::DIR), message });
        return LoadResult { items, errors };
    }

    let read_dir = match std::fs::read_dir(&dir) {
        Ok(rd) => rd,
        // A missing directory just means "no items of this kind yet".
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return LoadResult { items, errors },
        // Anything else (permissions, not a directory, ...) must be visible.
        Err(e) => {
            errors.push(LoadError {
                file: format!("{}/{}/", NEXUS_DIR, T::DIR),
                message: format!("Cannot read directory: {}", e),
            });
            return LoadResult { items, errors };
        }
    };

    let mut paths: Vec<PathBuf> = read_dir
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.extension().and_then(|s| s.to_str()) == Some("json")
                && !p
                    .file_name()
                    .map(|n| n.to_string_lossy().starts_with('.'))
                    .unwrap_or(false)
        })
        .collect();
    paths.sort();

    for path in paths {
        let rel = format!(
            "{}/{}/{}",
            NEXUS_DIR,
            T::DIR,
            path.file_name().unwrap_or_default().to_string_lossy()
        );
        if let Err(message) = refuse_symlink(&path) {
            errors.push(LoadError { file: rel, message });
            continue;
        }
        let content = match std::fs::read_to_string(&path) {
            Ok(c) => c,
            Err(e) => {
                errors.push(LoadError {
                    file: rel,
                    message: format!("Cannot read file: {}", e),
                });
                continue;
            }
        };
        match serde_json::from_str::<T>(&content) {
            Ok(item) => {
                let stem = path
                    .file_stem()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_default();
                if item.id() != stem {
                    errors.push(LoadError {
                        file: rel,
                        message: format!(
                            "id {:?} does not match the file name {:?}; rename the file or fix the id",
                            item.id(),
                            stem
                        ),
                    });
                } else if let Err(msg) = validate_id(item.id()) {
                    errors.push(LoadError { file: rel, message: msg });
                } else {
                    items.push(item);
                }
            }
            Err(e) => errors.push(LoadError {
                file: rel,
                message: format!("Invalid JSON: {}", e),
            }),
        }
    }

    LoadResult { items, errors }
}

/// `"Fix login redirect!"` -> `"fix-login-redirect"` (at most ~32 chars, cut on a word boundary).
pub fn slugify(title: &str) -> String {
    let mut words: Vec<String> = Vec::new();
    let mut current = String::new();
    for c in title.chars() {
        if c.is_ascii_alphanumeric() {
            current.push(c.to_ascii_lowercase());
        } else if !current.is_empty() {
            words.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        words.push(current);
    }

    let mut slug = String::new();
    for word in words {
        let candidate_len = if slug.is_empty() { word.len() } else { slug.len() + 1 + word.len() };
        if candidate_len > 32 && !slug.is_empty() {
            break;
        }
        if !slug.is_empty() {
            slug.push('-');
        }
        slug.push_str(&word);
        if slug.len() >= 32 {
            slug.truncate(32);
            break;
        }
    }
    if slug.is_empty() {
        "item".to_string()
    } else {
        slug
    }
}

/// Four random base-36 characters. Not cryptographic; only needs to make
/// simultaneous ids from different branches practically never collide.
fn random_suffix() -> String {
    const ALPHABET: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let mut hasher = RandomState::new().build_hasher();
    hasher.write_u128(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0),
    );
    let mut n = hasher.finish();
    let mut out = String::with_capacity(4);
    for _ in 0..4 {
        out.push(ALPHABET[(n % 36) as usize] as char);
        n /= 36;
    }
    out
}

/// Readable collision-safe id, e.g. `auth-login-7k2f`. Never returns an id
/// already used by a task, feature or roadmap item in this project.
pub fn new_id(project_root: &Path, title: &str) -> String {
    let slug = slugify(title);
    loop {
        let candidate = format!("{}-{}", slug, random_suffix());
        let taken = [TASKS_DIR, FEATURES_DIR, ROADMAP_DIR].iter().any(|dir| {
            project_root
                .join(NEXUS_DIR)
                .join(dir)
                .join(format!("{}.json", candidate))
                .exists()
        });
        if !taken {
            return candidate;
        }
    }
}

/// Writes the JSON Schemas agents can validate against into `.nexus/schema/`.
pub fn write_schemas(nexus_path: &Path) -> Result<(), String> {
    let dir = nexus_path.join(SCHEMA_DIR);
    refuse_symlink(nexus_path)?;
    refuse_symlink(&dir)?;
    let schemas: [(&str, String); 3] = [
        ("task.schema.json", crate::task::get_schema()),
        (
            "feature.schema.json",
            serde_json::to_string_pretty(&schemars::schema_for!(Feature)).unwrap_or_default(),
        ),
        (
            "roadmap.schema.json",
            serde_json::to_string_pretty(&schemars::schema_for!(RoadmapItem)).unwrap_or_default(),
        ),
    ];
    for (name, json) in schemas {
        write_atomic(&dir.join(name), &format!("{}\n", json))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("nexus_items_{}_{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn feature(id: &str) -> Feature {
        serde_json::from_str(&format!(r#"{{"id":"{}","title":"A feature"}}"#, id)).unwrap()
    }

    #[test]
    fn minimal_json_loads_with_defaults() {
        let f = feature("login-1abc");
        assert_eq!(f.status, "planned");
        assert!(f.links.is_empty());
        let r: RoadmapItem = serde_json::from_str(r#"{"id":"p0","title":"Phase 0"}"#).unwrap();
        assert_eq!(r.kind, "phase");
        assert_eq!(r.order, 0);
    }

    #[test]
    fn explicit_nulls_load_as_defaults() {
        let t: crate::task::Task = serde_json::from_str(
            r#"{"id":"t-1","title":"T","status":null,"kind":null,"priority":null,"summary":null,
                "body":null,"labels":null,"links":null,"fields":null,"blocks":null,"marked":null,
                "created_at":null,"updated_at":null,"feature_id":null,"parent_id":null,"anchor":null}"#,
        )
        .unwrap();
        assert_eq!(t.status.0, "todo");
        assert_eq!(t.kind, "task");
        assert!(t.labels.is_empty() && t.body.is_empty() && t.feature_id.is_none());

        let f: Feature = serde_json::from_str(
            r#"{"id":"f-1","title":"F","status":null,"depends_on":null,"roadmap_id":null,"links":[{"type":"doc","path":"a.md","note":null}]}"#,
        )
        .unwrap();
        assert_eq!(f.status, "planned");
        assert_eq!(f.links.len(), 1);

        let r: RoadmapItem =
            serde_json::from_str(r#"{"id":"r-1","title":"R","kind":null,"status":null,"order":null}"#).unwrap();
        assert_eq!((r.kind.as_str(), r.status.as_str(), r.order), ("phase", "planned", 0));
    }

    #[test]
    fn feature_round_trips_with_links_and_fields() {
        let root = temp_root("roundtrip");
        let mut f = feature("login-1abc");
        f.roadmap_id = Some("phase-1".into());
        f.fields.insert("origin".into(), "B-02".into());
        f.links.push(Link {
            link_type: LinkType::Doc,
            path: Some("docs/auth.md#login".into()),
            start_line: None,
            end_line: None,
            anchor: None,
            item_id: None,
            url: None,
            note: None,
            extra: BTreeMap::new(),
        });
        save_entity(&root, &mut f).unwrap();
        assert!(!f.updated_at.is_empty());
        let back: Feature = read_entity(&root, "login-1abc").unwrap();
        assert_eq!(back, f);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn list_reports_bad_files_without_failing() {
        let root = temp_root("badfiles");
        let mut good = feature("good-1abc");
        save_entity(&root, &mut good).unwrap();
        let dir = entity_dir::<Feature>(&root);
        std::fs::write(dir.join("broken.json"), "{ not json").unwrap();
        std::fs::write(dir.join("mismatch.json"), r#"{"id":"other","title":"x"}"#).unwrap();
        std::fs::write(dir.join(".hidden.json.1.tmp"), "ignored").unwrap();

        let result = list_entities::<Feature>(&root);
        assert_eq!(result.items.len(), 1);
        assert_eq!(result.errors.len(), 2);
        assert!(result.errors.iter().any(|e| e.file.ends_with("broken.json")));
        assert!(result.errors.iter().any(|e| e.message.contains("does not match")));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn missing_directory_is_empty_not_error() {
        let root = temp_root("missingdir");
        let result = list_entities::<RoadmapItem>(&root);
        assert!(result.items.is_empty() && result.errors.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn ids_cannot_escape_the_directory() {
        for bad in ["", "../x", "a/b", ".hidden", "a b", "x\\y"] {
            assert!(validate_id(bad).is_err(), "{:?} should be rejected", bad);
        }
        for good in ["auth-login-7k2f", "UUID-4c74-2330", "p0", "B-02", "a.b_c"] {
            assert!(validate_id(good).is_ok(), "{:?} should be accepted", good);
        }
        let root = temp_root("escape");
        assert!(read_entity::<Feature>(&root, "../../etc/passwd").is_err());
        assert!(delete_entity::<Feature>(&root, "../x").is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn slugify_and_new_id_are_readable_and_unique() {
        assert_eq!(slugify("Fix login redirect!"), "fix-login-redirect");
        assert_eq!(slugify("  ***  "), "item");
        assert!(slugify("a very long title that keeps going and going forever").len() <= 32);

        let root = temp_root("newid");
        let a = new_id(&root, "Fix login redirect");
        assert!(a.starts_with("fix-login-redirect-"));
        assert_eq!(a.len(), "fix-login-redirect-".len() + 4);
        assert!(validate_id(&a).is_ok());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn unknown_keys_survive_load_edit_and_save() {
        let root = temp_root("unknown");
        let path = entity_path::<Feature>(&root, "x-1abc").unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, r#"{"id":"x-1abc","title":"T","estimate":3,"owner":{"name":"agent"}}"#).unwrap();
        let base: Feature = read_entity(&root, "x-1abc").unwrap();
        let mut edited = base.clone();
        edited.title = "Edited".into();
        save_entity_checked(&root, &mut edited, Some(&base)).unwrap();
        let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(v["title"], "Edited");
        assert_eq!(v["estimate"], 3);
        assert_eq!(v["owner"]["name"], "agent");

        // An agent changing only an unknown key is still detected as an outside change.
        let mut agent = v.clone();
        agent["estimate"] = serde_json::json!(5);
        std::fs::write(&path, agent.to_string()).unwrap();
        let mut mine = edited.clone();
        mine.title = "Mine".into();
        assert!(save_entity_checked(&root, &mut mine, Some(&edited)).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn checked_save_refuses_outside_changes_even_without_timestamp_change() {
        let root = temp_root("checked");
        let mut f = feature("checked-1abc");
        save_entity(&root, &mut f).unwrap();
        let base = f.clone();

        // An agent edits a field but leaves `updated_at` alone.
        let mut agent = base.clone();
        agent.status = "shipped".into();
        write_entity(&root, &agent).unwrap();
        let mut mine = base.clone();
        mine.title = "Mine".into();
        assert!(save_entity_checked(&root, &mut mine, Some(&base)).is_err());
        assert_eq!(read_entity::<Feature>(&root, "checked-1abc").unwrap().status, "shipped");

        // Unchanged on disk: the save goes through.
        let mut mine = agent.clone();
        mine.title = "Mine".into();
        save_entity_checked(&root, &mut mine, Some(&agent)).unwrap();
        assert_eq!(read_entity::<Feature>(&root, "checked-1abc").unwrap().title, "Mine");

        // Half-written (invalid) file on disk: refused and left untouched.
        let path = entity_path::<Feature>(&root, "checked-1abc").unwrap();
        std::fs::write(&path, "{ \"id\": \"checked-1abc\", ").unwrap();
        let mut again = mine.clone();
        assert!(save_entity_checked(&root, &mut again, Some(&mine)).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{ \"id\": \"checked-1abc\", ");

        // Deleted on disk: refused, not silently recreated.
        std::fs::remove_file(&path).unwrap();
        assert!(save_entity_checked(&root, &mut again, Some(&mine)).is_err());
        assert!(!path.exists());

        // New items (no base) are written.
        let mut fresh = feature("fresh-1abc");
        save_entity_checked(&root, &mut fresh, None).unwrap();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_inside_nexus_are_never_followed() {
        let root = temp_root("symlinks");
        let outside = temp_root("symlinks_outside");
        std::fs::create_dir_all(root.join(NEXUS_DIR)).unwrap();
        // `.nexus/features` -> a directory outside the project.
        std::os::unix::fs::symlink(&outside, entity_dir::<Feature>(&root)).unwrap();
        let mut f = feature("x-1abc");
        assert!(save_entity(&root, &mut f).is_err());
        assert!(std::fs::read_dir(&outside).unwrap().next().is_none(), "nothing written outside");
        let listed = list_entities::<Feature>(&root);
        assert!(listed.items.is_empty() && listed.errors.len() == 1);

        // A task file that is a link to a file outside the project is not read.
        std::fs::create_dir_all(entity_dir::<crate::task::Task>(&root)).unwrap();
        let secret = outside.join("secret.json");
        std::fs::write(&secret, r#"{"id":"t-1","title":"secret"}"#).unwrap();
        std::os::unix::fs::symlink(&secret, entity_dir::<crate::task::Task>(&root).join("t-1.json")).unwrap();
        assert!(read_entity::<crate::task::Task>(&root, "t-1").is_err());
        let tasks = list_entities::<crate::task::Task>(&root);
        assert!(tasks.items.is_empty() && tasks.errors.len() == 1);
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&outside);
    }

    #[test]
    fn atomic_writes_leave_no_temp_files() {
        let root = temp_root("atomic");
        let path = root.join("x.json");
        // Several threads writing the same file must not trip over one temp file.
        let handles: Vec<_> = (0..8)
            .map(|i| {
                let path = path.clone();
                std::thread::spawn(move || write_atomic(&path, &format!("{{\"n\":{}}}", i)))
            })
            .collect();
        for h in handles {
            h.join().unwrap().unwrap();
        }
        let names: Vec<String> = std::fs::read_dir(&root)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        assert_eq!(names, vec!["x.json".to_string()]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn schemas_are_written_and_valid_json() {
        let root = temp_root("schemas");
        let nexus = root.join(NEXUS_DIR);
        write_schemas(&nexus).unwrap();
        for name in ["task", "feature", "roadmap"] {
            let text = std::fs::read_to_string(nexus.join("schema").join(format!("{}.schema.json", name))).unwrap();
            let v: serde_json::Value = serde_json::from_str(&text).unwrap();
            assert!(v.is_object());
        }
        let _ = std::fs::remove_dir_all(&root);
    }
}
