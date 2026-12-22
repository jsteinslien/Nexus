//! Issues: a toolbar over a list or a board (one column per status). The
//! open issue floats above in the item window (see `workspace`).

use std::collections::HashMap;

use gpui::prelude::*;
use gpui_kit::TestSupportExt;
use gpui::{div, px, FontWeight, MouseButton};

use crate::gui::icons::{self, Icon};
use crate::gui::state::{Sort, View, Workspace, ANY_KIND, ANY_LABEL, ANY_PRIORITY};
use crate::gui::task::Pane;
use crate::gui::theme::{self, Btn, Surface, Look};
use crate::gui::ui::{self, El, Vx};
use crate::gui::{IssueFilter, Message, QuickKind, Shortcut};
use crate::plan::{age_label, is_open_status, priority_rank, status_options, TextQuery, PRIORITIES, TASK_KINDS, TASK_STATUSES};
use crate::task::Task;

/// Space around the board and between its columns.
const BOARD_PAD: f32 = 20.0;
const COLUMN_GAP: f32 = 12.0;
/// Usual heights of a list row, a column heading and a board card: only used
/// for rows that were not drawn yet.
const ROW_HEIGHT: f32 = 44.0;
const HEADING_HEIGHT: f32 = 26.0;
const CARD_HEIGHT: f32 = 92.0;
/// Boards up to this many cards are drawn whole: card heights vary, and only
/// drawn ones are known exactly.
const WHOLE_BOARD: usize = 200;

/// The board's columns: the usual statuses, then any other status in use.
pub fn board_statuses(ws: &Workspace) -> Vec<String> {
    status_options(TASK_STATUSES, ws.data.tasks.iter().map(|t| t.status.0.as_str()), "")
}

/// Left edge and width of one board column, and the step to the next one.
fn column_geometry(ws: &Workspace, columns: usize) -> (f32, f32) {
    let left = super::workspace::side_width(ws) + BOARD_PAD;
    let width = (ws.window_width - left - BOARD_PAD).max(0.0);
    let column = (width - COLUMN_GAP * (columns.max(1) - 1) as f32) / columns.max(1) as f32;
    (left, column + COLUMN_GAP)
}

/// Distance between two neighbouring board columns.
pub fn column_step(ws: &Workspace) -> f32 {
    column_geometry(ws, board_statuses(ws).len()).1
}

/// The status of the board column under window x-coordinate `x`.
pub fn column_at(ws: &Workspace, x: f32) -> Option<String> {
    let statuses = board_statuses(ws);
    let (left, step) = column_geometry(ws, statuses.len());
    if x < left || step <= 0.0 {
        return None;
    }
    statuses.into_iter().nth(((x - left) / step) as usize)
}

/// The tasks on screen, in display order. The board shows every status (its
/// columns are the status filter), column by column.
pub fn visible_tasks(ws: &Workspace) -> Vec<&Task> {
    let f = &ws.issues;
    let board = ws.issues_board;
    let query = TextQuery::new(&f.query);
    let mut list: Vec<&Task> = ws
        .data
        .tasks
        .iter()
        .filter(|t| {
            let status_ok = board || match f.status.as_str() {
                "open" => is_open_status(&t.status.0),
                "closed" => !is_open_status(&t.status.0),
                "all" => true,
                s => t.status.0 == s,
            };
            if !status_ok {
                return false;
            }
            if f.kind != ANY_KIND && t.kind != f.kind {
                return false;
            }
            if f.priority != ANY_PRIORITY {
                let want = if f.priority == "none" { "" } else { f.priority.as_str() };
                if !t.priority.eq_ignore_ascii_case(want) {
                    return false;
                }
            }
            if !f.feature.is_empty() {
                if f.feature == "none" {
                    if t.feature_id.is_some() {
                        return false;
                    }
                } else if t.feature_id.as_deref() != Some(f.feature.as_str()) {
                    return false;
                }
            }
            if f.label != ANY_LABEL && !t.labels.contains(&f.label) {
                return false;
            }
            query.matches(&[&t.id, &t.title, &t.summary, &t.body], &t.labels)
        })
        .collect();
    list.sort_by(|a, b| match f.sort {
        Sort::Recent => b.updated_at.cmp(&a.updated_at),
        Sort::Newest => b.created_at.cmp(&a.created_at).then_with(|| b.id.cmp(&a.id)),
        Sort::Title => a.title.cmp(&b.title),
        Sort::Priority => priority_rank(&a.priority).cmp(&priority_rank(&b.priority)).then_with(|| a.title.cmp(&b.title)),
    });
    if board {
        let statuses = board_statuses(ws);
        list.sort_by_key(|t| statuses.iter().position(|s| *s == t.status.0).unwrap_or(statuses.len()));
    }
    list
}

