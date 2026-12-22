//! The shared editor for tasks, features and roadmap items.

use gpui::prelude::*;
use gpui_kit::TestSupportExt;
use gpui::{div, px, Div, FontWeight};

use crate::gui::icons::{self, Icon};
use crate::gui::state::{EditorState, Workspace};
use crate::gui::task::Field;
use crate::gui::theme::{self, hsla, Btn, Surface, Look};
use crate::gui::ui::{self, El, Vx};
use crate::gui::{Choice, EdMsg, Message, QuickKind};
use crate::items::{Link, LinkType};
use crate::plan::{self, Item};

fn ed(m: EdMsg) -> Message {
    Message::Ed(m)
}

fn choice_for(id: &Option<String>, none_label: &str, lookup: impl Fn(&str) -> Option<String>) -> Choice {
    match id {
        None => Choice::none(none_label),
        Some(id) => Choice { id: id.clone(), label: lookup(id).unwrap_or_else(|| format!("{id} (missing)")) },
    }
}

/// A picker over choices; the message gets the whole choice picked.
fn choice_pick(id: impl Into<gpui::SharedString>, options: Vec<Choice>, selected: Option<&Choice>, placeholder: &str, bare: bool, on_pick: impl Fn(Choice) -> Message + 'static) -> El {
    let pairs: Vec<(String, String)> = options.iter().map(|c| (c.id.clone(), c.label.clone())).collect();
    let selected_id = selected.map(|c| c.id.clone()).unwrap_or_else(|| "\u{0}none".to_string());
    let lookup = move |v: String| {
        let choice = options.iter().find(|c| c.id == v).cloned().unwrap_or(Choice { id: v.clone(), label: v });
        on_pick(choice)
    };
    if bare {
        ui::pick_bare(id, pairs, &selected_id, placeholder, lookup)
    } else {
        ui::pick(id, pairs, &selected_id, placeholder, lookup)
    }
}

pub fn link_label(ws: &Workspace, link: &Link) -> String {
    match link.link_type {
        LinkType::Item => {
            let id = link.item_id.clone().unwrap_or_default();
            ws.data.find(&id).map(|i| i.title().to_string()).unwrap_or_else(|| format!("{id} (missing)"))
        }
        LinkType::Code => {
            let a = link.anchor.as_ref();
            format!(
                "{}{}",
                a.map(|a| a.file_path.clone()).unwrap_or_else(|| "?".into()),
                a.and_then(|a| a.extra.get("node_name")).and_then(|v| v.as_str()).map(|n| format!(" · {n}")).unwrap_or_default()
            )
        }
        LinkType::Url => link.url.clone().unwrap_or_default(),
        _ => {
            let lines = link
                .start_line
                .map(|s| format!(":{s}{}", link.end_line.map(|e| format!("-{e}")).unwrap_or_default()))
                .unwrap_or_default();
            format!("{}{}", link.path.clone().unwrap_or_default(), lines)
        }
    }
}

/// Width of the floating item window and of its properties column.
pub(super) const WINDOW: f32 = 720.0;
const WINDOW_PROPS: f32 = 214.0;
/// The document column of an item page.
const DOCUMENT: f32 = 700.0;

/// Shown when the item changed (or vanished) on disk under unsaved edits.
fn stale_notice(e: &EditorState) -> Option<Div> {
    if !e.stale {
        return None;
    }
    let (notice, action) = if e.missing {
        (
            "This item was deleted on disk (or its file no longer loads) while you were editing. Your unsaved changes are still here.",
            "Discard mine, close",
        )
    } else {
        ("This item changed on disk while you were editing.", "Discard mine, reload")
    };
    Some(ui::row().gap(px(10.0)).px(px(12.0)).py(px(8.0)).notice(theme::Tone::Warning).child(ui::body_text(notice).flex_1()).child(ui::btn(action, Some(ed(EdMsg::ReloadStale)))))
}

fn title_input(e: &EditorState, size: f32, vx: &mut Vx) -> El {
    div().px(px(6.0)).child(ui::bare_input(vx, "item-title", "Title", e.draft.title(), size, |v| ed(EdMsg::Title(v)))).into_any_element()
}

