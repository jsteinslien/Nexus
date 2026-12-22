//! View-model helpers shared by the GUI and tests: item enum, status/priority
//! rules, progress counts, relationships and dirty-comparison.

use serde_json::Value;

use crate::items::{Feature, Link, RoadmapItem};
use crate::store::ProjectData;
use crate::task::Task;
#[cfg(test)]
use crate::task::TaskStatus;

pub const TASK_STATUSES: &[&str] = &["todo", "in_progress", "blocked", "done", "deferred"];
pub const FEATURE_STATUSES: &[&str] = &["planned", "in_progress", "shipped", "deferred", "dropped"];
pub const ROADMAP_STATUSES: &[&str] = &["planned", "in_progress", "done", "deferred"];
pub const PRIORITIES: &[&str] = &["p0", "p1", "p2", "p3"];
pub const TASK_KINDS: &[&str] = &["task", "issue", "bug", "todo"];
pub const ROADMAP_KINDS: &[&str] = &["phase", "milestone", "horizon"];

const CLOSED: &[&str] = &["done", "shipped", "dropped", "deferred", "wontfix", "closed", "resolved"];
const DONE: &[&str] = &["done", "shipped", "resolved", "closed"];

/// Closed statuses are no longer "open" work.
pub fn is_open_status(status: &str) -> bool {
    !CLOSED.contains(&status.to_lowercase().as_str())
}

pub fn is_done_status(status: &str) -> bool {
    DONE.contains(&status.to_lowercase().as_str())
}

pub fn status_label(status: &str) -> String {
    status.replace('_', " ")
}

/// Sort key so p0 < p1 < p2 < p3 < unset.
pub fn priority_rank(priority: &str) -> usize {
    PRIORITIES
        .iter()
        .position(|p| p.eq_ignore_ascii_case(priority))
        .unwrap_or(PRIORITIES.len())
}

