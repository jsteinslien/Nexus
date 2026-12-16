use gpui::prelude::*;
use gpui::{div, px};

use crate::gui::icons::Icon;
use crate::gui::state::{View, Workspace};
use crate::gui::task::Pane;
use crate::gui::ui::{self, El, Vx};
use crate::gui::{FeatureFilter, Message, QuickKind, Shortcut};
use crate::items::Feature;
use crate::plan::{is_open_status, matches_text, priority_rank, status_options, FEATURE_STATUSES};

/// Visible features grouped by roadmap item (roadmap order, then the
/// unplaced ones), each group sorted by priority then title: the order the
/// list shows them in.
pub fn grouped(ws: &Workspace) -> Vec<(String, Vec<&Feature>)> {
    let f = &ws.features;
    let visible: Vec<&Feature> = ws
        .data
        .features
        .iter()
        .filter(|x| {
            let ok = match f.status.as_str() {
                "all" => true,
                "open" => is_open_status(&x.status),
                "closed" => !is_open_status(&x.status),
                s => x.status == s,
            };
            let labels = x.labels.join(" ");
            ok && matches_text(&[&x.id, &x.title, &x.summary, &x.body, &labels], &f.query)
        })
        .collect();

    let mut groups: Vec<(String, Vec<&Feature>)> = Vec::new();
    for r in ws.data.sorted_roadmap() {
        let members: Vec<&Feature> = visible.iter().copied().filter(|x| x.roadmap_id.as_deref() == Some(&r.id)).collect();
        if !members.is_empty() {
            groups.push((r.title.clone(), members));
        }
    }
    let loose: Vec<&Feature> = visible
        .iter()
        .copied()
        .filter(|x| x.roadmap_id.as_ref().is_none_or(|id| !ws.data.roadmap.iter().any(|r| &r.id == id)))
        .collect();
    if !loose.is_empty() {
        groups.push(("Not on the roadmap".to_string(), loose));
    }
    for (_, members) in &mut groups {
        members.sort_by(|a, b| priority_rank(&a.priority).cmp(&priority_rank(&b.priority)).then_with(|| a.title.cmp(&b.title)));
    }
    groups
}

pub fn view(ws: &Workspace, vx: &mut Vx) -> El {
    let f = &ws.features;
    let groups = grouped(ws);
    let visible_count: usize = groups.iter().map(|(_, m)| m.len()).sum();

    let controls: Vec<El> = vec![ui::segmented_compact(&[("all", "All"), ("open", "Open"), ("closed", "Closed")], &f.status, |v| {
        Message::FeatureFilter(FeatureFilter::Status(v))
    })
    .into_any_element()];
    let search_width = (super::workspace::content_width(ws) - 490.0).clamp(140.0, 240.0);
    let trailing: Vec<El> = vec![
        div().w(px(search_width)).child(ui::search(vx, "features-search", "Search features", &f.query, |v| Message::FeatureFilter(FeatureFilter::Query(v)))).into_any_element(),
        ui::tip(ui::btn_primary_icon(Icon::Plus, "New feature", Some(Message::Key(Shortcut::New))), ui::shortcut("N")).into_any_element(),
    ];
    let mut top = ui::col().w_full().flex_none().child(ui::toolbar("Features", None, controls, trailing));
    if ws.quick_open {
        top = top.child(div().pb(px(12.0)).px(px(20.0)).child(ui::quick_add_row(
            vx,
            "features-quick-add",
            "Title of the new feature, then Enter",
            &f.new_title,
            |v| Message::QuickTitle(QuickKind::Feature, v),
            Message::QuickAdd(QuickKind::Feature, None),
        )));
    }

    let status_choices = status_options(FEATURE_STATUSES, ws.data.features.iter().map(|x| x.status.as_str()), "");
    let wide = super::workspace::content_width(ws) >= 820.0;
    let body: El = if visible_count == 0 && ws.data.features.is_empty() && ws.loading {
        ui::empty_state("Loading…").into_any_element()
    } else if visible_count == 0 && ws.data.features.is_empty() {
        ui::empty_state_action("No features yet.", ui::btn_primary_icon(Icon::Plus, "New feature", Some(Message::Key(Shortcut::New)))).into_any_element()
    } else if visible_count == 0 {
        let reset = Message::FeatureFilter(FeatureFilter::Status("all".into()));
        let clear = Message::FeatureFilter(FeatureFilter::Query(String::new()));
        let action = if f.query.is_empty() { ui::btn("Show all features", Some(reset)) } else { ui::btn("Clear search", Some(clear)) };
        ui::empty_state_action("Nothing matches these filters.", action).into_any_element()
    } else {
        let mut rows = ui::col().gap(px(2.0)).px(px(10.0)).py(px(8.0));
        let mut index = 0;
        for (title, members) in groups {
            vx.row(Pane::List, "");
            rows = rows.child(div().w_full().pt(px(12.0)).pb(px(4.0)).px(px(12.0)).child(ui::label(title)));
            for x in members {
                let active = ws.selected_feature.as_deref() == Some(&x.id);
                let progress = ws.data.feature_progress(&x.id);
                let mut line = ui::row()
                    .gap(px(10.0))
                    .w_full()
                    .overflow_hidden()
                    .child(ui::priority_mark(&x.priority))
                    .child(ui::id_text(&x.id).w(px(78.0)).overflow_hidden())
                    .child(ui::line(x.title.clone()));
                if progress.total > 0 {
                    line = line
                        .child(ui::muted(format!("{}/{} tasks done", progress.done, progress.total)).whitespace_nowrap().flex_none())
                        .when(wide, |r| r.child(div().w(px(72.0)).flex_none().child(ui::progress_bar(progress.done, progress.total))));
                }
                let id = x.id.clone();
                let status = div().w(px(132.0)).child(ui::status_control(format!("status-{}", x.id), status_choices.clone(), &x.status, move |s| Message::QuickStatus(id.clone(), s)));
                vx.row(Pane::List, &x.id);
                rows = rows.child(ui::entering(
                    ws,
                    index,
                    ui::list_row(&x.id, line, Message::Select(View::Features, Some(x.id.clone())), active, Some(status.into_any_element())),
                ));
                index += 1;
            }
        }
        vx.scroll_list("features-list", rows).into_any_element()
    };
    super::workspace::list_page(ws, top, body, vx)
}