/// The description: rendered Markdown; clicking the text switches to editing.
fn description(e: &EditorState, editor_height: f32, vx: &mut Vx) -> El {
    if e.preview {
        let body: El = if e.draft.body().trim().is_empty() {
            ui::text("Add a description…", theme::SIZE_BASE, theme::TEXT_MUTED).into_any_element()
        } else {
            super::docs::markdown_view(format!("item-body-{}", e.base.id()), e.draft.body(), true).into_any_element()
        };
        // A faint surface on hover says the text is editable.
        let hover = theme::button(Btn::Ghost, theme::BtnState::Hovered);
        ui::tip(
            div()
                .id("item-body-preview")
                .w_full()
                .px(px(6.0))
                .py(px(4.0))
                .rounded(px(theme::RADIUS_CHIP))
                .cursor(gpui::CursorStyle::IBeam)
                .hover(move |s| ui::apply_refinement(s, hover))
                .on_click(|_, _, cx| ui::send(ed(EdMsg::Preview(false)), cx))
                .child(body),
            "Click to edit · Markdown",
        )
        .into_any_element()
    } else {
        let area = ui::area(vx, "item-body", "Describe it in Markdown…", e.draft.body(), |v| ed(EdMsg::Body(v)), Some(Field::Body));
        ui::col()
            .gap(px(8.0))
            .child(div().min_h(px(editor_height)).font_family(theme::mono()).text_size(px(theme::SIZE_META)).child(area))
            .child(ui::row().px(px(6.0)).child(ui::muted("Markdown supported")).child(ui::fill()).child(ui::btn("Done", Some(ed(EdMsg::Preview(true))))))
            .into_any_element()
    }
}

fn statuses(ws: &Workspace, item: &Item) -> Vec<String> {
    let data = &ws.data;
    let (defaults, in_use): (&[&str], Vec<String>) = match item.kind() {
        plan::ItemKind::Task => (plan::TASK_STATUSES, data.tasks.iter().map(|t| t.status.0.clone()).collect()),
        plan::ItemKind::Feature => (plan::FEATURE_STATUSES, data.features.iter().map(|f| f.status.clone()).collect()),
        plan::ItemKind::Roadmap => (plan::ROADMAP_STATUSES, data.roadmap.iter().map(|r| r.status.clone()).collect()),
    };
    plan::status_options(defaults, in_use.iter().map(|s| s.as_str()), item.status())
}

/// A value shown with a capital first letter (`issue` -> `Issue`); the value itself is unchanged.
fn titled(values: Vec<String>) -> Vec<(String, String)> {
    values.into_iter().map(|v| (v.clone(), ui::status_text(&v))).collect()
}

/// Status, priority, kind (and order): the properties every item has.
fn core_properties(ws: &Workspace, e: &EditorState, vx: &mut Vx) -> Vec<El> {
    let item = &e.draft;
    let mut rows = vec![ui::prop("Status", ui::status_control("ed-status", statuses(ws, item), item.status(), |s| ed(EdMsg::Status(s)))).into_any_element()];
    if item.kind() != plan::ItemKind::Roadmap {
        let mut prios: Vec<String> = plan::PRIORITIES.iter().map(|p| p.to_string()).chain(std::iter::once("none".to_string())).collect();
        let cur = if item.priority().is_empty() { "none".to_string() } else { item.priority().to_string() };
        if !prios.contains(&cur) {
            prios.push(cur.clone());
        }
        rows.push(ui::prop("Priority", ui::priority_control("ed-priority", prios, &cur, |s| ed(EdMsg::Priority(s)))).into_any_element());
    }
    match item {
        Item::Task(t) => {
            let mut kinds: Vec<String> = plan::TASK_KINDS.iter().map(|s| s.to_string()).collect();
            if !kinds.contains(&t.kind) {
                kinds.push(t.kind.clone());
            }
            rows.push(ui::prop("Kind", ui::pick_bare("ed-kind", titled(kinds), &t.kind, "", |s| ed(EdMsg::Kind(s)))).into_any_element());
        }
        Item::Roadmap(r) => {
            let mut kinds: Vec<String> = plan::ROADMAP_KINDS.iter().map(|s| s.to_string()).collect();
            if !kinds.contains(&r.kind) {
                kinds.push(r.kind.clone());
            }
            rows.push(ui::prop("Kind", ui::pick_bare("ed-kind", titled(kinds), &r.kind, "", |s| ed(EdMsg::Kind(s)))).into_any_element());
            let order = ui::field(vx, "ed-order", "0", &e.order_text, |v| ed(EdMsg::Order(v)));
            rows.push(ui::prop("Order", div().w(px(80.0)).child(order)).into_any_element());
        }
        Item::Feature(_) => {}
    }
    rows
}