/// Distinct non-empty values, sorted, after the `first` ones (kept in order).
fn options_with_used(first: &[&str], used: impl Iterator<Item = String>) -> Vec<String> {
    let mut out: Vec<String> = first.iter().map(|s| s.to_string()).collect();
    let mut extra: Vec<String> = used.filter(|u| !u.is_empty() && !out.contains(u)).collect();
    extra.sort();
    extra.dedup();
    out.extend(extra);
    out
}

pub fn view(ws: &Workspace, vx: &mut Vx) -> El {
    let f = &ws.issues;
    let visible = visible_tasks(ws);
    let tasks = &ws.data.tasks;

    // Secondary filters live behind a toggle that says how many are active,
    // so a remembered filter is never invisible.
    let active = [!ws.issues_board && f.status != "open", f.kind != ANY_KIND, f.priority != ANY_PRIORITY, !f.feature.is_empty(), f.label != ANY_LABEL, f.sort != Sort::Priority]
        .iter()
        .filter(|on| **on)
        .count();
    let filter_label = match active {
        0 => "Filter".to_string(),
        n => format!("Filter ({n})"),
    };
    let filter_on = ws.issue_filters_open || active > 0;
    let tint = if active > 0 { theme::ACCENT } else { theme::TEXT_SECONDARY };
    let controls: Vec<El> = vec![
        ui::segmented_compact(&[("list", "List"), ("board", "Board")], if ws.issues_board { "board" } else { "list" }, |v| {
            Message::SetIssuesLayout(v == "board")
        })
        .into_any_element(),
        ui::tip(
            ui::button_base("issue-filters", if filter_on { Btn::Default } else { Btn::Ghost }, Some(Message::ToggleIssueFilters))
                .px(px(10.0))
                .py(px(5.0))
                .gap(px(6.0))
                .child(icons::icon(Icon::Filter, 14.0, tint))
                .child(ui::text(filter_label, theme::SIZE_BASE, if active > 0 { theme::ACCENT } else { theme::TEXT })),
            "Status, kind, priority, feature, label, sort",
        )
        .into_any_element(),
    ];
    let search_width = (super::workspace::content_width(ws) - 530.0).clamp(132.0, 240.0);
    let trailing: Vec<El> = vec![
        div().w(px(search_width)).child(ui::search(vx, "issues-search", "Search issues", &f.query, |v| Message::IssueFilter(IssueFilter::Query(v)))).into_any_element(),
        ui::tip(ui::btn_primary_icon(Icon::Plus, "New issue", Some(Message::Key(Shortcut::New))), ui::shortcut("N")).test_support().into_any_element(),
    ];
    let mut top = ui::col().w_full().flex_none().child(ui::toolbar("Issues", None, controls, trailing));
    if ws.quick_open {
        top = top.child(div().pb(px(12.0)).px(px(20.0)).child(ui::quick_add_row(
            vx,
            "issues-quick-add",
            "Title of the new issue, then Enter",
            &f.new_title,
            |v| Message::QuickTitle(QuickKind::Issue, v),
            Message::QuickAdd(QuickKind::Issue, None),
        )));
    }
    if ws.issue_filters_open {
        top = top.child(div().pb(px(12.0)).px(px(20.0)).child(filter_panel(ws, active)));
    }

    let body: El = if visible.is_empty() && tasks.is_empty() && ws.loading {
        ui::empty_state("Loading…").into_any_element()
    } else if visible.is_empty() && tasks.is_empty() {
        ui::empty_state_action("No issues yet.", ui::btn_primary_icon(Icon::Plus, "New issue", Some(Message::Key(Shortcut::New)))).into_any_element()
    } else if visible.is_empty() {
        // Clears whatever is in the way: the search text counts too.
        let (note, label, clear) = match (f.query.trim().is_empty(), active) {
            (true, _) => ("Nothing matches these filters.", "Clear filters", IssueFilter::Clear),
            (false, 0) => ("No issues match this search.", "Clear search", IssueFilter::Query(String::new())),
            (false, _) => ("Nothing matches this search and these filters.", "Clear search and filters", IssueFilter::ClearAll),
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(10.0))
            .child(ui::muted(note))
            .child(ui::btn(label, Some(Message::IssueFilter(clear))).test_support())
            .into_any_element()
    } else if ws.issues_board {
        board(ws, &visible, vx)
    } else {
        list(ws, &visible, vx)
    };
    super::workspace::list_page(ws, top, body, vx)
}

