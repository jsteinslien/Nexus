//! Message handling: every state change and every background task.

use std::collections::HashMap;

use crate::context;
use crate::doclinks;
use crate::items::{self, Link, LinkType};
use crate::plan::{self, Item};
use crate::project;
use crate::store::ProjectData;
use crate::structure;
use crate::tree_sitter::AnchorResolution;
use crate::watcher;

use super::state::*;
use super::task::{Effect, Field, Pane};
use super::views::palette::{palette_actions, PaletteAction};
use super::*;

/// Runs blocking work (disk, git, parsing) off the UI thread. If the work
/// panics, the app keeps running and the result is `T::default()` (an empty
/// list, no anchors checked, ...); use [`blocking_result`] when the user must
/// see the failure.
pub async fn blocking<T: Send + Default + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    match tokio::task::spawn_blocking(f).await {
        Ok(v) => v,
        Err(e) => {
            eprintln!("nexus: background task failed: {e}");
            T::default()
        }
    }
}

/// Like [`blocking`], but a panic becomes an error message for the banner.
pub async fn blocking_result<T: Send + 'static>(f: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
    match tokio::task::spawn_blocking(f).await {
        Ok(r) => r,
        Err(e) => Err(format!("Something went wrong in the background ({e}). Nothing was changed; please try again.")),
    }
}

/// Watches `.nexus/` and the docs of the project at `path`, sending
/// `FsChanged` (or an `Error` if watching is impossible) through `send`.
/// Watching stops when the returned watcher is dropped (on Close, or when
/// another project opens).
pub fn watch(path: &str, send: impl Fn(Message) + Send + Sync + 'static) -> Option<watcher::ProjectWatcher> {
    let send = std::sync::Arc::new(send);
    let events = send.clone();
    match watcher::start(path, move |event| events(Message::FsChanged { nexus: event.nexus, docs: event.docs })) {
        Ok(w) => Some(w),
        Err(e) => {
            // Without a watcher, outside edits only show up after reopening
            // the project: tell the user instead of failing silently.
            send(Message::Error(format!("{e}. Changes made outside Nexus will not appear until the project is reopened.")));
            None
        }
    }
}

impl App {
    fn ws(&mut self) -> Option<&mut Workspace> {
        match &mut self.screen {
            Screen::Workspace(ws) => Some(ws),
            Screen::Start(_) => None,
        }
    }

    fn fail(&mut self, message: impl Into<String>) {
        self.error = Some(message.into());
    }

    fn toast(&mut self, text: String) -> Task {
        let id = self.next_id;
        self.next_id += 1;
        self.toast = Some(Toast { text, id, created: std::time::Instant::now() });
        Task::perform(
            async move {
                tokio::time::sleep(std::time::Duration::from_secs(3)).await;
                id
            },
            Message::ToastExpired,
        )
    }

    fn open_workspace(&mut self, info: ProjectInfo, git: Option<GitProjectInfo>) -> Task {
        let generation = self.next_id;
        self.next_id += 1;
        let mut ws = Workspace::new(info.clone(), generation);
        ws.git = git;
        let load = reload_all(&mut ws);
        self.screen = Screen::Workspace(Box::new(ws));
        self.error = None;
        let path = info.path.clone();
        // Recents are read after the save, so the switcher lists this project first.
        let save = Task::perform(
            blocking(move || {
                let _ = project::save_last_project(&path);
                project::get_recent_projects()
            }),
            Message::RecentLoaded,
        );
        Task::batch([load, save])
    }
}

/// Starts a background reload of `.nexus/` data, tagged with a new sequence number.
fn reload_data(ws: &mut Workspace) -> Task {
    ws.load_seq += 1;
    let (seq, generation, path) = (ws.load_seq, ws.generation, ws.project.path.clone());
    Task::perform(blocking_result(move || project::load_project_data(&path)), move |r| {
        Message::Loaded(generation, seq, r)
    })
}

/// Reload after one of our own writes: any reload that started before the
/// write could carry the old file contents, so those results are dropped.
fn reload_after_write(ws: &mut Workspace) -> Task {
    let task = reload_data(ws);
    ws.load_floor = ws.load_seq;
    task
}

fn reload_docs(path: &str, generation: u64) -> Task {
    let path = path.to_string();
    Task::perform(
        blocking(move || watcher::list_markdown_files(std::path::Path::new(&path), 5000)),
        move |files| Message::DocsListed(generation, files),
    )
}

/// Lists the documents again and re-reads the open one.
fn refresh_docs(ws: &Workspace) -> Task {
    let list = reload_docs(&ws.project.path, ws.generation);
    let Some(doc) = &ws.docs_state.current else { return list };
    let (path, file, root) = (doc.path.clone(), doc.path.clone(), ws.project.path.clone());
    let read = Task::perform(blocking_result(move || project::read_file_at(&root, &file)), move |r| Message::DocLoaded(path, r));
    Task::batch([list, read])
}

fn load_structure(path: &str, generation: u64) -> Task {
    let path = path.to_string();
    Task::perform(blocking_result(move || structure::list_project_files(&path)), move |r| {
        Message::StructureLoaded(generation, r)
    })
}

fn reload_all(ws: &mut Workspace) -> Task {
    let (path, generation) = (ws.project.path.clone(), ws.generation);
    let mut tasks = vec![reload_data(ws), reload_docs(&path, generation)];
    // A scan that is still running is as fresh as a new one would be.
    if !ws.structure.loading {
        ws.structure.loading = true;
        tasks.push(load_structure(&path, generation));
    }
    Task::batch(tasks)
}

/// Checks every task anchor in the background. `seq` is the data load the
/// tasks came from, so results for an older load are ignored.
fn resolve_anchors(ws: &mut Workspace, seq: u64) -> Task {
    // Grouped by file: each file is read and parsed once, however many tasks point into it.
    let mut by_file: std::collections::BTreeMap<String, Vec<(String, crate::task::TaskAnchor)>> = Default::default();
    for t in &ws.data.tasks {
        if let Some(a) = &t.anchor {
            by_file.entry(a.file_path.clone()).or_default().push((t.id.clone(), a.clone()));
        }
    }
    if by_file.is_empty() {
        // Nothing to check: drop results for tasks that no longer exist.
        ws.anchor_ok.clear();
        return Task::none();
    }
    let (path, generation) = (ws.project.path.clone(), ws.generation);
    Task::perform(
        blocking(move || {
            let mut out = HashMap::new();
            for (file, anchors) in by_file {
                let text = project::read_file_at(&path, &file).ok();
                for (id, anchor) in anchors {
                    let ok = text.as_deref().is_some_and(|t| {
                        matches!(project::resolve_anchor_in(t, anchor), Ok(AnchorResolution::Resolved { .. }))
                    });
                    out.insert(id, ok);
                }
            }
            out
        }),
        move |m| Message::AnchorsResolved(generation, seq, m),
    )
}

/// Applies `message`, then points every animated value at the new state.
pub fn update(app: &mut App, message: Message) -> Task {
    let frame = matches!(message, Message::Frame(_));
    // Acting on an item or going elsewhere closes the floating menus.
    let closes_menus = matches!(
        message,
        Message::RequestDelete(_)
            | Message::OpenAnchorOf(_)
            | Message::OpenInEditor(_)
            | Message::Navigate(_)
            | Message::Select(..)
            | Message::OpenItem(_)
            | Message::CloseItem
            | Message::ItemPage(_)
            | Message::AnchorToCode(_)
    );
    if closes_menus && !matches!(message, Message::Navigate(_)) {
        if let Some(ws) = app.ws() {
            ws.health_open = false;
        }
    }
    let task = handle(app, message);
    if !frame {
        sync_motion(app);
    }
    task
}

/// Retargets the animated values after a state change. Views only read them.
fn sync_motion(app: &mut App) {
    use motion::Ease;
    let Some(ws) = app.ws() else { return };
    let now = std::time::Instant::now();
    ws.now = now;

    // Item window: opens when an item of this view is shown, leaves when closed.
    if !ws.window_shown() {
        ws.anim.window.set(0.0);
        ws.anim.window_closing = false;
    } else if !ws.anim.window_closing {
        ws.anim.window.go(1.0, now, motion::PANEL, Ease::Appear);
    }

    // Unsaved-changes bar.
    let dirty = ws.editor.as_ref().is_some_and(|e| e.dirty());
    if !ws.item_shown() {
        ws.anim.unsaved.set(0.0);
    } else if dirty {
        ws.anim.unsaved.go(1.0, now, motion::PANEL, Ease::Appear);
    } else {
        ws.anim.unsaved.go(0.0, now, motion::LEAVE, Ease::Leave);
    }

    // Navigation highlight slides to the current view.
    let nav = views::workspace::nav_offset(ws);
    if motion::moves() {
        ws.anim.nav.go(nav, now, motion::GLIDE, Ease::Travel);
    } else {
        ws.anim.nav.set(nav);
    }

    // The selection border fades in on the newly selected card.
    let selected = ws.selected_for(ws.view).cloned();
    if ws.anim.selected != selected {
        ws.anim.selected = selected;
        ws.anim.select.restart(0.0, 1.0, now, motion::SELECT, Ease::Appear);
    }

    // Rows enter when a list is first shown (and when its data first arrives).
    let shown = (ws.view, ws.issues_board, ws.loading);
    if ws.anim.entered_view != Some(shown) {
        let first = ws.anim.entered_view.is_none_or(|(view, board, loading)| (view, board) != (shown.0, shown.1) || (loading && !shown.2));
        ws.anim.entered_view = Some(shown);
        if first {
            ws.anim.entered = now;
        }
    }

    // Palette and its sliding highlight.
    match &ws.palette {
        Some(p) => {
            let row = p.selected as f32;
            if ws.anim.palette.target() == 0.0 {
                ws.anim.palette_row.set(row);
            }
            ws.anim.palette.go(1.0, now, motion::PANEL, Ease::Appear);
            ws.anim.palette_row.go(row, now, motion::QUICK, Ease::Appear);
        }
        None => ws.anim.palette.set(0.0),
    }

    // Properties panel.
    if ws.props_open {
        ws.anim.props.go(1.0, now, motion::PANEL, Ease::Appear);
    } else {
        ws.anim.props.go(0.0, now, motion::LEAVE, Ease::Leave);
    }

    // A card whose status changed glides in from its old column.
    let changed = ws.data.tasks.len() != ws.anim.statuses.len()
        || ws.data.tasks.iter().any(|t| ws.anim.statuses.get(&t.id).is_none_or(|old| *old != t.status.0));
    if changed {
        if ws.view == View::Issues && ws.issues_board {
            let columns = views::issues::board_statuses(ws);
            let column = |status: &str| columns.iter().position(|s| s == status);
            let moved = ws.data.tasks.iter().find_map(|t| {
                let old = ws.anim.statuses.get(&t.id).filter(|old| **old != t.status.0)?;
                Some((t.id.clone(), column(old)? as f32 - column(&t.status.0)? as f32))
            });
            if let Some(moved) = moved {
                ws.anim.moved = Some(moved);
                ws.anim.glide.restart(1.0, 0.0, now, motion::GLIDE, Ease::Appear);
            }
        }
        ws.anim.statuses = ws.data.tasks.iter().map(|t| (t.id.clone(), t.status.0.clone())).collect();
    }
}

/// Closes the open item for good (after its window has left).
fn finish_close(ws: &mut Workspace) {
    ws.anim.window_closing = false;
    if let Some(view) = ws.editor.as_ref().map(|e| View::for_kind(e.base.kind())) {
        ws.item_page = false;
        select(ws, view, None);
    }
}