/// Where the item belongs: feature and parent of a task, roadmap item of a feature.
fn placement(ws: &Workspace, e: &EditorState) -> Vec<El> {
    let data = &ws.data;
    let mut rows = Vec::new();
    match &e.draft {
        Item::Task(t) => {
            let mut options = vec![Choice::none("None")];
            options.extend(data.features.iter().map(|f| Choice { id: f.id.clone(), label: f.title.clone() }));
            let sel = choice_for(&t.feature_id, "None", |id| data.features.iter().find(|f| f.id == id).map(|f| f.title.clone()));
            if !options.contains(&sel) {
                options.push(sel.clone());
            }
            rows.push(ui::prop("Feature", choice_pick("ed-feature", options, Some(&sel), "None", true, |c| ed(EdMsg::Feature(c)))).into_any_element());

            // Not itself or its own subtasks: that would be a loop.
            let below: std::collections::HashSet<String> = data.ids_deleted_with(&t.id).into_iter().collect();
            let mut parents = vec![Choice::none("None")];
            parents.extend(data.tasks.iter().filter(|x| !below.contains(&x.id)).map(|x| Choice { id: x.id.clone(), label: x.title.clone() }));
            let psel = choice_for(&t.parent_id, "None", |id| data.tasks.iter().find(|x| x.id == id).map(|x| x.title.clone()));
            if !parents.contains(&psel) {
                parents.push(psel.clone());
            }
            rows.push(ui::prop("Parent", choice_pick("ed-parent", parents, Some(&psel), "None", true, |c| ed(EdMsg::Parent(c)))).into_any_element());
        }
        Item::Feature(f) => {
            let mut options = vec![Choice::none("Unplaced")];
            options.extend(data.sorted_roadmap().iter().map(|r| Choice { id: r.id.clone(), label: r.title.clone() }));
            let sel = choice_for(&f.roadmap_id, "Unplaced", |id| data.roadmap.iter().find(|r| r.id == id).map(|r| r.title.clone()));
            if !options.contains(&sel) {
                options.push(sel.clone());
            }
            rows.push(ui::prop("Roadmap", choice_pick("ed-roadmap", options, Some(&sel), "Unplaced", true, |c| ed(EdMsg::Roadmap(c)))).into_any_element());
        }
        Item::Roadmap(_) => {}
    }
    rows
}

/// Blocks / depends on / blocked by.
fn dependencies(ws: &Workspace, e: &EditorState) -> Vec<El> {
    let data = &ws.data;
    let mut rows = Vec::new();
    match &e.draft {
        Item::Task(t) => {
            let block_options: Vec<Choice> = data
                .tasks
                .iter()
                .filter(|x| x.id != t.id && !t.blocks.contains(&x.id))
                .map(|x| Choice { id: x.id.clone(), label: x.title.clone() })
                .collect();
            rows.push(
                ui::prop(
                    "Blocks",
                    chips(
                        "ed-blocks",
                        &t.blocks,
                        |id| data.tasks.iter().find(|x| x.id == id).map(|x| x.title.clone()),
                        block_options,
                        |c| ed(EdMsg::AddBlock(c)),
                        |id| ed(EdMsg::RemoveBlock(id)),
                    ),
                )
                .into_any_element(),
            );
            let blockers = data.blocked_by(&t.id);
            if !blockers.is_empty() {
                let mut col = ui::col().gap(px(2.0)).px(px(6.0)).py(px(3.0)).items_start();
                for b in blockers {
                    col = col.child(ui::btn_link(b.title.clone(), Message::OpenItem(b.id.clone())));
                }
                rows.push(ui::prop("Blocked by", col).into_any_element());
            }
        }
        Item::Feature(f) => {
            let dep_options: Vec<Choice> = data
                .features
                .iter()
                .filter(|x| x.id != f.id && !f.depends_on.contains(&x.id))
                .map(|x| Choice { id: x.id.clone(), label: x.title.clone() })
                .collect();
            rows.push(
                ui::prop(
                    "Depends on",
                    chips(
                        "ed-depends",
                        &f.depends_on,
                        |id| data.features.iter().find(|x| x.id == id).map(|x| x.title.clone()),
                        dep_options,
                        |c| ed(EdMsg::AddDepends(c)),
                        |id| ed(EdMsg::RemoveDepends(id)),
                    ),
                )
                .into_any_element(),
            );
        }
        Item::Roadmap(_) => {}
    }
    rows
}