/// Status options for a picker: defaults, then other statuses in use, then the current one.
pub fn status_options<'a>(
    defaults: &[&str],
    in_use: impl Iterator<Item = &'a str>,
    current: &str,
) -> Vec<String> {
    let mut out: Vec<String> = defaults.iter().map(|s| s.to_string()).collect();
    for s in in_use {
        if !s.is_empty() && !out.iter().any(|o| o == s) {
            out.push(s.to_string());
        }
    }
    if !current.is_empty() && !out.iter().any(|o| o == current) {
        out.push(current.to_string());
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ItemKind {
    Task,
    Feature,
    Roadmap,
}

impl ItemKind {
    pub fn label(self) -> &'static str {
        match self {
            ItemKind::Task => "task",
            ItemKind::Feature => "feature",
            ItemKind::Roadmap => "roadmap item",
        }
    }
}

/// Any of the three stored item types.
#[derive(Debug, Clone, PartialEq)]
pub enum Item {
    Task(Task),
    Feature(Feature),
    Roadmap(RoadmapItem),
}

impl Item {
    pub fn kind(&self) -> ItemKind {
        match self {
            Item::Task(_) => ItemKind::Task,
            Item::Feature(_) => ItemKind::Feature,
            Item::Roadmap(_) => ItemKind::Roadmap,
        }
    }
    pub fn id(&self) -> &str {
        match self {
            Item::Task(t) => &t.id,
            Item::Feature(f) => &f.id,
            Item::Roadmap(r) => &r.id,
        }
    }
    pub fn title(&self) -> &str {
        match self {
            Item::Task(t) => &t.title,
            Item::Feature(f) => &f.title,
            Item::Roadmap(r) => &r.title,
        }
    }
    pub fn status(&self) -> &str {
        match self {
            Item::Task(t) => &t.status.0,
            Item::Feature(f) => &f.status,
            Item::Roadmap(r) => &r.status,
        }
    }
    pub fn summary(&self) -> &str {
        match self {
            Item::Task(t) => &t.summary,
            Item::Feature(f) => &f.summary,
            Item::Roadmap(r) => &r.summary,
        }
    }
    pub fn body(&self) -> &str {
        match self {
            Item::Task(t) => &t.body,
            Item::Feature(f) => &f.body,
            Item::Roadmap(r) => &r.body,
        }
    }
    pub fn priority(&self) -> &str {
        match self {
            Item::Task(t) => &t.priority,
            Item::Feature(f) => &f.priority,
            Item::Roadmap(_) => "",
        }
    }
    pub fn updated_at(&self) -> &str {
        match self {
            Item::Task(t) => &t.updated_at,
            Item::Feature(f) => &f.updated_at,
            Item::Roadmap(r) => &r.updated_at,
        }
    }
    pub fn labels(&self) -> &[String] {
        match self {
            Item::Task(t) => &t.labels,
            Item::Feature(f) => &f.labels,
            Item::Roadmap(r) => &r.labels,
        }
    }
    pub fn links(&self) -> &[Link] {
        match self {
            Item::Task(t) => &t.links,
            Item::Feature(f) => &f.links,
            Item::Roadmap(r) => &r.links,
        }
    }
    pub fn fields(&self) -> &std::collections::BTreeMap<String, String> {
        match self {
            Item::Task(t) => &t.fields,
            Item::Feature(f) => &f.fields,
            Item::Roadmap(r) => &r.fields,
        }
    }
    fn as_json(&self) -> Value {
        match self {
            Item::Task(t) => serde_json::to_value(t),
            Item::Feature(f) => serde_json::to_value(f),
            Item::Roadmap(r) => serde_json::to_value(r),
        }
        .unwrap_or(Value::Null)
    }
}

/// Drops "empty" values (null, "", [], {}) recursively so `priority: ""` equals an absent priority.
fn strip_empty(value: Value) -> Option<Value> {
    match value {
        Value::Null => None,
        Value::String(s) if s.is_empty() => None,
        Value::Array(a) => {
            let items: Vec<Value> = a.into_iter().filter_map(strip_empty).collect();
            if items.is_empty() {
                None
            } else {
                Some(Value::Array(items))
            }
        }
        Value::Object(o) => {
            let map: serde_json::Map<String, Value> = o
                .into_iter()
                .filter_map(|(k, v)| strip_empty(v).map(|v| (k, v)))
                .collect();
            if map.is_empty() {
                None
            } else {
                Some(Value::Object(map))
            }
        }
        other => Some(other),
    }
}

/// Dirty/stale comparison that treats empty and absent values as equal.
pub fn same_content(a: &Item, b: &Item) -> bool {
    strip_empty(a.as_json()) == strip_empty(b.as_json())
}

/// Like [`same_content`], but ignores `created_at`/`updated_at` (a save
/// re-stamps them; this tells whether anything the user typed differs).
pub fn same_content_ignoring_timestamps(a: &Item, b: &Item) -> bool {
    let without_stamps = |item: &Item| {
        let mut v = item.as_json();
        if let Value::Object(map) = &mut v {
            map.remove("created_at");
            map.remove("updated_at");
        }
        strip_empty(v)
    };
    without_stamps(a) == without_stamps(b)
}

pub fn new_task(id: &str, title: &str) -> Task {
    Task {
        id: id.to_string(),
        title: title.to_string(),
        ..Default::default()
    }
}

pub fn new_feature(id: &str, title: &str) -> Feature {
    serde_json::from_value(serde_json::json!({ "id": id, "title": title })).expect("valid feature")
}

pub fn new_roadmap_item(id: &str, title: &str, order: i64) -> RoadmapItem {
    serde_json::from_value(serde_json::json!({ "id": id, "title": title, "order": order }))
        .expect("valid roadmap item")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Progress {
    pub done: usize,
    pub total: usize,
}

impl ProjectData {
    pub fn find(&self, id: &str) -> Option<Item> {
        if let Some(t) = self.tasks.iter().find(|t| t.id == id) {
            return Some(Item::Task(t.clone()));
        }
        if let Some(f) = self.features.iter().find(|f| f.id == id) {
            return Some(Item::Feature(f.clone()));
        }
        self.roadmap.iter().find(|r| r.id == id).map(|r| Item::Roadmap(r.clone()))
    }

    pub fn kind_of(&self, id: &str) -> Option<ItemKind> {
        if self.tasks.iter().any(|t| t.id == id) {
            Some(ItemKind::Task)
        } else if self.features.iter().any(|f| f.id == id) {
            Some(ItemKind::Feature)
        } else if self.roadmap.iter().any(|r| r.id == id) {
            Some(ItemKind::Roadmap)
        } else {
            None
        }
    }

    pub fn feature_tasks(&self, feature_id: &str) -> Vec<&Task> {
        self.tasks.iter().filter(|t| t.feature_id.as_deref() == Some(feature_id)).collect()
    }

    pub fn roadmap_features(&self, roadmap_id: &str) -> Vec<&Feature> {
        self.features.iter().filter(|f| f.roadmap_id.as_deref() == Some(roadmap_id)).collect()
    }

    pub fn blocked_by(&self, task_id: &str) -> Vec<&Task> {
        self.tasks.iter().filter(|t| t.blocks.iter().any(|b| b == task_id)).collect()
    }

    pub fn sorted_roadmap(&self) -> Vec<&RoadmapItem> {
        let mut v: Vec<&RoadmapItem> = self.roadmap.iter().collect();
        v.sort_by(|a, b| a.order.cmp(&b.order).then_with(|| a.title.cmp(&b.title)));
        v
    }

    pub fn task_progress(tasks: &[&Task]) -> Progress {
        Progress {
            done: tasks.iter().filter(|t| is_done_status(&t.status.0)).count(),
            total: tasks.len(),
        }
    }

    pub fn feature_progress(&self, feature_id: &str) -> Progress {
        Self::task_progress(&self.feature_tasks(feature_id))
    }

    /// Features finished vs total for a roadmap item.
    pub fn roadmap_progress(&self, roadmap_id: &str) -> Progress {
        let members = self.roadmap_features(roadmap_id);
        Progress {
            done: members.iter().filter(|f| is_done_status(&f.status)).count(),
            total: members.len(),
        }
    }
}

/// An item that still points at items about to be deleted, and which of its
/// fields do (for the delete confirmation and the cleanup itself).
#[derive(Debug, Clone, PartialEq)]
pub struct RefCleanup {
    pub kind: ItemKind,
    pub id: String,
    pub title: String,
    /// Human labels of the fields that change, e.g. `["feature", "link"]`.
    pub fields: Vec<&'static str>,
}

/// Removes every reference to an id in `deleted` from `item`: `feature_id`,
/// `roadmap_id`, `parent_id`, `blocks`, `depends_on` and `item` links. Returns
/// the labels of the fields that changed (empty: nothing pointed at them).
pub fn strip_references(item: &mut Item, deleted: &std::collections::HashSet<String>) -> Vec<&'static str> {
    let gone = |id: &Option<String>| id.as_ref().is_some_and(|id| deleted.contains(id));
    let mut changed = Vec::new();
    let strip_links = |links: &mut Vec<Link>, changed: &mut Vec<&'static str>| {
        let before = links.len();
        links.retain(|l| !(l.link_type == crate::items::LinkType::Item && l.item_id.as_ref().is_some_and(|id| deleted.contains(id))));
        if links.len() != before {
            changed.push("link");
        }
    };
    match item {
        Item::Task(t) => {
            if gone(&t.feature_id) {
                t.feature_id = None;
                changed.push("feature");
            }
            if gone(&t.parent_id) {
                t.parent_id = None;
                changed.push("parent");
            }
            let before = t.blocks.len();
            t.blocks.retain(|b| !deleted.contains(b));
            if t.blocks.len() != before {
                changed.push("blocks");
            }
            strip_links(&mut t.links, &mut changed);
        }
        Item::Feature(f) => {
            if gone(&f.roadmap_id) {
                f.roadmap_id = None;
                changed.push("roadmap");
            }
            let before = f.depends_on.len();
            f.depends_on.retain(|d| !deleted.contains(d));
            if f.depends_on.len() != before {
                changed.push("depends on");
            }
            strip_links(&mut f.links, &mut changed);
        }
        Item::Roadmap(r) => strip_links(&mut r.links, &mut changed),
    }
    changed
}

