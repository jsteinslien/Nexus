//! GUI state. Everything the views render lives here; messages mutate it in `update`.

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use super::motion::{self, Tween};
use crate::items::{Link, LinkType};
use crate::nexus_folder;
use crate::plan::{Item, ItemKind};
use crate::project::{GitProjectInfo, ProjectInfo, RecentProject};
use crate::store::ProjectData;
use crate::structure::ProjectStructure;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum View {
    Overview,
    Issues,
    Features,
    Roadmap,
    Docs,
    /// The file tree beside the code viewer.
    Code,
}

impl View {
    pub const NAV: [View; 6] = [View::Overview, View::Issues, View::Features, View::Roadmap, View::Docs, View::Code];

    /// Navigation groups in the sidebar: the plan, then the repository.
    pub const PLAN: [View; 4] = [View::Overview, View::Issues, View::Features, View::Roadmap];
    pub const REPO: [View; 2] = [View::Docs, View::Code];

    pub fn label(self) -> &'static str {
        match self {
            View::Overview => "Overview",
            View::Issues => "Issues",
            View::Features => "Features",
            View::Roadmap => "Roadmap",
            View::Docs => "Docs",
            View::Code => "Code",
        }
    }

    /// Which view shows an item of this kind.
    pub fn for_kind(kind: ItemKind) -> View {
        match kind {
            ItemKind::Task => View::Issues,
            ItemKind::Feature => View::Features,
            ItemKind::Roadmap => View::Roadmap,
        }
    }
}

// ---- project start -----------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartMode {
    Choose,
    Create,
    Connect,
    Git,
}

#[derive(Debug, Default)]
pub struct StartState {
    pub name: String,
    pub parent: String,
    pub git_url: String,
    pub git_folder: String,
    pub busy: Option<&'static str>,
    /// A folder picked for connecting that has no `.nexus/` yet: asks before initializing.
    pub pending_init: Option<ProjectInfo>,
    /// Set when `pending_init` has an older `.nexus/` that will be upgraded (its schema version).
    pub pending_upgrade_from: Option<u32>,
}

pub struct StartScreen {
    pub mode: StartMode,
    pub form: StartState,
    pub recent: Vec<RecentProject>,
}

// ---- lists -------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sort {
    Priority,
    /// Most recently updated first.
    Recent,
    /// Most recently created first.
    Newest,
    Title,
}

impl Sort {
    pub const ALL: [Sort; 4] = [Sort::Priority, Sort::Recent, Sort::Newest, Sort::Title];

    /// Stable name used in the saved preferences.
    pub fn key(self) -> &'static str {
        match self {
            Sort::Priority => "priority",
            Sort::Recent => "updated",
            Sort::Newest => "newest",
            Sort::Title => "title",
        }
    }

    pub fn from_key(key: &str) -> Option<Sort> {
        Sort::ALL.into_iter().find(|s| s.key() == key)
    }
}

impl std::fmt::Display for Sort {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Sort::Priority => "Sort: priority",
            Sort::Recent => "Sort: updated",
            Sort::Newest => "Sort: newest",
            Sort::Title => "Sort: title",
        })
    }
}

pub const ANY_KIND: &str = "Any kind";
pub const ANY_PRIORITY: &str = "Any priority";
pub const ANY_LABEL: &str = "Any label";

pub struct IssueFilters {
    pub query: String,
    /// "open", "all" or a literal status.
    pub status: String,
    pub kind: String,
    pub priority: String,
    /// Feature id; empty = any feature, "none" = tasks without a feature.
    pub feature: String,
    pub label: String,
    pub sort: Sort,
    pub new_title: String,
}

impl IssueFilters {
    /// Filters remembered for this project, or the defaults.
    pub fn restored(saved: Option<&super::prefs::SavedIssueFilters>) -> Self {
        let mut f = IssueFilters::default();
        if let Some(s) = saved {
            let pick = |v: &str, default: &str| if v.is_empty() { default.to_string() } else { v.to_string() };
            f.status = pick(&s.status, "open");
            f.kind = pick(&s.kind, ANY_KIND);
            f.priority = pick(&s.priority, ANY_PRIORITY);
            f.label = pick(&s.label, ANY_LABEL);
            f.feature = s.feature.clone();
            f.sort = Sort::from_key(&s.sort).unwrap_or(Sort::Priority);
        }
        f
    }