/// The links of the item as compact rows (icon, target, remove).
fn linked(ws: &Workspace, e: &EditorState, removable: bool) -> Div {
    let mut col = ui::col().gap(px(2.0)).w_full();
    for (i, link) in e.draft.links().iter().enumerate() {
        let icon = match link.link_type {
            LinkType::Code => Icon::Code,
            LinkType::Item => Icon::Issues,
            LinkType::Url => Icon::ChevronRight,
            _ => Icon::File,
        };
        let literal = !matches!(link.link_type, LinkType::Item);
        let label = ui::text(link_label(ws, link), theme::SIZE_META, theme::TEXT).flex_1().min_w_0().truncate().when(literal, |l| l.font_family(theme::mono()));
        let open = ui::button_base(gpui::ElementId::Name(format!("link-{i}").into()), Btn::Ghost, Some(ed(EdMsg::OpenLink(i))))
            .flex_1()
            .min_w_0()
            .px(px(6.0))
            .py(px(5.0))
            .gap(px(8.0))
            .child(icons::icon(icon, 14.0, theme::TEXT_SECONDARY))
            .child(label);
        col = col.child(ui::row().w_full().child(open).when(removable, |r| r.child(ui::icon_btn(Icon::Close, "Remove link", Some(ed(EdMsg::RemoveLink(i)))))));
    }
    col
}

/// The header buttons shared by the window and the page.
fn copy_context(e: &EditorState) -> El {
    ui::tip(
        ui::btn("Copy context", Some(Message::CopyContext(e.draft.clone()))),
        "Copies this item with its plan position, docs and code, ready to paste into a coding agent",
    )
    .into_any_element()
}

/// The item's "more" menu: copy, code actions and Delete.
fn more_menu(id: &str, e: &EditorState) -> El {
    use ui::MenuEntry;
    let item_id = e.base.id().to_string();
    let mut entries = vec![MenuEntry::item("Copy ID", Message::CopyText(item_id.clone(), item_id))];
    if let Item::Task(t) = &e.base {
        if t.anchor.is_some() {
            entries.push(MenuEntry::item("Open code", Message::OpenAnchorOf(t.id.clone())));
            entries.push(MenuEntry::item("Open in editor", Message::OpenInEditor(t.id.clone())));
        } else {
            entries.push(MenuEntry::item("Anchor to code…", Message::AnchorToCode(t.id.clone())));
        }
    }
    entries.push(MenuEntry::Separator);
    entries.push(MenuEntry::danger(format!("Delete {}…", e.base.kind().label()), Message::RequestDelete(e.base.clone())));
    ui::menu_button(id.to_string(), Icon::More, "More actions", entries)
}

