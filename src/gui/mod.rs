//! The Nexus desktop GUI, built with GPUI (via gpui-kit).
//!
//! The app is Elm-shaped: all state lives in [`App`], every change is a
//! [`Message`] handled by `update::update`, which returns a [`Task`] (background
//! work and window effects). Views are functions from state to GPUI elements.
//! `shell` is the GPUI entity that owns the app, runs tasks and draws views.

pub mod icons;
pub mod layout;
pub mod motion;
pub mod prefs;
pub mod shell;
pub mod state;
pub mod task;
pub mod theme;
pub mod ui;
pub mod update;
pub mod views;

use std::collections::HashMap;

pub use task::Task;

use crate::items::LinkType;
use crate::plan::Item;
use crate::project::{GitProjectInfo, ProjectInfo};

use crate::store::ProjectData;
use crate::structure::ProjectStructure;

use state::*;

/// A pick-list entry that carries an id; an empty id means "none".
#[derive(Debug, Clone, PartialEq)]
pub struct Choice {
    pub id: String,
    pub label: String,
}

impl Choice {
    pub fn none(label: &str) -> Self {
        Choice { id: String::new(), label: label.to_string() }
    }
}

impl std::fmt::Display for Choice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.label)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuickKind {
    Issue,
    Feature,
    Roadmap,
    /// A task attached to the feature with the given id.
    FeatureTask,
    /// A feature attached to the roadmap item with the given id.
    RoadmapFeature,
}

#[derive(Debug, Clone)]
pub enum IssueFilter {
    Query(String),
    Status(String),
    Kind(String),
    Priority(String),
    Feature(String),
    Label(String),
    Sort(Sort),
    /// Back to the defaults (keeps the search text).
    Clear,
    /// Back to the defaults, search text included.
    ClearAll,
}

#[derive(Debug, Clone)]
pub enum FeatureFilter {
    Query(String),
    Status(String),
}