fn handle(app: &mut App, message: Message) -> Task {
    match message {
        Message::Frame(now) => {
            if let Some(ws) = app.ws() {
                ws.now = now;
                if ws.anim.window_closing && !ws.anim.window.active(now) {
                    finish_close(ws);
                    ws.anim.window.set(0.0);
                }
            }
            Task::none()
        }
        Message::SetIssuesLayout(board) => {
            let Some(ws) = app.ws() else { return Task::none() };
            ws.issues_board = board;
            if cfg!(test) {
                return Task::none();
            }
            Task::perform(
                blocking(move || {
                    let _ = super::prefs::update(|p| p.issues_layout = if board { "board" } else { "list" }.to_string());
                }),
                |_| Message::Noop,
            )
        }
        Message::CloseItem => {
            let Some(ws) = app.ws() else { return Task::none() };
            if !ws.item_shown() {
                return Task::none();
            }
            // Unsaved edits: the usual question first.
            if ws.editor.as_ref().is_some_and(|e| e.dirty()) {
                let view = ws.view;
                return update(app, Message::Select(view, None));
            }
            if ws.page_shown() {
                finish_close(ws);
                return Task::none();
            }
            let now = std::time::Instant::now();
            ws.anim.window_closing = true;
            ws.anim.window.go(0.0, now, motion::LEAVE, motion::Ease::Leave);
            if !ws.anim.window.active(now) {
                finish_close(ws);
            }
            Task::none()
        }
        Message::ItemPage(on) => {
            let Some(ws) = app.ws() else { return Task::none() };
            // Without room for the window, "back to the list" closes the item.
            if !on && !ws.window_fits() && ws.item_shown() {
                return update(app, Message::CloseItem);
            }
            ws.item_page = on && ws.item_shown();
            ws.anim.window_closing = false;
            Task::none()
        }
        Message::ToggleProps => {
            if let Some(ws) = app.ws() {
                ws.props_open = !ws.props_open;
            }
            Task::none()
        }
        Message::ToggleSidebar => {
            let Some(ws) = app.ws() else { return Task::none() };
            ws.sidebar_collapsed = !ws.sidebar_collapsed;
            let collapsed = ws.sidebar_collapsed;
            let l = layout::Layout { sidebar: ws.sidebar_width, list: ws.list_width };
            let l = clamp_layout(ws, l);
            ws.sidebar_width = l.sidebar;
            ws.list_width = l.list;
            if cfg!(test) {
                return Task::none();
            }
            Task::perform(blocking(move || { let _ = super::prefs::update(|p| p.sidebar_collapsed = collapsed); }), |_| Message::Noop)
        }
        Message::CloseQuickAdd => {
            if let Some(ws) = app.ws() {
                ws.quick_open = false;
            }
            Task::none()
        }
        Message::CopyText(text, what) => Task::batch([Task::effect(Effect::Copy(text)), app.toast(format!("Copied {what}"))]),
        Message::ItemStep(step) => {
            let Some(ws) = app.ws() else { return Task::none() };
            let keys = visible_keys(ws);
            let view = ws.view;
            let Some(index) = ws.selected_for(view).and_then(|id| keys.iter().position(|k| k == id)) else { return Task::none() };
            let next = (index as i32 + step).clamp(0, keys.len() as i32 - 1) as usize;
            if next == index {
                return Task::none();
            }
            update(app, Message::Select(view, Some(keys[next].clone())))
        }
        Message::CardPress(id) => {
            if let Some(ws) = app.ws() {
                ws.card_drag = Some(CardDrag { id, origin: None, at: Point::ORIGIN, dragging: false });
            }
            Task::none()
        }
        Message::CardDragMove(at) => {
            if let Some(drag) = app.ws().and_then(|ws| ws.card_drag.as_mut()) {
                let origin = *drag.origin.get_or_insert(at);
                drag.at = at;
                // A few pixels of travel turn the click into a drag.
                if origin.distance(at) > 6.0 {
                    drag.dragging = true;
                }
            }
            Task::none()
        }
        Message::CardDrop => {
            let Some(ws) = app.ws() else { return Task::none() };
            let Some(drag) = ws.card_drag.take() else { return Task::none() };
            if !drag.dragging {
                return update(app, Message::Select(View::Issues, Some(drag.id)));
            }
            match views::issues::column_at(ws, drag.at.x) {
                Some(status) => update(app, Message::QuickStatus(drag.id, status)),
                None => Task::none(),
            }
        }
        Message::AnchorToCode(id) => {
            let Some(ws) = app.ws() else { return Task::none() };
            ws.anchor_target = Some(id.clone());
            // A file that is already open can be anchored in right away.
            if let Some(code) = ws.code.as_mut().filter(|c| !c.opening) {
                code.reanchor = Some(id);
            }
            update(app, Message::Navigate(View::Code))
        }
        Message::DismissError => {
            app.error = None;
            Task::none()
        }
        Message::ToastExpired(id) => {
            if app.toast.as_ref().is_some_and(|t| t.id == id) {
                app.toast = None;
            }
            Task::none()
        }
        Message::Noop => Task::none(),
        Message::Error(e) => {
            app.fail(e);
            Task::none()
        }
        Message::Key(shortcut) => handle_shortcut(app, shortcut),

        // ---- project start --------------------------------------------------
        Message::RecentLoaded(recent) => {
            match &mut app.screen {
                Screen::Start(s) => s.recent = recent,
                Screen::Workspace(ws) => ws.recent = recent,
            }
            Task::none()
        }
        Message::RemoveRecent(path) => {
            if let Screen::Start(s) = &mut app.screen {
                s.recent.retain(|r| r.info.path != path);
            }
            Task::perform(blocking(move || { let _ = project::remove_recent_project(&path); }), |_| Message::Noop)
        }
        Message::CloseRequested => {
            if let Some(ws) = app.ws() {
                if ask_before_discarding(ws, None, Message::Exit) {
                    return Task::none();
                }
            }
            update(app, Message::Exit)
        }
        Message::Exit => {
            if !cfg!(test) {
                super::prefs::end_session();
            }
            Task::effect(Effect::Exit)
        }
        Message::StartMode(mode) => {
            if let Screen::Start(s) = &mut app.screen {
                s.mode = mode;
                s.form.pending_init = None;
            }
            Task::none()
        }
        Message::StartName(v) => with_start(app, |f| f.name = v),
        Message::StartParent(v) => with_start(app, |f| f.parent = v),
        Message::StartGitUrl(v) => with_start(app, |f| {
            // Keep the folder name in step with the URL until the user types their own.
            let derived_before = repo_folder_name(&f.git_url);
            if f.git_folder.is_empty() || f.git_folder == derived_before {
                f.git_folder = repo_folder_name(&v);
            }
            f.git_url = v;
        }),
        Message::StartGitFolder(v) => with_start(app, |f| f.git_folder = v),
        Message::BrowseParent => Task::perform(pick_folder("Choose location"), Message::ParentPicked),
        Message::ParentPicked(p) => {
            if let Some(p) = p {
                with_start(app, |f| f.parent = p)
            } else {
                Task::none()
            }
        }
        Message::BrowseConnect => Task::perform(pick_folder("Select project folder"), Message::ConnectPicked),
        Message::ConnectPicked(Some(path)) if app.ws().is_some_and(|ws| ask_before_discarding(ws, None, Message::ConnectPicked(Some(path.clone())))) => Task::none(),
        Message::ConnectPicked(Some(path)) => match project::project_info(std::path::Path::new(&path)) {
            Ok(info) if info.initialized => app.open_workspace(info, None),
            Ok(info) => {
                ask_to_initialize(app, info);
                Task::none()
            }
            Err(e) => {
                app.fail(e);
                Task::none()
            }
        },
        Message::ConnectPicked(None) => Task::none(),
        Message::ConfirmInitialize => {
            let Screen::Start(s) = &mut app.screen else { return Task::none() };
            let Some(info) = s.form.pending_init.take() else { return Task::none() };
            s.form.busy = Some(if s.form.pending_upgrade_from.is_some() { "Upgrading…" } else { "Initializing…" });
            Task::perform(
                blocking_result(move || project::initialize_project_folder(&info.path)),
                Message::ProjectReady,
            )
        }
        Message::CancelInitialize => with_start(app, |f| f.pending_init = None),
        Message::CreateProject => {
            let Screen::Start(s) = &mut app.screen else { return Task::none() };
            let (parent, name) = (s.form.parent.trim().to_string(), s.form.name.clone());
            if parent.is_empty() {
                app.fail("Choose where to create the project");
                return Task::none();
            }
            s.form.busy = Some("Creating…");
            Task::perform(blocking_result(move || project::create_project_folder(&parent, &name)), Message::ProjectReady)
        }
        Message::CloneGit => {
            let Screen::Start(s) = &mut app.screen else { return Task::none() };
            let (url, parent, folder) = (s.form.git_url.clone(), s.form.parent.trim().to_string(), s.form.git_folder.clone());
            if parent.is_empty() {
                app.fail("Choose where to clone the repository");
                return Task::none();
            }
            s.form.busy = Some("Cloning…");
            Task::perform(
                blocking_result(move || project::clone_git_repository(&url, &parent, &folder)),
                Message::GitReady,
            )
        }
        Message::OpenRecent(path) if app.ws().is_some_and(|ws| ask_before_discarding(ws, None, Message::OpenRecent(path.clone()))) => Task::none(),
        Message::OpenRecent(path) => match project::project_info(std::path::Path::new(&path)) {
            Ok(info) if info.initialized => app.open_workspace(info, None),
            Ok(info) => {
                ask_to_initialize(app, info);
                Task::none()
            }
            Err(e) => {
                app.fail(e);
                Task::none()
            }
        },
        Message::ProjectReady(Ok(info)) => app.open_workspace(info, None),
        Message::ProjectReady(Err(e)) => {
            let _ = with_start(app, |f| f.busy = None);
            app.fail(e);
            Task::none()
        }
        Message::GitReady(Ok(git)) => {
            let info = git.project.clone();
            app.open_workspace(info, Some(git))
        }
        Message::GitReady(Err(e)) => {
            let _ = with_start(app, |f| f.busy = None);
            app.fail(e);
            Task::none()
        }

        // ---- workspace chrome -----------------------------------------------
        Message::CloseProject => {
            if let Some(ws) = app.ws() {
                if ask_before_discarding(ws, None, Message::CloseProject) {
                    return Task::none();
                }
            }
            // The list the project switcher had shows at once; a fresh one follows.
            let recent = app.ws().map(|ws| std::mem::take(&mut ws.recent)).unwrap_or_default();
            app.screen = Screen::Start(StartScreen { mode: StartMode::Choose, form: StartState::default(), recent });
            Task::perform(blocking(project::get_recent_projects), Message::RecentLoaded)
        }
        Message::SwitchProject => {
            // Unsaved edits are asked about once a folder is picked: cancelling
            // the picker must not cost anything.
            Task::perform(pick_folder("Select project folder"), Message::ConnectPicked)
        }
        Message::InitializeProject => {
            let Some(ws) = app.ws() else { return Task::none() };
            let path = ws.project.path.clone();
            Task::perform(blocking_result(move || project::initialize_project_folder(&path)), Message::ProjectReady)
        }
        Message::Navigate(view) => {
            let Some(ws) = app.ws() else { return Task::none() };
            ws.view = view;
            ws.palette = None;
            ws.item_page = false;
            ws.quick_open = false;
            ws.card_drag = None;
            // Show the item this view had selected, unless that would drop unsaved edits.
            if let Some(id) = ws.selected_for(view).cloned() {
                let current = ws.editor.as_ref().map(|e| (e.base.id() == id, e.dirty()));
                if matches!(current, None | Some((false, false))) {
                    ws.editor = ws.data.find(&id).map(EditorState::new);
                }
            }
            // The file tree is scanned on demand (and refreshed on each visit).
            if view == View::Code && !ws.structure.loading {
                ws.structure.loading = true;
                return load_structure(&ws.project.path, ws.generation);
            }
            Task::none()
        }
        Message::DragStart(which) => {
            if let Some(ws) = app.ws() {
                ws.drag = Some(which);
            }
            Task::none()
        }
        Message::DragMove(x) => {
            if let Some(ws) = app.ws() {
                let wanted = match ws.drag {
                    // The sidebar starts one gap in; the list starts after the sidebar (or rail) and the next gap.
                    Some(Divider::Sidebar) => Some(layout::Layout { sidebar: x - layout::DIVIDER / 2.0, list: ws.list_width }),
                    Some(Divider::List) => Some(layout::Layout { sidebar: ws.sidebar_width, list: x - ws.nav_width() - layout::DIVIDER / 2.0 }),
                    None => None,
                };
                if let Some(l) = wanted {
                    let l = clamp_layout(ws, l);
                    ws.sidebar_width = l.sidebar;
                    ws.list_width = l.list;
                }
            }
            Task::none()
        }
        Message::DragEnd => {
            let Some(ws) = app.ws() else { return Task::none() };
            ws.drag = None;
            let l = layout::Layout { sidebar: ws.sidebar_width, list: ws.list_width };
            Task::perform(blocking(move || layout::save(l)), |_| Message::Noop)
        }
        Message::WindowResized(width) => {
            if let Some(ws) = app.ws() {
                ws.window_width = width;
                let l = clamp_layout(ws, layout::Layout { sidebar: ws.sidebar_width, list: ws.list_width });
                ws.sidebar_width = l.sidebar;
                ws.list_width = l.list;
            }
            Task::none()
        }
        Message::ToggleIssueFilters => {
            if let Some(ws) = app.ws() {
                ws.issue_filters_open = !ws.issue_filters_open;
            }
            Task::none()
        }
        Message::FilesQuery(q) => {
            if let Some(ws) = app.ws() {
                ws.structure.query = q;
            }
            Task::none()
        }
        Message::ToggleHealth => {
            if let Some(ws) = app.ws() {
                ws.health_open = !ws.health_open;
            }
            Task::none()
        }
        Message::Loaded(generation, seq, result) => {
            let Some(ws) = app.ws() else { return Task::none() };
            // Another project, or an older reload finishing after a newer one.
            if ws.generation != generation || seq < ws.load_floor {
                return Task::none();
            }
            ws.load_floor = seq;
            ws.loading = false;
            match result {
                Ok(data) => {
                    ws.data = data;
                    reconcile_editor(ws);
                    // An emptied problem list must not swallow the next Escape.
                    ws.health_open &= views::workspace::problem_count(ws) > 0;
                    views::palette::refresh(ws);
                    resolve_anchors(ws, seq)
                }
                Err(e) => {
                    app.fail(e);
                    Task::none()
                }
            }
        }
        Message::AnchorsResolved(generation, seq, map) => {
            if let Some(ws) = app.ws() {
                if ws.generation == generation && seq >= ws.load_floor {
                    ws.anchor_ok = map;
                }
            }
            Task::none()
        }
        Message::DocsListed(generation, files) => {
            if let Some(ws) = app.ws() {
                if ws.generation == generation {
                    ws.docs = files;
                    views::palette::refresh(ws);
                }
            }
            Task::none()
        }
        Message::StructureLoaded(generation, result) => {
            if let Some(ws) = app.ws() {
                if ws.generation == generation {
                    ws.structure.loading = false;
                    match result {
                        Ok(s) => {
                            ws.structure.data = Some(s);
                            ws.structure.error = None;
                            views::palette::refresh(ws);
                        }
                        Err(e) => {
                            ws.structure.data = None;
                            ws.structure.error = Some(e);
                        }
                    }
                }
            }
            Task::none()
        }
        Message::FsChanged { nexus, docs } => {
            let Some(ws) = app.ws() else { return Task::none() };
            let mut tasks = Vec::new();
            if nexus {
                tasks.push(reload_data(ws));
            }
            if docs {
                tasks.push(refresh_docs(ws));
            }
            Task::batch(tasks)
        }

        // ---- navigation -------------------------------------------------------
        Message::OpenItem(id) => open_item(app, &id),
        Message::Select(view, id) => {
            let Some(ws) = app.ws() else { return Task::none() };
            if ask_before_discarding(ws, id.as_deref(), Message::Select(view, id.clone())) {
                return Task::none();
            }
            select(ws, view, id);
            Task::none()
        }

        // ---- editor ------------------------------------------------------------
        Message::Ed(msg) => edit(app, msg),
        Message::ItemSaved(id, result) => {
            let Some(ws) = app.ws() else { return Task::none() };
            // "Save" in the unsaved-changes dialog: what was asked for comes next.
            let next = ws.after_save.take_if(|(saving, _)| *saving == id);
            let shown = ws.item_shown();
            // The editor may have moved on to another item while the save ran.
            let editor = ws.editor.as_mut().filter(|ed| ed.base.id() == id);
            match result {
                Ok(saved) => {
                    upsert(&mut ws.data, &saved);
                    let note = format!("Saved \"{}\"", saved.title());
                    if let Some(ed) = editor {
                        if !ed.saving && !ed.dirty() {
                            // Opened while a status picked in the list was still being
                            // written: nothing was typed, so show what is on disk now.
                            ed.reset_to(saved);
                        } else if plan::same_content_ignoring_timestamps(&ed.draft, &saved) {
                            // Take the saved version (fresh timestamps) without rebuilding
                            // the editor: the body cursor and half-typed link stay put.
                            ed.draft = saved.clone();
                            ed.base = saved;
                            ed.saving = false;
                            ed.stale = false;
                            ed.missing = false;
                            ed.error = None;
                        } else {
                            // The user kept typing while the save ran: keep the newer
                            // draft, now measured against what is on disk.
                            ed.base = saved;
                            ed.saving = false;
                            ed.stale = false;
                            ed.missing = false;
                            ed.error = None;
                        }
                    }
                    let mut tasks = vec![reload_after_write(ws), app.toast(note)];
                    if let Some((_, next)) = next {
                        // Asks again when more was typed while the save ran.
                        tasks.push(update(app, *next));
                    }
                    Task::batch(tasks)
                }
                Err(e) => {
                    match editor {
                        Some(ed) => {
                            ed.saving = false;
                            ed.error = Some(e.clone());
                            // The editor's own error line is out of sight.
                            if !shown {
                                app.fail(e);
                            }
                        }
                        None => app.fail(e),
                    }
                    Task::none()
                }
            }
        }
        Message::QuickStatus(id, status) => quick_status(app, id, status),
        Message::QuickTitle(kind, text) => {
            if let Some(ws) = app.ws() {
                match kind {
                    QuickKind::Issue => ws.issues.new_title = text,
                    QuickKind::Feature => ws.features.new_title = text,
                    QuickKind::Roadmap => ws.roadmap_new_title = text,
                    QuickKind::FeatureTask | QuickKind::RoadmapFeature => ws.child_title = text,
                }
            }
            Task::none()
        }
        Message::QuickAdd(kind, parent) => quick_add(app, kind, parent),
        Message::ItemCreated(kind, result) => {
            let Some(ws) = app.ws() else { return Task::none() };
            ws.quick_busy = false;
            match result {
                Ok(item) => {
                    upsert(&mut ws.data, &item);
                    // Open the new item, unless that would throw away unsaved edits elsewhere.
                    let editing = ws.editor.as_ref().filter(|e| e.dirty()).map(|e| View::for_kind(e.base.kind()));
                    let opened = editing.is_none() && !matches!(kind, QuickKind::FeatureTask | QuickKind::RoadmapFeature);
                    let note = format!("Created \"{}\"", item.title());
                    let open_new = |ws: &mut Workspace, view: View, id: String| {
                        if editing == Some(view) {
                            // The item being edited stays the selected one.
                        } else if editing.is_some() {
                            match view {
                                View::Issues => ws.selected_issue = Some(id),
                                View::Features => ws.selected_feature = Some(id),
                                _ => ws.selected_roadmap = Some(id),
                            }
                        } else {
                            select(ws, view, Some(id));
                        }
                    };
                    match kind {
                        QuickKind::Issue => {
                            ws.issues.new_title.clear();
                            open_new(ws, View::Issues, item.id().to_string());
                        }
                        QuickKind::Feature => {
                            ws.features.new_title.clear();
                            open_new(ws, View::Features, item.id().to_string());
                        }
                        QuickKind::Roadmap => {
                            ws.roadmap_new_title.clear();
                            open_new(ws, View::Roadmap, item.id().to_string());
                        }
                        QuickKind::FeatureTask | QuickKind::RoadmapFeature => ws.child_title.clear(),
                    }
                    let reload = reload_after_write(ws);
                    // An item that opens speaks for itself.
                    if opened { reload } else { Task::batch([reload, app.toast(note)]) }
                }
                Err(e) => {
                    app.fail(e);
                    Task::none()
                }
            }
        }
        Message::IssueFilter(f) => {
            if let Some(ws) = app.ws() {
                let remember = !matches!(f, IssueFilter::Query(_));
                match f {
                    IssueFilter::Query(v) => ws.issues.query = v,
                    IssueFilter::Status(v) => ws.issues.status = v,
                    IssueFilter::Kind(v) => ws.issues.kind = v,
                    IssueFilter::Priority(v) => ws.issues.priority = v,
                    IssueFilter::Feature(v) => ws.issues.feature = v,
                    IssueFilter::Label(v) => ws.issues.label = v,
                    IssueFilter::Sort(v) => ws.issues.sort = v,
                    IssueFilter::ClearAll => {
                        let new_title = std::mem::take(&mut ws.issues.new_title);
                        ws.issues = IssueFilters { new_title, ..IssueFilters::default() };
                    }
                    IssueFilter::Clear => {
                        let query = std::mem::take(&mut ws.issues.query);
                        let new_title = std::mem::take(&mut ws.issues.new_title);
                        ws.issues = IssueFilters { query, new_title, ..IssueFilters::default() };
                    }
                }
                if remember && !cfg!(test) {
                    let (path, saved) = (ws.project.path.clone(), ws.issues.to_saved());
                    return Task::perform(
                        blocking(move || {
                            let _ = super::prefs::update(|p| {
                                p.issue_filters.insert(path, saved);
                            });
                        }),
                        |_| Message::Noop,
                    );
                }
            }
            Task::none()
        }
        Message::FeatureFilter(f) => {
            if let Some(ws) = app.ws() {
                match f {
                    FeatureFilter::Query(v) => ws.features.query = v,
                    FeatureFilter::Status(v) => ws.features.status = v,
                }
            }
            Task::none()
        }
        Message::RequestDelete(item) => {
            if let Some(ws) = app.ws() {
                let ids = ws.data.ids_deleted_with(item.id());
                let gone: std::collections::HashSet<String> = ids.iter().cloned().collect();
                let cleanups = ws.data.references_to(&gone);
                ws.dialog = Some(Dialog::DeleteItem { item: Box::new(item), deleted: ids.len(), cleanups });
            }
            Task::none()
        }
        Message::CancelDialog => {
            if let Some(ws) = app.ws() {
                ws.dialog = None;
            }
            Task::none()
        }
        Message::ConfirmDiscard => {
            let Some(ws) = app.ws() else { return Task::none() };
            let Some(Dialog::DiscardDraft { next, .. }) = ws.dialog.take() else { return Task::none() };
            ws.editor = None;
            update(app, *next)
        }
        Message::SaveAndContinue => {
            let Some(ws) = app.ws() else { return Task::none() };
            let Some(Dialog::DiscardDraft { next, .. }) = ws.dialog.take() else { return Task::none() };
            if ws.editor.as_ref().is_none_or(|e| !e.dirty()) {
                return update(app, *next); // saved meanwhile
            }
            let save = save_open(app);
            if let Some(ws) = app.ws() {
                // Not when the save was refused (no title): the reason is shown instead.
                ws.after_save = ws.editor.as_ref().filter(|e| e.saving).map(|e| (e.base.id().to_string(), next));
            }
            save
        }
        Message::ConfirmDelete => {
            let Some(ws) = app.ws() else { return Task::none() };
            let Some(Dialog::DeleteItem { item, .. }) = ws.dialog.take() else { return Task::none() };
            // An open editor with unsaved edits is never rewritten underneath the
            // user: its references are removed from the draft instead (on `Deleted`).
            let keep: std::collections::HashSet<String> =
                ws.editor.iter().filter(|e| e.dirty()).map(|e| e.base.id().to_string()).collect();
            let root = ws.project.path.clone();
            let id = item.id().to_string();
            let title = item.title().to_string();
            Task::perform(blocking_result(move || project::delete_item(&root, &id, &keep)), move |r| {
                Message::Deleted(title.clone(), r)
            })
        }
        Message::Deleted(target, result) => {
            let Some(ws) = app.ws() else { return Task::none() };
            match result {
                Ok(report) => {
                    let gone: std::collections::HashSet<String> = report.deleted.iter().cloned().collect();
                    for sel in [&mut ws.selected_issue, &mut ws.selected_feature, &mut ws.selected_roadmap] {
                        if sel.as_ref().is_some_and(|id| gone.contains(id)) {
                            *sel = None;
                        }
                    }
                    let mut draft_note = None;
                    if ws.editor.as_ref().is_some_and(|e| gone.contains(e.base.id())) {
                        close_editor(ws);
                    } else if let Some(ed) = ws.editor.as_mut() {
                        if ed.dirty() && !plan::strip_references(&mut ed.draft, &gone).is_empty() {
                            draft_note = Some(format!(" Links to it were removed from your unsaved \"{}\"; save to keep that.", ed.draft.title()));
                        }
                    }
                    let failed: Vec<String> = report
                        .skipped
                        .iter()
                        .filter(|(id, _)| ws.editor.as_ref().is_none_or(|e| e.base.id() != id))
                        .map(|(id, why)| format!("{id} ({why})"))
                        .collect();
                    let reload = reload_after_write(ws);
                    let mut note = format!("Deleted {}", if report.deleted.len() > 1 { format!("{} items", report.deleted.len()) } else { format!("\"{target}\"") });
                    if !report.updated.is_empty() {
                        note.push_str(&format!(" · unlinked from {} item(s)", report.updated.len()));
                    }
                    note.push_str(&draft_note.unwrap_or_default());
                    if !failed.is_empty() {
                        app.fail(format!(
                            "Deleted, but these items still reference it and were not changed: {}. Edit them to remove the reference.",
                            failed.join(", ")
                        ));
                    }
                    let toast = app.toast(note);
                    Task::batch([reload, toast])
                }
                Err(e) => {
                    app.fail(e);
                    Task::none()
                }
            }
        }
        Message::CopyContext(item) => {
            let Some(ws) = app.ws() else { return Task::none() };
            let (path, data) = (ws.project.path.clone(), ws.data.clone());
            Task::perform(blocking_result(move || Ok(context::build_context(&path, &item, &data))), Message::ContextBuilt)
        }
        Message::ContextBuilt(result) => match result {
            Ok(text) => {
                let note = format!("Copied context ({} characters)", text.chars().count());
                Task::batch([Task::effect(Effect::Copy(text)), app.toast(note)])
            }
            Err(e) => {
                app.fail(e);
                Task::none()
            }
        },

        // ---- docs --------------------------------------------------------------
        Message::DocQuery(q) => {
            if let Some(ws) = app.ws() {
                ws.docs_state.query = q;
            }
            Task::none()
        }
        Message::OpenDoc(path, fragment) => open_doc(app, path, fragment),
        Message::DocLoaded(path, result) => {
            let Some(ws) = app.ws() else { return Task::none() };
            // Ignore a response for a document the user has already navigated away from
            // (checked first so a stale response is not even parsed).
            if ws.docs_state.requested.as_deref() != Some(path.as_str()) {
                return Task::none();
            }
            // Re-read (the window got focus, a sibling file changed) but the same.
            if ws.docs_state.current.as_ref().is_some_and(|d| d.path == path && d.error.is_none() && result.as_ref() == Ok(&d.source)) {
                return jump_to_fragment(ws);
            }
            let (source, error) = match result {
                Ok(text) => (text, None),
                Err(e) => (String::new(), Some(e)),
            };
            let (sections, heading_items) = views::docs::split_sections(&source);
            ws.docs_state.current = Some(DocView { path, source, sections, heading_items, error });
            jump_to_fragment(ws)
        }
        Message::LinkClicked(uri) => handle_link(app, LinkBase::OpenDoc, &uri),
        Message::ItemLinkClicked(uri) => handle_link(app, LinkBase::RepoRoot, &uri),

        // ---- code ----------------------------------------------------------------
        Message::OpenFile(path, line) => {
            let Some(ws) = app.ws() else { return Task::none() };
            ws.view = View::Code;
            reveal_in_tree(ws, &path);
            ws.code = Some(CodeView::opening(&path));
            let root = ws.project.path.clone();
            let p = path.clone();
            Task::perform(blocking_result(move || project::read_file_at(&root, &p)), move |r| {
                Message::FileLoaded(path.clone(), r, line)
            })
        }
        Message::FileLoaded(path, result, line) => {
            let Some(ws) = app.ws() else { return Task::none() };
            // Ignore a response for a file the user has already left.
            if !ws.code.as_ref().is_some_and(|c| c.opening && c.path == path) {
                return Task::none();
            }
            match result {
                Ok(text) => {
                    let mut code = CodeView::loaded(path, text, line.unwrap_or(1).saturating_sub(1), None);
                    // "Anchor to code…": the next selection anchors that task.
                    code.reanchor = ws.anchor_target.clone().filter(|id| ws.data.tasks.iter().any(|t| &t.id == id));
                    ws.code = Some(code);
                }
                Err(e) => {
                    ws.code = None;
                    app.fail(e);
                }
            }
            Task::none()
        }
        Message::OpenAnchorOf(id) => {
            let Some(ws) = app.ws() else { return Task::none() };
            let Some(anchor) = ws.data.tasks.iter().find(|t| t.id == id).and_then(|t| t.anchor.clone()) else {
                return Task::none();
            };
            ws.view = View::Code;
            reveal_in_tree(ws, &anchor.file_path);
            ws.code = Some(CodeView::opening(&anchor.file_path));
            let root = ws.project.path.clone();
            let path = anchor.file_path.clone();
            Task::perform(
                // One read: the anchor is resolved against exactly the text shown.
                blocking_result(move || {
                    let text = project::read_file_at(&root, &anchor.file_path)?;
                    let range = match project::resolve_anchor_in(&text, anchor)? {
                        AnchorResolution::Resolved { start_byte, end_byte } => Some((start_byte, end_byte)),
                        AnchorResolution::Orphaned => None,
                    };
                    Ok((text, range))
                }),
                move |r| Message::AnchorOpened(path.clone(), id.clone(), r),
            )
        }
        Message::AnchorOpened(path, task_id, result) => {
            let Some(ws) = app.ws() else { return Task::none() };
            // Ignore a response for a file the user has already left.
            if !ws.code.as_ref().is_some_and(|c| c.opening && c.path == path) {
                return Task::none();
            }
            match result {
                Ok((text, Some((start, end)))) => {
                    // Invalid ranges (past the end, inside a character) just skip the selection.
                    let end = end.min(text.len());
                    let valid = start <= end && text.is_char_boundary(start) && text.is_char_boundary(end);
                    let line = text[..if valid { start } else { 0 }].matches('\n').count();
                    ws.code = Some(CodeView::loaded(path, text, line, valid.then_some((start, end))));
                    ws.anchor_ok.insert(task_id, true);
                    if valid {
                        // The selection shows best in a focused viewer.
                        return Task::effect(Effect::Focus(Field::Code));
                    }
                }
                Ok((text, None)) => {
                    // Lost anchor: show the file anyway so the user can re-anchor the task.
                    let mut code = CodeView::loaded(path, text, 0, None);
                    code.reanchor = Some(task_id.clone());
                    ws.code = Some(code);
                    ws.anchor_ok.insert(task_id, false);
                }
                Err(e) => {
                    // The file itself is gone or unreadable.
                    ws.code = None;
                    ws.anchor_ok.insert(task_id, false);
                    app.fail(format!("{e} The task's anchor could not be opened; the task itself is unchanged."));
                }
            }
            Task::none()
        }
        Message::CodeCursor { selection, line } => {
            let Some(ws) = app.ws() else { return Task::none() };
            let Some(code) = &mut ws.code else { return Task::none() };
            if code.opening {
                return Task::none();
            }
            code.cursor_line = line;
            // Only ranges that are really inside the shown text.
            let selection = selection.filter(|(a, b)| *b <= code.source.len() && code.source.is_char_boundary(*a) && code.source.is_char_boundary(*b));
            match selection {
                Some((start, end)) if end > start => {
                    // A create that is running stays marked, so it cannot be sent twice.
                    let (title, busy) = code.create.as_ref().map(|c| (c.title.clone(), c.busy)).unwrap_or_default();
                    let supported = crate::tree_sitter::SupportedLanguage::from_path(std::path::Path::new(&code.path))
                        != crate::tree_sitter::SupportedLanguage::Unknown;
                    let preview = if supported && code.tree.is_none() {
                        // A supported file that was too large to parse: never mislabel it as plain text.
                        Err("This file is too large to anchor tasks to (over 1 MB).".to_string())
                    } else {
                        crate::tree_sitter::CodeAnchor::preview(code.tree.as_ref(), &code.source, start..end)
                    };
                    code.create = Some(CreateTaskForm { title, range: Some((start, end)), preview, busy });
                }
                _ => {
                    // Deselected: never keep a range that is no longer highlighted.
                    match &mut code.create {
                        Some(form) if !form.busy && form.title.is_empty() => code.create = None,
                        Some(form) if !form.busy => {
                            form.range = None;
                            form.preview = Err("Select the code to anchor the task to.".to_string());
                        }
                        _ => {}
                    }
                }
            }
            Task::none()
        }
        Message::CodeCreateTitle(t) => {
            if let Some(form) = app.ws().and_then(|w| w.code.as_mut()).and_then(|c| c.create.as_mut()) {
                form.title = t;
            }
            Task::none()
        }
        Message::CodeCreateCancel => {
            if let Some(code) = app.ws().and_then(|w| w.code.as_mut()) {
                code.create = None;
            }
            Task::none()
        }
        Message::CodeCreateSubmit => {
            let Some(ws) = app.ws() else { return Task::none() };
            let Some(code) = &mut ws.code else { return Task::none() };
            let Some(form) = &mut code.create else { return Task::none() };
            let Some((start, end)) = form.range.filter(|_| form.preview.is_ok()) else { return Task::none() };
            let (root, file, shown) = (ws.project.path.clone(), code.path.clone(), code.source.clone());
            if let Some(task_id) = code.reanchor.clone() {
                if form.busy {
                    return Task::none();
                }
                if ws.editor.as_ref().is_some_and(|e| e.base.id() == task_id && e.dirty()) {
                    app.fail("This task has unsaved changes in its editor. Save or revert them first, then re-anchor.");
                    return Task::none();
                }
                form.busy = true;
                return Task::perform(
                    blocking_result(move || reanchor_task(&root, &task_id, &file, &shown, start, end)),
                    Message::Reanchored,
                );
            }
            if form.busy || form.title.trim().is_empty() {
                return Task::none();
            }
            form.busy = true;
            let title = form.title.trim().to_string();
            Task::perform(
                blocking_result(move || create_task_from_selection(&root, &file, &shown, start, end, title)),
                Message::CodeTaskCreated,
            )
        }
        Message::Reanchored(result) => {
            let Some(ws) = app.ws() else { return Task::none() };
            match result {
                Ok(item) => {
                    // Another file or task may have been picked while this ran.
                    if let Some(code) = ws.code.as_mut().filter(|c| c.reanchor.as_deref() == Some(item.id())) {
                        code.create = None;
                        code.reanchor = None;
                    }
                    let first = ws.anchor_target.take_if(|id| *id == item.id()).is_some();
                    ws.anchor_ok.insert(item.id().to_string(), true);
                    upsert(&mut ws.data, &item);
                    let reload = reload_after_write(ws);
                    let toast = app.toast(format!("{} \"{}\"", if first { "Anchored" } else { "Re-anchored" }, item.title()));
                    Task::batch([reload, toast])
                }
                Err(e) => {
                    if let Some(f) = ws.code.as_mut().and_then(|c| c.create.as_mut()) {
                        f.busy = false;
                    }
                    app.fail(e);
                    Task::none()
                }
            }
        }
        Message::CancelReanchor => {
            if let Some(ws) = app.ws() {
                ws.anchor_target = None;
                if let Some(code) = ws.code.as_mut() {
                    code.reanchor = None;
                    code.create = None;
                }
            }
            Task::none()
        }
        Message::WindowFocused => {
            // Source files are not watched: re-check anchors when the user comes
            // back from their editor.
            let Some(ws) = app.ws() else { return Task::none() };
            let seq = ws.load_floor;
            let anchors = resolve_anchors(ws, seq);
            // Same for the open file, unless a selection is being turned into a task.
            let refresh = match &ws.code {
                Some(code) if !code.opening && code.create.is_none() && code.reanchor.is_none() => {
                    let (root, path) = (ws.project.path.clone(), code.path.clone());
                    let p = path.clone();
                    Task::perform(blocking_result(move || project::read_file_at(&root, &p)), move |r| {
                        Message::FileRefreshed(path.clone(), r)
                    })
                }
                _ => Task::none(),
            };
            // Documents outside the watched folders (a package's README, say).
            let docs = if ws.view == View::Docs { refresh_docs(ws) } else { Task::none() };
            Task::batch([anchors, refresh, docs])
        }
        Message::FileRefreshed(path, result) => {
            let Some(code) = app.ws().and_then(|w| w.code.as_mut()) else { return Task::none() };
            let Ok(text) = result else { return Task::none() };
            if code.opening || code.path != path || code.create.is_some() || code.reanchor.is_some() || code.source == text {
                return Task::none();
            }
            // Changed on disk: show the new text, near where the user was.
            let line = code.cursor_line;
            *code = CodeView::loaded(path, text, line, None);
            Task::none()
        }
        Message::CodeTaskCreated(result) => {
            let Some(ws) = app.ws() else { return Task::none() };
            match result {
                Ok(item) => {
                    if let Some(code) = ws.code.as_mut().filter(|c| c.create.as_ref().is_some_and(|f| f.busy)) {
                        code.create = None;
                    }
                    upsert(&mut ws.data, &item);
                    let reload = reload_after_write(ws);
                    let toast = app.toast(format!("Created task \"{}\"", item.title()));
                    Task::batch([reload, toast])
                }
                Err(e) => {
                    if let Some(code) = app.ws().and_then(|w| w.code.as_mut()) {
                        if let Some(f) = &mut code.create {
                            f.busy = false;
                        }
                    }
                    app.fail(e);
                    Task::none()
                }
            }
        }
        Message::CloseFile => {
            if let Some(ws) = app.ws() {
                ws.code = None;
            }
            Task::none()
        }
        Message::OpenInEditor(id) => {
            let Some(ws) = app.ws() else { return Task::none() };
            let Some(anchor) = ws.data.tasks.iter().find(|t| t.id == id).and_then(|t| t.anchor.clone()) else {
                return Task::none();
            };
            let root = ws.project.path.clone();
            let command = ws.editor_command.clone();
            Task::perform(
                blocking_result(move || {
                    let text = project::read_file_at(&root, &anchor.file_path)?;
                    let line = match project::resolve_anchor_in(&text, anchor.clone())? {
                        AnchorResolution::Resolved { start_byte, .. } => {
                            text.get(..start_byte).map(|s| s.matches('\n').count() + 1).unwrap_or(1)
                        }
                        AnchorResolution::Orphaned => {
                            return Err("This task's code anchor can no longer be found, so there is no line to open. Open the file from the Code view and re-anchor the task.".to_string());
                        }
                    };
                    project::open_in_editor(&root, &anchor.file_path, line, command.as_deref())
                }),
                |r| match r {
                    Ok(()) => Message::Noop,
                    Err(e) => Message::Error(e),
                },
            )
        }

        Message::OpenFileInEditor => {
            let Some(ws) = app.ws() else { return Task::none() };
            let Some(code) = ws.code.as_ref().filter(|c| !c.opening) else { return Task::none() };
            let (root, path, line) = (ws.project.path.clone(), code.path.clone(), code.cursor_line + 1);
            let command = ws.editor_command.clone();
            Task::perform(blocking_result(move || project::open_in_editor(&root, &path, line, command.as_deref())), |r| match r {
                Ok(()) => Message::Noop,
                Err(e) => Message::Error(e),
            })
        }

        // ---- structure --------------------------------------------------------
        Message::ToggleDir(path) => {
            if let Some(ws) = app.ws() {
                if !ws.structure.expanded.remove(&path) {
                    ws.structure.expanded.insert(path);
                }
            }
            Task::none()
        }
        Message::RetryStructure => {
            let Some(ws) = app.ws() else { return Task::none() };
            ws.structure.loading = true;
            load_structure(&ws.project.path, ws.generation)
        }

        // ---- palette -------------------------------------------------------------
        Message::OpenPalette => {
            if let Some(ws) = app.ws() {
                ws.palette = Some(views::palette::open(ws));
            }
            Task::effect(Effect::Focus(Field::Palette))
        }
        Message::ClosePalette => {
            if let Some(ws) = app.ws() {
                ws.palette = None;
            }
            Task::none()
        }
        Message::PaletteQuery(q) => {
            if let Some(p) = app.ws().and_then(|w| w.palette.as_mut()) {
                p.query = q;
                p.selected = 0;
                views::palette::refilter(p);
            }
            // New results start at the top again.
            Task::effect(Effect::ScrollTop(Pane::Palette))
        }
        Message::PaletteRun => {
            let index = app.ws().and_then(|w| w.palette.as_ref()).map(|p| p.selected).unwrap_or(0);
            run_palette(app, index)
        }
        Message::PaletteRunIndex(i) => run_palette(app, i),
        Message::PaletteCommand(c) => run_command(app, c),
        Message::EditorCommandInput(v) => {
            if let Some(Dialog::EditorCommand { value }) = app.ws().and_then(|w| w.dialog.as_mut()) {
                *value = v;
            }
            Task::none()
        }
        Message::SaveEditorCommand => {
            let Some(ws) = app.ws() else { return Task::none() };
            let Some(Dialog::EditorCommand { value }) = ws.dialog.take() else { return Task::none() };
            let command = Some(value.trim().to_string()).filter(|v| !v.is_empty());
            ws.editor_command = command.clone();
            let note = match &command {
                Some(c) => format!("Editor command set to \"{c}\""),
                None => "Editor command reset to the default".to_string(),
            };
            let save = Task::perform(
                blocking(move || {
                    let _ = super::prefs::update(|p| p.editor_command = command);
                }),
                |_| Message::Noop,
            );
            Task::batch([save, app.toast(note)])
        }
    }
}

