//! Workspace navigation, content, inspector and overlays.

use gpui::prelude::*;
use gpui_kit::TestSupportExt;
use gpui::{canvas, div, point, px, CursorStyle, DispatchPhase, Div, FontWeight, MouseButton, MouseMoveEvent, MouseUpEvent, Pixels, Point};

use crate::gui::icons::{self, Icon};
use crate::gui::layout;
use crate::gui::state::{Divider, View, Workspace};
use crate::gui::theme::{self, hsla, Btn, Surface, Look};
use crate::gui::ui::{self, El, Vx};
use crate::gui::Message;
use crate::plan::is_open_status;

use super::{code, docs, editor, features, issues, overview, roadmap};

/// Width of the icon rail (a collapsed sidebar, or beside an item page).
pub const RAIL: f32 = layout::RAIL;
/// Width of the item page's properties panel.
pub const PROPS: f32 = 272.0;
/// Space between the item window and the edges of the list it floats over.
pub const ITEM_INSET: f32 = 20.0;

const NAV_ROW: f32 = 36.0;
const NAV_GAP: f32 = 2.0;
/// Height of the "Repository" label between the two navigation groups.
const NAV_GROUP: f32 = 40.0;
const RAIL_BTN: f32 = 36.0;
const RAIL_GAP: f32 = 4.0;
/// Height of the separator between the rail's two groups.
const RAIL_GROUP: f32 = 17.0;

/// Start of the content area, including the divider.
pub fn side_width(ws: &Workspace) -> f32 {
    if ws.page_shown() { RAIL + 1.0 } else { ws.nav_width() }
}

pub fn content_width(ws: &Workspace) -> f32 {
    (ws.window_width - side_width(ws)).max(0.0)
}

pub fn view(ws: &Workspace, vx: &mut Vx) -> El {
    let page = ws.page_shown();
    let main = ui::surface(Surface::Main, div().size_full().flex().flex_col().overflow_hidden().child(content(ws, vx))).flex_1().min_w_0().h_full();

    let mut panels = ui::row().size_full().items_stretch();
    if page {
        panels = panels.child(rail(ws)).child(ui::rule_v()).child(main);
        let presence = ws.anim.props.value(ws.now);
        if ws.props_open || presence > 0.001 {
            if let Some(e) = &ws.editor {
                let panel = ui::surface_at(Surface::Side, presence, editor::properties_panel(ws, e, vx)).w(px(PROPS)).h_full().flex_none();
                panels = panels.child(ui::rule_v()).child(
                    div().relative().flex_none().left(px((1.0 - presence) * (PROPS + 1.0))).opacity(presence).child(panel).h_full(),
                );
            }
        }
    } else if ws.sidebar_collapsed {
        panels = panels.child(rail(ws)).child(ui::rule_v()).child(main);
    } else {
        panels = panels.child(sidebar(ws)).child(ui::divider(Divider::Sidebar)).child(main);
    }

    let mut layers = div().relative().size_full().child(panels);
    let left = side_width(ws);

    // Edits in progress on an item of another list stay in sight.
    if !page && !ws.item_shown() {
        if let Some(notice) = ui::unsaved_elsewhere(ws) {
            layers = layers.child(
                div().absolute().left(px(left)).right(px(0.0)).bottom(px(20.0)).flex().justify_center().child(div().occlude().child(notice)),
            );
        }
    }

    // On an item page the unsaved bar floats at the bottom of the document.
    if page {
        if let Some(e) = &ws.editor {
            let presence = ws.anim.unsaved.value(ws.now);
            if presence > 0.001 {
                let bar = ui::surface_at(Surface::Menu, presence, ui::unsaved_controls(e, false).pt(px(6.0)).pb(px(6.0)).pl(px(14.0)).pr(px(7.0)));
                let right = if ws.props_open { PROPS + 1.0 } else { 0.0 };
                layers = layers.child(
                    div()
                        .absolute()
                        .left(px(left))
                        .right(px(right))
                        .bottom(px(24.0))
                        .flex()
                        .justify_center()
                        .child(div().relative().top(px((1.0 - presence) * 12.0)).opacity(presence).occlude().child(bar)),
                );
            }
        }
    }

    if ws.health_open && problem_count(ws) > 0 {
        let list = div().absolute().bottom(px(6.0)).left(px(side_width(ws) + 6.0)).child(problems(ws, vx));
        layers = layers.child(popover(list, Message::ToggleHealth));
    }
    if let Some(ghost) = issues::drag_ghost(ws) {
        layers = layers.child(ghost);
    }
    layers.into_any_element()
}