/// Edits to the open item editor.
#[derive(Debug, Clone)]
pub enum EdMsg {
    Title(String),
    Status(String),
    Priority(String),
    Kind(String),
    Order(String),
    Feature(Choice),
    Roadmap(Choice),
    Parent(Choice),
    AddBlock(Choice),
    RemoveBlock(String),
    AddDepends(Choice),
    RemoveDepends(String),
    Summary(String),
    Labels(String),
    /// The description's new text.
    Body(String),
    Preview(bool),
    RemoveLink(usize),
    OpenLink(usize),
    LinkType(String),
    LinkValue(String),
    LinkItem(Choice),
    LinkNote(String),
    AddLink,
    FieldValue(String, String),
    RemoveField(String),
    NewFieldKey(String),
    AddField,
    Save,
    Revert,
    ReloadStale,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shortcut {
    Palette,
    Save,
    /// Ctrl+N: focus the current list's quick-add box.
    New,
    /// Ctrl+F: focus the current list's search box.
    Find,
    /// Ctrl+Q: quit (asks first if there are unsaved edits).
    Quit,
    Escape,
    Up,
    Down,
    /// Tab / Shift+Tab: move between fields.
    FocusNext,
    FocusPrevious,
    /// Ctrl+1..6: go to `View::NAV[n]`.
    View(usize),
    /// Ctrl+B: collapse or expand the sidebar.
    ToggleSidebar,
    /// Enter outside text fields: open the shown item as a full page (or
    /// save and continue in the unsaved-changes dialog).
    Open,
}

#[derive(Debug, Clone)]
pub enum Message {
    // global
    DismissError,
    ToastExpired(u64),
    Key(Shortcut),
    /// Show an error in the banner (from a background task).
    Error(String),
    Noop,
    // project start
    RecentLoaded(Vec<crate::project::RecentProject>),
    RemoveRecent(String),
    StartMode(StartMode),
    StartName(String),
    StartParent(String),
    StartGitUrl(String),
    StartGitFolder(String),
    BrowseParent,
    ParentPicked(Option<String>),
    BrowseConnect,
    ConnectPicked(Option<String>),
    CreateProject,
    CloneGit,
    OpenRecent(String),
    ProjectReady(Result<ProjectInfo, String>),
    GitReady(Result<GitProjectInfo, String>),
    ConfirmInitialize,
    CancelInitialize,
    /// The window manager asked to close the window (or Ctrl+Q).
    CloseRequested,
    /// Leave the app now (after any unsaved-changes prompt).
    Exit,
    // workspace
    CloseProject,
    SwitchProject,
    InitializeProject,
    Navigate(View),
    /// (project generation, load sequence number, result)
    Loaded(u64, u64, Result<ProjectData, String>),
    /// (project generation, load sequence number of the data it was computed from, map)
    AnchorsResolved(u64, u64, HashMap<String, bool>),
    DocsListed(u64, Vec<String>),
    StructureLoaded(u64, Result<ProjectStructure, String>),
    FsChanged { nexus: bool, docs: bool },
    OpenItem(String),
    Select(View, Option<String>),
    // item editing
    Ed(EdMsg),
    /// Status picked in a list row: saved right away (or put into the open draft).
    QuickStatus(String, String),
    /// (id of the item that was saved, result)
    ItemSaved(String, Result<Item, String>),
    QuickTitle(QuickKind, String),
    QuickAdd(QuickKind, Option<String>),
    ItemCreated(QuickKind, Result<Item, String>),
    IssueFilter(IssueFilter),
    FeatureFilter(FeatureFilter),
    RequestDelete(Item),
    ConfirmDelete,
    CancelDialog,
    ConfirmDiscard,
    /// The unsaved-changes dialog's "Save": save, then do what was asked.
    SaveAndContinue,
    /// (title of the item the user deleted, result)
    Deleted(String, Result<crate::project::DeleteReport, String>),
    CopyContext(Item),
    ContextBuilt(Result<String, String>),
    // docs
    DocQuery(String),
    OpenDoc(String, Option<String>),
    DocLoaded(String, Result<String, String>),
    LinkClicked(String),
    /// A link clicked in an item's Markdown preview: relative paths are repo-relative.
    ItemLinkClicked(String),
    // code
    OpenFile(String, Option<usize>),
    FileLoaded(String, Result<String, String>, Option<usize>),
    /// The open file re-read after the window got focus back: (path, text).
    FileRefreshed(String, Result<String, String>),
    OpenAnchorOf(String),
    /// (requested file path, task id, result: file text and the anchor's byte range, `None` if lost)
    AnchorOpened(String, String, Result<(String, Option<(usize, usize)>), String>),
    Reanchored(Result<Item, String>),
    CancelReanchor,
    /// The window got focus back (source files may have changed meanwhile).
    WindowFocused,
    /// The code viewer's selection (byte range of the shown text, `None` when
    /// nothing is selected) and cursor line changed.
    CodeCursor { selection: Option<(usize, usize)>, line: usize },
    CodeCreateTitle(String),
    CodeCreateSubmit,
    CodeCreateCancel,
    CodeTaskCreated(Result<Item, String>),
    CloseFile,
    /// Open the task's anchored code in the user's editor.
    OpenInEditor(String),
    /// Open the Code view's file in the user's editor, at the cursor's line.
    OpenFileInEditor,
    // structure
    ToggleDir(String),
    RetryStructure,
    // palette
    PaletteQuery(String),
    PaletteRun,
    PaletteRunIndex(usize),
    ClosePalette,
    OpenPalette,
    PaletteCommand(views::palette::Command),
    EditorCommandInput(String),
    SaveEditorCommand,
    // health bar
    ToggleHealth,
    // sidebar / lists
    ToggleSidebar,
    ToggleIssueFilters,
    /// Hide the list's quick-add row.
    CloseQuickAdd,
    /// Put text on the clipboard and say so: (text, what was copied).
    CopyText(String, String),
    FilesQuery(String),
    // pane resizing
    DragStart(Divider),
    DragMove(f32),
    DragEnd,
    WindowResized(f32),
    // item window / item page
    /// Issues as a board (`true`) or a list.
    SetIssuesLayout(bool),
    /// Close the open item (its window leaves first).
    CloseItem,
    /// Show the open item as a full page (`true`) or in its floating window.
    ItemPage(bool),
    ToggleProps,
    /// Previous (-1) / next (+1) item of the current list.
    ItemStep(i32),
    /// Start anchoring this task to code picked in the Code view.
    AnchorToCode(String),
    // board
    CardPress(String),
    CardDragMove(Point),
    CardDrop,
    // motion
    /// A frame is about to be drawn (only sent while something is animating).
    Frame(std::time::Instant),
}

pub struct App {
    pub screen: Screen,
    pub error: Option<String>,
    pub toast: Option<Toast>,
    pub next_id: u64,
}

pub enum Screen {
    Start(StartScreen),
    Workspace(Box<Workspace>),
}

/// What the command line asked for.
#[derive(Debug, Clone, Default)]
pub struct StartOptions {
    /// `nexus <path>`: open this folder.
    pub open: Option<String>,
    /// `--no-restore`: do not reopen the last project.
    pub no_restore: bool,
}

/// A point in window coordinates (logical pixels).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Point {
    pub x: f32,
    pub y: f32,
}