/// Expands the folders above `path` in the Code view's file tree, so the open
/// file is visible.
fn reveal_in_tree(ws: &mut Workspace, path: &str) {
    let mut dir = String::new();
    for part in path.split('/').collect::<Vec<_>>().split_last().map(|(_, dirs)| dirs.to_vec()).unwrap_or_default() {
        if !dir.is_empty() {
            dir.push('/');
        }
        dir.push_str(part);
        ws.structure.expanded.insert(dir.clone());
    }
}

/// Keeps the panes within their limits for the current window, with the
/// sidebar shown or collapsed to the rail.
fn clamp_layout(ws: &Workspace, wanted: layout::Layout) -> layout::Layout {
    if !ws.sidebar_collapsed {
        return wanted.clamped(ws.window_width);
    }
    let list_max = (ws.window_width - ws.nav_width() - layout::DETAIL_MIN - layout::DIVIDER).max(layout::LIST_MIN);
    layout::Layout { sidebar: wanted.sidebar, list: wanted.list.clamp(layout::LIST_MIN, list_max) }
}

fn with_start(app: &mut App, f: impl FnOnce(&mut StartState)) -> Task {
    if let Screen::Start(s) = &mut app.screen {
        f(&mut s.form);
    }
    Task::none()
}

async fn pick_folder(title: &'static str) -> Option<String> {
    rfd::AsyncFileDialog::new()
        .set_title(title)
        .pick_folder()
        .await
        .map(|h| h.path().to_string_lossy().to_string())
}