/// Distance from the top right of the list. Only lives while the editor is open.
#[derive(Default)]
struct WindowPosition {
    offset: Point<Pixels>,
    pointer: Option<Point<Pixels>>,
}

const ITEM_HEIGHT: f32 = 440.0;

fn window_title(id: &str, lost: bool, draggable: bool) -> Div {
    ui::row()
        .flex_1()
        .min_w_0()
        .h(px(32.0))
        .justify_center()
        .gap(px(8.0))
        .when(draggable, |row| row.child(icons::icon(Icon::Grip, 14.0, theme::TEXT_MUTED)))
        .child(ui::id_text(id).flex_shrink_1().min_w_0().truncate().text_size(px(theme::SIZE_META)).text_color(hsla(theme::TEXT_SECONDARY)))
        .when(lost, |row| row.child(ui::badge("Anchor lost", theme::Tone::Error)))
}

fn window_handle(position: gpui::Entity<WindowPosition>, id: &str, lost: bool, held: bool) -> El {
    let handle = window_title(id, lost, true)
        .id("item-window-handle")
        .cursor(if held { CursorStyle::ClosedHand } else { CursorStyle::OpenHand })
        .on_mouse_down(MouseButton::Left, move |event, _, cx| {
            position.update(cx, |state, cx| {
                state.pointer = Some(event.position);
                cx.notify();
            });
            cx.stop_propagation();
        });
    ui::tip(handle, "Drag to move").test_support().into_any_element()
}

/// Keep tracking outside the title bar, even if the pointer crosses another
/// control or the press and release both happen before the next frame.
fn window_tracker(position: gpui::Entity<WindowPosition>) -> El {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let limit = point(
                (bounds.size.width - px(editor::WINDOW + 2.0)).max(px(0.)),
                (bounds.size.height - px(ITEM_HEIGHT)).max(px(0.)),
            );
            let moving = position.clone();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                if phase != DispatchPhase::Capture || moving.read(cx).pointer.is_none() {
                    return;
                }
                moving.update(cx, |state, cx| {
                    let last = state.pointer.replace(event.position).unwrap();
                    if event.pressed_button != Some(MouseButton::Left) {
                        state.pointer = None;
                    } else {
                        let delta = event.position - last;
                        state.offset.x = (state.offset.x.min(limit.x) - delta.x).clamp(px(0.), limit.x);
                        state.offset.y = (state.offset.y.min(limit.y) + delta.y).clamp(px(0.), limit.y);
                    }
                    cx.notify();
                });
            });
            window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                if phase == DispatchPhase::Capture && event.button == MouseButton::Left && position.read(cx).pointer.is_some() {
                    position.update(cx, |state, cx| {
                        state.pointer = None;
                        cx.notify();
                    });
                    cx.stop_propagation();
                }
            });
        },
    )
    .absolute()
    .inset_0()
    .into_any_element()
}