/// The item in a floating window over its list. `presence` (0..=1) is
/// how far it has opened; the surface fades with it.
pub fn window(ws: &Workspace, e: &EditorState, presence: f32, title: El, vx: &mut Vx) -> El {
    let item = &e.draft;
    let head = ui::row()
        .flex_none()
        .gap(px(2.0))
        .py(px(8.0))
        .px(px(10.0))
        .child(ui::icon_btn(Icon::Close, "Close (Esc)", Some(Message::CloseItem)))
        .child(ui::icon_btn(Icon::Expand, "Open as full page (Enter)", Some(Message::ItemPage(true))))
        .children(pager(ws, e, false))
        .child(title)
        .child(copy_context(e))
        .child(ui::gap_w(4.0))
        .child(more_menu("window-more", e));

    let mut left = ui::col().gap(px(12.0)).pt(px(16.0)).pb(px(20.0)).px(px(18.0));
    if let Some(notice) = stale_notice(e) {
        left = left.child(notice);
    }
    left = left.child(title_input(e, theme::SIZE_WINDOW_TITLE, vx)).child(description(e, 220.0, vx));

    let mut props = ui::col().gap(px(6.0)).pt(px(16.0)).pb(px(16.0)).pl(px(14.0)).pr(px(10.0));
    for p in core_properties(ws, e, vx).into_iter().chain(placement(ws, e)) {
        props = props.child(p);
    }
    if let Some((i, link)) = item.links().iter().enumerate().find(|(_, l)| matches!(l.link_type, LinkType::Doc | LinkType::File)) {
        let name = link_label(ws, link);
        let short = name.rsplit('/').next().unwrap_or(&name).to_string();
        props = props.child(ui::prop(
            "Doc",
            ui::button_base("window-doc-link", Btn::Link, Some(ed(EdMsg::OpenLink(i)))).px(px(8.0)).py(px(4.0)).max_w_full().child(
                ui::text(short, theme::SIZE_META, theme::LINK).font_family(theme::mono()).truncate(),
            ),
        ));
    }

    let left = vx.scroll("item-window-left", ui::col().child(left.flex_none())).flex_1().min_w_0();
    let props = vx.scroll("item-window-props", ui::col().child(props.flex_none())).w(px(WINDOW_PROPS)).flex_none();
    let body = div().flex().flex_row().flex_1().min_h_0().items_stretch().child(left).child(ui::rule_v()).child(props);

    let available = super::workspace::content_width(ws) - 2.0 * super::workspace::ITEM_INSET - 2.0; // Window border
    let mut col = ui::col().w(px(WINDOW.min(available))).h_full().child(head).child(ui::rule_h()).child(body);
    let unsaved = ws.anim.unsaved.value(ws.now);
    if unsaved > 0.001 {
        col = col.child(ui::rule_h()).child(
            div()
                .relative()
                .top(px((1.0 - unsaved) * 12.0))
                .opacity(unsaved)
                .pt(px(8.0))
                .pb(px(8.0))
                .pl(px(18.0))
                .pr(px(12.0))
                .child(ui::unsaved_controls(e, true)),
        );
    }
    // The window takes its own clicks; around it the list stays clickable.
    ui::surface_at(Surface::Window, presence, col).id("item-window").flex_none().h_full().occlude().test_support().into_any_element()
}

/// Previous / next item of the list (Up and Down outside text fields);
/// `count` adds "3 of 12" between the arrows.
fn pager(ws: &Workspace, e: &EditorState, count: bool) -> Option<El> {
    let keys = crate::gui::update::visible_keys(ws);
    let i = keys.iter().position(|k| k == e.draft.id())?;
    let row = ui::row()
        .gap(px(2.0))
        .child(ui::icon_btn(Icon::ChevronUp, "Previous (↑)", (i > 0).then_some(Message::ItemStep(-1))))
        .when(count, |r| r.child(ui::secondary(format!("{} of {}", i + 1, keys.len())).px(px(4.0))))
        .child(ui::icon_btn(Icon::ChevronDown, "Next (↓)", (i + 1 < keys.len()).then_some(Message::ItemStep(1))));
    Some(if count { row.inset_box() } else { row }.into_any_element())
}

/// What the item is, in a line: "Urgent issue in <feature>".
fn lead_line(ws: &Workspace, e: &EditorState) -> Div {
    let item = &e.draft;
    let mut r = ui::row().gap(px(6.0));
    let urgent = theme::is_urgent(item.priority());
    if urgent {
        r = r.child(ui::priority_mark(item.priority()));
    }
    let (what, home): (String, Option<(String, String)>) = match item {
        Item::Task(t) => (
            t.kind.clone(),
            t.feature_id.as_ref().and_then(|id| ws.data.features.iter().find(|f| &f.id == id)).map(|f| (f.id.clone(), f.title.clone())),
        ),
        Item::Feature(f) => (
            "feature".to_string(),
            f.roadmap_id.as_ref().and_then(|id| ws.data.roadmap.iter().find(|r| &r.id == id)).map(|r| (r.id.clone(), r.title.clone())),
        ),
        Item::Roadmap(r) => (r.kind.clone(), None),
    };
    let what = if urgent {
        format!("Urgent {what}")
    } else if item.priority().is_empty() {
        ui::status_text(&what)
    } else {
        format!("{} {what}", item.priority().to_uppercase())
    };
    match home {
        Some((id, title)) => r.child(ui::secondary(format!("{what} in"))).child(ui::btn_link(title, Message::OpenItem(id))),
        None => r.child(ui::secondary(what)),
    }
}