fn handle_shortcut(app: &mut App, shortcut: Shortcut) -> Task {
    if shortcut == Shortcut::Quit {
        return update(app, Message::CloseRequested);
    }
    if matches!(shortcut, Shortcut::FocusNext | Shortcut::FocusPrevious) {
        // Not while an overlay is open: focus would land in a field underneath it.
        if app.ws().is_some_and(|ws| ws.palette.is_some() || ws.dialog.is_some()) {
            return Task::none();
        }
        return Task::effect(if shortcut == Shortcut::FocusNext { Effect::FocusNext } else { Effect::FocusPrevious });
    }
    if let (Screen::Start(s), Shortcut::Escape) = (&mut app.screen, shortcut) {
        // The start screen: the error first, then the "Initialize?" question.
        if app.error.take().is_none() && s.form.busy.is_none() {
            s.form.pending_init = None;
        }
        return Task::none();
    }
    let has_error = app.error.is_some();
    let Some(ws) = app.ws() else { return Task::none() };
    match shortcut {
        Shortcut::Palette => {
            // Not over a question that is waiting for an answer.
            if ws.dialog.is_some() {
                return Task::none();
            }
            if ws.palette.is_some() {
                ws.palette = None;
                Task::none()
            } else {
                update(app, Message::OpenPalette)
            }
        }
        Shortcut::Save => {
            if ws.palette.is_some() || ws.dialog.is_some() {
                return Task::none();
            }
            if ws.view == View::Code && ws.code.as_ref().is_some_and(|c| c.create.is_some()) {
                return update(app, Message::CodeCreateSubmit);
            }
            // From any view: unsaved edits elsewhere are announced on all of them.
            save_open(app)
        }
        Shortcut::New => {
            if ws.palette.is_some() || ws.dialog.is_some() {
                return Task::none();
            }
            // Views without a list of their own add issues; an item page goes back to its list.
            if !matches!(ws.view, View::Issues | View::Features | View::Roadmap) {
                let nav = update(app, Message::Navigate(View::Issues));
                if let Some(ws) = app.ws() {
                    ws.quick_open = true;
                }
                return Task::batch([nav, Task::effect(Effect::Focus(Field::QuickAdd))]);
            }
            if !leave_page(ws, Message::Key(Shortcut::New)) {
                return Task::none();
            }
            ws.quick_open = true;
            Task::effect(Effect::Focus(Field::QuickAdd))
        }
        Shortcut::Find => {
            if ws.palette.is_some() || ws.dialog.is_some() {
                return Task::none();
            }
            match ws.view {
                View::Issues | View::Features | View::Docs | View::Code => {
                    if !leave_page(ws, Message::Key(Shortcut::Find)) {
                        return Task::none();
                    }
                    Task::effect(Effect::Focus(Field::Search))
                }
                _ => update(app, Message::OpenPalette),
            }
        }
        Shortcut::Quit | Shortcut::FocusNext | Shortcut::FocusPrevious => Task::none(),
        Shortcut::View(n) => {
            if ws.dialog.is_some() {
                return Task::none();
            }
            match View::NAV.get(n) {
                Some(view) => update(app, Message::Navigate(*view)),
                None => Task::none(),
            }
        }
        Shortcut::ToggleSidebar => {
            if ws.dialog.is_some() {
                return Task::none();
            }
            update(app, Message::ToggleSidebar)
        }
        Shortcut::Open => {
            if ws.palette.is_none() && matches!(ws.dialog, Some(Dialog::DiscardDraft { .. })) {
                return update(app, Message::SaveAndContinue);
            }
            if ws.palette.is_some() || ws.dialog.is_some() {
                return Task::none();
            }
            if ws.window_shown() {
                return update(app, Message::ItemPage(true));
            }
            Task::none()
        }
        Shortcut::Escape => {
            // Close the topmost overlay: the palette, then a dialog, an error, a panel, a form.
            if ws.palette.is_some() {
                ws.palette = None;
            } else if ws.dialog.is_some() {
                ws.dialog = None;
            } else if has_error {
                app.error = None;
            } else if ws.health_open {
                ws.health_open = false;
            } else if ws.card_drag.is_some() {
                ws.card_drag = None;
            } else if let Some(code) = ws.code.as_mut().filter(|c| ws.view == View::Code && c.create.as_ref().is_some_and(|f| !f.busy)) {
                code.create = None;
            } else if ws.quick_open && matches!(ws.view, View::Issues | View::Features | View::Roadmap) && !ws.page_shown() {
                ws.quick_open = false;
            } else if ws.item_shown() && ws.editor.as_ref().is_some_and(|e| !e.dirty()) {
                // Never with unsaved edits: Escape must not raise a "discard?" question.
                return update(app, Message::CloseItem);
            }
            Task::none()
        }
        Shortcut::Up | Shortcut::Down => {
            if ws.palette.is_some() {
                let count = palette_actions(ws).len();
                let mut selected = 0;
                if let Some(p) = &mut ws.palette {
                    p.selected = if shortcut == Shortcut::Down {
                        (p.selected + 1).min(count.saturating_sub(1))
                    } else {
                        p.selected.saturating_sub(1)
                    };
                    selected = p.selected;
                }
                return Task::effect(Effect::Reveal(Pane::Palette, views::palette::row_key(selected)));
            }
            if ws.dialog.is_some() {
                return Task::none();
            }
            move_selection(app, if shortcut == Shortcut::Down { 1 } else { -1 })
        }
    }
}