/// The area around the editor remains clickable.
pub fn item_window(ws: &Workspace, vx: &mut Vx) -> Option<El> {
    if !ws.window_shown() {
        return None;
    }
    let e = ws.editor.as_ref()?;
    let id = e.draft.id();
    let lost = ws.anchor_ok.get(id) == Some(&false);
    let presence = ws.anim.window.value(ws.now);
    if ws.view == View::Issues && ws.issues_board {
        let title = window_title(id, lost, false).id("item-window-title").test_support().into_any_element();
        let row = ui::row()
            .justify_center()
            .h(px(ITEM_HEIGHT))
            .max_h_full()
            .opacity(presence)
            .child(editor::window(ws, e, presence, title, vx));
        return Some(ui::col().absolute().inset(px(ITEM_INSET)).justify_center().child(row).into_any_element());
    }

    let position = vx.window.use_keyed_state("item-window-position", vx.cx, |_, _| WindowPosition::default());
    let offset = position.read(vx.cx).offset;
    let held = position.read(vx.cx).pointer.is_some();
    let handle = window_handle(position.clone(), id, lost, held);
    let rise = if crate::gui::motion::moves() && !held { (1.0 - presence) * 8.0 } else { 0.0 };
    let row = ui::row()
        .relative()
        .top(px(rise))
        .opacity(presence)
        .h(px(ITEM_HEIGHT))
        .max_h_full()
        .flex_none()
        .justify_end()
        .child(editor::window(ws, e, presence, handle, vx))
        .child(div().w(offset.x).min_w_0());
    Some(
        ui::col()
            .absolute()
            .top(px(12.0))
            .right(px(ITEM_INSET))
            .bottom(px(ITEM_INSET))
            .left(px(ITEM_INSET))
            .child(div().h(offset.y).min_h_0())
            .child(row)
            .child(window_tracker(position))
            .into_any_element(),
    )
}

/// A list page: `top` (toolbar, quick-add, filters), a rule, and `body`
/// with the open item's window floating over it.
pub fn list_page(ws: &Workspace, top: impl IntoElement, body: El, vx: &mut Vx) -> El {
    let window = item_window(ws, vx);
    ui::col()
        .size_full()
        .child(top)
        .child(ui::rule_h())
        .child(div().relative().flex_1().min_h_0().flex().flex_col().child(body).children(window))
        .into_any_element()
}

/// A floating menu (`placed`: positioned absolutely in the window); a press
/// anywhere else sends `close`.
fn popover(placed: Div, close: Message) -> El {
    div()
        .absolute()
        .inset_0()
        .occlude()
        .on_mouse_down(MouseButton::Left, move |_, _, cx| ui::send(close.clone(), cx))
        .child(placed.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()))
        .into_any_element()
}

fn content(ws: &Workspace, vx: &mut Vx) -> El {
    if ws.page_shown() {
        if let Some(e) = &ws.editor {
            return editor::page(ws, e, vx);
        }
    }
    match ws.view {
        View::Overview => overview::view(ws, vx),
        View::Issues => issues::view(ws, vx),
        View::Features => features::view(ws, vx),
        View::Roadmap => roadmap::view(ws, vx),
        View::Docs => docs::view(ws, vx),
        View::Code => code::view(ws, vx),
    }
}

pub fn view_icon(v: View) -> Icon {
    match v {
        View::Overview => Icon::Overview,
        View::Issues => Icon::Issues,
        View::Features => Icon::Features,
        View::Roadmap => Icon::Roadmap,
        View::Docs => Icon::Docs,
        View::Code => Icon::Code,
    }
}

fn nav_count(ws: &Workspace, v: View) -> Option<usize> {
    match v {
        View::Issues => Some(ws.data.tasks.iter().filter(|t| is_open_status(&t.status.0)).count()),
        View::Features => Some(ws.data.features.len()),
        View::Roadmap => Some(ws.data.roadmap.len()),
        _ => None,
    }
    .filter(|n| *n > 0)
}

/// Animate in pixels so crossing the group gap doesn't change the speed.
pub fn nav_offset(ws: &Workspace) -> f32 {
    let (step, gap) = if ws.sidebar_collapsed || ws.page_shown() {
        (RAIL_BTN + RAIL_GAP, RAIL_GROUP)
    } else {
        (NAV_ROW + NAV_GAP, NAV_GROUP)
    };
    let index = View::NAV.iter().position(|v| *v == ws.view).unwrap_or(0);
    index as f32 * step + if index >= View::PLAN.len() { gap } else { 0.0 }
}

fn logo(initial: String, size: f32, text_size: f32) -> Div {
    div()
        .size(px(size))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .logo()
        .text_size(px(text_size))
        .font_weight(FontWeight::BOLD)
        .child(initial)
}

fn initial(ws: &Workspace) -> String {
    ws.project.name.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_else(|| "N".into())
}