    pub fn to_saved(&self) -> super::prefs::SavedIssueFilters {
        super::prefs::SavedIssueFilters {
            status: self.status.clone(),
            kind: self.kind.clone(),
            priority: self.priority.clone(),
            feature: self.feature.clone(),
            label: self.label.clone(),
            sort: self.sort.key().to_string(),
        }
    }
}

impl Default for IssueFilters {
    fn default() -> Self {
        Self {
            query: String::new(),
            status: "open".into(),
            kind: ANY_KIND.into(),
            priority: ANY_PRIORITY.into(),
            feature: String::new(),
            label: ANY_LABEL.into(),
            sort: Sort::Priority,
            new_title: String::new(),
        }
    }
}

pub struct FeatureFilters {
    pub query: String,
    pub status: String,
    pub new_title: String,
}

impl Default for FeatureFilters {
    fn default() -> Self {
        Self { query: String::new(), status: "all".into(), new_title: String::new() }
    }
}

// ---- editor ------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub struct LinkDraft {
    pub ty: Option<LinkType>,
    pub value: String,
    pub item_choice: Option<String>,
    pub note: String,
}

/// Editing session for one item: a draft, the version it started from, and widget state.
pub struct EditorState {
    pub kind: ItemKind,
    pub base: Item,
    pub draft: Item,
    /// The description is shown rendered; `false` while it is being edited.
    pub preview: bool,
    pub labels_text: String,
    /// The roadmap "Order" field as typed (may be empty while retyping).
    pub order_text: String,
    /// The item changed on disk while the draft had unsaved edits.
    pub stale: bool,
    /// The item's file was deleted (or no longer loads) while the draft had
    /// unsaved edits. Implies `stale`; the draft is kept so nothing is lost.
    pub missing: bool,
    pub saving: bool,
    pub error: Option<String>,
    pub new_field_key: String,
    pub link: LinkDraft,
}

impl EditorState {
    pub fn new(item: Item) -> Self {
        let labels_text = item.labels().join(", ");
        let order_text = match &item {
            Item::Roadmap(r) => r.order.to_string(),
            _ => String::new(),
        };
        Self {
            kind: item.kind(),
            base: item.clone(),
            draft: item,
            // Descriptions are read rendered; clicking the text switches to editing.
            preview: true,
            labels_text,
            order_text,
            stale: false,
            missing: false,
            saving: false,
            error: None,
            new_field_key: String::new(),
            link: LinkDraft { ty: Some(LinkType::Doc), ..Default::default() },
        }
    }

    /// Whether anything the user typed differs from the version it started
    /// from. Timestamps do not count: a save re-stamps the base, not the draft.
    pub fn dirty(&self) -> bool {
        // Equal items are the common case, and far cheaper to compare.
        self.draft != self.base && !crate::plan::same_content_ignoring_timestamps(&self.draft, &self.base)
    }

    /// Replace both draft and baseline (after save, revert or an outside change).
    pub fn reset_to(&mut self, item: Item) {
        let preview = self.preview;
        *self = EditorState::new(item);
        self.preview = preview;
    }

    pub fn add_link(&mut self, link: Link) {
        match &mut self.draft {
            Item::Task(t) => t.links.push(link),
            Item::Feature(f) => f.links.push(link),
            Item::Roadmap(r) => r.links.push(link),
        }
    }
}

// ---- docs / code / structure ---------------------------------------------------

pub struct DocView {
    pub path: String,
    pub source: String,
    /// `source` cut before each top-level heading, so a heading can be
    /// scrolled to (see `views::docs::split_sections`).
    pub sections: Vec<String>,
    /// (slug, index into `sections` of the section the heading starts).
    pub heading_items: Vec<(String, usize)>,
    pub error: Option<String>,
}

pub struct DocsState {
    pub query: String,
    pub current: Option<DocView>,
    pub pending_fragment: Option<String>,
    /// The document most recently asked for; older responses are ignored.
    pub requested: Option<String>,
    pub scroll_y: f32,
}