/// The filters behind the Filter button.
fn filter_panel(ws: &Workspace, active: usize) -> El {
    let f = &ws.issues;
    let tasks = &ws.data.tasks;
    let kinds = options_with_used(&[ANY_KIND], TASK_KINDS.iter().map(|s| s.to_string()).chain(tasks.iter().map(|t| t.kind.clone())));
    let mut prios = options_with_used(&[ANY_PRIORITY], PRIORITIES.iter().map(|s| s.to_string()).chain(tasks.iter().filter(|t| priority_rank(&t.priority) == PRIORITIES.len()).map(|t| t.priority.clone())));
    prios.push("none".into());
    let mut labels = options_with_used(&[ANY_LABEL], tasks.iter().flat_map(|t| t.labels.iter().cloned()));
    if !labels.contains(&f.label) {
        labels.push(f.label.clone()); // a remembered label no item uses any more
    }
    let mut feature_options: Vec<(String, String)> = vec![(String::new(), "Any feature".into()), ("none".into(), "No feature".into())];
    feature_options.extend(ws.data.features.iter().map(|x| (x.id.clone(), x.title.clone())));
    // A remembered feature that was deleted meanwhile stays visible (and clearable).
    if !f.feature.is_empty() && !feature_options.iter().any(|(id, _)| id == &f.feature) {
        feature_options.push((f.feature.clone(), format!("{} (missing)", f.feature)));
    }

    let mut fields = Vec::new();
    if !ws.issues_board {
        let mut statuses = vec!["open".to_string(), "closed".to_string(), "all".to_string()];
        statuses.extend(options_with_used(&[], tasks.iter().map(|t| t.status.0.clone())));
        fields.push(("Status", ui::status_pick("filter-status", statuses, &f.status, |v| Message::IssueFilter(IssueFilter::Status(v)))));
    }
    let sorts: Vec<(String, String)> = Sort::ALL.iter().map(|s| (s.key().to_string(), s.to_string())).collect();
    fields.extend([
        ("Kind", ui::pick("filter-kind", ui::same(kinds), &f.kind, "", |v| Message::IssueFilter(IssueFilter::Kind(v)))),
        ("Priority", ui::pick("filter-priority", ui::same(prios), &f.priority, "", |v| Message::IssueFilter(IssueFilter::Priority(v)))),
        ("Feature", ui::pick("filter-feature", feature_options, &f.feature, "Any feature", |v| Message::IssueFilter(IssueFilter::Feature(v)))),
        ("Label", ui::pick("filter-label", ui::same(labels), &f.label, "", |v| Message::IssueFilter(IssueFilter::Label(v)))),
        ("Sort by", ui::pick("filter-sort", sorts, f.sort.key(), "", |v| Message::IssueFilter(IssueFilter::Sort(Sort::from_key(&v).unwrap_or(Sort::Priority))))),
    ]);

    // Reserve a separate slot so resetting never needs a row to itself.
    let width = super::workspace::content_width(ws) - 40.0 - if active > 0 { 120.0 } else { 0.0 };
    let columns = if width >= 960.0 { fields.len() } else { 3 };
    let field_width = ((width + 8.0) / columns as f32).floor() - 8.0;
    let mut grid = ui::row().w(px(width)).flex_none().flex_wrap().items_end().gap(px(8.0));
    for (label, field) in fields {
        grid = grid.child(ui::labeled(label, field).w(px(field_width)).min_w_0().flex_none());
    }
    let mut panel = ui::row().gap(px(8.0)).items_end().child(grid);
    if active > 0 {
        panel = panel.child(ui::btn_ghost("Reset filters", Some(Message::IssueFilter(IssueFilter::Clear))).test_support());
    }
    panel.into_any_element()
}