/// The shortcut that jumps to `v` (`Ctrl+2` for Issues).
fn view_shortcut(v: View) -> String {
    ui::shortcut(&(View::NAV.iter().position(|n| *n == v).unwrap_or(0) + 1).to_string())
}

/// A navigation row: icon, name and, for the plan views, a muted count.
fn nav_row(ws: &Workspace, v: View) -> El {
    let active = ws.view == v;
    let icon = icons::icon(view_icon(v), 16.0, if active { theme::ACCENT } else { theme::TEXT_SECONDARY }).into_any_element();
    let row = ui::button_base(gpui::ElementId::Name(format!("nav-{}", v.label()).into()), Btn::Nav(active), Some(Message::Navigate(v)))
        .w_full()
        .h(px(NAV_ROW))
        .px(px(10.0))
        .gap(px(10.0))
        .text_size(px(theme::SIZE_BASE))
        .child(icon)
        .child(div().flex_1().child(v.label()))
        .when_some(nav_count(ws, v), |r, n| r.child(ui::muted(n.to_string())));
    ui::tip(row, view_shortcut(v)).test_support().into_any_element()
}

/// What the project switcher offers: the path, recent projects, open, close.
fn project_entries(ws: &Workspace) -> Vec<ui::MenuEntry> {
    use ui::MenuEntry;
    let mut entries = vec![MenuEntry::Label(ws.project.path.clone()), MenuEntry::Separator];
    let others: Vec<_> = ws.recent.iter().filter(|r| r.info.path != ws.project.path && !r.missing).take(6).collect();
    if !others.is_empty() {
        entries.push(MenuEntry::Label("Switch to".into()));
        for r in others {
            entries.push(MenuEntry::item(r.info.name.clone(), Message::OpenRecent(r.info.path.clone())));
        }
        entries.push(MenuEntry::Separator);
    }
    entries.push(MenuEntry::item("Open another project…", Message::SwitchProject));
    entries.push(MenuEntry::item("Close project", Message::CloseProject));
    entries
}

fn sidebar(ws: &Workspace) -> El {
    // Project block: the name is the switcher.
    let project = ui::trigger_base("project-switcher", Btn::Nav(false))
        .w_full()
        .px(px(8.0))
        .py(px(6.0))
        .gap(px(10.0))
        .child(logo(initial(ws), 24.0, theme::SIZE_BASE))
        .child(div().flex_1().min_w_0().truncate().text_size(px(14.0)).font_weight(FontWeight::SEMIBOLD).child(ws.project.name.clone()))
        .child(icons::icon(Icon::ChevronDown, 14.0, theme::TEXT_MUTED));
    let project = ui::with_menu(project, gpui::Anchor::TopLeft, project_entries(ws));

    let search = ui::button_base("sidebar-search", Btn::SearchField, Some(Message::OpenPalette))
        .w_full()
        .px(px(10.0))
        .py(px(7.0))
        .gap(px(8.0))
        .child(icons::icon(Icon::Search, 14.0, theme::TEXT_MUTED))
        .child(div().flex_1().text_size(px(theme::SIZE_BASE)).child("Search"))
        .child(ui::text(ui::shortcut("K"), 11.0, theme::TEXT_MUTED))
        .test_support();

    let mut nav = ui::col().gap(px(NAV_GAP)).w_full();
    for v in View::PLAN {
        nav = nav.child(nav_row(ws, v));
    }
    nav = nav.child(div().h(px(NAV_GROUP - NAV_GAP)).pt(px(12.0)).pl(px(10.0)).child(ui::label("Repository")));
    for v in View::REPO {
        nav = nav.child(nav_row(ws, v));
    }
    // The highlight is its own layer so it can slide between rows.
    let highlight = div()
        .id("nav-highlight")
        .absolute()
        .left(px(0.0))
        .right(px(0.0))
        .top(px(ws.anim.nav.value(ws.now)))
        .h(px(NAV_ROW))
        .nav_highlight()
        .test_support();
    let nav = div().relative().w_full().child(highlight).child(nav);

    // Bottom: background state and problems, quiet until there is something to say.
    let mut foot = ui::col().gap(px(8.0)).w_full();
    if !ws.project.initialized {
        foot = foot.child(ui::btn_primary("Initialize .nexus", Some(Message::InitializeProject)).w_full().justify_center());
    }
    let problems = problem_count(ws);
    if problems > 0 {
        foot = foot.child(
            ui::button_base("problems-chip", Btn::WarnChip, Some(Message::ToggleHealth))
                .w_full()
                .px(px(10.0))
                .py(px(8.0))
                .gap(px(8.0))
                .text_size(px(theme::SIZE_META))
                .child(icons::icon(Icon::Warning, 14.0, theme::WARN_CHIP_TEXT))
                .child(div().flex_1().child(format!("{problems} problem{}", if problems == 1 { "" } else { "s" })))
                .child(if ws.health_open { "Hide" } else { "View" })
                .test_support(),
        );
    }
    let status = if ws.loading { ui::muted("Loading…") } else { div() };
    foot = foot.child(
        ui::row()
            .w_full()
            .pl(px(10.0))
            .child(status.flex_1())
            .child(ui::icon_btn(Icon::PanelLeft, &format!("Collapse sidebar ({})", ui::shortcut("B")), Some(Message::ToggleSidebar))),
    );

    ui::surface(
        Surface::Side,
        ui::col().size_full().px(px(12.0)).py(px(16.0))
            .child(project)
            .child(ui::gap_h(12.0))
            .child(search)
            .child(ui::gap_h(24.0))
            .child(div().pl(px(10.0)).child(ui::label("Workspace")))
            .child(ui::gap_h(8.0))
            .child(nav).child(ui::fill()).child(foot),
    )
    .w(px(ws.sidebar_width))
    .h_full()
    .flex_none()
    .into_any_element()
}