/// Keys of the rows the current list shows, in display order.
pub(crate) fn visible_keys(ws: &Workspace) -> Vec<String> {
    match ws.view {
        View::Issues => views::issues::visible_tasks(ws).iter().map(|t| t.id.clone()).collect(),
        View::Features => views::features::grouped(ws).into_iter().flat_map(|(_, m)| m.into_iter().map(|f| f.id.clone())).collect(),
        View::Roadmap => ws.data.sorted_roadmap().iter().map(|r| r.id.clone()).collect(),
        View::Docs => views::docs::grouped(ws).into_values().flatten().cloned().collect(),
        View::Code => views::structure::visible_files(ws).iter().map(|f| f.path.clone()).collect(),
        View::Overview => Vec::new(),
    }
}

/// Up/Down outside text fields: select the previous/next row of the current
/// list and scroll it into view. Never while the open editor has unsaved
/// edits (an arrow key must not trigger a "discard changes?" prompt).
fn move_selection(app: &mut App, step: i32) -> Task {
    let Some(ws) = app.ws() else { return Task::none() };
    let unsaved = match ws.view {
        View::Docs => false,
        View::Code => ws.code.as_ref().and_then(|c| c.create.as_ref()).is_some_and(|f| f.busy || !f.title.trim().is_empty()),
        _ => ws.editor.as_ref().is_some_and(|e| e.dirty()),
    };
    if unsaved {
        return Task::none();
    }
    let keys = visible_keys(ws);
    if keys.is_empty() {
        return Task::none();
    }
    let current = match ws.view {
        View::Docs => ws.docs_state.requested.clone(),
        View::Code => ws.code.as_ref().map(|c| c.path.clone()),
        v => ws.selected_for(v).cloned(),
    };
    let index = match current.and_then(|c| keys.iter().position(|k| *k == c)) {
        Some(i) => (i as i32 + step).clamp(0, keys.len() as i32 - 1) as usize,
        None => 0,
    };
    let key = keys[index].clone();
    let view = ws.view;
    let open = match view {
        View::Docs => open_doc(app, key.clone(), None),
        View::Code if ws.code.as_ref().is_some_and(|c| c.path == key) => Task::none(),
        View::Code => update(app, Message::OpenFile(key.clone(), None)),
        _ => update(app, Message::Select(view, Some(key.clone()))),
    };
    Task::batch([open, Task::effect(Effect::Reveal(Pane::List, key))])
}

