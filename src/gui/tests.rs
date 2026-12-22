//! Headless GUI tests: drive `update` with messages, and render the views in
//! GPUI's headless test window (layout, hit testing and clicks; no pixels).

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{Entity, TestAppContext, VisualTestContext};
use gpui_kit::test::TestWindowExt;

use super::*;
use crate::items;
use crate::project;

thread_local! {
    /// The list row the next frames scroll into view ([`task::Effect::Reveal`]).
    static REVEAL: RefCell<Option<String>> = const { RefCell::new(None) };
}

struct Snap {
    app: Option<App>,
    ui: super::ui::UiState,
}

impl gpui::Render for Snap {
    fn render(&mut self, window: &mut gpui::Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        self.ui.begin_frame();
        let mut vx = super::ui::Vx { window, cx, ui: &mut self.ui };
        let root = match &self.app {
            Some(app) => views::root(app, &mut vx),
            None => gpui::div().into_any_element(),
        };
        // Like the shell: once the frame's rows are known, again until it settles.
        REVEAL.with_borrow_mut(|reveal| reveal.take_if(|key| self.ui.reveal(task::Pane::List, key)));
        root
    }
}

/// Returns the interaction result and any messages dispatched by the views.
fn with_window<R>(app: &mut App, interact: impl FnOnce(&mut VisualTestContext) -> R) -> (R, Vec<Message>) {
    let sent: Rc<RefCell<Vec<Message>>> = Rc::default();
    let sink = sent.clone();
    super::ui::set_dispatch(move |m, _| sink.borrow_mut().push(m));
    let lent = std::mem::replace(app, App::boot().0);
    let mut cx = TestAppContext::single();
    cx.update(|cx| {
        gpui_kit::init(cx);
        theme::detect_fonts();
    });
    let snap: Rc<RefCell<Option<Entity<Snap>>>> = Rc::default();
    let slot = snap.clone();
    let (_root, vcx) = cx.add_window_view(move |window, cx| {
        let view = cx.new(|_| Snap { app: Some(lent), ui: Default::default() });
        *slot.borrow_mut() = Some(view.clone());
        gpui_kit::base::Root::new(view, window, cx)
    });
    vcx.run_until_parked();
    vcx.update(|window, cx| window.render_frame(cx));
    let result = interact(vcx);
    vcx.run_until_parked();
    let view = snap.borrow().clone().unwrap();
    *app = view.update(vcx, |s, _| s.app.take().unwrap());
    let messages = sent.borrow_mut().drain(..).collect();
    (result, messages)
}

fn render_once(app: &mut App) {
    with_window(app, |_| ());
}

/// Whether an element with this id was drawn.
fn shown(app: &mut App, id: impl Into<gpui::ElementId>) -> bool {
    let id = id.into();
    with_window(app, move |vcx| vcx.update(|window, _| window.try_find(id).is_some())).0
}

fn range_of(text: &str, needle: &str) -> (usize, usize) {
    let a = text.find(needle).expect("needle");
    (a, a + needle.len())
}

/// As if the user selected `range` of the open file in the code viewer.
fn select_code(app: &mut App, range: (usize, usize)) {
    let line = ws(app).code.as_ref().map(|c| views::code::line_of(&c.source, range.0)).unwrap_or(0);
    send(app, Message::CodeCursor { selection: Some(range), line });
}

fn make_app(root: &Path) -> App {
    let (mut app, _) = App::boot();
    let info = project::project_info(root).expect("project info");
    let _ = update::update(&mut app, Message::ProjectReady(Ok(info)));
    // Load synchronously instead of waiting for background tasks.
    let generation = match &app.screen {
        Screen::Workspace(ws) => ws.generation,
        _ => panic!("expected workspace"),
    };
    load_now(&mut app, root);
    let docs = crate::watcher::list_markdown_files(root, 5000);
    let _ = update::update(&mut app, Message::DocsListed(generation, docs));
    let structure = crate::structure::build_project_structure(root.to_str().unwrap());
    let _ = update::update(&mut app, Message::StructureLoaded(generation, structure));
    app
}

/// Applies a fresh load of `root` as if the newest background reload finished.
fn load_now(app: &mut App, root: &Path) {
    let (generation, seq) = (ws(app).generation, ws(app).load_seq);
    let data = project::load_project_data(root.to_str().unwrap()).unwrap();
    send(app, Message::Loaded(generation, seq, Ok(data)));
}

fn ws_mut(app: &mut App) -> &mut Workspace {
    match &mut app.screen {
        Screen::Workspace(ws) => ws,
        _ => panic!("expected workspace"),
    }
}

fn ws(app: &App) -> &Workspace {
    match &app.screen {
        Screen::Workspace(ws) => ws,
        _ => panic!("expected workspace"),
    }
}

