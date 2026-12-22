//! Loads a whole `.nexus/` project (tasks, features, roadmap) in one pass and
//! checks it for problems an agent or human may have introduced by editing
//! the JSON files directly: dangling references, id clashes, malformed links.
//!
//! The GUI (`load_project_data` command) and the `nexus-validate` CLI share
//! this code so both report exactly the same things.

use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::path::Path;

use crate::items::{
    list_entities, Feature, Link, LinkType, LoadError, RoadmapItem, FEATURES_DIR, ROADMAP_DIR,
    TASKS_DIR,
};
use crate::task::Task;

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Error,
    Warning,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ValidationIssue {
    pub severity: Severity,
    /// "task", "feature" or "roadmap item".
    pub entity: String,
    pub id: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProjectData {
    pub tasks: Vec<Task>,
    pub features: Vec<Feature>,
    pub roadmap: Vec<RoadmapItem>,
    /// Files that could not be loaded at all.
    pub load_errors: Vec<LoadError>,
    /// Problems in files that did load (dangling ids, bad links, ...).
    pub issues: Vec<ValidationIssue>,
}

impl ProjectData {
    pub fn error_count(&self) -> usize {
        self.load_errors.len()
            + self
                .issues
                .iter()
                .filter(|i| i.severity == Severity::Error)
                .count()
    }
}

pub fn load_project_data(project_root: &Path) -> ProjectData {
    let tasks = list_entities::<Task>(project_root);
    let features = list_entities::<Feature>(project_root);
    let roadmap = list_entities::<RoadmapItem>(project_root);

    let mut load_errors = tasks.errors;
    load_errors.extend(features.errors);
    load_errors.extend(roadmap.errors);

    let issues = validate(project_root, &tasks.items, &features.items, &roadmap.items);

    ProjectData {
        tasks: tasks.items,
        features: features.items,
        roadmap: roadmap.items,
        load_errors,
        issues,
    }
}

fn issue(severity: Severity, entity: &str, id: &str, message: String) -> ValidationIssue {
    ValidationIssue {
        severity,
        entity: entity.to_string(),
        id: id.to_string(),
        message,
    }
}

pub fn validate(
    project_root: &Path,
    tasks: &[Task],
    features: &[Feature],
    roadmap: &[RoadmapItem],
) -> Vec<ValidationIssue> {
    let mut out = Vec::new();

    // Every id must be unique across all three kinds, because `item` links
    // and Copy Context resolve ids without knowing the kind.
    let mut kinds: HashMap<&str, &str> = HashMap::new();
    let all_ids = tasks
        .iter()
        .map(|t| (t.id.as_str(), TASKS_DIR))
        .chain(features.iter().map(|f| (f.id.as_str(), FEATURES_DIR)))
        .chain(roadmap.iter().map(|r| (r.id.as_str(), ROADMAP_DIR)));
    for (id, dir) in all_ids {
        if let Some(prev) = kinds.insert(id, dir) {
            out.push(issue(
                Severity::Error,
                "item",
                id,
                format!("id is used in both {}/ and {}/; ids must be unique", prev, dir),
            ));
        }
    }

    // Looked up by id: a linear search per reference is quadratic in the project.
    let parents: HashMap<&str, Option<&str>> = tasks.iter().map(|t| (t.id.as_str(), t.parent_id.as_deref())).collect();
    let depends: HashMap<&str, &[String]> = features.iter().map(|f| (f.id.as_str(), f.depends_on.as_slice())).collect();
    let roadmap_ids: HashSet<&str> = roadmap.iter().map(|r| r.id.as_str()).collect();

    for t in tasks {
        let e = "task";
        if let Some(parent) = &t.parent_id {
            if parent == &t.id {
                out.push(issue(Severity::Error, e, &t.id, "parent_id points at itself".into()));
            } else if !parents.contains_key(parent.as_str()) {
                out.push(issue(
                    Severity::Error,
                    e,
                    &t.id,
                    format!("parent_id {:?} is not an existing task", parent),
                ));
            }
        }
        // A self-parent is reported above; only look for longer loops.
        if t.parent_id.as_deref() != Some(t.id.as_str()) && parent_chain_has_cycle(&parents, &t.id) {
            out.push(issue(
                Severity::Error,
                e,
                &t.id,
                "parent_id chain loops back to this task (a cycle)".into(),
            ));
        }
        if let Some(anchor) = &t.anchor {
            check_anchor_path(e, &t.id, "anchor", &anchor.file_path, &mut out);
        }
        for blocked in &t.blocks {
            if blocked == &t.id {
                out.push(issue(Severity::Warning, e, &t.id, "blocks itself".into()));
            } else if !parents.contains_key(blocked.as_str()) {
                out.push(issue(
                    Severity::Error,
                    e,
                    &t.id,
                    format!("blocks {:?} is not an existing task", blocked),
                ));
            }
        }
        if let Some(feature) = &t.feature_id {
            if !depends.contains_key(feature.as_str()) {
                out.push(issue(
                    Severity::Error,
                    e,
                    &t.id,
                    format!("feature_id {:?} is not an existing feature", feature),
                ));
            }
        }
        check_links(project_root, e, &t.id, &t.links, &kinds, &mut out);
    }

    for f in features {
        let e = "feature";
        if let Some(r) = &f.roadmap_id {
            if !roadmap_ids.contains(r.as_str()) {
                out.push(issue(
                    Severity::Error,
                    e,
                    &f.id,
                    format!("roadmap_id {:?} is not an existing roadmap item", r),
                ));
            }
        }
        // Dependency loops and self-references are planning mistakes worth
        // flagging, but nothing breaks on them, so they are warnings
        // (`nexus-validate` still exits 0). Parent cycles above are errors:
        // they break the task hierarchy.
        if depends_on_cycle(&depends, &f.id) {
            out.push(issue(
                Severity::Warning,
                e,
                &f.id,
                "depends_on leads back to this feature (a cycle)".into(),
            ));
        }
        for dep in &f.depends_on {
            if dep == &f.id {
                out.push(issue(Severity::Warning, e, &f.id, "depends_on itself".into()));
            } else if !depends.contains_key(dep.as_str()) {
                out.push(issue(
                    Severity::Error,
                    e,
                    &f.id,
                    format!("depends_on {:?} is not an existing feature", dep),
                ));
            }
        }
        check_links(project_root, e, &f.id, &f.links, &kinds, &mut out);
    }

    for r in roadmap {
        check_links(project_root, "roadmap item", &r.id, &r.links, &kinds, &mut out);
    }

    out
}

/// True when following `parent_id` upward from `start` comes back to `start`.
fn parent_chain_has_cycle(parents: &HashMap<&str, Option<&str>>, start: &str) -> bool {
    let parent_of = |id: &str| parents.get(id).copied().flatten();
    let mut seen: HashSet<&str> = HashSet::new();
    let mut current = parent_of(start);
    while let Some(id) = current {
        if id == start {
            return true;
        }
        if !seen.insert(id) {
            return false; // a loop further up that does not include `start`
        }
        current = parent_of(id);
    }
    false
}

/// True when `start` can reach itself through `depends_on` (longer than a self-reference).
fn depends_on_cycle(depends: &HashMap<&str, &[String]>, start: &str) -> bool {
    let deps_of = |id: &str| depends.get(id).copied().unwrap_or_default().iter().map(String::as_str);
    let mut stack: Vec<&str> = deps_of(start).filter(|d| *d != start).collect();
    let mut seen: HashSet<&str> = HashSet::new();
    while let Some(id) = stack.pop() {
        if id == start {
            return true;
        }
        if seen.insert(id) {
            stack.extend(deps_of(id));
        }
    }
    false
}

/// Not a portable repo-relative path: absolute (`/x`, `C:\x`, `\\server`)
/// or escaping with `..`, checked with both separators whatever the OS.
pub fn escapes_repo(path: &str) -> bool {
    let bytes = path.as_bytes();
    let drive = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    path.starts_with('/') || path.starts_with('\\') || drive || path.split(['/', '\\']).any(|c| c == "..")
}

/// Anchor paths must be repo-relative so they work on every machine and can
/// never point outside the project.
fn check_anchor_path(entity: &str, id: &str, at: &str, path: &str, out: &mut Vec<ValidationIssue>) {
    if path.is_empty() || escapes_repo(path) {
        out.push(issue(
            Severity::Error,
            entity,
            id,
            format!("{} file_path {:?} must be repo-relative without '..'", at, path),
        ));
    }
}

fn check_links(
    project_root: &Path,
    entity: &str,
    id: &str,
    links: &[Link],
    kinds: &HashMap<&str, &str>,
    out: &mut Vec<ValidationIssue>,
) {
    for (i, link) in links.iter().enumerate() {
        let at = format!("links[{}]", i);
        match link.link_type {
            LinkType::File | LinkType::Doc => match link.path.as_deref() {
                None | Some("") => out.push(issue(
                    Severity::Error,
                    entity,
                    id,
                    format!("{} ({:?}) needs a path", at, link.link_type),
                )),
                Some(path) => {
                    let candidates = crate::doclinks::link_path_candidates(path);
                    if candidates.iter().any(|c| escapes_repo(c)) {
                        out.push(issue(
                            Severity::Error,
                            entity,
                            id,
                            format!("{} path {:?} must be repo-relative without '..'", at, path),
                        ));
                    } else if !candidates.iter().any(|c| project_root.join(c).exists()) {
                        out.push(issue(
                            Severity::Warning,
                            entity,
                            id,
                            format!("{} path {:?} does not exist", at, path),
                        ));
                    }
                }
            },
            LinkType::Code => match &link.anchor {
                None => out.push(issue(
                    Severity::Error,
                    entity,
                    id,
                    format!("{} (code) needs an anchor", at),
                )),
                Some(anchor) => check_anchor_path(entity, id, &at, &anchor.file_path, out),
            },
            LinkType::Item => match link.item_id.as_deref() {
                None | Some("") => out.push(issue(
                    Severity::Error,
                    entity,
                    id,
                    format!("{} (item) needs item_id", at),
                )),
                Some(target) => {
                    if !kinds.contains_key(target) {
                        out.push(issue(
                            Severity::Error,
                            entity,
                            id,
                            format!("{} item_id {:?} does not exist", at, target),
                        ));
                    }
                }
            },
            LinkType::Url => {
                if link.url.as_deref().unwrap_or("").is_empty() {
                    out.push(issue(
                        Severity::Error,
                        entity,
                        id,
                        format!("{} (url) needs a url", at),
                    ));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::items::{save_entity, NEXUS_DIR};

    fn temp_root(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("nexus_store_{}_{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(NEXUS_DIR)).unwrap();
        dir
    }

    fn feature(id: &str) -> Feature {
        serde_json::from_str(&format!(r#"{{"id":"{}","title":"F"}}"#, id)).unwrap()
    }

    fn task(id: &str) -> Task {
        serde_json::from_str(&format!(r#"{{"id":"{}","title":"T"}}"#, id)).unwrap()
    }

    fn item_link(target: &str) -> Link {
        serde_json::from_str(&format!(r#"{{"type":"item","item_id":"{}"}}"#, target)).unwrap()
    }

    #[test]
    fn non_portable_paths_are_rejected_on_every_os() {
        for bad in ["/etc/passwd", "..\\..\\x", "C:\\x", "c:/x", "\\\\server\\share", "a/../../b"] {
            assert!(escapes_repo(bad), "{bad:?}");
        }
        for ok in ["src/a.ts", "docs/x.md#h", "a..b/c", "src\\win.ts"] {
            assert!(!escapes_repo(ok), "{ok:?}");
        }
    }

    #[test]
    fn clean_project_has_no_issues() {
        let root = temp_root("clean");
        let mut r: RoadmapItem = serde_json::from_str(r#"{"id":"phase-1","title":"P1"}"#).unwrap();
        save_entity(&root, &mut r).unwrap();
        let mut f = feature("feat-1");
        f.roadmap_id = Some("phase-1".into());
        save_entity(&root, &mut f).unwrap();
        let mut t = task("task-1");
        t.feature_id = Some("feat-1".into());
        t.links.push(item_link("phase-1"));
        save_entity(&root, &mut t).unwrap();

        let data = load_project_data(&root);
        assert_eq!(data.tasks.len(), 1);
        assert_eq!(data.features.len(), 1);
        assert_eq!(data.roadmap.len(), 1);
        assert!(data.load_errors.is_empty());
        assert!(data.issues.is_empty(), "{:?}", data.issues);
        assert_eq!(data.error_count(), 0);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn dangling_references_are_reported() {
        let root = temp_root("dangling");
        let mut f = feature("feat-1");
        f.roadmap_id = Some("nope".into());
        f.depends_on = vec!["ghost".into()];
        save_entity(&root, &mut f).unwrap();
        let mut t = task("task-1");
        t.parent_id = Some("missing-parent".into());
        t.blocks = vec!["missing-blocked".into()];
        t.feature_id = Some("missing-feature".into());
        t.links.push(item_link("missing-target"));
        save_entity(&root, &mut t).unwrap();

        let data = load_project_data(&root);
        let errors: Vec<_> = data
            .issues
            .iter()
            .filter(|i| i.severity == Severity::Error)
            .collect();
        assert_eq!(errors.len(), 6, "{:?}", data.issues);
        assert_eq!(data.error_count(), 6);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn id_reused_across_kinds_is_an_error() {
        let root = temp_root("dupe");
        let mut f = feature("same-id");
        save_entity(&root, &mut f).unwrap();
        let mut t = task("same-id");
        save_entity(&root, &mut t).unwrap();
        let data = load_project_data(&root);
        assert!(data
            .issues
            .iter()
            .any(|i| i.severity == Severity::Error && i.message.contains("both")));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn links_to_encoded_and_hash_paths_are_found() {
        let root = temp_root("linkpaths");
        std::fs::create_dir_all(root.join("C#")).unwrap();
        std::fs::write(root.join("C#/Main.cs"), "x").unwrap();
        std::fs::write(root.join("my notes.md"), "# Hi").unwrap();
        let mut t = task("task-1");
        t.links = serde_json::from_str(
            r##"[{"type":"file","path":"C#/Main.cs"},{"type":"doc","path":"my%20notes.md#hi"},{"type":"doc","path":"%2e%2e/secret.md"}]"##,
        )
        .unwrap();
        save_entity(&root, &mut t).unwrap();
        let issues = load_project_data(&root).issues;
        assert_eq!(issues.len(), 1, "{issues:?}");
        assert!(issues[0].severity == Severity::Error && issues[0].message.contains("links[2]"), "{issues:?}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn link_shape_and_paths_are_checked() {
        let root = temp_root("links");
        std::fs::write(root.join("exists.md"), "# hi").unwrap();
        let mut t = task("task-1");
        t.links = serde_json::from_str(
            r#"[
              {"type":"doc","path":"exists.md#hi"},
              {"type":"doc","path":"gone.md"},
              {"type":"file","path":"../secret"},
              {"type":"file"},
              {"type":"code"},
              {"type":"url"}
            ]"#,
        )
        .unwrap();
        save_entity(&root, &mut t).unwrap();
        let data = load_project_data(&root);
        let errs = data.issues.iter().filter(|i| i.severity == Severity::Error).count();
        let warns = data.issues.iter().filter(|i| i.severity == Severity::Warning).count();
        assert_eq!(errs, 4, "{:?}", data.issues);
        assert_eq!(warns, 1, "{:?}", data.issues);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn cycles_self_references_and_anchor_paths_are_reported() {
        let root = temp_root("cycles");
        let mut a = task("a");
        a.parent_id = Some("b".into());
        a.blocks = vec!["a".into()];
        let mut b = task("b");
        b.parent_id = Some("a".into());
        let mut c = task("c");
        c.parent_id = Some("a".into()); // inside the tree, not part of the loop
        c.anchor = serde_json::from_str(r#"{"file_path":"/etc/passwd"}"#).unwrap();
        for t in [&mut a, &mut b, &mut c] {
            save_entity(&root, t).unwrap();
        }
        let mut f1 = feature("f1");
        f1.depends_on = vec!["f2".into(), "f1".into()];
        let mut f2 = feature("f2");
        f2.depends_on = vec!["f1".into()];
        save_entity(&root, &mut f1).unwrap();
        save_entity(&root, &mut f2).unwrap();

        let data = load_project_data(&root);
        let has = |id: &str, text: &str| data.issues.iter().any(|i| i.id == id && i.message.contains(text));
        assert!(has("a", "cycle") && has("b", "cycle"), "{:?}", data.issues);
        assert!(!has("c", "cycle"), "{:?}", data.issues);
        assert!(has("a", "blocks itself"));
        assert!(has("c", "repo-relative"));
        assert!(has("f1", "depends_on itself") && has("f1", "cycle") && has("f2", "cycle"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn schema_v1_task_defaults_to_task_kind() {
        let root = temp_root("v1");
        let dir = root.join(NEXUS_DIR).join("tasks");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("12345678-1234-4234-8234-123456789abc.json"),
            r#"{
              "id": "12345678-1234-4234-8234-123456789abc",
              "title": "Load profile",
              "status": "todo",
              "anchor": {"file_path": "profile.js", "node_name": "Profile", "node_type": "class_declaration"},
              "created_at": "2025-01-01T00:00:00.000Z",
              "updated_at": "2025-01-01T00:00:00.000Z",
              "body": "",
              "marked": false
            }"#,
        )
        .unwrap();
        let data = load_project_data(&root);
        assert!(data.load_errors.is_empty());
        assert_eq!(data.tasks.len(), 1);
        assert_eq!(data.tasks[0].kind, "task");
        assert!(data.tasks[0].anchor.is_some());
        let _ = std::fs::remove_dir_all(&root);
    }
}