fn run_palette(app: &mut App, index: usize) -> Task {
    let Some(ws) = app.ws() else { return Task::none() };
    let action = palette_actions(ws).get(index).map(|e| e.action.clone());
    ws.palette = None;
    let Some(action) = action else { return Task::none() };
    match action {
        PaletteAction::Go(view) => update(app, Message::Navigate(view)),
        PaletteAction::Item(id) => open_item(app, &id),
        PaletteAction::Doc(path) => open_doc(app, path, None),
        PaletteAction::File(path) => update(app, Message::OpenFile(path, None)),
        PaletteAction::Command(c) => update(app, Message::PaletteCommand(c)),
    }
}

fn run_command(app: &mut App, command: views::palette::Command) -> Task {
    use views::palette::Command as C;
    let Some(ws) = app.ws() else { return Task::none() };
    ws.palette = None;
    let new_in = |app: &mut App, view: View| {
        let nav = update(app, Message::Navigate(view));
        Task::batch([nav, handle_shortcut(app, Shortcut::New)])
    };
    match command {
        C::NewIssue => new_in(app, View::Issues),
        C::NewFeature => new_in(app, View::Features),
        C::NewRoadmapItem => new_in(app, View::Roadmap),
        C::Search => handle_shortcut(app, Shortcut::Find),
        C::Save => handle_shortcut(app, Shortcut::Save),
        C::OpenInEditor => match (&ws.code, ws.view) {
            (Some(_), View::Code) => update(app, Message::OpenFileInEditor),
            _ => match ws.editor.as_ref().map(|e| &e.base) {
                Some(Item::Task(t)) if t.anchor.is_some() => {
                    let id = t.id.clone();
                    update(app, Message::OpenInEditor(id))
                }
                _ => {
                    app.fail("Open a file in the Code view, or a task that is anchored to code, first.");
                    Task::none()
                }
            },
        },
        C::CopyContext => match ws.editor.as_ref().map(|e| e.draft.clone()) {
            Some(item) => update(app, Message::CopyContext(item)),
            None => {
                app.fail("Open an issue, feature or roadmap item first.");
                Task::none()
            }
        },
        C::Reload => {
            let reload = reload_all(ws);
            Task::batch([reload, app.toast("Reloading the project".to_string())])
        }
        C::ToggleSidebar => update(app, Message::ToggleSidebar),
        C::EditorCommand => {
            let value = ws.editor_command.clone().or_else(|| project::default_editor_command().map(str::to_string)).unwrap_or_default();
            ws.dialog = Some(Dialog::EditorCommand { value });
            Task::effect(Effect::Focus(Field::EditorCommand))
        }
        C::OpenProject => update(app, Message::SwitchProject),
        C::CloseProject => update(app, Message::CloseProject),
        C::Quit => update(app, Message::CloseRequested),
    }
}

fn select(ws: &mut Workspace, view: View, id: Option<String>) {
    ws.view = view;
    ws.anim.window_closing = false;
    ws.child_title.clear();
    if id.is_none() {
        ws.item_page = false;
    }
    match view {
        View::Issues => ws.selected_issue = id.clone(),
        View::Features => ws.selected_feature = id.clone(),
        View::Roadmap => ws.selected_roadmap = id.clone(),
        _ => {}
    }
    // Selecting the item that is already open keeps its draft.
    if ws.editor.as_ref().is_some_and(|e| Some(e.base.id()) == id.as_deref()) {
        return;
    }
    ws.editor = id.and_then(|id| ws.data.find(&id)).map(EditorState::new);
}

/// Closes the editor because its item is gone; the next item opens as usual.
fn close_editor(ws: &mut Workspace) {
    ws.editor = None;
    ws.item_page = false;
}

/// Saves the open item, from any view. A refusal the editor would explain is
/// raised as a notice when the editor is not on screen.
fn save_open(app: &mut App) -> Task {
    let task = edit(app, EdMsg::Save);
    let hidden = app.ws().filter(|ws| !ws.item_shown()).and_then(|ws| ws.editor.as_ref()).filter(|e| !e.saving && e.dirty());
    if let Some(reason) = hidden.and_then(|e| e.error.clone()) {
        app.fail(reason);
    }
    task
}

/// Brings back the list behind an item page. Without room for the item
/// window beside it the item closes, which asks about unsaved edits first
/// (`false`: it asked, and runs `next` afterwards).
fn leave_page(ws: &mut Workspace, next: Message) -> bool {
    if ws.page_shown() && !ws.window_fits() {
        if ask_before_discarding(ws, None, next) {
            return false;
        }
        finish_close(ws);
    }
    ws.item_page = false;
    true
}

/// If leaving the open editor (for anything other than item `target`) would
/// drop unsaved edits, shows a "discard changes?" dialog that runs `next` on
/// confirmation, and returns `true`. The caller must then do nothing else.
fn ask_before_discarding(ws: &mut Workspace, target: Option<&str>, next: Message) -> bool {
    let Some(ed) = &ws.editor else { return false };
    if !ed.dirty() || target == Some(ed.base.id()) {
        return false;
    }
    ws.dialog = Some(Dialog::DiscardDraft { title: ed.draft.title().to_string(), next: Box::new(next) });
    true
}