pub struct CodeView {
    pub path: String,
    /// The exact text shown. Selections are byte ranges in this text, so a new
    /// anchor is only created if the file on disk still matches.
    pub source: String,
    /// Changes whenever another text is loaded, so the viewer knows to show it.
    pub load_id: u64,
    /// What to show selected (byte range of `source`) right after loading.
    pub initial_selection: Option<(usize, usize)>,
    /// The line the cursor is on (0-based): where to start right after
    /// loading, then wherever the user moves it.
    pub cursor_line: usize,
    /// Syntax highlighting language for the viewer.
    pub language: String,
    /// `source` parsed once on load (supported languages), so the anchor
    /// preview can run on every selection change without re-parsing.
    pub tree: Option<::tree_sitter::Tree>,
    /// New-task form shown after the user selects code.
    pub create: Option<CreateTaskForm>,
    /// Set when a task's anchor was lost: selecting code re-anchors that task
    /// (its id) instead of creating a new one.
    pub reanchor: Option<String>,
    pub opening: bool,
}

impl CodeView {
    /// Placeholder while the file is read in the background.
    pub fn opening(path: &str) -> Self {
        CodeView {
            path: path.to_string(),
            source: String::new(),
            load_id: next_load_id(),
            initial_selection: None,
            cursor_line: 0,
            language: String::new(),
            tree: None,
            create: None,
            reanchor: None,
            opening: true,
        }
    }

    /// A loaded file, showing `selection` (a byte range of `source`) or with
    /// the cursor on line `line`.
    pub fn loaded(path: String, source: String, line: usize, selection: Option<(usize, usize)>) -> Self {
        let language = highlight_token(&path);
        // Parsing runs on the UI thread here: skip huge (usually generated) files.
        let tree = (source.len() <= MAX_ANCHOR_PARSE_BYTES)
            .then(|| crate::tree_sitter::parse_file(std::path::Path::new(&path), &source))
            .flatten();
        CodeView {
            path,
            source,
            load_id: next_load_id(),
            initial_selection: selection,
            cursor_line: line,
            language,
            tree,
            create: None,
            reanchor: None,
            opening: false,
        }
    }
}

fn next_load_id() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// Larger source files open read-only without anchoring (see `CodeView::loaded`).
pub const MAX_ANCHOR_PARSE_BYTES: usize = 1024 * 1024;

/// The syntax-highlighting language for a file (a tree-sitter grammar the
/// code viewer knows), or an empty string for plain text.
pub fn highlight_token(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_string()).unwrap_or_default();
    let language = match ext.as_str() {
        "rs" => "rust",
        "py" | "pyi" | "pyw" => "python",
        "js" | "jsx" | "mjs" | "cjs" => "javascript",
        "ts" | "mts" | "cts" => "typescript",
        "tsx" => "tsx",
        "json" | "jsonc" => "json",
        "toml" => "toml",
        "yml" | "yaml" => "yaml",
        "md" | "markdown" => "markdown",
        "sh" | "bash" | "zsh" => "bash",
        "css" => "css",
        "html" | "htm" => "html",
        "go" => "go",
        "c" => "c",
        "h" | "cc" | "cpp" | "cxx" | "c++" | "hh" | "hpp" | "hxx" | "h++" | "ipp" | "tpp" | "inl" => "cpp",
        "java" => "java",
        _ if name == "cargo.lock" => "toml",
        _ => "",
    };
    language.to_string()
}

impl CodeView {
    /// Tasks whose anchor is in this file.
    pub fn anchored_tasks<'a>(&self, data: &'a ProjectData) -> Vec<&'a crate::task::Task> {
        data.tasks.iter().filter(|t| t.anchor.as_ref().is_some_and(|a| a.file_path == self.path)).collect()
    }
}

pub struct CreateTaskForm {
    pub title: String,
    /// The selected byte range of `CodeView::source`; `None` once deselected.
    pub range: Option<(usize, usize)>,
    /// What the selection would be anchored to, or why it cannot be.
    pub preview: Result<crate::tree_sitter::AnchorPreview, String>,
    pub busy: bool,
}

#[derive(Default)]
pub struct StructureState {
    /// Filter typed above the file tree (matches file paths).
    pub query: String,
    pub data: Option<ProjectStructure>,
    pub loading: bool,
    pub error: Option<String>,
    pub expanded: HashSet<String>,
}

// ---- dialogs -----------------------------------------------------------------

pub enum Dialog {
    /// `deleted`: how many items go (the item and, for a task, its subtasks);
    /// `cleanups`: other items whose references to them will be removed.
    DeleteItem { item: Box<Item>, deleted: usize, cleanups: Vec<crate::plan::RefCleanup> },
    /// The open editor has unsaved changes; `next` runs once they are saved or discarded.
    DiscardDraft { title: String, next: Box<super::Message> },
    /// Editing the "Open in editor" command template.
    EditorCommand { value: String },
}

