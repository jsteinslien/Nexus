use gpui::prelude::*;
use gpui_kit::TestSupportExt;
use gpui::{div, px, Div};

use crate::gui::state::Workspace;
use crate::gui::theme::{self, Btn};
use crate::gui::icons::Icon;
use super::palette::Command;
use crate::gui::ui::{self, El, Vx};
use crate::gui::Message;
use crate::plan::{is_open_status, priority_rank};

fn metric(label: &str, value: usize, detail: String, open: Message) -> El {
    ui::button_base(ui::auto_id(label, &Some(open.clone())), Btn::Row(false), Some(open))
        .flex_1()
        .min_w_0()
        .px(px(12.0))
        .py(px(8.0))
        .flex_col()
        .items_start()
        .gap(px(4.0))
        .child(ui::row().gap(px(8.0)).child(ui::semibold(value.to_string(), 22.0)).child(ui::body_text(label.to_string())))
        .child(ui::muted(detail))
        .into_any_element()
}

/// First screen of a project with nothing in it yet: what to do next.
fn welcome(ws: &Workspace) -> El {
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .p(px(24.0))
        .child(
            ui::col()
                .gap(px(14.0))
                .max_w(px(520.0))
                .child(ui::semibold(format!("Welcome to {}", ws.project.name), 22.0))
                .child(ui::text(
                    "Nothing is planned here yet. Start with an issue, sketch a feature, or anchor a task to a piece of code.",
                    theme::SIZE_BASE,
                    theme::TEXT_SECONDARY,
                ))
                .child(
                    ui::row()
                        .gap(px(8.0))
                        .child(ui::btn_primary("New issue", Some(Message::PaletteCommand(Command::NewIssue))).test_support())
                        .child(ui::btn("New feature", Some(Message::PaletteCommand(Command::NewFeature))))
                        .child(ui::btn("Browse code", Some(Message::Navigate(crate::gui::state::View::Code)))),
                )
                .child(ui::muted(format!("{} finds anything and runs commands.", ui::shortcut("K")))),
        )
        .into_any_element()
}

fn section(title: &str, body: impl IntoElement) -> Div {
    ui::col()
        .w_full()
        .min_w_0()
        .flex_none()
        .child(div().px(px(12.0)).py(px(12.0)).child(ui::semibold(title.to_string(), 15.0)))
        .child(ui::rule_h())
        .child(body)
}

pub fn view(ws: &Workspace, vx: &mut Vx) -> El {
    use crate::gui::state::View;
    let tasks = &ws.data.tasks;
    if !ws.loading && tasks.is_empty() && ws.data.features.is_empty() && ws.data.roadmap.is_empty() && ws.data.load_errors.is_empty() {
        return welcome(ws);
    }
    let first_lost = tasks.iter().find(|t| ws.anchor_ok.get(&t.id) == Some(&false)).map(|t| t.id.clone());
    let open: Vec<_> = tasks.iter().filter(|t| is_open_status(&t.status.0)).collect();
    let done = tasks.len() - open.len();
    let orphaned = ws.anchor_ok.values().filter(|ok| !**ok).count();
    let anchored = ws.anchor_ok.len();

    let mut recent: Vec<_> = tasks.iter().collect();
    recent.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));

    let mut focus = open.clone();
    focus.sort_by(|a, b| priority_rank(&a.priority).cmp(&priority_rank(&b.priority)).then_with(|| a.title.cmp(&b.title)));

    let summary = ui::row()
        .w_full()
        .flex_none()
        .gap(px(12.0))
        .child(metric("Open issues", open.len(), format!("{done} closed"), Message::Navigate(View::Issues)))
        .child(metric("Features", ws.data.features.len(),
            format!("{} on the roadmap", ws.data.features.iter().filter(|f| f.roadmap_id.is_some()).count()),
            Message::Navigate(View::Features)))
        .child(if anchored > 0 {
            metric("Lost anchors", orphaned, format!("{anchored} linked to code"),
                first_lost.map(Message::OpenAnchorOf).unwrap_or(Message::Navigate(View::Issues)))
        } else {
            let active = ws.data.roadmap.iter().filter(|r| r.status == "in_progress").count();
            metric("Roadmap", ws.data.roadmap.len(), format!("{active} in progress"), Message::Navigate(View::Roadmap))
        });

    let row_for = |section: &str, t: &crate::task::Task| -> El {
        ui::button_base(gpui::ElementId::Name(format!("overview-{section}-{}", t.id).into()), Btn::Row(false), Some(Message::OpenItem(t.id.clone())))
            .w_full()
            .px(px(12.0))
            .py(px(10.0))
            .gap(px(10.0))
            .child(ui::priority_mark(&t.priority))
            .child(ui::line(t.title.clone()))
            .child(ui::status_mark(&t.status.0).max_w(px(132.0)).overflow_hidden().flex_none())
            .test_support()
            .into_any_element()
    };

    let mut focus_col = ui::col().pt(px(4.0));
    for t in focus.iter().take(8) {
        focus_col = focus_col.child(row_for("next", t));
    }
    if focus.is_empty() {
        focus_col = focus_col.child(div().p(px(14.0)).child(ui::muted("Nothing open.")));
    }
    let mut recent_col = ui::col().pt(px(4.0));
    for t in recent.iter().take(8) {
        recent_col = recent_col.child(row_for("recent", t));
    }
    if recent.is_empty() {
        recent_col = recent_col.child(div().p(px(14.0)).child(ui::muted("No activity yet.")));
    }

    // Only worth a panel when something is actually lost.
    let mut lost = ui::col().gap(px(2.0)).items_start();
    for t in ws.data.tasks.iter().filter(|t| ws.anchor_ok.get(&t.id) == Some(&false)) {
        lost = lost.child(ui::btn_link(t.title.clone(), Message::OpenAnchorOf(t.id.clone())));
    }

    let mut activity = ui::col().gap(px(20.0)).min_w_0();
    if orphaned > 0 {
        activity = activity.child(section("Lost anchors", lost.p(px(12.0))));
    }
    activity = activity.child(section("Recently updated", recent_col));
    let next = section("Next up", focus_col);
    let lists = if super::workspace::content_width(ws) >= 960.0 {
        ui::row().items_start().gap(px(32.0)).child(next.flex_1()).child(activity.flex_1())
    } else {
        ui::col().gap(px(16.0)).child(next).child(activity.w_full())
    };
    let board = ui::col()
        .py(px(20.0))
        .px(px(12.0))
        .child(ui::col().w_full().max_w(px(1240.0)).mx_auto().flex_none().gap(px(16.0)).child(summary).child(lists));
    let new_issue = ui::btn_primary_icon(Icon::Plus, "New issue", Some(Message::PaletteCommand(Command::NewIssue)));
    ui::col().size_full()
        .child(ui::toolbar("Overview", None, vec![], vec![new_issue.test_support().into_any_element()]))
        .child(ui::rule_h())
        .child(vx.scroll("overview-scroll", board).flex_1().min_h_0())
        .into_any_element()
}