/// The item as a full page: breadcrumb and pager above the centered document.
pub fn page(ws: &Workspace, e: &EditorState, vx: &mut Vx) -> El {
    let item = &e.draft;
    let view = crate::gui::state::View::for_kind(item.kind());

    let mut head = ui::row()
        .gap(px(6.0))
        .pt(px(10.0))
        .pb(px(10.0))
        .px(px(14.0))
        .child(ui::button_base("page-crumb", Btn::Ghost, Some(Message::ItemPage(false))).px(px(6.0)).py(px(4.0)).text_size(px(theme::SIZE_BASE)).child(view.label()))
        .child(icons::icon(Icon::ChevronRight, 12.0, theme::TEXT_MUTED))
        .child(div().px(px(6.0)).child(ui::id_text(item.id()).text_size(px(theme::SIZE_META)).text_color(hsla(theme::TEXT))));
    if ws.anchor_ok.get(item.id()) == Some(&false) {
        head = head.child(ui::badge("Anchor lost", theme::Tone::Error));
    }
    head = head.child(ui::fill()).children(pager(ws, e, true));
    head = head
        .child(copy_context(e))
        .child(more_menu("page-more", e))
        .child(ui::icon_btn(Icon::PanelRight, if ws.props_open { "Hide properties" } else { "Show properties" }, Some(Message::ToggleProps)));

    let mut doc = ui::col().gap(px(14.0)).w_full().max_w(px(DOCUMENT)).pt(px(44.0)).pb(px(96.0)).px(px(24.0));
    if let Some(notice) = stale_notice(e) {
        doc = doc.child(notice);
    }
    doc = doc.child(lead_line(ws, e).px(px(6.0))).child(title_input(e, theme::SIZE_ITEM_TITLE, vx)).child(description(e, 320.0, vx));

    // The sections below share the text edge of the title and description.
    let mut more = ui::col().gap(px(18.0)).px(px(6.0));
    let summary = ui::field(vx, "ed-summary", "A one-line summary (included in Copy context)", item.summary(), |v| ed(EdMsg::Summary(v)));
    more = more.child(ui::labeled("Summary", summary));
    if let Some(children) = children(ws, e, vx) {
        more = more.child(children);
    }
    more = more.child(add_link(ws, e, vx)).child(fields(e, vx));
    doc = doc.child(ui::gap_h(8.0)).child(ui::rule_h()).child(ui::gap_h(4.0)).child(more);

    ui::col()
        .size_full()
        .child(head)
        .child(ui::rule_h())
        .child(vx.scroll("item-page-scroll", ui::col().items_center().child(doc.flex_none())).flex_1().min_h_0())
        .into_any_element()
}

/// The floating panel beside an item page: Properties, Relationships, Linked.
pub fn properties_panel(ws: &Workspace, e: &EditorState, vx: &mut Vx) -> El {
    let mut col = ui::col().gap(px(6.0)).p(px(18.0)).child(ui::group_title("Properties"));
    for p in core_properties(ws, e, vx) {
        col = col.child(p);
    }
    let labels = ui::field(vx, "ed-labels", "+ Add", &e.labels_text, |v| ed(EdMsg::Labels(v)));
    col = col.child(ui::prop("Labels", labels));

    let relations: Vec<El> = placement(ws, e).into_iter().chain(dependencies(ws, e)).collect();
    if !relations.is_empty() {
        col = col.child(ui::gap_h(6.0)).child(ui::rule_h()).child(ui::gap_h(6.0)).child(ui::group_title("Relationships")).children(relations);
    }

    col = col.child(ui::gap_h(6.0)).child(ui::rule_h()).child(ui::gap_h(6.0)).child(ui::group_title("Linked"));
    if e.draft.links().is_empty() {
        col = col.child(ui::muted("Nothing linked yet."));
    } else {
        col = col.child(linked(ws, e, true));
    }
    if let Item::Task(t) = &e.base {
        let (label, message) = if t.anchor.is_some() { ("Open code", Message::OpenAnchorOf(t.id.clone())) } else { ("Anchor to code…", Message::AnchorToCode(t.id.clone())) };
        col = col.child(
            ui::button_base("props-code", Btn::Outline, Some(message))
                .w_full()
                .px(px(10.0))
                .py(px(7.0))
                .gap(px(8.0))
                .text_size(px(theme::SIZE_BASE))
                .child(icons::icon(Icon::Code, 14.0, theme::TEXT_SECONDARY))
                .child(label),
        );
    }
    vx.scroll("item-props-panel", ui::col().child(col.flex_none())).size_full().into_any_element()
}