impl ProjectData {
    /// Ids that deleting `id` removes: the item itself and, for a task, all of
    /// its subtasks (see `project::delete_task`). Cycle-safe.
    pub fn ids_deleted_with(&self, id: &str) -> Vec<String> {
        let mut order = vec![id.to_string()];
        if self.kind_of(id) != Some(ItemKind::Task) {
            return order;
        }
        let mut seen: std::collections::HashSet<String> = order.iter().cloned().collect();
        let mut next = 0;
        while next < order.len() {
            let parent = order[next].clone();
            next += 1;
            for t in &self.tasks {
                if t.parent_id.as_deref() == Some(parent.as_str()) && seen.insert(t.id.clone()) {
                    order.push(t.id.clone());
                }
            }
        }
        order
    }

    /// Every remaining item that references one of `deleted`, with the fields involved.
    pub fn references_to(&self, deleted: &std::collections::HashSet<String>) -> Vec<RefCleanup> {
        let all = self
            .tasks
            .iter()
            .map(|t| Item::Task(t.clone()))
            .chain(self.features.iter().map(|f| Item::Feature(f.clone())))
            .chain(self.roadmap.iter().map(|r| Item::Roadmap(r.clone())));
        all.filter(|item| !deleted.contains(item.id()))
            .filter_map(|mut item| {
                let fields = strip_references(&mut item, deleted);
                (!fields.is_empty()).then(|| RefCleanup {
                    kind: item.kind(),
                    id: item.id().to_string(),
                    title: item.title().to_string(),
                    fields,
                })
            })
            .collect()
    }
}