impl Point {
    pub const ORIGIN: Point = Point { x: 0.0, y: 0.0 };

    pub fn new(x: f32, y: f32) -> Point {
        Point { x, y }
    }

    pub fn distance(self, other: Point) -> f32 {
        ((self.x - other.x).powi(2) + (self.y - other.y).powi(2)).sqrt()
    }
}

/// Opens the window and runs until the app quits.
pub fn run(options: StartOptions) {
    shell::run(options)
}

impl App {
    /// Boot without command-line options and without reopening anything (tests).
    #[cfg(test)]
    pub(crate) fn boot() -> (App, Task) {
        App::boot_with(StartOptions { open: None, no_restore: true })
    }

    pub(crate) fn boot_with(options: StartOptions) -> (App, Task) {
        // Only reopen the last project when the previous run ended normally.
        let clean_exit = if cfg!(test) { false } else { prefs::begin_session() };
        let restore = !options.no_restore && clean_exit;
        let mut app = App {
            screen: Screen::Start(StartScreen {
                mode: StartMode::Choose,
                form: StartState::default(),
                recent: Vec::new(),
            }),
            error: None,
            toast: None,
            next_id: 1,
        };
        let recent = Task::perform(update::blocking(crate::project::get_recent_projects), Message::RecentLoaded);
        let open = options.open.clone().or_else(|| {
            restore.then(crate::project::read_recent_paths).and_then(|r| r.into_iter().next()).filter(|p| {
                // Reopen only a project that can be opened as is.
                crate::project::is_initialized_project(std::path::Path::new(p))
            })
        });
        let task = match open {
            Some(path) => {
                // `nexus src/` means the project around that folder.
                let path = crate::project::enclosing_project(std::path::Path::new(&path)).to_string_lossy().to_string();
                Task::batch([recent, update::update(&mut app, Message::OpenRecent(path))])
            }
            None => recent,
        };
        (app, task)
    }

    pub(crate) fn title(&self) -> String {
        match &self.screen {
            Screen::Start(_) => "Nexus".to_string(),
            Screen::Workspace(ws) => {
                let dirty = if ws.editor.as_ref().is_some_and(|e| e.dirty()) { "● " } else { "" };
                format!("{dirty}{} — Nexus", ws.project.name)
            }
        }
    }
}

pub fn link_type_from_str(s: &str) -> LinkType {
    match s {
        "file" => LinkType::File,
        "item" => LinkType::Item,
        "url" => LinkType::Url,
        "code" => LinkType::Code,
        _ => LinkType::Doc,
    }
}

#[cfg(test)]
mod tests;