/// Shows the "Initialize <folder>?" prompt for a folder without `.nexus/`.
/// From an open project this returns to the start screen, where the prompt lives.
fn ask_to_initialize(app: &mut App, info: ProjectInfo) {
    let upgrade = project::upgrade_from_version(std::path::Path::new(&info.path));
    if let Screen::Start(s) = &mut app.screen {
        s.form.pending_init = Some(info);
        s.form.pending_upgrade_from = upgrade;
        return;
    }
    let recent = app.ws().map(|ws| std::mem::take(&mut ws.recent)).unwrap_or_default();
    let form = StartState { pending_init: Some(info), pending_upgrade_from: upgrade, ..Default::default() };
    app.screen = Screen::Start(StartScreen { mode: StartMode::Connect, form, recent });
}

fn open_item(app: &mut App, id: &str) -> Task {
    let Some(ws) = app.ws() else { return Task::none() };
    match ws.data.kind_of(id) {
        Some(kind) => {
            if ask_before_discarding(ws, Some(id), Message::OpenItem(id.to_string())) {
                return Task::none();
            }
            select(ws, View::for_kind(kind), Some(id.to_string()));
            Task::none()
        }
        None => {
            app.fail(format!("No item with id \"{id}\" exists."));
            Task::none()
        }
    }
}

fn open_doc(app: &mut App, path: String, fragment: Option<String>) -> Task {
    let Some(ws) = app.ws() else { return Task::none() };
    ws.view = View::Docs;
    ws.docs_state.pending_fragment = fragment;
    ws.docs_state.requested = Some(path.clone());
    if ws.docs_state.current.as_ref().is_some_and(|d| d.path == path && d.error.is_none()) {
        return jump_to_fragment(ws);
    }
    // Drop the previous document right away so a stale one is never shown under the new title.
    ws.docs_state.current = None;
    let root = ws.project.path.clone();
    let p = path.clone();
    Task::perform(blocking_result(move || project::read_file_at(&root, &p)), move |r| Message::DocLoaded(path.clone(), r))
}

/// Scrolls the doc pane to `pending_fragment`: finds the heading and the pane, then scrolls by the difference.
fn jump_to_fragment(ws: &mut Workspace) -> Task {
    let Some(fragment) = ws.docs_state.pending_fragment.clone() else { return Task::none() };
    let Some(doc) = &ws.docs_state.current else { return Task::none() };
    ws.docs_state.pending_fragment = None;
    let wanted = doclinks::normalize_fragment(&fragment);
    let Some((_, item_index)) = doc.heading_items.iter().find(|(slug, _)| *slug == wanted) else {
        // No such heading: the document stays where it is.
        return Task::none();
    };
    Task::effect(Effect::DocSection(*item_index))
}

/// Opens a web or mail link in the system browser/mail client. Anything else
/// (`file://`, bare paths, custom schemes) is refused: links come from
/// repository files and agent-written JSON, and handing an arbitrary target to
/// the OS opener could launch a program.
fn open_external(app: &mut App, url: &str) -> Task {
    let lower = url.trim().to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("mailto:") {
        if let Err(e) = open::that_detached(url.trim()) {
            app.fail(format!("Could not open {url}: {e}"));
        }
    } else {
        app.fail(format!("Not opened: only http, https and mailto links open outside Nexus ({url})."));
    }
    Task::none()
}

/// What a relative link is relative to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LinkBase {
    /// The document open in the Docs view.
    OpenDoc,
    /// The repository root (links in an item's Markdown body).
    RepoRoot,
}

fn handle_link(app: &mut App, base: LinkBase, uri: &str) -> Task {
    let Some(ws) = app.ws() else { return Task::none() };
    if let Some(id) = uri.strip_prefix("nexus:") {
        return open_item(app, id);
    }
    if uri.contains("://") || uri.starts_with("mailto:") {
        return open_external(app, uri);
    }
    let current = match base {
        LinkBase::OpenDoc => ws.docs_state.current.as_ref().map(|d| d.path.clone()).unwrap_or_default(),
        LinkBase::RepoRoot => String::new(),
    };
    let (path_part, fragment) = match uri.split_once('#') {
        Some((p, f)) => (p, Some(doclinks::percent_decode(f))),
        None => (uri, None),
    };
    if path_part.is_empty() {
        // "#something": a heading in the open doc, or else an item id.
        let Some(frag) = fragment else { return Task::none() };
        let is_heading = base == LinkBase::OpenDoc
            && ws.docs_state.current.as_ref().is_some_and(|d| {
                let wanted = doclinks::normalize_fragment(&frag);
                d.heading_items.iter().any(|(s, _)| *s == wanted)
            });
        if !is_heading {
            // Ids are case-sensitive (`B-02`): try the exact text first.
            if ws.data.kind_of(&frag).is_some() {
                return open_item(app, &frag);
            }
            let lower = frag.to_lowercase();
            if ws.data.kind_of(&lower).is_some() {
                return open_item(app, &lower);
            }
        }
        if base == LinkBase::OpenDoc {
            ws.docs_state.pending_fragment = Some(frag);
            return jump_to_fragment(ws);
        }
        return Task::none();
    }
    let target = doclinks::resolve_doc_path(&current, uri);
    if ws.docs.contains(&target) {
        open_doc(app, target, fragment)
    } else if !target.is_empty() {
        // `src/a.ts#L10` opens at line 10.
        let line = fragment.as_deref().and_then(doclinks::line_fragment);
        update(app, Message::OpenFile(target, line))
    } else {
        app.fail(format!("Cannot open link: {uri}"));
        Task::none()
    }
}

/// After a reload: keep the open editor in sync with what is on disk.
///
/// * unchanged on disk: nothing to do (and any old "changed" notice is cleared);
/// * changed on disk, no unsaved edits: show the new version;
/// * changed on disk while the draft has unsaved edits: keep the draft and
///   show the "changed on disk" notice (`stale`); the save guard refuses to
///   overwrite until the user reloads;
/// * gone from disk (deleted, or the file no longer parses, which happens while
///   an agent is mid-edit): close a clean editor, but keep a dirty draft and
///   flag it (`missing`) so unsaved work is never dropped silently.
fn reconcile_editor(ws: &mut Workspace) {
    let Some(ed) = &mut ws.editor else { return };
    match ws.data.find(ed.base.id()) {
        None if ed.dirty() => {
            ed.stale = true;
            ed.missing = true;
        }
        None => {
            close_editor(ws);
            for sel in [&mut ws.selected_issue, &mut ws.selected_feature, &mut ws.selected_roadmap] {
                *sel = sel.take().filter(|id| ws.data.kind_of(id).is_some());
            }
        }
        Some(fresh) => {
            ed.missing = false;
            if plan::same_content(&fresh, &ed.base) {
                ed.stale = false;
                return;
            }
            if ed.dirty() {
                // Only re-stamped (a rebase, a formatter): nothing to choose between.
                if plan::same_content_ignoring_timestamps(&fresh, &ed.base) {
                    ed.base = fresh;
                    ed.stale = false;
                } else {
                    ed.stale = true;
                }
            } else {
                ed.reset_to(fresh);
            }
        }
    }
}

fn upsert(data: &mut ProjectData, item: &Item) {
    match item {
        Item::Task(t) => match data.tasks.iter_mut().find(|x| x.id == t.id) {
            Some(slot) => *slot = t.clone(),
            None => data.tasks.push(t.clone()),
        },
        Item::Feature(f) => match data.features.iter_mut().find(|x| x.id == f.id) {
            Some(slot) => *slot = f.clone(),
            None => data.features.push(f.clone()),
        },
        Item::Roadmap(r) => match data.roadmap.iter_mut().find(|x| x.id == r.id) {
            Some(slot) => *slot = r.clone(),
            None => data.roadmap.push(r.clone()),
        },
    }
}

fn quick_add(app: &mut App, kind: QuickKind, parent: Option<String>) -> Task {
    let Some(ws) = app.ws() else { return Task::none() };
    let title = match kind {
        QuickKind::Issue => ws.issues.new_title.clone(),
        QuickKind::Feature => ws.features.new_title.clone(),
        QuickKind::Roadmap => ws.roadmap_new_title.clone(),
        QuickKind::FeatureTask | QuickKind::RoadmapFeature => ws.child_title.clone(),
    };
    let title = title.trim().to_string();
    if title.is_empty() || ws.quick_busy {
        return Task::none();
    }
    ws.quick_busy = true;
    let next_order = ws.data.roadmap.iter().map(|r| r.order).max().unwrap_or(0) + 10;
    let root = ws.project.path.clone();
    Task::perform(
        blocking_result(move || {
            let root_path = project::project_root(&root)?;
            let id = items::new_id(&root_path, &title);
            let mut item = match kind {
                QuickKind::Issue => {
                    let mut t = plan::new_task(&id, &title);
                    t.kind = "issue".into();
                    Item::Task(t)
                }
                QuickKind::FeatureTask => {
                    let mut t = plan::new_task(&id, &title);
                    t.feature_id = parent;
                    Item::Task(t)
                }
                QuickKind::Feature => Item::Feature(plan::new_feature(&id, &title)),
                QuickKind::RoadmapFeature => {
                    let mut f = plan::new_feature(&id, &title);
                    f.roadmap_id = parent;
                    Item::Feature(f)
                }
                QuickKind::Roadmap => Item::Roadmap(plan::new_roadmap_item(&id, &title, next_order)),
            };
            save_item(&root_path, &mut item, None)?;
            Ok(item)
        }),
        move |r| Message::ItemCreated(kind, r),
    )
}

/// A status picked in a list row. The open item's editor takes it into its
/// draft (and saves right away when there were no other edits); any other
/// item is saved directly, refusing to overwrite an outside change.
fn quick_status(app: &mut App, id: String, status: String) -> Task {
    let Some(ws) = app.ws() else { return Task::none() };
    if let Some(ed) = ws.editor.as_ref().filter(|e| e.base.id() == id) {
        if ed.draft.status() == status {
            return Task::none();
        }
        let had_edits = ed.dirty();
        let _ = edit(app, EdMsg::Status(status));
        return if had_edits { Task::none() } else { edit(app, EdMsg::Save) };
    }
    let Some(base) = ws.data.find(&id) else { return Task::none() };
    if base.status() == status {
        return Task::none();
    }
    let mut edited = base.clone();
    set_status(&mut edited, &status);
    let root = ws.project.path.clone();
    Task::perform(blocking_result(move || save_draft(&root, edited, base)), move |r| Message::ItemSaved(id.clone(), r))
}

fn set_status(item: &mut Item, status: &str) {
    match item {
        Item::Task(t) => t.status = crate::task::TaskStatus::new(status),
        Item::Feature(f) => f.status = status.to_string(),
        Item::Roadmap(r) => r.status = status.to_string(),
    }
}

/// `git@host:team/my-app.git` -> `my-app` (the folder `git clone` would make).
pub(crate) fn repo_folder_name(url: &str) -> String {
    let trimmed = url.trim().trim_end_matches('/');
    let last = trimmed.rsplit(['/', ':']).next().unwrap_or("");
    last.strip_suffix(".git").unwrap_or(last).to_string()
}

/// Saves `item`. With `base` (the version the editor started from), refuses to
/// overwrite a file that changed on disk since then (see `save_entity_checked`).
fn save_item(root: &std::path::Path, item: &mut Item, base: Option<&Item>) -> Result<(), String> {
    project::save_item(root, item, base)
}

/// Creates a task anchored to bytes `start..end` of `file`, where the offsets
/// refer to `shown` (the text displayed in the Code view). If the file changed
/// on disk since it was opened, those bytes may now be something else, so the
/// task is refused rather than anchored to the wrong code. Never edits `file`.
pub(crate) fn create_task_from_selection(
    project_path: &str,
    file: &str,
    shown: &str,
    start: usize,
    end: usize,
    title: String,
) -> Result<Item, String> {
    if project::read_file_at(project_path, file)? != shown {
        return Err("The file changed on disk since it was opened. Reopen it and select the code again.".to_string());
    }
    let root_path = project::project_root(project_path)?;
    let id = items::new_id(&root_path, &title);
    let now = chrono::Utc::now().to_rfc3339();
    let task = project::create_anchored_task(project_path, file, start, end, title, id, now, None, None)?;
    Ok(Item::Task(task))
}