/// The icon rail: the same navigation, icons only. Beside an item page, and
/// in place of a collapsed sidebar.
fn rail(ws: &Workspace) -> El {
    fn rail_btn(id: String, icon: El, name: String, msg: Message, kind: Btn) -> El {
        ui::tip(
            ui::button_base(gpui::ElementId::Name(id.into()), kind, Some(msg)).size(px(RAIL_BTN)).justify_center().rounded(px(theme::RADIUS_CARD)).child(icon),
            name,
        )
        .test_support()
        .into_any_element()
    }
    let page = ws.page_shown();
    let nav_btn = |v: View| {
        let active = ws.view == v;
        let icon = icons::icon(view_icon(v), 18.0, if active { theme::ACCENT } else { theme::TEXT_SECONDARY }).into_any_element();
        let name = match nav_count(ws, v) {
            Some(n) => format!("{} ({n}) · {}", v.label(), view_shortcut(v)),
            None => format!("{} · {}", v.label(), view_shortcut(v)),
        };
        rail_btn(format!("rail-{}", v.label()), icon, name, Message::Navigate(v), Btn::Nav(active))
    };
    // On an item page the logo leads back to the list; otherwise it is the project switcher.
    let logo: El = if page {
        ui::tip(
            ui::button_base("rail-logo", Btn::Nav(false), Some(Message::ItemPage(false))).child(logo(initial(ws), 32.0, 14.0)),
            format!("{} — back to the list", ws.project.name),
        )
        .into_any_element()
    } else {
        let base = ui::tip(ui::trigger_base("rail-logo", Btn::Nav(false)).child(logo(initial(ws), 32.0, 14.0)), ws.project.name.clone());
        ui::with_menu(base, gpui::Anchor::TopLeft, project_entries(ws))
    };
    let separator = || div().w(px(RAIL_BTN)).h(px(RAIL_GROUP - RAIL_GAP)).flex().items_center().justify_center().child(div().w(px(24.0)).h(px(1.0)).fill(theme::white(0.10)));

    let mut nav = ui::col().gap(px(RAIL_GAP));
    for v in View::PLAN {
        nav = nav.child(nav_btn(v));
    }
    nav = nav.child(separator());
    for v in View::REPO {
        nav = nav.child(nav_btn(v));
    }
    let highlight = div()
        .id("nav-highlight")
        .absolute()
        .left(px(0.0))
        .top(px(ws.anim.nav.value(ws.now)))
        .size(px(RAIL_BTN))
        .nav_highlight()
        .test_support();

    let mut col = ui::col()
        .items_center()
        .gap(px(RAIL_GAP))
        .size_full()
        .py(px(12.0))
        .child(logo)
        .child(ui::gap_h(12.0))
        .child(div().relative().child(highlight).child(nav))
        .child(separator())
        .child(rail_btn(
            "rail-search".into(),
            icons::icon(Icon::Search, 18.0, theme::TEXT_SECONDARY).into_any_element(),
            format!("Search ({})", ui::shortcut("K")),
            Message::OpenPalette,
            Btn::Ghost,
        ))
        .child(ui::fill());
    let problems = problem_count(ws);
    if problems > 0 {
        col = col.child(rail_btn(
            "rail-problems".into(),
            icons::icon(Icon::Warning, 18.0, theme::WARN_CHIP_TEXT).into_any_element(),
            format!("{problems} problem{}", if problems == 1 { "" } else { "s" }),
            Message::ToggleHealth,
            Btn::WarnChip,
        ));
    }
    if !page {
        col = col.child(rail_btn(
            "rail-expand".into(),
            icons::icon(Icon::PanelLeft, 18.0, theme::TEXT_SECONDARY).into_any_element(),
            format!("Expand sidebar ({})", ui::shortcut("B")),
            Message::ToggleSidebar,
            Btn::Ghost,
        ));
    }
    ui::surface(Surface::Side, col).w(px(RAIL)).h_full().flex_none().into_any_element()
}