fn fixture(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("nexus_gui_{}_{}", name, std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("docs")).unwrap();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(root.join("README.md"), "# Example app\n\nSee [the spec](docs/spec.md#auth).\n\n- one\n- two\n").unwrap();
    std::fs::write(
        root.join("docs/spec.md"),
        "# Spec\n\nIntro text.\n\n## Auth\n\nLogin flow: [ISS-01](nexus:iss-01).\n\n| Role | Check |\n|---|---|\n| admin | invite |\n\n```ts\nconst a = 1;\n```\n\n## Billing\n\nLater.\n",
    )
    .unwrap();
    std::fs::write(root.join("src/auth.ts"), "export function login(user: string) {\n  return `café ${user}`;\n}\n\nexport const x = 1;\n").unwrap();
    nexus_core_init(&root);

    let r1: crate::items::RoadmapItem = serde_json::from_str(r#"{"id":"phase-1","title":"Accounts","status":"done","order":80}"#).unwrap();
    let r2: crate::items::RoadmapItem = serde_json::from_str(r#"{"id":"phase-2","title":"Teams","status":"in_progress","order":90}"#).unwrap();
    let f1: crate::items::Feature = serde_json::from_str(r##"{"id":"invites","title":"Team invitations","status":"in_progress","priority":"p1","summary":"Invite teammates by email","roadmap_id":"phase-2","body":"# Spec\nDetails here."}"##).unwrap();
    let f2: crate::items::Feature = serde_json::from_str(r#"{"id":"signup","title":"Account registration","status":"shipped","priority":"p0","roadmap_id":"phase-1"}"#).unwrap();
    let t1: crate::task::Task = serde_json::from_str(
        r##"{"id":"iss-01","title":"Invitation link expires on first use","kind":"issue","priority":"p0","status":"todo","feature_id":"invites",
        "summary":"Check invitation expiry","body":"Open the **invitation** link twice.\n\n| Role | Check |\n|---|---|\n| admin | invite |\n\nSee [spec](docs/spec.md#auth).",
        "links":[{"type":"doc","path":"docs/spec.md#auth"},{"type":"file","path":"src/auth.ts","start_line":1,"end_line":3},{"type":"item","item_id":"invites"}],
        "fields":{"browser":"Firefox"},"labels":["auth"]}"##,
    )
    .unwrap();
    let t2: crate::task::Task = serde_json::from_str(r#"{"id":"iss-06","title":"Member listing loads slowly","kind":"issue","priority":"p2","status":"deferred"}"#).unwrap();
    let t3: crate::task::Task = serde_json::from_str(r#"{"id":"task-a","title":"Wire the login button","status":"in_progress","feature_id":"invites","blocks":["iss-06"],"links":[{"type":"item","item_id":"ghost"}]}"#).unwrap();
    let mut r1 = r1;
    let mut r2 = r2;
    items::save_entity(&root, &mut r1).unwrap();
    items::save_entity(&root, &mut r2).unwrap();
    for mut f in [f1, f2] {
        items::save_entity(&root, &mut f).unwrap();
    }
    for mut t in [t1, t2, t3] {
        items::save_entity(&root, &mut t).unwrap();
    }
    std::fs::write(root.join(".nexus/features/broken.json"), "{ nope").unwrap();
    root
}

fn nexus_core_init(root: &Path) {
    crate::nexus_folder::create(root).expect("init .nexus");
}

fn send(app: &mut App, m: Message) {
    let _ = update::update(app, m);
}

#[test]
fn start_screen_renders() {
    let (mut app, _) = App::boot();
    let recent = vec![
        project::RecentProject {
            info: project::ProjectInfo { path: "/projects/example-app".into(), name: "example-app".into(), initialized: true },
            missing: false,
        },
        project::RecentProject {
            info: project::ProjectInfo { path: "/projects/archive".into(), name: "archive".into(), initialized: false },
            missing: true,
        },
    ];
    send(&mut app, Message::RecentLoaded(recent));
    render_once(&mut app);
}

#[test]
fn overview_and_work_views_render() {
    let root = fixture("views");
    let mut app = make_app(&root);
    assert_eq!(ws(&app).data.tasks.len(), 3);
    assert_eq!(ws(&app).data.load_errors.len(), 1, "broken.json is reported");
    render_once(&mut app);

    send(&mut app, Message::Navigate(View::Issues));
    send(&mut app, Message::Select(View::Issues, Some("iss-01".into())));
    render_once(&mut app);

    send(&mut app, Message::Ed(EdMsg::Title("Invitation link expires after login".into())));
    render_once(&mut app);
    send(&mut app, Message::ItemPage(true));
    render_once(&mut app);
    send(&mut app, Message::Ed(EdMsg::Revert));
    send(&mut app, Message::ItemPage(false));
    send(&mut app, Message::CloseItem);
    assert!(ws(&app).editor.is_none() && ws(&app).selected_issue.is_none(), "closing the window closes the item");
    send(&mut app, Message::SetIssuesLayout(false));
    render_once(&mut app);
    send(&mut app, Message::SetIssuesLayout(true));

    send(&mut app, Message::OpenItem("invites".into()));
    assert_eq!(ws(&app).view, View::Features);
    render_once(&mut app);

    send(&mut app, Message::Navigate(View::Roadmap));
    send(&mut app, Message::Select(View::Roadmap, Some("phase-2".into())));
    render_once(&mut app);

    send(&mut app, Message::ToggleHealth);
    render_once(&mut app);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn problems_scrollbar_reaches_the_last_issue() {
    use gpui::{point, px, Modifiers, MouseButton};

    let root = fixture("problems-scroll");
    let mut app = make_app(&root);
    let data = &mut ws_mut(&mut app).data;
    data.load_errors.resize(20, data.load_errors[0].clone());
    let last = data.issues.last().unwrap();
    let link = gpui::ElementId::Name(format!("problem-{}-{}", last.id, last.message).into());
    send(&mut app, Message::ToggleHealth);

    let (_, messages) = with_window(&mut app, |cx| {
        let area = cx.update(|window, _| {
            assert!(!window.find(link.clone()).visible());
            window.find("problems-scroll").bounds()
        });
        let start = point(area.right() - px(5.), area.top() + px(8.));
        let end = point(start.x, area.bottom() - px(2.));
        cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_move(end, Some(MouseButton::Left), Modifiers::default());
        cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
        cx.update(|window, cx| {
            window.render_frame(cx);
            assert_eq!(window.find("problems-scroll").bounds(), area);
            assert!(window.find(link).visible());
        });
    });
    assert!(messages.is_empty(), "dragging should leave the popup open");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn editing_saves_and_detects_outside_changes() {
    let root = fixture("edit");
    let mut app = make_app(&root);
    send(&mut app, Message::Select(View::Issues, Some("iss-01".into())));

    send(&mut app, Message::Ed(EdMsg::Title("Edited title".into())));
    assert!(ws(&app).editor.as_ref().unwrap().dirty());

    // External changes must preserve the unsaved draft.
    let mut changed: crate::task::Task = items::read_entity(&root, "iss-01").unwrap();
    changed.title = "Changed by an agent".into();
    items::save_entity(&root, &mut changed).unwrap();
    load_now(&mut app, &root);
    let ed = ws(&app).editor.as_ref().unwrap();
    assert!(ed.stale);
    assert_eq!(ed.draft.title(), "Edited title");
    let (draft, base) = (ed.draft.clone(), ed.base.clone());
    render_once(&mut app);

    let res = update::save_draft(root.to_str().unwrap(), draft, base);
    assert!(res.is_err());
    let on_disk: crate::task::Task = items::read_entity(&root, "iss-01").unwrap();
    assert_eq!(on_disk.title, "Changed by an agent", "the agent's edit survives");

    send(&mut app, Message::Ed(EdMsg::ReloadStale));
    let ed = ws(&app).editor.as_ref().unwrap();
    assert!(!ed.stale && !ed.dirty());
    assert_eq!(ed.draft.title(), "Changed by an agent");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn docs_view_renders_and_links_resolve() {
    let root = fixture("docs");
    let mut app = make_app(&root);
    send(&mut app, Message::Navigate(View::Docs));
    render_once(&mut app);

    send(&mut app, Message::OpenDoc("docs/spec.md".into(), Some("auth".into())));
    let text = std::fs::read_to_string(root.join("docs/spec.md")).unwrap();
    send(&mut app, Message::DocLoaded("docs/spec.md".into(), Ok(text)));
    let doc = ws(&app).docs_state.current.as_ref().unwrap();
    assert!(doc.heading_items.iter().any(|(s, _)| s == "auth"));
    render_once(&mut app);

    send(&mut app, Message::LinkClicked("nexus:iss-01".into()));
    assert_eq!(ws(&app).view, View::Issues);
    assert_eq!(ws(&app).selected_issue.as_deref(), Some("iss-01"));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn code_view_selection_creates_anchor_range() {
    let root = fixture("code");
    let mut app = make_app(&root);
    let text = std::fs::read_to_string(root.join("src/auth.ts")).unwrap();
    send(&mut app, Message::OpenFile("src/auth.ts".into(), None));
    send(&mut app, Message::FileLoaded("src/auth.ts".into(), Ok(text.clone()), None));

    // Select the whole first function (lines 0..=2).
    select_code(&mut app, range_of(&text, "export function login(user: string) {\n  return `café ${user}`;\n}"));
    let code = ws(&app).code.as_ref().unwrap();
    let form = code.create.as_ref().expect("selection opens the create form");
    let (a, b) = form.range.unwrap();
    assert_eq!(&text[a..b], "export function login(user: string) {\n  return `café ${user}`;\n}");
    assert!(
        matches!(&form.preview, Ok(crate::tree_sitter::AnchorPreview::Node { name: Some(n), .. }) if n == "login"),
        "{:?}",
        form.preview
    );
    render_once(&mut app);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn palette_filters_and_runs() {
    let root = fixture("palette");
    let mut app = make_app(&root);
    send(&mut app, Message::OpenPalette);
    send(&mut app, Message::PaletteQuery("orph".into()));
    render_once(&mut app);
    send(&mut app, Message::PaletteQuery("wire".into()));
    send(&mut app, Message::PaletteRun);
    assert_eq!(ws(&app).selected_issue.as_deref(), Some("task-a"));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn structure_view_renders() {
    let root = fixture("structure");
    let mut app = make_app(&root);
    send(&mut app, Message::Navigate(View::Code));
    send(&mut app, Message::ToggleDir("src".into()));
    render_once(&mut app);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn large_project_renders() {
    let root = fixture("large");
    for i in 0..100 {
        let mut feature = crate::plan::new_feature(&format!("feature-{i}"), &format!("Feature {i}"));
        feature.roadmap_id = Some("phase-2".into());
        items::save_entity(&root, &mut feature).unwrap();
    }
    let doc = "docs/features.md";
    let text: String = (0..100)
        .map(|i| format!("## Feature {i}\n\nSee [issue](nexus:iss-01).\n\n"))
        .collect();
    std::fs::write(root.join(doc), &text).unwrap();

    let mut app = make_app(&root);
    assert_eq!(ws(&app).data.features.len(), 102);
    render_once(&mut app);
    send(&mut app, Message::OpenItem("feature-99".into()));
    assert_eq!(ws(&app).view, View::Features);
    render_once(&mut app);
    send(&mut app, Message::OpenItem("iss-01".into()));
    assert_eq!(ws(&app).view, View::Issues);
    render_once(&mut app);
    send(&mut app, Message::Navigate(View::Roadmap));
    render_once(&mut app);
    send(&mut app, Message::OpenDoc(doc.into(), None));
    send(&mut app, Message::DocLoaded(doc.into(), Ok(text)));
    assert_eq!(ws(&app).docs_state.current.as_ref().unwrap().heading_items.len(), 100);
    render_once(&mut app);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn save_completion_keeps_typing_done_during_the_save() {
    let root = fixture("save_race");
    let mut app = make_app(&root);
    send(&mut app, Message::Select(View::Issues, Some("iss-01".into())));
    send(&mut app, Message::Ed(EdMsg::Title("First".into())));
    let ed = ws(&app).editor.as_ref().unwrap();
    let saved = update::save_draft(root.to_str().unwrap(), ed.draft.clone(), ed.base.clone()).unwrap();

    // Edits made during a save must remain dirty.
    send(&mut app, Message::Ed(EdMsg::Title("First, then more".into())));
    send(&mut app, Message::ItemSaved("iss-01".into(), Ok(saved.clone())));
    let ed = ws(&app).editor.as_ref().unwrap();
    assert_eq!(ed.draft.title(), "First, then more", "newer typing is not reset");
    assert_eq!(ed.base, saved, "baseline is what is on disk now");
    assert!(ed.dirty() && !ed.saving && !ed.stale);

    // The next save is accepted (the base matches the disk).
    let again = update::save_draft(root.to_str().unwrap(), ed.draft.clone(), ed.base.clone()).unwrap();
    assert_eq!(again.title(), "First, then more");

    // A save error for an item that is no longer open goes to the banner, not to the open editor.
    send(&mut app, Message::Select(View::Issues, Some("task-a".into())));
    send(&mut app, Message::ConfirmDiscard); // the draft is still dirty in this test
    assert_eq!(ws(&app).editor.as_ref().unwrap().base.id(), "task-a");
    send(&mut app, Message::ItemSaved("iss-01".into(), Err("disk full".into())));
    assert_eq!(app.error.as_deref(), Some("disk full"));
    assert!(ws(&app).editor.as_ref().unwrap().error.is_none());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn an_older_reload_never_replaces_newer_data() {
    let root = fixture("reload_order");
    let mut app = make_app(&root);
    let generation = ws(&app).generation;
    let old_data = project::load_project_data(root.to_str().unwrap()).unwrap();
    let old_seq = ws(&app).load_seq;

    // Our own write, then its reload (sequence numbers go up).
    send(&mut app, Message::Select(View::Issues, Some("iss-01".into())));
    send(&mut app, Message::Ed(EdMsg::Title("Saved title".into())));
    let ed = ws(&app).editor.as_ref().unwrap();
    let saved = update::save_draft(root.to_str().unwrap(), ed.draft.clone(), ed.base.clone()).unwrap();
    send(&mut app, Message::ItemSaved("iss-01".into(), Ok(saved)));
    assert!(ws(&app).load_floor > old_seq);

    // A reload that started before the write finishes late: ignored.
    send(&mut app, Message::Loaded(generation, old_seq, Ok(old_data)));
    let ed = ws(&app).editor.as_ref().unwrap();
    assert_eq!(ed.draft.title(), "Saved title");
    assert_eq!(ws(&app).data.find("iss-01").unwrap().title(), "Saved title");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn deleting_on_disk_keeps_a_dirty_draft_and_closes_a_clean_one() {
    let root = fixture("deleted");
    let mut app = make_app(&root);
    send(&mut app, Message::Select(View::Issues, Some("iss-01".into())));
    send(&mut app, Message::Ed(EdMsg::Summary("unsaved words".into())));
    std::fs::remove_file(root.join(".nexus/tasks/iss-01.json")).unwrap();
    load_now(&mut app, &root);
    let ed = ws(&app).editor.as_ref().expect("dirty draft is kept");
    assert!(ed.stale && ed.missing);
    assert_eq!(ed.draft.summary(), "unsaved words");
    // Saving it is refused (no silent re-creation)...
    assert!(update::save_draft(root.to_str().unwrap(), ed.draft.clone(), ed.base.clone()).is_err());
    // ...and "Discard mine" closes it.
    send(&mut app, Message::Ed(EdMsg::ReloadStale));
    assert!(ws(&app).editor.is_none());
    assert!(ws(&app).selected_issue.is_none());

    send(&mut app, Message::Select(View::Issues, Some("task-a".into())));
    std::fs::remove_file(root.join(".nexus/tasks/task-a.json")).unwrap();
    load_now(&mut app, &root);
    assert!(ws(&app).editor.is_none());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn switching_items_asks_before_dropping_unsaved_edits() {
    let root = fixture("discard");
    let mut app = make_app(&root);
    send(&mut app, Message::Select(View::Issues, Some("iss-01".into())));
    send(&mut app, Message::Ed(EdMsg::Title("Unsaved".into())));

    // Re-selecting the same item keeps the draft.
    send(&mut app, Message::Select(View::Issues, Some("iss-01".into())));
    assert_eq!(ws(&app).editor.as_ref().unwrap().draft.title(), "Unsaved");

    // Another item: a dialog first; "Keep editing" keeps everything.
    send(&mut app, Message::OpenItem("invites".into()));
    assert!(matches!(ws(&app).dialog, Some(Dialog::DiscardDraft { .. })));
    render_once(&mut app);
    send(&mut app, Message::CancelDialog);
    assert_eq!(ws(&app).editor.as_ref().unwrap().draft.title(), "Unsaved");
    assert_eq!(ws(&app).view, View::Issues);

    // "Discard changes" then goes where the user asked.
    send(&mut app, Message::OpenItem("invites".into()));
    send(&mut app, Message::ConfirmDiscard);
    assert_eq!(ws(&app).view, View::Features);
    assert_eq!(ws(&app).editor.as_ref().unwrap().base.id(), "invites");

    // Closing the project with unsaved edits asks too.
    send(&mut app, Message::Ed(EdMsg::Summary("more".into())));
    send(&mut app, Message::CloseProject);
    assert!(matches!(app.screen, Screen::Workspace(_)));
    send(&mut app, Message::ConfirmDiscard);
    assert!(matches!(app.screen, Screen::Start(_)));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn navigating_back_shows_that_views_selected_item() {
    let root = fixture("navigate");
    let mut app = make_app(&root);
    send(&mut app, Message::Select(View::Issues, Some("iss-01".into())));
    send(&mut app, Message::OpenItem("invites".into()));
    send(&mut app, Message::Navigate(View::Issues));
    assert_eq!(ws(&app).editor.as_ref().unwrap().base.id(), "iss-01");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn links_open_items_by_exact_id_and_refuse_non_web_urls() {
    let root = fixture("links");
    let mut app = make_app(&root);
    // An id with capitals (ids are case-sensitive).
    let mut t: crate::task::Task = serde_json::from_str(r#"{"id":"B-02","title":"Capital id"}"#).unwrap();
    items::save_entity(&root, &mut t).unwrap();
    load_now(&mut app, &root);
    send(&mut app, Message::LinkClicked("#B-02".into()));
    assert_eq!(ws(&app).selected_issue.as_deref(), Some("B-02"));
    assert!(app.error.is_none());

    // `file://` and other schemes are never handed to the OS opener.
    for url in ["file:///etc/passwd", "javascript:alert(1)", "/usr/bin/xterm"] {
        app.error = None;
        let link: crate::items::Link = serde_json::from_value(serde_json::json!({"type": "url", "url": url})).unwrap();
        ws_mut(&mut app).editor.as_mut().unwrap().add_link(link);
        let i = ws(&app).editor.as_ref().unwrap().draft.links().len() - 1;
        send(&mut app, Message::Ed(EdMsg::OpenLink(i)));
        assert!(app.error.as_deref().is_some_and(|e| e.contains("Not opened")), "{url}: {:?}", app.error);
    }

    // Repo-escaping link paths are refused when adding.
    send(&mut app, Message::Ed(EdMsg::LinkType("file".into())));
    send(&mut app, Message::Ed(EdMsg::LinkValue("../secret.txt".into())));
    let before = ws(&app).editor.as_ref().unwrap().draft.links().len();
    send(&mut app, Message::Ed(EdMsg::AddLink));
    let ed = ws(&app).editor.as_ref().unwrap();
    assert_eq!(ed.draft.links().len(), before);
    assert!(ed.error.is_some());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn doc_heading_targets_follow_the_parsed_document() {
    let root = fixture("headings");
    let mut app = make_app(&root);
    // Setext heading first, then a repeated heading: GitHub numbers repeats.
    let md = "Intro\n=====\n\n## Setup\n\nA\n\n## Setup\n\nB\n\n## `code` and [link](x.md)\n";
    std::fs::write(root.join("docs/dups.md"), md).unwrap();
    send(&mut app, Message::OpenDoc("docs/dups.md".into(), None));
    send(&mut app, Message::DocLoaded("docs/dups.md".into(), Ok(md.to_string())));
    let doc = ws(&app).docs_state.current.as_ref().unwrap();
    let slugs: Vec<&str> = doc.heading_items.iter().map(|(s, _)| s.as_str()).collect();
    assert_eq!(slugs, ["intro", "setup", "setup-1", "code-and-link"]);
    // Each slug points at a heading item.
    for (_, i) in &doc.heading_items {
        let section = &doc.sections[*i];
        assert!(section.starts_with('#') || section.lines().nth(1).is_some_and(|l| l.starts_with('=')), "{section:?}");
    }

    // A late response for a document the user already left is ignored.
    send(&mut app, Message::OpenDoc("docs/spec.md".into(), None));
    send(&mut app, Message::DocLoaded("docs/dups.md".into(), Ok(md.to_string())));
    assert!(ws(&app).docs_state.current.is_none());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn opening_an_anchor_selects_exactly_its_bytes_and_late_files_are_ignored() {
    let root = fixture("anchor_open");
    let mut app = make_app(&root);
    let text = std::fs::read_to_string(root.join("src/auth.ts")).unwrap();
    let start = text.find("export const").unwrap();
    let end = text.len() - 1; // without the final newline
    send(&mut app, Message::OpenFile("src/auth.ts".into(), None));
    send(&mut app, Message::AnchorOpened("src/auth.ts".into(), "t".into(), Ok((text.clone(), Some((start, end))))));
    let code = ws(&app).code.as_ref().unwrap();
    assert_eq!(code.initial_selection, Some((start, end)));

    // A response for a file the user already navigated away from is dropped.
    send(&mut app, Message::OpenFile("README.md".into(), None));
    send(&mut app, Message::FileLoaded("src/auth.ts".into(), Ok(text), None));
    let code = ws(&app).code.as_ref().unwrap();
    assert!(code.opening && code.path == "README.md");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn creating_an_anchored_task_refuses_a_changed_file() {
    let root = fixture("anchor_stale");
    let mut app = make_app(&root);
    let text = std::fs::read_to_string(root.join("src/auth.ts")).unwrap();
    send(&mut app, Message::OpenFile("src/auth.ts".into(), None));
    send(&mut app, Message::FileLoaded("src/auth.ts".into(), Ok(text.clone()), None));
    let source = ws(&app).code.as_ref().unwrap().source.clone();
    assert_eq!(source, text, "the view keeps the text the selection refers to");
    // The file changes on disk after it was opened: the create task refuses.
    std::fs::write(root.join("src/auth.ts"), format!("// new header line\n{text}")).unwrap();
    let r = update::create_task_from_selection(root.to_str().unwrap(), "src/auth.ts", &source, 0, 10, "Anchor".into());
    assert!(r.is_err());
    assert_eq!(std::fs::read_dir(root.join(".nexus/tasks")).unwrap().count(), 3, "no task written");
    // Unchanged file: the anchored task is created and the source is untouched.
    std::fs::write(root.join("src/auth.ts"), &text).unwrap();
    let end = text.find('}').unwrap() + 1;
    let created = update::create_task_from_selection(root.to_str().unwrap(), "src/auth.ts", &source, 0, end, "Anchor".into()).unwrap();
    assert!(matches!(created, crate::plan::Item::Task(ref t) if t.anchor.is_some()));
    assert_eq!(std::fs::read_to_string(root.join("src/auth.ts")).unwrap(), text);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn opening_an_uninitialized_folder_from_a_project_asks_on_the_start_screen() {
    let root = fixture("switch");
    let mut app = make_app(&root);
    let plain = std::env::temp_dir().join(format!("nexus_gui_plain_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&plain);
    std::fs::create_dir_all(&plain).unwrap();
    send(&mut app, Message::ConnectPicked(Some(plain.to_string_lossy().to_string())));
    match &app.screen {
        Screen::Start(s) => assert!(s.form.pending_init.is_some()),
        _ => panic!("expected the start screen with the initialize prompt"),
    }
    assert!(!plain.join(".nexus").exists(), "nothing is written before the user confirms");
    let _ = std::fs::remove_dir_all(&plain);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn quick_add_ignores_a_second_enter_while_creating() {
    let root = fixture("quick");
    let mut app = make_app(&root);
    send(&mut app, Message::QuickTitle(QuickKind::Issue, "New one".into()));
    let _first = update::update(&mut app, Message::QuickAdd(QuickKind::Issue, None));
    assert!(ws(&app).quick_busy);
    let second = update::update(&mut app, Message::QuickAdd(QuickKind::Issue, None));
    assert_eq!(second.into_parts().0.len(), 0, "no second create task is started");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn anchor_far_down_a_long_file_is_scrolled_into_view() {
    let root = fixture("anchor_scroll");
    let mut app = make_app(&root);
    let mut text = String::new();
    for i in 0..200 {
        text.push_str(&format!("export const value{i} = {i};\n"));
    }
    let start = text.find("export const value150").unwrap();
    let end = start + "export const value150 = 150;".len();
    send(&mut app, Message::OpenFile("src/long.ts".into(), None));
    send(&mut app, Message::AnchorOpened("src/long.ts".into(), "t".into(), Ok((text.clone(), Some((start, end))))));
    let code = ws(&app).code.as_ref().unwrap();
    assert_eq!(code.initial_selection, Some((start, end)));
    render_once(&mut app);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn dragging_dividers_resizes_panes_within_limits() {
    let root = fixture("resize");
    let mut app = make_app(&root);
    send(&mut app, Message::WindowResized(1400.0));
    send(&mut app, Message::Navigate(View::Issues));

    send(&mut app, Message::DragStart(Divider::Sidebar));
    assert_eq!(ws(&app).drag, Some(Divider::Sidebar));
    // Dragging measures the center of the divider.
    send(&mut app, Message::DragMove(320.0 + layout::DIVIDER / 2.0));
    assert_eq!(ws(&app).sidebar_width, 320.0);
    send(&mut app, Message::DragMove(5.0));
    assert_eq!(ws(&app).sidebar_width, layout::SIDEBAR_MIN, "cannot shrink below the minimum");
    send(&mut app, Message::DragMove(5000.0));
    let w = ws(&app);
    assert!(w.sidebar_width + w.list_width + layout::DETAIL_MIN <= 1400.0, "the detail pane keeps its room");
    send(&mut app, Message::DragEnd);
    assert_eq!(ws(&app).drag, None);

    // The list divider is measured from the window's left edge, past the sidebar.
    send(&mut app, Message::DragMove(0.0)); // ignored: no drag in progress
    assert_ne!(ws(&app).sidebar_width, layout::SIDEBAR_MIN);
    send(&mut app, Message::DragStart(Divider::Sidebar));
    send(&mut app, Message::DragMove(300.0 + layout::DIVIDER / 2.0));
    send(&mut app, Message::DragEnd);
    let sidebar = ws(&app).sidebar_width;
    assert_eq!(sidebar, 300.0);
    send(&mut app, Message::DragStart(Divider::List));
    send(&mut app, Message::DragMove(sidebar + layout::DIVIDER + layout::DIVIDER / 2.0 + 400.0));
    assert_eq!(ws(&app).list_width, 400.0);
    send(&mut app, Message::DragEnd);
    render_once(&mut app);

    // A smaller window pulls oversized panes back in.
    send(&mut app, Message::WindowResized(960.0));
    let w = ws(&app);
    assert!(w.sidebar_width + w.list_width + layout::DETAIL_MIN <= 960.0 + 0.5);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn quick_status_goes_into_an_open_draft_or_saves_with_the_stale_check() {
    let root = fixture("quickstatus");
    let mut app = make_app(&root);

    // Open with unsaved edits: the status lands in the draft, nothing is written.
    send(&mut app, Message::Select(View::Issues, Some("iss-01".into())));
    send(&mut app, Message::Ed(EdMsg::Summary("typing".into())));
    send(&mut app, Message::QuickStatus("iss-01".into(), "in_progress".into()));
    let ed = ws(&app).editor.as_ref().unwrap();
    assert_eq!(ed.draft.status(), "in_progress");
    assert!(!ed.saving);
    let on_disk: crate::task::Task = items::read_entity(&root, "iss-01").unwrap();
    assert_eq!(on_disk.status.0, "todo");

    // Open without edits: the change is saved right away.
    send(&mut app, Message::Ed(EdMsg::Revert));
    send(&mut app, Message::QuickStatus("iss-01".into(), "done".into()));
    let ed = ws(&app).editor.as_ref().unwrap();
    assert_eq!(ed.draft.status(), "done");
    assert!(ed.saving, "a clean editor saves the new status at once");

    // An item that is not open: the save the task runs refuses an outside change.
    let base = ws(&app).data.find("task-a").unwrap();
    let mut agent: crate::task::Task = items::read_entity(&root, "task-a").unwrap();
    agent.title = "Renamed by an agent".into();
    items::save_entity(&root, &mut agent).unwrap();
    let mut edited = base.clone();
    if let crate::plan::Item::Task(t) = &mut edited {
        t.status = crate::task::TaskStatus::new("done");
    }
    assert!(update::save_draft(root.to_str().unwrap(), edited, base).is_err());
    render_once(&mut app);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn picking_a_row_status_does_not_select_the_row() {
    let root = fixture("rowpick");
    let mut app = make_app(&root);
    send(&mut app, Message::Navigate(View::Issues));
    send(&mut app, Message::SetIssuesLayout(false));
    // The status picker sits beside the row: clicking it opens the picker
    // but must not select the row.
    let (_, messages) = with_window(&mut app, |vcx| vcx.update(|window, cx| window.click("status-task-a", cx)));
    assert!(!messages.iter().any(|m| matches!(m, Message::Select(..))), "{messages:?}");
    // The rest of the row selects it.
    let (_, messages) = with_window(&mut app, |vcx| vcx.update(|window, cx| window.click("row-task-a", cx)));
    assert!(messages.iter().any(|m| matches!(m, Message::Select(View::Issues, Some(id)) if id == "task-a")), "{messages:?}");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn deleting_a_feature_unlinks_its_tasks_and_updates_an_open_draft() {
    let root = fixture("deleteflow");
    let mut app = make_app(&root);
    // task-a references invites and is open with unsaved edits.
    send(&mut app, Message::Select(View::Issues, Some("task-a".into())));
    send(&mut app, Message::Ed(EdMsg::Summary("unsaved".into())));

    let feature = ws(&app).data.find("invites").unwrap();
    send(&mut app, Message::RequestDelete(feature));
    match &ws(&app).dialog {
        Some(Dialog::DeleteItem { cleanups, .. }) => {
            let ids: Vec<&str> = cleanups.iter().map(|c| c.id.as_str()).collect();
            assert!(ids.contains(&"iss-01") && ids.contains(&"task-a"), "{ids:?}");
        }
        _ => panic!("expected the delete dialog"),
    }
    render_once(&mut app);

    let keep: std::collections::HashSet<String> = ["task-a".to_string()].into_iter().collect();
    let report = project::delete_item(root.to_str().unwrap(), "invites", &keep).unwrap();
    send(&mut app, Message::CancelDialog);
    send(&mut app, Message::Deleted("invites".into(), Ok(report)));
    let ed = ws(&app).editor.as_ref().unwrap();
    assert_eq!(ed.draft.summary(), "unsaved", "the draft is kept");
    match &ed.draft {
        crate::plan::Item::Task(t) => assert!(t.feature_id.is_none(), "its reference is removed from the draft"),
        _ => unreachable!(),
    }
    // Saving the draft then leaves the project valid (other than the fixture's broken file).
    update::save_draft(root.to_str().unwrap(), ed.draft.clone(), ed.base.clone()).unwrap();
    let data = crate::store::load_project_data(&root);
    let dangling: Vec<_> = data.issues.iter().filter(|i| i.message.contains("invites")).collect();
    assert!(dangling.is_empty(), "{dangling:?}");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn closing_the_window_asks_only_when_there_are_unsaved_edits() {
    // Start screen: closes without a prompt.
    let (mut app, _) = App::boot();
    send(&mut app, Message::CloseRequested);
    assert!(matches!(app.screen, Screen::Start(_)));

    let root = fixture("closewin");
    let mut app = make_app(&root);
    send(&mut app, Message::Select(View::Issues, Some("iss-01".into())));
    send(&mut app, Message::CloseRequested);
    assert!(ws(&app).dialog.is_none(), "a clean editor closes at once");

    send(&mut app, Message::Ed(EdMsg::Title("Unsaved".into())));
    send(&mut app, Message::Key(Shortcut::Quit));
    match &ws(&app).dialog {
        Some(Dialog::DiscardDraft { next, .. }) => assert!(matches!(**next, Message::Exit)),
        _ => panic!("expected the discard prompt"),
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn arrow_keys_move_through_the_list_but_never_away_from_unsaved_edits() {
    let root = fixture("arrows");
    let mut app = make_app(&root);
    send(&mut app, Message::Navigate(View::Issues));
    send(&mut app, Message::SetIssuesLayout(false));
    send(&mut app, Message::Key(Shortcut::Down));
    assert_eq!(ws(&app).selected_issue.as_deref(), Some("iss-01"));
    send(&mut app, Message::Key(Shortcut::Down));
    assert_eq!(ws(&app).selected_issue.as_deref(), Some("task-a"));
    send(&mut app, Message::Key(Shortcut::Down));
    assert_eq!(ws(&app).selected_issue.as_deref(), Some("task-a"), "stops at the end");
    send(&mut app, Message::Key(Shortcut::Up));
    assert_eq!(ws(&app).selected_issue.as_deref(), Some("iss-01"));

    send(&mut app, Message::Ed(EdMsg::Title("Unsaved".into())));
    send(&mut app, Message::Key(Shortcut::Down));
    assert_eq!(ws(&app).selected_issue.as_deref(), Some("iss-01"));
    assert!(ws(&app).dialog.is_none());

    // Filters: closed + label.
    send(&mut app, Message::Ed(EdMsg::Revert));
    send(&mut app, Message::IssueFilter(IssueFilter::Status("closed".into())));
    assert_eq!(views::issues::visible_tasks(ws(&app)).iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), vec!["iss-06"]);
    send(&mut app, Message::IssueFilter(IssueFilter::Status("all".into())));
    send(&mut app, Message::IssueFilter(IssueFilter::Label("auth".into())));
    assert_eq!(views::issues::visible_tasks(ws(&app)).iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), vec!["iss-01"]);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn warnings_alone_show_a_header_chip_and_the_editor_command_dialog_renders() {
    let root = fixture("chip");
    // Remove the fixture's broken file and dangling link so only a warning is left.
    std::fs::remove_file(root.join(".nexus/features/broken.json")).unwrap();
    let mut t: crate::task::Task = items::read_entity(&root, "task-a").unwrap();
    t.links.clear();
    t.blocks = vec!["task-a".into()]; // blocks itself: a warning
    items::save_entity(&root, &mut t).unwrap();
    let mut app = make_app(&root);
    assert_eq!(ws(&app).data.error_count(), 0);
    assert!(!ws(&app).data.issues.is_empty());
    assert!(shown(&mut app, "problems-chip"), "warnings show as the sidebar's problem chip");
    render_once(&mut app);

    send(&mut app, Message::PaletteCommand(views::palette::Command::EditorCommand));
    assert!(matches!(ws(&app).dialog, Some(Dialog::EditorCommand { .. })));
    send(&mut app, Message::EditorCommandInput("zed {file}:{line}".into()));
    send(&mut app, Message::SaveEditorCommand);
    assert_eq!(ws(&app).editor_command.as_deref(), Some("zed {file}:{line}"));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn git_folder_name_follows_the_url_until_edited() {
    assert_eq!(update::repo_folder_name("git@host:team/my-app.git"), "my-app");
    assert_eq!(update::repo_folder_name("https://host/a/b/"), "b");
    let (mut app, _) = App::boot();
    send(&mut app, Message::StartGitUrl("https://host/team/web.git".into()));
    let folder = |app: &App| match &app.screen {
        Screen::Start(s) => s.form.git_folder.clone(),
        _ => unreachable!(),
    };
    assert_eq!(folder(&app), "web");
    send(&mut app, Message::StartGitFolder("custom".into()));
    send(&mut app, Message::StartGitUrl("https://host/team/api.git".into()));
    assert_eq!(folder(&app), "custom");
}

#[test]
fn a_lost_anchor_opens_the_file_and_can_be_re_anchored() {
    let root = fixture("reanchor");
    let path = root.to_str().unwrap().to_string();
    let text = std::fs::read_to_string(root.join("src/auth.ts")).unwrap();
    let start = text.find("return").unwrap();
    let created = update::create_task_from_selection(&path, "src/auth.ts", &text, start, start + 6, "Login copy".into()).unwrap();
    let id = created.id().to_string();
    // The function is renamed: the anchor is lost.
    let renamed = text.replace("login", "signIn");
    std::fs::write(root.join("src/auth.ts"), &renamed).unwrap();
    let mut app = make_app(&root);

    send(&mut app, Message::OpenAnchorOf(id.clone()));
    send(&mut app, Message::AnchorOpened("src/auth.ts".into(), id.clone(), Ok((renamed.clone(), None))));
    let code = ws(&app).code.as_ref().unwrap();
    assert_eq!(code.reanchor.as_deref(), Some(id.as_str()), "the file opens in re-anchor mode");
    assert_eq!(ws(&app).anchor_ok.get(&id), Some(&false));

    // Select inside signIn: the bar offers to re-anchor; the background step updates only the anchor.
    let shown_text = ws(&app).code.as_ref().unwrap().source.clone();
    select_code(&mut app, (0, shown_text.find('\n').map(|i| i + 1).unwrap_or(shown_text.len())));
    assert!(ws(&app).code.as_ref().unwrap().create.as_ref().is_some_and(|f| f.preview.is_ok()));
    render_once(&mut app);
    let s = renamed.find("return").unwrap();
    let item = update::reanchor_task(&path, &id, "src/auth.ts", &renamed, s, s + 6).unwrap();
    send(&mut app, Message::Reanchored(Ok(item)));
    assert!(ws(&app).code.as_ref().unwrap().reanchor.is_none());
    let task: crate::task::Task = items::read_entity(&root, &id).unwrap();
    assert_eq!(task.title, "Login copy");
    let anchor = task.anchor.unwrap();
    assert_eq!(anchor.extra.get("node_name"), Some(&serde_json::json!("signIn")));
    assert!(matches!(
        project::resolve_anchor_in(&renamed, anchor).unwrap(),
        crate::tree_sitter::AnchorResolution::Resolved { .. }
    ));
    // A changed file is refused rather than anchored to the wrong bytes.
    assert!(update::reanchor_task(&path, &id, "src/auth.ts", &text, s, s + 6).is_err());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_remembered_filter_that_matches_nothing_stays_visible_and_clearable() {
    let root = fixture("stalefilter");
    let mut app = make_app(&root);
    send(&mut app, Message::Navigate(View::Issues));
    // As if restored from prefs: a label nothing uses and a deleted feature.
    send(&mut app, Message::IssueFilter(IssueFilter::Label("gone-label".into())));
    send(&mut app, Message::IssueFilter(IssueFilter::Feature("deleted-feature".into())));
    assert!(views::issues::visible_tasks(ws(&app)).is_empty());
    assert!(shown(&mut app, super::ui::auto_id("Clear filters", &Some(Message::IssueFilter(IssueFilter::Clear)))));
    render_once(&mut app);
    send(&mut app, Message::IssueFilter(IssueFilter::Query("invitation".into())));
    send(&mut app, Message::IssueFilter(IssueFilter::Clear));
    assert_eq!(ws(&app).issues.query, "invitation", "the search text is kept");
    assert_eq!(views::issues::visible_tasks(ws(&app)).len(), 1);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn re_anchoring_is_refused_while_the_task_has_unsaved_edits() {
    let root = fixture("reanchor_dirty");
    let mut app = make_app(&root);
    let text = std::fs::read_to_string(root.join("src/auth.ts")).unwrap();
    send(&mut app, Message::Select(View::Issues, Some("iss-01".into())));
    send(&mut app, Message::Ed(EdMsg::Summary("unsaved".into())));
    send(&mut app, Message::OpenFile("src/auth.ts".into(), None));
    send(&mut app, Message::AnchorOpened("src/auth.ts".into(), "iss-01".into(), Ok((text, None))));
    let shown_text = ws(&app).code.as_ref().unwrap().source.clone();
    select_code(&mut app, (0, shown_text.find('\n').map(|i| i + 1).unwrap_or(shown_text.len())));
    send(&mut app, Message::CodeCreateSubmit);
    assert!(app.error.as_deref().is_some_and(|e| e.contains("unsaved changes")));
    assert!(!ws(&app).code.as_ref().unwrap().create.as_ref().unwrap().busy);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn saving_keeps_the_body_cursor_and_a_half_typed_link() {
    let root = fixture("save_cursor");
    let mut app = make_app(&root);
    send(&mut app, Message::Select(View::Issues, Some("iss-01".into())));
    let body = format!("{}!", ws(&app).editor.as_ref().unwrap().draft.body());
    send(&mut app, Message::Ed(EdMsg::Body(body.clone())));
    send(&mut app, Message::Ed(EdMsg::LinkValue("docs/half".into())));
    let ed = ws(&app).editor.as_ref().unwrap();
    let saved = update::save_draft(root.to_str().unwrap(), ed.draft.clone(), ed.base.clone()).unwrap();
    send(&mut app, Message::ItemSaved("iss-01".into(), Ok(saved)));
    let ed = ws(&app).editor.as_ref().unwrap();
    assert!(!ed.dirty() && !ed.saving);
    assert_eq!(ed.draft.body(), body, "the text being typed stays as it is (the field keeps its cursor)");
    assert_eq!(ed.link.value, "docs/half");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn the_roadmap_order_field_can_be_cleared_and_retyped() {
    let root = fixture("order");
    let mut app = make_app(&root);
    send(&mut app, Message::Select(View::Roadmap, Some("phase-2".into())));
    let order = |app: &App| match &ws(app).editor.as_ref().unwrap().draft {
        Item::Roadmap(r) => r.order,
        _ => panic!("roadmap item"),
    };
    assert_eq!(ws(&app).editor.as_ref().unwrap().order_text, "90");
    send(&mut app, Message::Ed(EdMsg::Order("9".into())));
    send(&mut app, Message::Ed(EdMsg::Order("".into())));
    assert_eq!(ws(&app).editor.as_ref().unwrap().order_text, "", "the field really is empty");
    assert_eq!(order(&app), 9, "the order keeps its last valid value");
    send(&mut app, Message::Ed(EdMsg::Order("25".into())));
    assert_eq!(order(&app), 25);
    send(&mut app, Message::Ed(EdMsg::Order("25x".into())));
    assert_eq!(ws(&app).editor.as_ref().unwrap().order_text, "25", "a non-number keystroke is ignored");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn saving_without_a_title_says_why_and_delete_names_the_item() {
    let root = fixture("empty_title");
    let mut app = make_app(&root);
    send(&mut app, Message::Select(View::Issues, Some("iss-06".into())));
    send(&mut app, Message::Ed(EdMsg::Title("  ".into())));
    send(&mut app, Message::Key(Shortcut::Save));
    let ed = ws(&app).editor.as_ref().unwrap();
    assert!(!ed.saving);
    assert!(ed.error.as_deref().is_some_and(|e| e.contains("title")));
    send(&mut app, Message::Ed(EdMsg::Revert));

    let item = ws(&app).data.find("iss-06").unwrap();
    send(&mut app, Message::RequestDelete(item));
    let report = project::delete_item(root.to_str().unwrap(), "iss-06", &Default::default()).unwrap();
    send(&mut app, Message::Deleted("Member listing loads slowly".into(), Ok(report)));
    assert!(app.toast.as_ref().unwrap().text.contains("Member listing"), "the toast names the item, not its id");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn quick_add_boxes_have_distinct_ids_and_unsaved_edits_stay_reachable() {
    let root = fixture("child_add");
    let mut app = make_app(&root);
    send(&mut app, Message::Select(View::Features, Some("invites".into())));
    // The list's quick-add box (Ctrl+N) and the item page's "add a task" box
    // have ids of their own: focusing by id focuses every match.
    send(&mut app, Message::Key(Shortcut::New));
    assert!(shown(&mut app, "features-quick-add"));
    assert!(!shown(&mut app, "child-add"));
    send(&mut app, Message::ItemPage(true));
    assert!(shown(&mut app, "child-add"));
    assert!(!shown(&mut app, "features-quick-add"));
    render_once(&mut app);

    // Unsaved edits in a feature, then over to Issues: the pane points back.
    send(&mut app, Message::Ed(EdMsg::Summary("unsaved".into())));
    send(&mut app, Message::Navigate(View::Issues));
    assert!(shown(&mut app, super::ui::auto_id("Go back to it", &Some(Message::OpenItem("invites".into())))));
    render_once(&mut app);
    send(&mut app, Message::OpenItem("invites".into()));
    assert_eq!(ws(&app).view, View::Features);
    assert!(ws(&app).editor.as_ref().unwrap().dirty());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn the_open_file_follows_the_disk_when_the_window_regains_focus() {
    let root = fixture("refresh");
    let mut app = make_app(&root);
    let old = std::fs::read_to_string(root.join("src/auth.ts")).unwrap();
    send(&mut app, Message::OpenFile("src/auth.ts".into(), None));
    send(&mut app, Message::FileLoaded("src/auth.ts".into(), Ok(old.clone()), None));
    let new = format!("// edited elsewhere\n{old}");
    send(&mut app, Message::FileRefreshed("src/auth.ts".into(), Ok(new.clone())));
    assert_eq!(ws(&app).code.as_ref().unwrap().source, new);

    // Never while a selection is being turned into a task: its byte range belongs to the shown text.
    let shown_text = ws(&app).code.as_ref().unwrap().source.clone();
    select_code(&mut app, (0, shown_text.find('\n').map(|i| i + 1).unwrap_or(shown_text.len())));
    assert!(ws(&app).code.as_ref().unwrap().create.is_some());
    send(&mut app, Message::FileRefreshed("src/auth.ts".into(), Ok(old)));
    assert_eq!(ws(&app).code.as_ref().unwrap().source, new);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_new_project_gets_a_welcome_and_the_palette_snapshot_renders() {
    let root = std::env::temp_dir().join(format!("nexus_gui_welcome_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    nexus_core_init(&root);
    let mut app = make_app(&root);
    let new_issue = Some(Message::PaletteCommand(views::palette::Command::NewIssue));
    assert!(shown(&mut app, super::ui::auto_id("New issue", &new_issue)));
    render_once(&mut app);
    send(&mut app, Message::OpenPalette);
    render_once(&mut app);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn board_cards_open_on_click_and_change_status_when_dropped_on_a_column() {
    let root = fixture("board");
    let mut app = make_app(&root);
    send(&mut app, Message::WindowResized(1400.0));
    send(&mut app, Message::Navigate(View::Issues));
    assert!(ws(&app).issues_board, "issues open as a board");
    // The board shows every status, column by column.
    let order: Vec<&str> = views::issues::visible_tasks(ws(&app)).iter().map(|t| t.id.as_str()).collect();
    assert_eq!(order, vec!["iss-01", "task-a", "iss-06"]);

    // A press and release without travel is a click: it opens the item window.
    send(&mut app, Message::CardPress("task-a".into()));
    send(&mut app, Message::CardDrop);
    assert_eq!(ws(&app).selected_issue.as_deref(), Some("task-a"));
    assert!(ws(&app).window_shown() && !ws(&app).page_shown());

    // Columns are found from the pointer's x: the first and the last.
    let statuses = views::issues::board_statuses(ws(&app));
    let left = ws(&app).sidebar_width + layout::DIVIDER;
    assert_eq!(views::issues::column_at(ws(&app), left + 40.0).as_deref(), Some("todo"));
    assert_eq!(views::issues::column_at(ws(&app), 1400.0 - 60.0), statuses.last().cloned());
    assert_eq!(views::issues::column_at(ws(&app), 5.0), None, "the sidebar is not a column");

    // Dragging the open item's card onto another column changes its status
    // (into the draft here, because the draft has other unsaved edits).
    send(&mut app, Message::Ed(EdMsg::Summary("touched".into())));
    send(&mut app, Message::CardPress("task-a".into()));
    send(&mut app, Message::CardDragMove(Point::new(left + 300.0, 200.0)));
    assert!(!ws(&app).card_drag.as_ref().unwrap().dragging);
    send(&mut app, Message::CardDragMove(Point::new(left + 40.0, 220.0)));
    assert!(ws(&app).card_drag.as_ref().unwrap().dragging);
    render_once(&mut app);
    send(&mut app, Message::CardDrop);
    assert!(ws(&app).card_drag.is_none());
    assert_eq!(ws(&app).editor.as_ref().unwrap().draft.status(), "todo");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn escape_closes_a_clean_item_window_but_never_one_with_unsaved_edits() {
    let root = fixture("escape");
    let mut app = make_app(&root);
    send(&mut app, Message::Select(View::Issues, Some("iss-01".into())));
    send(&mut app, Message::Ed(EdMsg::Title("Unsaved".into())));
    send(&mut app, Message::Key(Shortcut::Escape));
    assert!(ws(&app).editor.is_some() && ws(&app).dialog.is_none(), "unsaved edits: Escape does nothing");
    send(&mut app, Message::Ed(EdMsg::Revert));

    // The page steps through the list and goes back to the window.
    send(&mut app, Message::ItemPage(true));
    assert!(ws(&app).page_shown());
    send(&mut app, Message::ItemStep(1));
    assert_eq!(ws(&app).selected_issue.as_deref(), Some("task-a"));
    assert!(ws(&app).page_shown(), "stepping stays on the page");
    send(&mut app, Message::ItemPage(false));
    assert!(ws(&app).window_shown());

    send(&mut app, Message::Key(Shortcut::Escape));
    assert!(ws(&app).editor.is_none() && ws(&app).selected_issue.is_none());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn narrow_windows_open_items_as_pages_and_the_sidebar_collapses_to_the_rail() {
    let root = fixture("narrow");
    let mut app = make_app(&root);
    send(&mut app, Message::WindowResized(1100.0));
    send(&mut app, Message::Select(View::Issues, Some("iss-01".into())));
    assert!(!ws(&app).window_fits() && ws(&app).page_shown(), "no room for the window beside the list: the item fills the page");
    render_once(&mut app);
    // Back to the list closes the item: there is no window to go back to.
    send(&mut app, Message::ItemPage(false));
    assert!(ws(&app).editor.is_none() && ws(&app).selected_issue.is_none());
    send(&mut app, Message::Select(View::Issues, Some("iss-01".into())));
    send(&mut app, Message::Ed(EdMsg::Title("Unsaved".into())));
    send(&mut app, Message::ItemPage(false));
    assert!(ws(&app).editor.is_some() && matches!(ws(&app).dialog, Some(Dialog::DiscardDraft { .. })));
    send(&mut app, Message::CancelDialog);
    assert_eq!(ws(&app).editor.as_ref().unwrap().draft.title(), "Unsaved");
    send(&mut app, Message::Ed(EdMsg::Revert));
    send(&mut app, Message::CloseItem);
    assert!(ws(&app).editor.is_none());

    // With the sidebar collapsed to the rail the window fits again.
    send(&mut app, Message::Key(Shortcut::ToggleSidebar));
    assert!(ws(&app).sidebar_collapsed && ws(&app).window_fits());
    // Board columns start after the rail.
    send(&mut app, Message::SetIssuesLayout(true));
    let left = layout::RAIL + 1.0;
    assert_eq!(views::issues::column_at(ws(&app), left + 40.0).as_deref(), Some("todo"));
    assert_eq!(views::issues::column_at(ws(&app), 30.0), None, "the rail is not a column");
    send(&mut app, Message::Select(View::Issues, Some("iss-01".into())));
    assert!(ws(&app).window_shown());
    assert!(shown(&mut app, "rail-expand") && !shown(&mut app, "sidebar-search"));
    // Enter (outside text fields) opens the item as a page.
    send(&mut app, Message::Key(Shortcut::Open));
    assert!(ws(&app).page_shown());
    send(&mut app, Message::ItemPage(false));
    assert!(ws(&app).window_shown(), "with room for it, back to the list returns to the window");
    // Expanding the sidebar takes the window's room: the item becomes a page.
    send(&mut app, Message::ToggleSidebar);
    assert!(!ws(&app).sidebar_collapsed && ws(&app).page_shown());
    send(&mut app, Message::CloseItem);
    assert!(shown(&mut app, "sidebar-search"));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn menus_open_from_their_buttons_without_sending_anything() {
    let root = fixture("menus");
    let mut app = make_app(&root);
    send(&mut app, Message::Select(View::Issues, Some("iss-01".into())));
    // Opening a menu sends nothing; its first entry is picked with the keyboard.
    let open_and_pick = |app: &mut App, trigger: &'static str| {
        let (opened, picked) = with_window(app, |vcx| {
            vcx.update(|window, cx| {
                window.click(trigger, cx);
                window.render_frame(cx);
            });
            vcx.run_until_parked();
            vcx.update(|window, cx| window.render_frame(cx));
            vcx.simulate_keystrokes("down enter");
        });
        assert_eq!(opened, (), "{trigger}");
        picked
    };
    let picked = open_and_pick(&mut app, "window-more");
    assert!(picked.iter().any(|m| matches!(m, Message::CopyText(id, _) if id == "iss-01")), "Copy ID leads the More menu: {picked:?}");
    let picked = open_and_pick(&mut app, "project-switcher");
    assert!(picked.iter().any(|m| matches!(m, Message::SwitchProject)), "Open another project leads the switcher: {picked:?}");
    send(&mut app, Message::ItemPage(true));
    let picked = open_and_pick(&mut app, "page-more");
    assert!(picked.iter().any(|m| matches!(m, Message::CopyText(id, _) if id == "iss-01")), "{picked:?}");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn view_shortcuts_quick_add_cancel_and_the_palette_cache() {
    let root = fixture("shortcuts");
    let mut app = make_app(&root);
    for (i, view) in View::NAV.into_iter().enumerate() {
        send(&mut app, Message::Key(Shortcut::View(i)));
        assert_eq!(ws(&app).view, view);
    }
    send(&mut app, Message::Key(Shortcut::View(1)));
    send(&mut app, Message::Key(Shortcut::New));
    assert!(ws(&app).quick_open);
    send(&mut app, Message::CloseQuickAdd);
    assert!(!ws(&app).quick_open);

    send(&mut app, Message::OpenPalette);
    let all = ws(&app).palette.as_ref().unwrap().entries.len();
    assert!(all > View::NAV.len());
    send(&mut app, Message::PaletteQuery("member".into()));
    let p = ws(&app).palette.as_ref().unwrap();
    assert!(!p.matches.is_empty() && p.matches.len() < all);
    assert!(views::palette::palette_actions(ws(&app)).iter().any(|e| e.title == "Member listing loads slowly"));

    // An item that appears on disk while the palette is open can be found at once.
    let mut t: crate::task::Task = serde_json::from_str(r#"{"id":"iss-77","title":"Member invites expire too early","kind":"issue","status":"todo"}"#).unwrap();
    items::save_entity(&root, &mut t).unwrap();
    load_now(&mut app, &root);
    assert_eq!(ws(&app).palette.as_ref().unwrap().entries.len(), all + 1);
    assert!(views::palette::palette_actions(ws(&app)).iter().any(|e| e.title == "Member invites expire too early"));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn anchor_to_code_makes_the_next_selection_anchor_that_task() {
    let root = fixture("anchor_to");
    let mut app = make_app(&root);
    send(&mut app, Message::Select(View::Issues, Some("iss-06".into())));
    send(&mut app, Message::AnchorToCode("iss-06".into()));
    assert_eq!(ws(&app).view, View::Code);
    let text = std::fs::read_to_string(root.join("src/auth.ts")).unwrap();
    send(&mut app, Message::OpenFile("src/auth.ts".into(), None));
    send(&mut app, Message::FileLoaded("src/auth.ts".into(), Ok(text), None));
    assert_eq!(ws(&app).code.as_ref().unwrap().reanchor.as_deref(), Some("iss-06"));
    render_once(&mut app);
    send(&mut app, Message::CancelReanchor);
    assert!(ws(&app).anchor_target.is_none() && ws(&app).code.as_ref().unwrap().reanchor.is_none());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn overview_and_issue_controls_fit_resized_windows() {
    use gpui::{px, size};
    let root = fixture("responsive");
    for width in [960.0, 1400.0] {
        let mut app = make_app(&root);
        send(&mut app, Message::WindowResized(width));
        if width == 960.0 {
            send(&mut app, Message::DragStart(Divider::Sidebar));
            send(&mut app, Message::DragMove(width));
            send(&mut app, Message::DragEnd);
        }
        send(&mut app, Message::Navigate(View::Overview));
        with_window(&mut app, |vcx| {
            vcx.simulate_resize(size(px(width), px(640.0)));
            vcx.update(|window, cx| {
                window.render_frame(cx);
                let next = window.find("overview-next-task-a").bounds();
                let recent = window.find("overview-recent-task-a").bounds();
                if width == 960.0 {
                    assert_eq!(next.left(), recent.left());
                    assert!(next.bottom() <= recent.top());
                } else {
                    assert!(next.right() <= recent.left());
                }
                assert!(recent.right() <= px(width));
            });
        });

        send(&mut app, Message::Navigate(View::Issues));
        send(&mut app, Message::SetIssuesLayout(false));
        send(&mut app, Message::IssueFilter(IssueFilter::Status("all".into())));
        send(&mut app, Message::ToggleIssueFilters);
        let (_, messages) = with_window(&mut app, |vcx| {
            vcx.simulate_resize(size(px(width), px(640.0)));
            vcx.update(|window, cx| {
                window.render_frame(cx);
                let new = ui::auto_id("New issue", &Some(Message::Key(Shortcut::New)));
                let reset = ui::auto_id("Reset filters", &Some(Message::IssueFilter(IssueFilter::Clear)));
                assert!(window.find(new).bounds().right() <= px(width));
                assert!(window.find(reset.clone()).bounds().right() <= px(width));
                window.click(reset, cx);
            });
        });
        assert!(messages.iter().any(|m| matches!(m, Message::IssueFilter(IssueFilter::Clear))));
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn board_card_opens_a_fixed_centered_editor() {
    use gpui::{point, px, size, Modifiers, MouseButton};

    let root = fixture("board-editor");
    let mut app = make_app(&root);
    send(&mut app, Message::WindowResized(1400.));
    send(&mut app, Message::Navigate(View::Issues));
    let (_, clicks) = with_window(&mut app, |cx| {
        cx.simulate_resize(size(px(1400.), px(800.)));
        cx.update(|window, cx| {
            window.render_frame(cx);
            window.click("card-iss-01", cx);
        });
    });
    for message in clicks {
        send(&mut app, message);
    }
    assert_eq!(ws(&app).selected_issue.as_deref(), Some("iss-01"));
    let (_, sent) = with_window(&mut app, |cx| {
        for (width, height) in [(1400., 800.), (1240., 480.)] {
            cx.simulate_resize(size(px(width), px(height)));
            let (panel, start) = cx.update(|window, cx| {
                window.render_frame(cx);
                let area = window.find("issues-board").bounds();
                let panel = window.find("item-window").bounds();
                assert_eq!(panel.center(), area.center());
                assert!(panel.top() >= area.top() && panel.bottom() <= area.bottom());
                assert!(window.try_find("item-window-handle").is_none());
                (panel, window.find("item-window-title").bounds().center())
            });
            let end = start + point(px(-120.), px(80.));
            cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
            cx.simulate_mouse_move(end, Some(MouseButton::Left), Modifiers::default());
            cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
            cx.update(|window, cx| {
                window.render_frame(cx);
                assert_eq!(window.find("item-window").bounds(), panel);
            });
        }
    });
    assert!(sent.is_empty(), "dragging the title dispatched {sent:?}");
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn list_editor_moves_by_its_handle_and_stays_inside_the_list() {
    use gpui::{point, px, size, Modifiers, MouseButton};

    let root = fixture("move-editor");
    let mut app = make_app(&root);
    send(&mut app, Message::SetIssuesLayout(false));
    send(&mut app, Message::Select(View::Issues, Some("iss-01".into())));
    let (_, sent) = with_window(&mut app, |cx| {
        cx.simulate_resize(size(px(1400.), px(800.)));
        let bounds = |cx: &mut VisualTestContext, id: &'static str| cx.update(|window, cx| {
            window.render_frame(cx);
            window.find(id).bounds()
        });
        let original = bounds(cx, "item-window");
        let start = bounds(cx, "item-window-handle").center();
        let delta = point(px(-180.), px(96.));
        cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_move(start + delta, Some(MouseButton::Left), Modifiers::default());
        assert_eq!(bounds(cx, "item-window").origin, original.origin + delta);
        let end = point(px(0.), px(799.));
        cx.simulate_mouse_move(end, Some(MouseButton::Left), Modifiers::default());
        cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
        for (width, height) in [(1400., 800.), (1240., 640.)] {
            cx.simulate_resize(size(px(width), px(height)));
            let area = bounds(cx, "issues-list");
            let panel = bounds(cx, "item-window");
            assert!(panel.left() >= area.left() && panel.right() <= area.right(), "{panel:?} in {area:?}");
            assert!(panel.top() >= area.top() && panel.bottom() <= area.bottom(), "{panel:?} in {area:?}");
            cx.simulate_mouse_move(start, None, Modifiers::default());
            assert_eq!(bounds(cx, "item-window"), panel);
        }
    });
    assert!(sent.is_empty(), "moving the editor should not interact with cards: {sent:?}");
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn navigation_highlight_lands_on_each_button() {
    let root = fixture("nav-highlight");
    let mut app = make_app(&root);
    for rail in [false, true] {
        ws_mut(&mut app).sidebar_collapsed = rail;
        for view in View::NAV {
            send(&mut app, Message::Navigate(view));
            let id = format!("{}-{}", if rail { "rail" } else { "nav" }, view.label());
            with_window(&mut app, |cx| cx.update(|window, _| {
                assert_eq!(window.find("nav-highlight").bounds(), window.find(id.clone()).bounds(), "{id}");
            }));
        }
    }
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn long_board_cards_stay_in_their_column_and_scroll_to_the_last_row() {
    use gpui::{point, px, size, ScrollDelta, ScrollEvent};

    let root = fixture("long-board");
    let mut app = make_app(&root);
    send(&mut app, Message::WindowResized(960.));
    send(&mut app, Message::Navigate(View::Issues));
    let tasks = &mut ws_mut(&mut app).data.tasks;
    let mut task = tasks.iter().find(|t| t.id == "iss-01").unwrap().clone();
    task.title = "a_very_long_unbroken_title".repeat(30);
    task.priority = "custom-priority".into();
    tasks.clear();
    for i in 0..20 {
        task.id = format!("{}-{i:02}", "long-id".repeat(10));
        tasks.push(task.clone());
    }
    let first = format!("card-{}", tasks.first().unwrap().id);
    let last = format!("card-{}", tasks.last().unwrap().id);
    let step = views::issues::column_step(ws(&app));
    with_window(&mut app, |cx| {
        cx.simulate_resize(size(px(960.), px(640.)));
        let area = cx.update(|window, cx| {
            window.render_frame(cx);
            let area = window.find("issues-board").bounds();
            let card = window.find(first.clone()).bounds();
            assert!(card.right() <= area.left() + px(20. + step));
            assert!(card.size.height <= px(110.), "{card:?}");
            assert!(window.try_find(last.clone()).is_none_or(|e| !e.visible()));
            area
        });
        cx.simulate_event(ScrollEvent {
            position: area.center(),
            delta: ScrollDelta::Pixels(point(px(0.), px(-10000.))),
            ..Default::default()
        });
        cx.update(|window, cx| {
            window.render_frame(cx);
            assert!(window.try_find(first).is_none_or(|e| !e.visible()));
            assert!(window.find(last).visible());
        });
    });
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn sidebar_click_animates_across_the_group_gap_and_finishes_after_a_slow_frame() {
    use std::time::Duration;

    let root = fixture("sidebar-motion");
    let mut app = make_app(&root);
    let (_, messages) = with_window(&mut app, |cx| cx.update(|window, cx| window.click("nav-Docs", cx)));
    motion::TEST_MODE.set(motion::Mode::Full);
    for message in messages {
        send(&mut app, message);
    }
    assert_eq!(ws(&app).view, View::Docs);
    let start = ws(&app).now;
    let target = views::workspace::nav_offset(ws(&app));
    send(&mut app, Message::Frame(start + Duration::from_millis(motion::GLIDE / 2)));
    let anim = &ws(&app).anim;
    assert!((anim.nav.value(ws(&app).now) - target / 2.).abs() < 0.1);
    assert!(anim.active(ws(&app).now));
    send(&mut app, Message::Frame(start + Duration::from_millis(motion::GLIDE + 50)));
    assert_eq!(ws(&app).anim.nav.value(ws(&app).now), target);
    assert!(!ws(&app).anim.active(ws(&app).now));
    motion::TEST_MODE.set(motion::Mode::Reduced);
    send(&mut app, Message::Navigate(View::Issues));
    assert_eq!(ws(&app).anim.nav.value(ws(&app).now), views::workspace::nav_offset(ws(&app)));
    motion::TEST_MODE.set(motion::Mode::Off);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn wheel_steps_accumulate_and_horizontal_scroll_does_not_move_the_list() {
    use gpui::{point, px, ScrollDelta, ScrollEvent};

    let root = fixture("wheel");
    let mut app = make_app(&root);
    send(&mut app, Message::Navigate(View::Issues));
    send(&mut app, Message::SetIssuesLayout(false));
    let tasks = &mut ws_mut(&mut app).data.tasks;
    let mut task = tasks.iter().find(|t| t.id == "iss-01").unwrap().clone();
    tasks.clear();
    for i in 0..60 {
        task.id = format!("row-{i:02}");
        tasks.push(task.clone());
    }
    motion::TEST_MODE.set(motion::Mode::Full);
    let settled = ws(&app).now + std::time::Duration::from_millis(motion::entrance_millis());
    send(&mut app, Message::Frame(settled));
    with_window(&mut app, |cx| {
        let position = cx.update(|window, _| window.find("issues-list").bounds().center());
        let row_top = |cx: &mut VisualTestContext| cx.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.render_frame(cx);
            window.find("row-row-00").bounds().top()
        });
        let start = row_top(cx);
        cx.simulate_event(ScrollEvent { position, delta: ScrollDelta::Lines(point(4., 0.)), ..Default::default() });
        assert_eq!(row_top(cx), start);
        for _ in 0..2 {
            cx.simulate_event(ScrollEvent { position, delta: ScrollDelta::Lines(point(0., -2.)), ..Default::default() });
        }
        // Headless GPUI has no display clock. Deliver the next frame after the glide.
        std::thread::sleep(std::time::Duration::from_millis(motion::QUICK + 10));
        let end = row_top(cx);
        assert!(end < start - px(50.), "two wheel events should advance four lines: {start:?} to {end:?}");
        cx.simulate_event(ScrollEvent { position, delta: ScrollDelta::Pixels(point(px(0.), px(20.))), ..Default::default() });
        assert_eq!(row_top(cx), end + px(20.));
        motion::TEST_MODE.set(motion::Mode::Off);
    });
    let _ = std::fs::remove_dir_all(root);
}

/// Runs a save the way the background task would, then reports it.
fn finish_save(app: &mut App, root: &Path) {
    let ed = ws(app).editor.as_ref().unwrap();
    assert!(ed.saving, "a save was started");
    let (id, saved) = (ed.base.id().to_string(), update::save_draft(root.to_str().unwrap(), ed.draft.clone(), ed.base.clone()));
    send(app, Message::ItemSaved(id, saved));
}

#[test]
fn new_item_commands_open_the_quick_add_row() {
    use views::palette::Command;
    let root = fixture("new_commands");
    let mut app = make_app(&root);
    for (command, view, field) in [
        (Command::NewIssue, View::Issues, "issues-quick-add"),
        (Command::NewFeature, View::Features, "features-quick-add"),
        (Command::NewRoadmapItem, View::Roadmap, "roadmap-quick-add"),
    ] {
        send(&mut app, Message::Navigate(View::Overview));
        let effects = update::update(&mut app, Message::PaletteCommand(command)).effects();
        assert!(effects.contains(&task::Effect::Focus(task::Field::QuickAdd)), "{command:?}");
        assert_eq!(ws(&app).view, view);
        assert!(shown(&mut app, field), "{command:?} shows its title box");
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn new_and_find_leave_an_item_page_in_a_narrow_window() {
    let root = fixture("narrow_new");
    let mut app = make_app(&root);
    send(&mut app, Message::WindowResized(1100.0));
    for (shortcut, field) in [(Shortcut::New, "issues-quick-add"), (Shortcut::Find, "issues-search")] {
        send(&mut app, Message::Select(View::Issues, Some("iss-01".into())));
        assert!(ws(&app).page_shown());
        send(&mut app, Message::Key(shortcut));
        assert!(!ws(&app).page_shown() && shown(&mut app, field), "{shortcut:?}");
    }
    // With unsaved edits the question comes first, and the shortcut after it.
    send(&mut app, Message::CloseQuickAdd);
    send(&mut app, Message::Select(View::Issues, Some("iss-01".into())));
    send(&mut app, Message::Ed(EdMsg::Title("Unsaved".into())));
    send(&mut app, Message::Key(Shortcut::New));
    assert!(matches!(ws(&app).dialog, Some(Dialog::DiscardDraft { .. })) && ws(&app).page_shown());
    send(&mut app, Message::ConfirmDiscard);
    assert!(ws(&app).quick_open && ws(&app).editor.is_none());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn the_unsaved_changes_question_can_save_and_go_on() {
    let root = fixture("save_continue");
    let mut app = make_app(&root);
    send(&mut app, Message::Select(View::Issues, Some("iss-01".into())));
    send(&mut app, Message::Ed(EdMsg::Title("Kept title".into())));
    send(&mut app, Message::OpenItem("invites".into()));
    render_once(&mut app);
    // Enter picks "Save and continue"; the move happens once the file is written.
    send(&mut app, Message::Key(Shortcut::Open));
    assert!(ws(&app).dialog.is_none());
    assert_eq!(ws(&app).view, View::Issues);
    finish_save(&mut app, &root);
    assert_eq!(ws(&app).view, View::Features);
    assert_eq!(ws(&app).editor.as_ref().unwrap().base.id(), "invites");
    let on_disk: crate::task::Task = items::read_entity(&root, "iss-01").unwrap();
    assert_eq!(on_disk.title, "Kept title");

    // A refused save goes nowhere and says why.
    send(&mut app, Message::Ed(EdMsg::Title(" ".into())));
    send(&mut app, Message::OpenItem("iss-01".into()));
    send(&mut app, Message::SaveAndContinue);
    assert_eq!(ws(&app).view, View::Features);
    assert!(ws(&app).after_save.is_none());
    assert!(ws(&app).editor.as_ref().unwrap().error.as_deref().is_some_and(|e| e.contains("title")));

    // A failed one too: a later save must not suddenly leave.
    send(&mut app, Message::Ed(EdMsg::Title("Fine".into())));
    send(&mut app, Message::OpenItem("iss-01".into()));
    send(&mut app, Message::SaveAndContinue);
    send(&mut app, Message::ItemSaved("invites".into(), Err("disk full".into())));
    assert!(ws(&app).after_save.is_none() && ws(&app).editor.as_ref().unwrap().dirty());
    send(&mut app, Message::Key(Shortcut::Save));
    finish_save(&mut app, &root);
    assert_eq!(ws(&app).view, View::Features);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn unsaved_edits_can_be_saved_from_any_view() {
    let root = fixture("save_anywhere");
    let mut app = make_app(&root);
    send(&mut app, Message::Select(View::Issues, Some("iss-01".into())));
    send(&mut app, Message::Ed(EdMsg::Title(String::new())));
    send(&mut app, Message::Navigate(View::Docs));
    send(&mut app, Message::Key(Shortcut::Save));
    assert!(app.error.as_deref().is_some_and(|e| e.contains("title")), "the editor is out of sight, so a notice says why");
    send(&mut app, Message::Key(Shortcut::Escape));
    assert!(app.error.is_none(), "Escape dismisses the notice");
    send(&mut app, Message::Ed(EdMsg::Title("Saved from Docs".into())));
    send(&mut app, Message::Key(Shortcut::Save));
    finish_save(&mut app, &root);
    assert_eq!(ws(&app).view, View::Docs);
    assert!(!ws(&app).editor.as_ref().unwrap().dirty());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn edits_undone_during_a_save_are_not_unsaved() {
    let root = fixture("undone");
    let mut app = make_app(&root);
    send(&mut app, Message::Select(View::Issues, Some("iss-01".into())));
    send(&mut app, Message::Ed(EdMsg::Title("New".into())));
    let ed = ws(&app).editor.as_ref().unwrap();
    let saved = update::save_draft(root.to_str().unwrap(), ed.draft.clone(), ed.base.clone()).unwrap();
    send(&mut app, Message::Ed(EdMsg::Title("New and more".into())));
    send(&mut app, Message::ItemSaved("iss-01".into(), Ok(saved)));
    assert!(ws(&app).editor.as_ref().unwrap().dirty());
    send(&mut app, Message::Ed(EdMsg::Title("New".into())));
    assert!(!ws(&app).editor.as_ref().unwrap().dirty(), "only the timestamps differ");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn an_item_opened_while_its_status_is_written_shows_the_new_status() {
    let root = fixture("status_race");
    let mut app = make_app(&root);
    let base = ws(&app).data.find("iss-01").unwrap();
    let mut edited = base.clone();
    if let Item::Task(t) = &mut edited {
        t.status = crate::task::TaskStatus::new("done");
    }
    let saved = update::save_draft(root.to_str().unwrap(), edited, base).unwrap();
    send(&mut app, Message::Select(View::Issues, Some("iss-01".into())));
    send(&mut app, Message::ItemSaved("iss-01".into(), Ok(saved)));
    let ed = ws(&app).editor.as_ref().unwrap();
    assert_eq!(ed.draft.status(), "done");
    assert!(!ed.dirty());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_search_without_results_can_be_cleared() {
    let root = fixture("clear_search");
    let mut app = make_app(&root);
    send(&mut app, Message::Navigate(View::Issues));
    send(&mut app, Message::IssueFilter(IssueFilter::Query("zzz-nothing".into())));
    let clear = Message::IssueFilter(IssueFilter::Query(String::new()));
    assert!(shown(&mut app, super::ui::auto_id("Clear search", &Some(clear))));
    send(&mut app, Message::IssueFilter(IssueFilter::Kind("bug".into())));
    let both = Message::IssueFilter(IssueFilter::ClearAll);
    assert!(shown(&mut app, super::ui::auto_id("Clear search and filters", &Some(both.clone()))));
    send(&mut app, both);
    assert_eq!(views::issues::visible_tasks(ws(&app)).len(), 3);

    // Priorities match whatever their case, as they already sort.
    send(&mut app, Message::IssueFilter(IssueFilter::Priority("P0".into())));
    assert_eq!(views::issues::visible_tasks(ws(&app)).len(), 1);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn arrow_keys_step_through_the_visible_files() {
    let root = fixture("file_arrows");
    std::fs::write(root.join("src/b.ts"), "export const b = 1;\n").unwrap();
    let mut app = make_app(&root);
    send(&mut app, Message::Navigate(View::Code));
    let files = |app: &App| update::visible_keys(ws(app));
    assert_eq!(files(&app), ["README.md"], "folders are closed");
    send(&mut app, Message::ToggleDir("src".into()));
    assert_eq!(files(&app), ["src/auth.ts", "src/b.ts", "README.md"]);
    send(&mut app, Message::Key(Shortcut::Down));
    send(&mut app, Message::Key(Shortcut::Down));
    assert_eq!(ws(&app).code.as_ref().unwrap().path, "src/b.ts");
    send(&mut app, Message::FilesQuery("AUTH".into()));
    assert_eq!(files(&app), ["src/auth.ts"]);
    send(&mut app, Message::FilesQuery(String::new()));

    // Not away from a task title that is being typed.
    send(&mut app, Message::FileLoaded("src/b.ts".into(), Ok("export const b = 1;\n".into()), None));
    select_code(&mut app, (0, 10));
    send(&mut app, Message::CodeCreateTitle("Check b".into()));
    send(&mut app, Message::Key(Shortcut::Up));
    assert_eq!(ws(&app).code.as_ref().unwrap().path, "src/b.ts");
    render_once(&mut app);

    // Escape in another view leaves that form alone.
    send(&mut app, Message::Navigate(View::Issues));
    send(&mut app, Message::Key(Shortcut::Escape));
    assert!(ws(&app).code.as_ref().unwrap().create.is_some());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_running_create_is_not_sent_twice_by_a_new_selection() {
    let root = fixture("code_busy");
    let mut app = make_app(&root);
    let text = std::fs::read_to_string(root.join("src/auth.ts")).unwrap();
    send(&mut app, Message::OpenFile("src/auth.ts".into(), None));
    send(&mut app, Message::FileLoaded("src/auth.ts".into(), Ok(text.clone()), None));
    select_code(&mut app, range_of(&text, "login"));
    send(&mut app, Message::CodeCreateTitle("Once".into()));
    send(&mut app, Message::CodeCreateSubmit);
    select_code(&mut app, range_of(&text, "return"));
    let again = update::update(&mut app, Message::CodeCreateSubmit);
    assert_eq!(again.into_parts().0.len(), 0);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn links_with_escapes_and_line_numbers_open_the_right_place() {
    let root = fixture("link_targets");
    std::fs::write(root.join("docs/my notes.md"), "# Hi\n").unwrap();
    let mut app = make_app(&root);
    send(&mut app, Message::Select(View::Issues, Some("task-a".into())));
    let link: crate::items::Link = serde_json::from_value(serde_json::json!({"type": "doc", "path": "docs/my%20notes.md#hi"})).unwrap();
    ws_mut(&mut app).editor.as_mut().unwrap().add_link(link);
    let last = ws(&app).editor.as_ref().unwrap().draft.links().len() - 1;
    send(&mut app, Message::Ed(EdMsg::OpenLink(last)));
    assert_eq!(ws(&app).docs_state.requested.as_deref(), Some("docs/my notes.md"));

    // `file.ts#L3`: the load it starts carries the line.
    let (futures, _) = update::update(&mut app, Message::ItemLinkClicked("src/auth.ts#L3".into())).into_parts();
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let loaded = futures.into_iter().map(|f| rt.block_on(f)).next().unwrap();
    assert!(matches!(&loaded, Message::FileLoaded(path, Ok(_), Some(3)) if path == "src/auth.ts"), "{loaded:?}");
    send(&mut app, loaded);
    assert_eq!(ws(&app).code.as_ref().unwrap().cursor_line, 2);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn switching_projects_keeps_unsaved_edits_until_a_folder_is_picked() {
    let root = fixture("switch_ask");
    let other = fixture("switch_ask_other");
    let mut app = make_app(&root);
    send(&mut app, Message::RecentLoaded(vec![project::RecentProject { info: project::project_info(&other).unwrap(), missing: false }]));
    send(&mut app, Message::Select(View::Issues, Some("iss-01".into())));
    send(&mut app, Message::Ed(EdMsg::Title("Unsaved".into())));
    send(&mut app, Message::SwitchProject);
    send(&mut app, Message::ConnectPicked(None));
    assert!(ws(&app).dialog.is_none() && ws(&app).editor.as_ref().unwrap().dirty(), "cancelling the picker costs nothing");
    send(&mut app, Message::ConnectPicked(Some(other.to_string_lossy().to_string())));
    assert!(matches!(ws(&app).dialog, Some(Dialog::DiscardDraft { .. })));
    send(&mut app, Message::ConfirmDiscard);
    assert_eq!(Path::new(&ws(&app).project.path), other.canonicalize().unwrap());

    // Closing shows the recent projects at once.
    send(&mut app, Message::RecentLoaded(vec![project::RecentProject { info: project::project_info(&root).unwrap(), missing: false }]));
    send(&mut app, Message::CloseProject);
    assert!(matches!(&app.screen, Screen::Start(s) if s.recent.len() == 1));
    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&other);
}

#[test]
fn the_item_after_a_deleted_page_opens_in_its_window() {
    let root = fixture("deleted_page");
    let mut app = make_app(&root);
    send(&mut app, Message::Select(View::Issues, Some("iss-06".into())));
    send(&mut app, Message::ItemPage(true));
    let report = project::delete_item(root.to_str().unwrap(), "iss-06", &Default::default()).unwrap();
    send(&mut app, Message::Deleted("Member listing".into(), Ok(report)));
    send(&mut app, Message::Select(View::Issues, Some("iss-01".into())));
    assert!(ws(&app).window_shown());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn an_item_created_while_editing_another_does_not_take_over() {
    let root = fixture("create_while_editing");
    let mut app = make_app(&root);
    send(&mut app, Message::Select(View::Issues, Some("iss-01".into())));
    send(&mut app, Message::Ed(EdMsg::Title("Unsaved".into())));
    let new = Item::Task(crate::plan::new_task("new-1", "Fresh"));
    send(&mut app, Message::ItemCreated(QuickKind::Issue, Ok(new)));
    assert_eq!(ws(&app).selected_issue.as_deref(), Some("iss-01"), "the highlight stays on the item being edited");
    assert!(app.toast.as_ref().unwrap().text.contains("Fresh"));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_title_with_a_line_break_keeps_the_cursor_where_it_is_put() {
    let root = fixture("line_break");
    let mut t: crate::task::Task = items::read_entity(&root, "iss-01").unwrap();
    t.title = "First line\nsecond line".into();
    items::save_entity(&root, &mut t).unwrap();
    let mut app = make_app(&root);
    send(&mut app, Message::Select(View::Issues, Some("iss-01".into())));
    with_window(&mut app, |vcx| {
        let texts: Vec<usize> = (0..2)
            .map(|_| {
                vcx.update(|window, cx| {
                    window.render_frame(cx);
                    ui::VALUE_SYNCS.get()
                })
            })
            .collect();
        assert_eq!(texts[0], texts[1], "drawing again does not set the text again");
    });
    assert!(!ws(&app).editor.as_ref().unwrap().dirty());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn the_palette_lists_a_document_once() {
    let root = fixture("palette_docs");
    let mut app = make_app(&root);
    send(&mut app, Message::OpenPalette);
    send(&mut app, Message::PaletteQuery("SPEC.md".into()));
    let hits: Vec<_> = views::palette::palette_actions(ws(&app)).into_iter().filter(|e| e.title == "spec.md").map(|e| e.group.clone()).collect();
    assert_eq!(hits, ["Doc"]);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn the_start_screen_shows_that_it_is_initializing() {
    let (mut app, _) = App::boot();
    let info = project::ProjectInfo { path: "/projects/x".into(), name: "x".into(), initialized: false };
    if let Screen::Start(s) = &mut app.screen {
        s.form.pending_init = Some(info);
    }
    send(&mut app, Message::ConfirmInitialize);
    render_once(&mut app);
    assert!(matches!(&app.screen, Screen::Start(s) if s.form.busy.is_some()));
    send(&mut app, Message::ProjectReady(Err("no permission".into())));
    send(&mut app, Message::Key(Shortcut::Escape));
    assert!(app.error.is_none());
}

#[test]
fn long_lists_build_only_the_rows_around_the_visible_ones() {
    use gpui::{point, px, size, ScrollDelta, ScrollEvent};

    let root = fixture("lazy");
    let mut app = make_app(&root);
    send(&mut app, Message::WindowResized(1400.));
    send(&mut app, Message::Navigate(View::Issues));
    let tasks = &mut ws_mut(&mut app).data.tasks;
    let task = tasks.iter().find(|t| t.id == "iss-01").unwrap().clone();
    tasks.clear();
    for i in 0..400 {
        let mut t = task.clone();
        t.id = format!("bulk-{i:03}");
        t.title = format!("{i:03} {}", "words ".repeat(i % 40)); // cards of different heights
        tasks.push(t);
    }
    for (board, area, row) in [(false, "issues-list", "row"), (true, "issues-board", "card")] {
        send(&mut app, Message::SetIssuesLayout(board));
        with_window(&mut app, |cx| {
            cx.simulate_resize(size(px(1400.), px(800.)));
            let id = |i: usize| format!("{row}-bulk-{i:03}");
            let built = |cx: &mut VisualTestContext| cx.update(|window, cx| {
                window.render_frame(cx);
                window.render_frame(cx);
                (0..400).filter(|i| window.try_find(id(*i)).is_some()).collect::<Vec<_>>()
            });
            let first = built(cx);
            assert!(first.contains(&0) && first.len() < 120, "{area}: {} rows built", first.len());
            let center = cx.update(|window, _| window.find(area).bounds().center());
            // Down in steps: wherever it stops, the visible part has no holes.
            for step in [-3000., -9000., -100000.] {
                cx.simulate_event(ScrollEvent { position: center, delta: ScrollDelta::Pixels(point(px(0.), px(step))), ..Default::default() });
                let now = built(cx);
                assert!(now.len() < 120, "{area}: {} rows built", now.len());
                cx.update(|window, _| {
                    let view = window.find(area).bounds();
                    let mut rows: Vec<_> = now.iter().map(|i| window.find(id(*i)).bounds()).collect();
                    rows.sort_by(|a, b| a.top().partial_cmp(&b.top()).unwrap());
                    assert!(rows[0].top() <= view.top() && rows.last().unwrap().bottom() >= view.bottom() - px(40.), "{area} at {step}");
                    assert!(rows.windows(2).all(|w| w[1].top() - w[0].bottom() < px(12.)), "{area} at {step}");
                });
            }
            assert!(cx.update(|window, _| window.find(id(399)).visible()), "{area} reaches the last row");
        });
        // The arrow keys bring the selected row into view, wherever it is.
        let keys = update::visible_keys(ws(&app));
        for i in [250, 30] {
            ws_mut(&mut app).selected_issue = Some(keys[i - 1].clone());
            let effects = update::update(&mut app, Message::Key(Shortcut::Down)).effects();
            assert_eq!(ws(&app).selected_issue.as_deref(), Some(keys[i].as_str()));
            assert!(effects.contains(&task::Effect::Reveal(task::Pane::List, keys[i].clone())));
            send(&mut app, Message::CloseItem);
            let id = format!("{row}-{}", keys[i]);
            with_window(&mut app, |cx| {
                cx.simulate_resize(size(px(1400.), px(800.)));
                REVEAL.set(Some(keys[i].clone()));
                cx.update(|window, cx| {
                    for _ in 0..5 {
                        window.render_frame(cx);
                    }
                    assert!(window.find(id.clone()).visible(), "{area}: {id} is revealed");
                });
                assert!(REVEAL.take().is_none(), "{area}: settled");
            });
        }
    }
    let _ = std::fs::remove_dir_all(&root);
}