/// What belongs to the item: the tasks of a feature, the features of a roadmap item.
fn children(ws: &Workspace, e: &EditorState, vx: &mut Vx) -> Option<El> {
    let child_row = |status: &str, title: String, progress: Option<String>, id: String| -> El {
        ui::button_base(gpui::ElementId::Name(format!("child-{id}").into()), Btn::Row(false), Some(Message::OpenItem(id)))
            .w_full()
            .px(px(8.0))
            .py(px(6.0))
            .gap(px(10.0))
            .child(ui::status_icon(status))
            .child(ui::body_text(title).flex_1())
            .when_some(progress, |r, p| r.child(ui::muted(p)))
            .into_any_element()
    };
    match &e.base {
        Item::Feature(feature) => {
            let progress = ws.data.feature_progress(&feature.id);
            let mut col = ui::col().gap(px(4.0)).child(ui::row().gap(px(8.0)).child(section("Tasks in this feature")).child(ui::muted(format!("{}/{}", progress.done, progress.total))));
            for t in ws.data.feature_tasks(&feature.id) {
                col = col.child(child_row(&t.status.0, t.title.clone(), None, t.id.clone()));
            }
            col = col.child(ui::quick_add(
                vx,
                "child-add",
                Field::ChildAdd,
                "Add a task to this feature…",
                &ws.child_title,
                |v| Message::QuickTitle(QuickKind::FeatureTask, v),
                Message::QuickAdd(QuickKind::FeatureTask, Some(feature.id.clone())),
            ));
            Some(col.into_any_element())
        }
        Item::Roadmap(item) => {
            let mut col = ui::col().gap(px(4.0)).child(section("Features in this item"));
            for f in ws.data.roadmap_features(&item.id) {
                let p = ws.data.feature_progress(&f.id);
                col = col.child(child_row(&f.status, f.title.clone(), (p.total > 0).then(|| format!("{}/{}", p.done, p.total)), f.id.clone()));
            }
            col = col.child(ui::quick_add(
                vx,
                "child-add",
                Field::ChildAdd,
                "Add a feature to this item…",
                &ws.child_title,
                |v| Message::QuickTitle(QuickKind::RoadmapFeature, v),
                Message::QuickAdd(QuickKind::RoadmapFeature, Some(item.id.clone())),
            ));
            Some(col.into_any_element())
        }
        Item::Task(_) => None,
    }
}

/// Free-form fields of the item.
fn fields(e: &EditorState, vx: &mut Vx) -> El {
    let item = &e.draft;
    let mut fields = ui::col().gap(px(6.0)).child(section("Fields"));
    for (k, v) in item.fields() {
        let key = k.clone();
        let input = ui::field(vx, &format!("ed-field-{k}"), "", v, move |val| ed(EdMsg::FieldValue(key.clone(), val)));
        fields = fields.child(
            ui::row()
                .gap(px(6.0))
                .child(div().w(px(150.0)).flex_none().px(px(8.0)).py(px(6.0)).child(ui::text(k.clone(), theme::SIZE_BASE, theme::TEXT_SECONDARY)))
                .child(div().flex_1().child(input))
                .child(ui::icon_btn(Icon::Close, "Remove field", Some(ed(EdMsg::RemoveField(k.clone()))))),
        );
    }
    let can_add_field = !e.new_field_key.trim().is_empty() && !item.fields().contains_key(e.new_field_key.trim());
    let new_key = ui::field(vx, "ed-new-field", "New field name", &e.new_field_key, |v| ed(EdMsg::NewFieldKey(v)));
    fields = fields.child(ui::row().gap(px(6.0)).child(div().w(px(150.0)).flex_none().child(new_key)).child(ui::btn("Add field", can_add_field.then(|| ed(EdMsg::AddField)))));
    fields.into_any_element()
}

