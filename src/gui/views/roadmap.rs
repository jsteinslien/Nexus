use gpui::prelude::*;
use gpui::{div, px};

use crate::gui::icons::Icon;
use crate::gui::state::{View, Workspace};
use crate::gui::task::Pane;
use crate::gui::ui::{self, El, Vx};
use crate::gui::{Message, QuickKind, Shortcut};
use crate::plan::{status_options, ROADMAP_STATUSES};

pub fn view(ws: &Workspace, vx: &mut Vx) -> El {
    let compact = super::workspace::content_width(ws) < 820.0;
    let items = ws.data.sorted_roadmap();
    let trailing: Vec<El> =
        vec![ui::tip(ui::btn_primary_icon(Icon::Plus, "New roadmap item", Some(Message::Key(Shortcut::New))), ui::shortcut("N")).into_any_element()];
    let mut top = ui::col().w_full().flex_none().child(ui::toolbar("Roadmap", None, Vec::new(), trailing));
    if ws.quick_open {
        top = top.child(div().pb(px(12.0)).px(px(20.0)).child(ui::quick_add_row(
            vx,
            "roadmap-quick-add",
            "Title of the new roadmap item, then Enter",
            &ws.roadmap_new_title,
            |v| Message::QuickTitle(QuickKind::Roadmap, v),
            Message::QuickAdd(QuickKind::Roadmap, None),
        )));
    }

    let status_choices = status_options(ROADMAP_STATUSES, ws.data.roadmap.iter().map(|r| r.status.as_str()), "");
    let body: El = if items.is_empty() && ws.loading {
        ui::empty_state("Loading…").into_any_element()
    } else if items.is_empty() {
        ui::empty_state_action(
            "No roadmap yet. Phases and milestones group features.",
            ui::btn_primary_icon(Icon::Plus, "New roadmap item", Some(Message::Key(Shortcut::New))),
        )
        .into_any_element()
    } else {
        let mut rows = ui::col().gap(px(2.0)).px(px(10.0)).py(px(8.0));
        for (index, r) in items.iter().enumerate() {
            let active = ws.selected_roadmap.as_deref() == Some(&r.id);
            let progress = ws.data.roadmap_progress(&r.id);
            let mut line = ui::row().gap(px(10.0)).w_full().overflow_hidden().child(ui::id_text(&r.id).w(px(78.0)).overflow_hidden()).child(ui::line(r.title.clone()));
            // Only what is informative: an unusual kind, real progress.
            if !compact && r.kind != "phase" {
                line = line.child(ui::muted(r.kind.clone()).max_w(px(96.0)).truncate());
            }
            if progress.total > 0 {
                line = line
                    .child(ui::muted(format!("{}/{} features done", progress.done, progress.total)).whitespace_nowrap().flex_none())
                    .when(!compact, |r| r.child(div().w(px(90.0)).flex_none().child(ui::progress_bar(progress.done, progress.total))));
            }
            let id = r.id.clone();
            let status = div().w(px(132.0)).child(ui::status_control(format!("status-{}", r.id), status_choices.clone(), &r.status, move |s| Message::QuickStatus(id.clone(), s)));
            vx.row(Pane::List, &r.id);
            rows = rows.child(ui::entering(
                ws,
                index,
                ui::list_row(&r.id, line, Message::Select(View::Roadmap, Some(r.id.clone())), active, Some(status.into_any_element())),
            ));
        }
        vx.scroll_list("roadmap-list", rows).into_any_element()
    };
    super::workspace::list_page(ws, top, body, vx)
}