// ---- workspace -----------------------------------------------------------------

/// A draggable divider between panes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Divider {
    /// Between the sidebar and the main area.
    Sidebar,
    /// Between a view's list column and its detail pane.
    List,
}

pub struct Workspace {
    pub sidebar_width: f32,
    pub list_width: f32,
    pub window_width: f32,
    pub drag: Option<Divider>,
    pub project: ProjectInfo,
    pub generation: u64,
    pub data: ProjectData,
    pub loading: bool,
    /// Sequence number of the most recently started data reload.
    pub load_seq: u64,
    /// Data loads with a lower sequence number are ignored. Raised to the newest
    /// load whenever one is applied, and after our own writes, so a slow reload
    /// that started earlier can never replace newer data.
    pub load_floor: u64,
    /// A quick-add create is running (stops a double Enter creating two items).
    pub quick_busy: bool,
    pub docs: Vec<String>,
    pub view: View,
    pub selected_issue: Option<String>,
    pub selected_feature: Option<String>,
    pub selected_roadmap: Option<String>,
    pub editor: Option<EditorState>,
    pub issues: IssueFilters,
    pub features: FeatureFilters,
    pub roadmap_new_title: String,
    /// Title typed into the inline "add task/feature" box of the open editor.
    pub child_title: String,
    pub docs_state: DocsState,
    pub code: Option<CodeView>,
    pub structure: StructureState,
    pub anchor_ok: HashMap<String, bool>,
    pub health_open: bool,
    pub palette: Option<PaletteState>,
    pub dialog: Option<Dialog>,
    /// "Save" was picked in the unsaved-changes dialog: what to do once the
    /// item with this id is saved. Dropped when the save fails.
    pub after_save: Option<(String, Box<super::Message>)>,
    pub git: Option<GitProjectInfo>,
    /// "Open in editor" command template (from prefs); `None` = default.
    pub editor_command: Option<String>,
    /// The sidebar is collapsed to the icon rail.
    pub sidebar_collapsed: bool,
    /// Recently opened projects (for the project switcher).
    pub recent: Vec<RecentProject>,
    /// The Issues list shows its secondary filters.
    pub issue_filters_open: bool,
    /// Issues are shown as a board (one column per status) instead of a list.
    pub issues_board: bool,
    /// The open item fills the page (rail, document, properties panel)
    /// instead of floating in a window over its list.
    pub item_page: bool,
    /// The item page shows its properties panel.
    pub props_open: bool,
    /// The list's quick-add row is showing.
    pub quick_open: bool,
    /// A board card being pressed or dragged.
    pub card_drag: Option<CardDrag>,
    /// A task waiting to be anchored to code picked in the Code view.
    pub anchor_target: Option<String>,
    /// When this frame is drawn; every animated value is read at this instant.
    pub now: Instant,
    pub anim: Anim,
}

/// A press on a board card: a click until the pointer travels, then a drag.
#[derive(Debug, Clone, PartialEq)]
pub struct CardDrag {
    pub id: String,
    /// Where the pointer was first seen after the press.
    pub origin: Option<super::Point>,
    pub at: super::Point,
    pub dragging: bool,
}

/// Animation state for the workspace.
pub struct Anim {
    /// Presence of the floating item window (0 hidden, 1 open).
    pub window: Tween,
    /// The window is on its way out; the item closes when it has left.
    pub window_closing: bool,
    /// Presence of the unsaved-changes bar.
    pub unsaved: Tween,
    /// Glow of the selected card.
    pub select: Tween,
    pub selected: Option<String>,
    /// Top of the navigation highlight in pixels relative to the first row.
    pub nav: Tween,
    /// When the rows of the current list started entering.
    pub entered: Instant,
    /// (view, board layout, still loading) the rows last entered for.
    pub entered_view: Option<(View, bool, bool)>,
    /// A card whose status changed: (item id, columns travelled); `glide`
    /// runs from 1 (still at the old column) to 0.
    pub moved: Option<(String, f32)>,
    pub glide: Tween,
    /// Statuses the board last showed, to notice a card changing column.
    pub statuses: HashMap<String, String>,
    pub palette: Tween,
    /// Position of the palette's highlight, as a row index.
    pub palette_row: Tween,
    /// Presence of the properties panel.
    pub props: Tween,
}