/// Heading of an editor section.
fn section(title: &str) -> Div {
    ui::text(title.to_string(), theme::SIZE_BASE, theme::TEXT_SECONDARY).font_weight(FontWeight::SEMIBOLD)
}

/// Related items as chips (open on click, × removes) with an "add" picker.
fn chips(
    id: &str,
    values: &[String],
    lookup: impl Fn(&str) -> Option<String>,
    options: Vec<Choice>,
    on_add: impl Fn(Choice) -> Message + 'static,
    on_remove: impl Fn(String) -> Message,
) -> Div {
    let mut col = ui::col().gap(px(4.0)).w_full();
    for value in values {
        let known = lookup(value);
        let label = known.clone().unwrap_or_else(|| value.clone());
        let color = if known.is_some() { theme::TEXT } else { theme::ERROR };
        let msg = known.is_some().then(|| Message::OpenItem(value.clone()));
        col = col.child(
            ui::row()
                .w_full()
                .outlined()
                .child(
                    ui::button_base(gpui::ElementId::Name(format!("{id}-{value}").into()), Btn::Ghost, msg)
                        .flex_1()
                        .min_w_0()
                        .px(px(6.0))
                        .py(px(3.0))
                        .child(ui::text(label, theme::SIZE_META, color).truncate()),
                )
                .child(ui::icon_btn(Icon::Close, "Remove", Some(on_remove(value.clone())))),
        );
    }
    if !options.is_empty() {
        col = col.child(choice_pick(format!("{id}-add"), options, None, "+ Add", true, on_add));
    }
    col
}

/// The form that links the item to a doc, file, item or URL.
fn add_link(ws: &Workspace, e: &EditorState, vx: &mut Vx) -> El {
    let ty = e.link.ty.unwrap_or(LinkType::Doc);
    let types = ui::same(["doc", "file", "item", "url"].iter().map(|s| s.to_string()));
    let selected_ty = match ty {
        LinkType::Code => "doc",
        LinkType::Doc => "doc",
        LinkType::File => "file",
        LinkType::Item => "item",
        LinkType::Url => "url",
    };
    let target: El = if ty == LinkType::Item {
        let options: Vec<Choice> = ws
            .data
            .tasks
            .iter()
            .map(|t| (t.id.clone(), format!("task: {}", t.title)))
            .chain(ws.data.features.iter().map(|f| (f.id.clone(), format!("feature: {}", f.title))))
            .chain(ws.data.roadmap.iter().map(|r| (r.id.clone(), format!("roadmap: {}", r.title))))
            .map(|(id, label)| Choice { id, label })
            .collect();
        let sel = e.link.item_choice.as_ref().and_then(|id| options.iter().find(|c| &c.id == id).cloned());
        choice_pick("link-item", options, sel.as_ref(), "Choose item…", false, |c| ed(EdMsg::LinkItem(c)))
    } else {
        let placeholder = match ty {
            LinkType::Url => "https://…",
            LinkType::File => "src/path/file.ts",
            _ => "docs/spec.md#heading",
        };
        ui::field_ex(vx, "link-value", placeholder, &e.link.value, |v| ed(EdMsg::LinkValue(v)), Some(ed(EdMsg::AddLink)), None)
    };
    let can_add = match ty {
        LinkType::Item => e.link.item_choice.is_some(),
        _ => !e.link.value.trim().is_empty(),
    };
    let note = ui::field(vx, "link-note", "Note (optional)", &e.link.note, |v| ed(EdMsg::LinkNote(v)));
    ui::col()
        .gap(px(6.0))
        .child(section("Add a link"))
        .child(
            ui::row()
                .gap(px(6.0))
                .child(ui::pick("link-type", types, selected_ty, "", |s| ed(EdMsg::LinkType(s))))
                .child(div().flex_1().min_w_0().child(target))
                .child(div().w(px(150.0)).flex_none().child(note))
                .child(ui::btn("Add link", can_add.then(|| ed(EdMsg::AddLink)))),
        )
        .into_any_element()
}