/// Feature titles by id, looked up once per row.
fn feature_titles(ws: &Workspace) -> HashMap<&str, &str> {
    ws.data.features.iter().map(|f| (f.id.as_str(), f.title.as_str())).collect()
}

fn feature_title<'a>(titles: &HashMap<&str, &'a str>, t: &Task) -> Option<&'a str> {
    titles.get(t.feature_id.as_deref()?).copied()
}

fn age(t: &Task, now: chrono::DateTime<chrono::Utc>) -> Option<String> {
    age_label(&t.updated_at, now).map(|age| if age == "just now" { age } else { format!("{age} ago") })
}

fn list(ws: &Workspace, visible: &[&Task], vx: &mut Vx) -> El {
    let now = chrono::Utc::now();
    let titles = feature_titles(ws);
    // Every status in use is already in here, so each row can share the list.
    let status_choices = board_statuses(ws);
    let width = super::workspace::content_width(ws);
    let mut lazy = vx.lazy_rows("issues-list", 8.0, 2.0, ROW_HEIGHT);
    let mut rows = ui::col().gap(px(2.0)).px(px(10.0)).py(px(8.0));
    for (index, t) in visible.iter().enumerate() {
        vx.row(Pane::List, &t.id);
        rows = rows.child(lazy.row(&t.id, || {
        let active = ws.selected_issue.as_deref() == Some(&t.id);
        let mut line = ui::row().gap(px(10.0)).w_full().overflow_hidden().child(ui::priority_mark(&t.priority)).child(ui::id_text(&t.id).w(px(78.0)).truncate()).child(ui::line(t.title.clone()));
        // "task" and "issue" are the everyday kinds; only the unusual ones are worth a word.
        if width >= 800.0 && t.kind != "task" && t.kind != "issue" {
            line = line.child(ui::muted(t.kind.clone()).max_w(px(96.0)).truncate());
        }
        if ws.anchor_ok.get(&t.id) == Some(&false) {
            line = line.child(ui::badge("Anchor lost", theme::Tone::Error));
        }
        if let Some(feature) = feature_title(&titles, t).filter(|_| width >= 920.0) {
            line = line.child(ui::muted(feature.to_string()).max_w(px(160.0)).truncate());
        }
        if let Some(age) = age(t, now).filter(|_| width >= 760.0) {
            line = line.child(ui::muted(age).whitespace_nowrap().w(px(76.0)).flex_none().flex().justify_end());
        }
        let id = t.id.clone();
        let status = div().w(px(132.0)).child(ui::status_control(format!("status-{}", t.id), status_choices.clone(), &t.status.0, move |s| Message::QuickStatus(id.clone(), s)));
        ui::entering(
            ws,
            index,
            ui::list_row(&t.id, line, Message::Select(View::Issues, Some(t.id.clone())), active, Some(status.into_any_element())),
        )
        }));
    }
    vx.scroll_list("issues-list", lazy.measured(rows)).into_any_element()
}