impl Anim {
    pub fn new(now: Instant) -> Self {
        Anim {
            window: Tween::at(0.0),
            window_closing: false,
            unsaved: Tween::at(0.0),
            select: Tween::at(1.0),
            selected: None,
            nav: Tween::at(0.0),
            entered: now,
            entered_view: None,
            moved: None,
            glide: Tween::at(0.0),
            statuses: HashMap::new(),
            palette: Tween::at(0.0),
            palette_row: Tween::at(0.0),
            props: Tween::at(1.0),
        }
    }

    /// Something is still moving at `now`, so frames are needed.
    pub fn active(&self, now: Instant) -> bool {
        [&self.window, &self.unsaved, &self.select, &self.nav, &self.glide, &self.palette, &self.palette_row, &self.props]
            .iter()
            .any(|t| t.active(now))
            || (motion::mode() != motion::Mode::Off && now.saturating_duration_since(self.entered).as_millis() < u128::from(motion::entrance_millis()))
    }
}

pub struct PaletteState {
    pub query: String,
    pub selected: usize,
    /// Everything the palette can jump to, gathered once when it opens (and
    /// again when the project data changes underneath it).
    pub entries: Vec<super::views::palette::PaletteEntry>,
    /// Indices into `entries` matching `query`, best first.
    pub matches: Vec<usize>,
}

impl Workspace {
    pub fn new(project: ProjectInfo, generation: u64) -> Self {
        let layout = super::layout::load().clamped(1400.0);
        let prefs = super::prefs::load();
        let issues = IssueFilters::restored(prefs.issue_filters.get(&project.path));
        Self {
            sidebar_width: layout.sidebar,
            list_width: layout.list,
            window_width: 1400.0,
            drag: None,
            project,
            generation,
            data: ProjectData { tasks: vec![], features: vec![], roadmap: vec![], load_errors: vec![], issues: vec![] },
            loading: true,
            load_seq: 0,
            load_floor: 0,
            quick_busy: false,
            docs: vec![],
            view: View::Overview,
            selected_issue: None,
            selected_feature: None,
            selected_roadmap: None,
            editor: None,
            issues,
            features: FeatureFilters::default(),
            roadmap_new_title: String::new(),
            child_title: String::new(),
            docs_state: DocsState { query: String::new(), current: None, pending_fragment: None, requested: None, scroll_y: 0.0 },
            code: None,
            structure: StructureState::default(),
            anchor_ok: HashMap::new(),
            health_open: false,
            palette: None,
            dialog: None,
            after_save: None,
            git: None,
            editor_command: prefs.editor_command.clone(),
            sidebar_collapsed: prefs.sidebar_collapsed,
            recent: Vec::new(),
            issue_filters_open: false,
            issues_board: prefs.issues_layout != "list",
            item_page: false,
            props_open: true,
            quick_open: false,
            card_drag: None,
            anchor_target: None,
            now: Instant::now(),
            anim: Anim::new(Instant::now()),
        }
    }

    /// The open item belongs to the view on screen (so it is being shown).
    pub fn item_shown(&self) -> bool {
        self.editor.as_ref().is_some_and(|e| View::for_kind(e.base.kind()) == self.view)
    }

    /// Width of the navigation beside the content (sidebar and divider, or the rail).
    pub fn nav_width(&self) -> f32 {
        if self.sidebar_collapsed {
            super::layout::RAIL + 1.0
        } else {
            self.sidebar_width + super::layout::DIVIDER
        }
    }

    /// The item window has room beside the list; otherwise items open as pages.
    pub fn window_fits(&self) -> bool {
        self.window_width - self.nav_width() >= super::layout::WINDOW_FIT
    }

    /// The open item fills the page.
    pub fn page_shown(&self) -> bool {
        (self.item_page || !self.window_fits()) && self.item_shown()
    }

    /// The open item floats in its window over the list.
    pub fn window_shown(&self) -> bool {
        !self.page_shown() && self.item_shown()
    }

    pub fn selected_for(&self, view: View) -> Option<&String> {
        match view {
            View::Issues => self.selected_issue.as_ref(),
            View::Features => self.selected_feature.as_ref(),
            View::Roadmap => self.selected_roadmap.as_ref(),
            _ => None,
        }
    }
}

pub struct Toast {
    pub text: String,
    pub id: u64,
    pub created: Instant,
}

pub fn nexus_dir_name() -> &'static str {
    nexus_folder::NEXUS_DIR_NAME
}