/// Compact age of an RFC 3339 timestamp relative to `now`: `just now`, `5m`,
/// `3h`, `2d`, `3w`, `4mo`, `2y`. `None` for an empty or unreadable timestamp.
pub fn age_label(timestamp: &str, now: chrono::DateTime<chrono::Utc>) -> Option<String> {
    let then = chrono::DateTime::parse_from_rfc3339(timestamp.trim()).ok()?;
    let secs = (now - then.with_timezone(&chrono::Utc)).num_seconds().max(0);
    let (minute, hour, day) = (60, 3600, 86_400);
    Some(match secs {
        s if s < minute => "just now".to_string(),
        s if s < hour => format!("{}m", s / minute),
        s if s < day => format!("{}h", s / hour),
        s if s < 14 * day => format!("{}d", s / day),
        s if s < 60 * day => format!("{}w", s / (7 * day)),
        s if s < 365 * day => format!("{}mo", s / (30 * day)),
        s => format!("{}y", s / (365 * day)),
    })
}

/// A search text, prepared once for a whole list.
pub struct TextQuery(String);

impl TextQuery {
    pub fn new(query: &str) -> Self {
        TextQuery(query.trim().to_lowercase())
    }

    /// Whether any of the texts or labels contains the query, ignoring case.
    pub fn matches(&self, texts: &[&str], labels: &[String]) -> bool {
        self.0.is_empty() || texts.iter().any(|t| t.to_lowercase().contains(&self.0)) || labels.join(" ").to_lowercase().contains(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data() -> ProjectData {
        let mut f1 = new_feature("f1", "Feature one");
        f1.roadmap_id = Some("r1".into());
        f1.status = "shipped".into();
        let mut f2 = new_feature("f2", "Feature two");
        f2.roadmap_id = Some("r1".into());
        let mut t1 = new_task("t1", "Task");
        t1.feature_id = Some("f1".into());
        t1.status = TaskStatus::new("done");
        t1.blocks = vec!["t2".into()];
        let mut t2 = new_task("t2", "Other");
        t2.feature_id = Some("f1".into());
        ProjectData {
            tasks: vec![t1, t2],
            features: vec![f1, f2],
            roadmap: vec![new_roadmap_item("r2", "B", 20), new_roadmap_item("r1", "A", 10)],
            load_errors: vec![],
            issues: vec![],
        }
    }

    #[test]
    fn age_labels_are_compact() {
        let now = chrono::DateTime::parse_from_rfc3339("2026-10-18T12:00:00Z").unwrap().with_timezone(&chrono::Utc);
        assert_eq!(age_label("2026-10-18T11:59:30Z", now).as_deref(), Some("just now"));
        assert_eq!(age_label("2026-10-18T11:55:00Z", now).as_deref(), Some("5m"));
        assert_eq!(age_label("2026-10-18T09:00:00+00:00", now).as_deref(), Some("3h"));
        assert_eq!(age_label("2026-10-16T12:00:00Z", now).as_deref(), Some("2d"));
        assert_eq!(age_label("2026-09-20T12:00:00Z", now).as_deref(), Some("4w"));
        assert_eq!(age_label("2025-10-01T12:00:00Z", now).as_deref(), Some("1y"));
        assert_eq!(age_label("", now), None);
        assert_eq!(age_label("yesterday", now), None);
        // A clock that is ahead elsewhere never gives a negative age.
        assert_eq!(age_label("2026-10-19T12:00:00Z", now).as_deref(), Some("just now"));
    }

    #[test]
    fn status_rules() {
        assert!(is_open_status("todo") && is_open_status("custom thing"));
        assert!(!is_open_status("Done") && !is_open_status("deferred"));
        assert!(is_done_status("shipped") && !is_done_status("deferred"));
        assert_eq!(status_label("in_progress"), "in progress");
        assert!(priority_rank("p0") < priority_rank("p2") && priority_rank("p3") < priority_rank(""));
        let opts = status_options(TASK_STATUSES, ["custom", "todo"].into_iter(), "weird");
        assert_eq!(opts.len(), TASK_STATUSES.len() + 2);
        assert_eq!(opts.last().unwrap(), "weird");
    }

    #[test]
    fn relationships_and_progress() {
        let d = data();
        assert_eq!(d.kind_of("f1"), Some(ItemKind::Feature));
        assert_eq!(d.kind_of("nope"), None);
        assert_eq!(d.find("t2").unwrap().title(), "Other");
        assert_eq!(d.blocked_by("t2").len(), 1);
        assert_eq!(d.feature_progress("f1"), Progress { done: 1, total: 2 });
        assert_eq!(d.roadmap_progress("r1"), Progress { done: 1, total: 2 });
        let order: Vec<_> = d.sorted_roadmap().iter().map(|r| r.id.clone()).collect();
        assert_eq!(order, ["r1", "r2"]);
    }

    #[test]
    fn dirty_comparison_ignores_empty_values() {
        let a = Item::Task(new_task("x", "T"));
        let mut b_task = new_task("x", "T");
        b_task.priority = String::new();
        b_task.labels = vec![];
        b_task.parent_id = None;
        assert!(same_content(&a, &Item::Task(b_task.clone())));
        b_task.priority = "p1".into();
        assert!(!same_content(&a, &Item::Task(b_task.clone())));

        // Timestamps only matter for `same_content`.
        let mut stamped = new_task("x", "T");
        stamped.updated_at = "2026-10-08T00:00:00Z".into();
        assert!(!same_content(&a, &Item::Task(stamped.clone())));
        assert!(same_content_ignoring_timestamps(&a, &Item::Task(stamped)));
        assert!(!same_content_ignoring_timestamps(&a, &Item::Task(b_task)));
    }

    #[test]
    fn text_matching_is_case_insensitive_and_empty_matches() {
        assert!(TextQuery::new("WORLD").matches(&["Hello World"], &[]));
        assert!(TextQuery::new(" Auth ").matches(&["x"], &["ui".into(), "auth".into()]));
        assert!(TextQuery::new("  ").matches(&[], &[]));
        assert!(!TextQuery::new("zzz").matches(&["abc"], &[]));
    }
}