/// Everything wrong with the project data: files that failed to load and
/// validation findings.
pub fn problem_count(ws: &Workspace) -> usize {
    ws.data.load_errors.len() + ws.data.issues.len()
}

/// The list behind the problem chip.
fn problems(ws: &Workspace, vx: &mut Vx) -> El {
    let mut list = ui::col().flex_none().gap(px(8.0)).p(px(14.0));
    for e in &ws.data.load_errors {
        list = list.child(
            div()
                .flex()
                .flex_row()
                .gap(px(10.0))
                .child(div().pt(px(5.0)).child(ui::dot(theme::ERROR)))
                .child(ui::col().gap(px(2.0)).min_w_0().child(ui::path_text(e.file.clone())).child(ui::secondary(e.message.clone()))),
        );
    }
    for i in &ws.data.issues {
        let error = i.severity == crate::store::Severity::Error;
        list = list.child(
            div()
                .flex()
                .flex_row()
                .gap(px(10.0))
                .child(div().pt(px(5.0)).child(ui::dot(if error { theme::ERROR } else { theme::WARNING })))
                .child(
                    ui::col()
                        .gap(px(2.0))
                        .min_w_0()
                        .child(
                            ui::button_base(gpui::ElementId::Name(format!("problem-{}-{}", i.id, i.message).into()), Btn::Link, Some(Message::OpenItem(i.id.clone())))
                                .child(ui::id_text(&i.id).text_color(hsla(theme::LINK)))
                                .test_support(),
                        )
                        .child(ui::secondary(i.message.clone())),
                ),
        );
    }
    let count = problem_count(ws);
    ui::surface(
        Surface::Window,
        ui::col()
            .w(px(440.0))
            .child(
                ui::row()
                    .gap(px(8.0))
                    .pt(px(8.0))
                    .pb(px(8.0))
                    .pl(px(14.0))
                    .pr(px(8.0))
                    .child(icons::icon(Icon::Warning, 15.0, theme::WARN_CHIP_TEXT))
                    .child(ui::body_text(format!("{count} problem{} in the project data", if count == 1 { "" } else { "s" })).flex_1())
                    .child(ui::icon_btn(Icon::Close, "Close", Some(Message::ToggleHealth))),
            )
            .child(ui::rule_h())
            .child(vx.scroll("problems-scroll", ui::col().child(list)).max_h(px(280.0))),
    )
    .into_any_element()
}