fn board(ws: &Workspace, visible: &[&Task], vx: &mut Vx) -> El {
    let now = chrono::Utc::now();
    let titles = feature_titles(ws);
    let statuses = board_statuses(ws);
    let dragging = ws.card_drag.as_ref().filter(|d| d.dragging);
    let over = dragging.and_then(|d| column_at(ws, d.at.x));
    let selected = ws.anim.select.value(ws.now);
    let glide = ws.anim.glide.value(ws.now);
    let step = column_step(ws);
    let compact = step < 190.0;

    let mut columns = div().flex().flex_row().items_start().w_full().gap(px(COLUMN_GAP)).pt(px(16.0)).pb(px(BOARD_PAD)).px(px(BOARD_PAD));
    let mut index = 0;
    for status in &statuses {
        let members: Vec<&&Task> = visible.iter().filter(|t| &t.status.0 == status).collect();
        // Below the board's top padding and the column's own.
        let mut lazy = vx.lazy_rows("issues-board", 22.0, 8.0, CARD_HEIGHT);
        if visible.len() <= WHOLE_BOARD {
            lazy.draw_all();
        }
        lazy.fixed(HEADING_HEIGHT);
        let mut col = ui::col()
            .gap(px(8.0))
            .w_full()
            .child(ui::row().gap(px(8.0)).pl(px(4.0)).pb(px(6.0)).child(ui::status_icon(status)).child(ui::semibold(ui::status_text(status), theme::SIZE_BASE).min_w_0().truncate()).child(ui::muted(members.len().to_string())));
        let target = over.as_deref() == Some(status.as_str());
        if members.is_empty() {
            col = col.child(
                div()
                    .w_full()
                    .h(px(56.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .drop_zone(target)
                    .text_size(px(theme::SIZE_META))
                    .child(if dragging.is_some() { "Drop here" } else { "Empty" }),
            );
        }
        for t in members {
            col = col.child(lazy.row(&t.id, || {
            let is_selected = ws.selected_issue.as_deref() == Some(&t.id);
            let selection = if is_selected { selected } else { 0.0 };
            let mut meta = ui::row().gap(px(8.0)).w_full().overflow_hidden().child(ui::muted(feature_title(&titles, t).unwrap_or("").to_string()).flex_1().min_w_0().truncate());
            if ws.anchor_ok.get(&t.id) == Some(&false) {
                meta = meta.child(ui::badge("Anchor lost", theme::Tone::Error).max_w_full().truncate());
            }
            if let Some(age) = age(t, now).filter(|_| !compact) {
                meta = meta.child(ui::muted(age).whitespace_nowrap().flex_none());
            }
            let press = t.id.clone();
            let slot = ui::col()
                .id(gpui::ElementId::Name(format!("card-{}", t.id).into()))
                .gap(px(8.0))
                .w_full()
                .min_w_0()
                .flex_none()
                .overflow_hidden()
                .p(px(if compact { 8.0 } else { 12.0 }))
                .board_card(0.0, selection)
                .when(dragging.is_none(), |card| card.hover(move |s| s.board_card(1.0, selection)))
                .cursor_pointer()
                .on_mouse_down(MouseButton::Left, move |_, _, cx| ui::send(Message::CardPress(press.clone()), cx))
                // A quick click can release before the window-wide drag tracker
                // exists (it is added on the next frame), so the card ends it too.
                .on_mouse_up(MouseButton::Left, |_, _, cx| ui::send(Message::CardDrop, cx))
                .child(card_heading(t))
                .child(card_title(t))
                .when(!compact || ws.anchor_ok.get(&t.id) == Some(&false), |c| c.child(meta))
                .test_support();
            // A card whose status just changed glides in from its old column.
            match &ws.anim.moved {
                Some((id, cols)) if id == &t.id && glide > 0.001 => div().relative().left(px(cols * step * glide)).child(slot).into_any_element(),
                _ => ui::entering(ws, index, slot),
            }
            }));
            index += 1;
        }
        let col = lazy.measured(col);
        // The whole column lights up while a card is dragged over it.
        let holder = div().flex_1().min_w_0().p(px(6.0)).child(col);
        columns = columns.child(if target && dragging.is_some() { holder.drop_zone(true) } else { holder });
    }
    vx.scroll_list("issues-board", ui::col().child(columns.flex_none())).into_any_element()
}

fn card_heading(task: &Task) -> gpui::Div {
    ui::row()
        .w_full()
        .overflow_hidden()
        .gap(px(4.0))
        .child(ui::priority_mark(&task.priority))
        .child(ui::id_text(&task.id).flex_1().min_w_0().truncate())
}

fn card_title(task: &Task) -> gpui::Div {
    ui::body_text(task.title.clone())
        .font_weight(FontWeight::MEDIUM)
        .whitespace_normal()
        .w_full()
        .min_w_0()
        .line_clamp(3)
        .text_ellipsis()
}

/// The card being dragged, drawn at the pointer.
pub fn drag_ghost(ws: &Workspace) -> Option<El> {
    let drag = ws.card_drag.as_ref().filter(|d| d.dragging)?;
    let task = ws.data.tasks.iter().find(|t| t.id == drag.id)?;
    let ghost = ui::surface(
        Surface::Menu,
        ui::col().gap(px(6.0)).p(px(12.0)).child(card_heading(task)).child(card_title(task)),
    )
    .w(px(240.0));
    Some(div().absolute().top(px((drag.at.y - 14.0).max(0.0))).left(px((drag.at.x - 30.0).max(0.0))).child(ghost).into_any_element())
}