/// Points task `task_id`'s anchor at bytes `start..end` of `file` (the text
/// `shown` in the Code view). Only the anchor changes, saved with the
/// stale-write check; refused if the file changed since it was shown.
pub(crate) fn reanchor_task(
    project_path: &str,
    task_id: &str,
    file: &str,
    shown: &str,
    start: usize,
    end: usize,
) -> Result<Item, String> {
    if project::read_file_at(project_path, file)? != shown {
        return Err("The file changed on disk since it was opened. Reopen it and select the code again.".to_string());
    }
    let root = project::project_root(project_path)?;
    let fresh: crate::task::Task = items::read_entity(&root, task_id)?;
    let mut anchor = crate::tree_sitter::CodeAnchor::from_content_range(root.join(file), shown, start..end)?;
    anchor.relativize(&root);
    let mut task = fresh.clone();
    task.anchor = Some(anchor.to_task_anchor());
    let mut item = Item::Task(task);
    save_item(&root, &mut item, Some(&Item::Task(fresh)))?;
    Ok(item)
}

/// The editor's Save: writes `draft` unless the file changed on disk since
/// `base` was loaded. Returns the saved item (with fresh timestamps).
pub(crate) fn save_draft(project_path: &str, mut draft: Item, base: Item) -> Result<Item, String> {
    let root_path = project::project_root(project_path)?;
    save_item(&root_path, &mut draft, Some(&base))?;
    Ok(draft)
}

fn edit(app: &mut App, msg: EdMsg) -> Task {
    let Some(ws) = app.ws() else { return Task::none() };
    let root = ws.project.path.clone();
    let Some(ed) = &mut ws.editor else { return Task::none() };

    match msg {
        EdMsg::Title(v) => set_title(&mut ed.draft, v),
        EdMsg::Status(v) => set_status(&mut ed.draft, &v),
        EdMsg::Priority(v) => {
            let v = if v == "none" { String::new() } else { v };
            match &mut ed.draft {
                Item::Task(t) => t.priority = v,
                Item::Feature(f) => f.priority = v,
                Item::Roadmap(_) => {}
            }
        }
        EdMsg::Kind(v) => match &mut ed.draft {
            Item::Task(t) => t.kind = v,
            Item::Roadmap(r) => r.kind = v,
            Item::Feature(_) => {}
        },
        EdMsg::Order(v) => {
            if let Item::Roadmap(r) = &mut ed.draft {
                // The text is kept as typed, so the field can be cleared and retyped;
                // the order itself only changes once the text is a number.
                let t = v.trim();
                if t.is_empty() || t == "-" {
                    ed.order_text = v;
                } else if let Ok(n) = t.parse() {
                    r.order = n;
                    ed.order_text = v;
                }
            }
        }
        EdMsg::Feature(c) => {
            if let Item::Task(t) = &mut ed.draft {
                t.feature_id = Some(c.id).filter(|s| !s.is_empty());
            }
        }
        EdMsg::Roadmap(c) => {
            if let Item::Feature(f) = &mut ed.draft {
                f.roadmap_id = Some(c.id).filter(|s| !s.is_empty());
            }
        }
        EdMsg::Parent(c) => {
            if let Item::Task(t) = &mut ed.draft {
                t.parent_id = Some(c.id).filter(|s| !s.is_empty());
            }
        }
        EdMsg::AddBlock(c) => {
            if let Item::Task(t) = &mut ed.draft {
                if !c.id.is_empty() && !t.blocks.contains(&c.id) {
                    t.blocks.push(c.id);
                }
            }
        }
        EdMsg::RemoveBlock(id) => {
            if let Item::Task(t) = &mut ed.draft {
                t.blocks.retain(|b| *b != id);
            }
        }
        EdMsg::AddDepends(c) => {
            if let Item::Feature(f) = &mut ed.draft {
                if !c.id.is_empty() && !f.depends_on.contains(&c.id) {
                    f.depends_on.push(c.id);
                }
            }
        }
        EdMsg::RemoveDepends(id) => {
            if let Item::Feature(f) = &mut ed.draft {
                f.depends_on.retain(|d| *d != id);
            }
        }
        EdMsg::Summary(v) => match &mut ed.draft {
            Item::Task(t) => t.summary = v,
            Item::Feature(f) => f.summary = v,
            Item::Roadmap(r) => r.summary = v,
        },
        EdMsg::Labels(v) => {
            let labels: Vec<String> = v.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
            ed.labels_text = v;
            match &mut ed.draft {
                Item::Task(t) => t.labels = labels,
                Item::Feature(f) => f.labels = labels,
                Item::Roadmap(r) => r.labels = labels,
            }
        }
        EdMsg::Body(text) => match &mut ed.draft {
            Item::Task(t) => t.body = text,
            Item::Feature(f) => f.body = text,
            Item::Roadmap(r) => r.body = text,
        },
        EdMsg::Preview(on) => {
            ed.preview = on;
            if !on {
                // Clicking the rendered text starts editing it.
                return Task::effect(Effect::Focus(Field::Body));
            }
        }
        EdMsg::RemoveLink(i) => with_links(&mut ed.draft, |links| {
            if i < links.len() {
                links.remove(i);
            }
        }),
        EdMsg::OpenLink(i) => {
            let link = ed.draft.links().get(i).cloned();
            if let Some(link) = link {
                return open_link(app, link);
            }
        }
        EdMsg::LinkType(s) => {
            ed.link.ty = Some(link_type_from_str(&s));
            ed.link.value.clear();
            ed.link.item_choice = None;
        }
        EdMsg::LinkValue(v) => ed.link.value = v,
        EdMsg::LinkItem(c) => ed.link.item_choice = Some(c.id),
        EdMsg::LinkNote(v) => ed.link.note = v,
        EdMsg::AddLink => {
            let ty = ed.link.ty.unwrap_or(LinkType::Doc);
            let value = match ty {
                LinkType::Item => ed.link.item_choice.clone().unwrap_or_default(),
                LinkType::File | LinkType::Doc => ed.link.value.trim().trim_start_matches("./").to_string(),
                _ => ed.link.value.trim().to_string(),
            };
            // File and doc links are repo-relative; refuse paths that leave the repo
            // (the validator would flag them as errors right after saving).
            if matches!(ty, LinkType::File | LinkType::Doc) && crate::store::escapes_repo(value.split('#').next().unwrap_or("")) {
                ed.error = Some("Link paths are relative to the repository root and cannot contain '..'.".to_string());
                return Task::none();
            }
            if !value.is_empty() {
                ed.error = None;
                let mut link = Link {
                    link_type: ty,
                    path: None,
                    start_line: None,
                    end_line: None,
                    anchor: None,
                    item_id: None,
                    url: None,
                    note: Some(ed.link.note.trim().to_string()).filter(|s| !s.is_empty()),
                    extra: Default::default(),
                };
                match ty {
                    LinkType::Item => link.item_id = Some(value),
                    LinkType::Url => link.url = Some(value),
                    _ => link.path = Some(value),
                }
                ed.add_link(link);
                ed.link.value.clear();
                ed.link.item_choice = None;
                ed.link.note.clear();
            }
        }
        EdMsg::FieldValue(k, v) => with_fields(&mut ed.draft, |f| {
            f.insert(k, v);
        }),
        EdMsg::RemoveField(k) => with_fields(&mut ed.draft, |f| {
            f.remove(&k);
        }),
        EdMsg::NewFieldKey(v) => ed.new_field_key = v,
        EdMsg::AddField => {
            let key = ed.new_field_key.trim().to_string();
            if !key.is_empty() {
                with_fields(&mut ed.draft, |f| {
                    f.entry(key).or_default();
                });
                ed.new_field_key.clear();
            }
        }
        EdMsg::Revert | EdMsg::ReloadStale => match ws.data.find(ed.base.id()) {
            Some(fresh) => ed.reset_to(fresh),
            None if ed.missing => {
                // "Discard mine" for an item that is gone from disk: close it.
                close_editor(ws);
                for sel in [&mut ws.selected_issue, &mut ws.selected_feature, &mut ws.selected_roadmap] {
                    *sel = sel.take().filter(|id| ws.data.kind_of(id).is_some());
                }
            }
            None => {
                let base = ed.base.clone();
                ed.reset_to(base);
            }
        },
        EdMsg::Save => {
            if ed.saving {
                return Task::none();
            }
            if ed.draft.title().trim().is_empty() {
                ed.error = Some("Give the item a title before saving.".to_string());
                return Task::none();
            }
            if !ed.dirty() {
                return Task::none();
            }
            ed.saving = true;
            ed.error = None;
            // Trim the title in the draft too, so the saved item and the draft match.
            let title = ed.draft.title().trim().to_string();
            set_title(&mut ed.draft, title);
            let (draft, base, id) = (ed.draft.clone(), ed.base.clone(), ed.base.id().to_string());
            return Task::perform(blocking_result(move || save_draft(&root, draft, base)), move |r| {
                Message::ItemSaved(id.clone(), r)
            });
        }
    }
    Task::none()
}

fn set_title(item: &mut Item, title: String) {
    match item {
        Item::Task(t) => t.title = title,
        Item::Feature(f) => f.title = title,
        Item::Roadmap(r) => r.title = title,
    }
}

fn with_links(item: &mut Item, f: impl FnOnce(&mut Vec<Link>)) {
    match item {
        Item::Task(t) => f(&mut t.links),
        Item::Feature(x) => f(&mut x.links),
        Item::Roadmap(r) => f(&mut r.links),
    }
}

fn with_fields(item: &mut Item, f: impl FnOnce(&mut std::collections::BTreeMap<String, String>)) {
    match item {
        Item::Task(t) => f(&mut t.fields),
        Item::Feature(x) => f(&mut x.fields),
        Item::Roadmap(r) => f(&mut r.fields),
    }
}

fn open_link(app: &mut App, link: Link) -> Task {
    let Some(ws) = app.ws() else { return Task::none() };
    match link.link_type {
        LinkType::Item => match link.item_id {
            Some(id) => open_item(app, &id),
            None => Task::none(),
        },
        LinkType::Url => match link.url {
            Some(url) => open_external(app, &url),
            None => Task::none(),
        },
        LinkType::Code => {
            if let Some(anchor) = link.anchor {
                if let Some(task) = ws.data.tasks.iter().find(|t| t.anchor.as_ref() == Some(&anchor)) {
                    let id = task.id.clone();
                    return update(app, Message::OpenAnchorOf(id));
                }
                return update(app, Message::OpenFile(anchor.file_path, None));
            }
            Task::none()
        }
        LinkType::Doc => {
            let path = link.path.unwrap_or_default();
            let fragment = path.split_once('#').map(|(_, f)| f.to_string());
            let mut candidates = doclinks::link_path_candidates(&path);
            match candidates.iter().find(|c| ws.docs.contains(c)).cloned() {
                Some(file) => open_doc(app, file, fragment),
                None => update(app, Message::OpenFile(candidates.pop().unwrap_or(path), None)),
            }
        }
        LinkType::File => match link.path {
            Some(p) => update(app, Message::OpenFile(p, link.start_line.map(|l| l as usize))),
            None => Task::none(),
        },
    }
}
