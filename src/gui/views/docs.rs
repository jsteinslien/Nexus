//! Docs view: rendered Markdown with in-app links, heading jumps and backlinks.
//!
//! A document is drawn as one Markdown block per section (the text before
//! each top-level heading), each a direct child of the scrolled column, so a
//! `#fragment` link can scroll to the section that starts at its heading.

use std::collections::BTreeMap;

use gpui::prelude::*;
use gpui::{div, px, SharedString};
use gpui_kit::component::text::TextView;

use crate::doclinks;
use crate::gui::icons::{self, Icon};
use crate::gui::state::Workspace;
use crate::gui::task::Pane;
use crate::gui::theme::{self, hsla, Btn};
use crate::gui::ui::{self, El, Vx};
use crate::gui::Message;

/// Splits a Markdown document before each top-level heading. Returns the
/// sections and, for every top-level heading, its GitHub-style slug and the
/// index of the section it starts.
///
/// The headings come from the parsed document, so setext headings, inline
/// code in headings and anything else the parser understands are handled.
/// Link reference definitions are copied into every section so reference
/// links keep working after the split.
pub fn split_sections(source: &str) -> (Vec<String>, Vec<(String, usize)>) {
    let Ok(tree) = markdown::to_mdast(source, &markdown::ParseOptions::gfm()) else {
        return (vec![source.to_string()], Vec::new());
    };
    let Some(children) = tree.children() else {
        return (vec![source.to_string()], Vec::new());
    };
    let mut cuts: Vec<(usize, String)> = Vec::new();
    let mut definitions = String::new();
    for node in children {
        match node {
            markdown::mdast::Node::Heading(h) => {
                if let Some(pos) = &h.position {
                    cuts.push((pos.start.offset, plain_text(node)));
                }
            }
            markdown::mdast::Node::Definition(d) => {
                if let Some(pos) = &d.position {
                    definitions.push('\n');
                    definitions.push_str(&source[pos.start.offset..pos.end.offset]);
                }
            }
            _ => {}
        }
    }
    let mut sections = Vec::new();
    let mut headings = Vec::new();
    let mut slugger = doclinks::Slugger::default();
    let with_definitions = |text: &str| if definitions.is_empty() { text.to_string() } else { format!("{text}\n{definitions}\n") };
    let first = cuts.first().map(|(at, _)| *at).unwrap_or(source.len());
    if !source[..first].trim().is_empty() {
        sections.push(with_definitions(&source[..first]));
    }
    for (i, (at, title)) in cuts.iter().enumerate() {
        let end = cuts.get(i + 1).map(|(next, _)| *next).unwrap_or(source.len());
        headings.push((slugger.slug(title), sections.len()));
        sections.push(with_definitions(&source[*at..end]));
    }
    if sections.is_empty() {
        sections.push(source.to_string());
    }
    (sections, headings)
}

/// The text of a node, without its markup.
fn plain_text(node: &markdown::mdast::Node) -> String {
    use markdown::mdast::Node;
    match node {
        Node::Text(t) => t.value.clone(),
        Node::InlineCode(c) => c.value.clone(),
        Node::InlineMath(m) => m.value.clone(),
        other => other.children().map(|c| c.iter().map(plain_text).collect()).unwrap_or_default(),
    }
}

/// Documents matching the filter, grouped by folder (in display order).
pub fn grouped(ws: &Workspace) -> BTreeMap<String, Vec<&String>> {
    let q = ws.docs_state.query.trim().to_lowercase();
    let mut groups: BTreeMap<String, Vec<&String>> = BTreeMap::new();
    for d in ws.docs.iter().filter(|d| q.is_empty() || d.to_lowercase().contains(&q)) {
        let dir = d.rsplit_once('/').map(|(dir, _)| dir.to_string()).unwrap_or_default();
        groups.entry(dir).or_default().push(d);
    }
    groups
}

/// Markdown with the app's link handling: `on_link` turns a clicked URL into a message.
pub fn markdown_view(id: impl Into<SharedString>, source: &str, item_links: bool) -> TextView {
    let id: SharedString = id.into();
    let view = TextView::markdown(gpui::ElementId::Name(id), source.to_string()).selectable(true);
    if item_links {
        view.on_link_click(|url, _, _, cx| ui::send(Message::ItemLinkClicked(url.to_string()), cx))
    } else {
        view.on_link_click(|url, _, _, cx| ui::send(Message::LinkClicked(url.to_string()), cx))
    }
}

pub fn view(ws: &Workspace, vx: &mut Vx) -> El {
    let groups = grouped(ws);
    let filtered_count: usize = groups.values().map(|v| v.len()).sum();

    let selected = ws.docs_state.current.as_ref().map(|d| d.path.as_str());
    let body: El = if filtered_count == 0 {
        ui::empty_state(if ws.docs.is_empty() { "No Markdown files in this project." } else { "No documents match." }).into_any_element()
    } else {
        let mut rows = ui::col().px(px(8.0));
        for (dir, paths) in groups {
            vx.row(Pane::List, "");
            rows = rows.child(
                div()
                    .w_full()
                    .pt(px(12.0))
                    .pb(px(4.0))
                    .px(px(10.0))
                    .child(ui::path_text(if dir.is_empty() { "Top level".to_string() } else { dir }).text_size(px(11.0)).text_color(hsla(theme::TEXT_MUTED))),
            );
            for p in paths {
                let name = p.rsplit('/').next().unwrap_or(p).to_string();
                vx.row(Pane::List, p);
                rows = rows.child(
                    ui::button_base(gpui::ElementId::Name(format!("doc-{p}").into()), Btn::Row(selected == Some(p.as_str())), Some(Message::OpenDoc(p.clone(), None)))
                        .w_full()
                        .px(px(10.0))
                        .py(px(6.0))
                        .gap(px(8.0))
                        .text_size(px(theme::SIZE_BASE))
                        .child(icons::icon(Icon::File, 14.0, theme::TEXT_MUTED))
                        .child(div().truncate().child(name)),
                );
            }
        }
        vx.scroll_list("docs-list", rows).into_any_element()
    };
    let search = ui::search(vx, "docs-search", "Filter documents", &ws.docs_state.query, Message::DocQuery);
    let list = ui::col()
        .size_full()
        .child(ui::list_header("Documents", filtered_count, vec![search]))
        .child(ui::rule_h())
        .child(div().flex_1().min_h_0().flex().flex_col().child(body))
        .into_any_element();

    let detail = ws.docs_state.current.as_ref().map(|doc| {
        let top = ui::row()
            .gap(px(8.0))
            .pt(px(10.0))
            .pb(px(10.0))
            .pl(px(20.0))
            .pr(px(14.0))
            .child(ui::path_text(doc.path.clone()).flex_1().min_w_0().truncate())
            .child(ui::tip(ui::btn("View source", Some(Message::OpenFile(doc.path.clone(), None))), "Open the Markdown file in the Code view"));

        // Every section is a direct child of the scrolled column (see `split_sections`).
        let mut scroll = ui::col().items_center().py(px(28.0)).px(px(32.0));
        match &doc.error {
            Some(e) => scroll = scroll.child(ui::text(e.clone(), theme::SIZE_BASE, theme::ERROR).w_full().max_w(px(700.0))),
            None => {
                for (i, section) in doc.sections.iter().enumerate() {
                    scroll = scroll.child(div().flex_none().w_full().max_w(px(700.0)).pb(px(10.0)).child(markdown_view(format!("doc-{}-{i}", doc.path), section, false)));
                }
                let backlinks = backlinks(ws, &doc.path);
                if !backlinks.is_empty() {
                    let mut links = ui::col().gap(px(4.0)).child(ui::label("Linked from"));
                    for (kind, id, title) in backlinks {
                        links = links.child(ui::row().gap(px(6.0)).child(ui::muted(kind).w(px(64.0)).flex_none()).child(ui::btn_link(title, Message::OpenItem(id))));
                    }
                    scroll = scroll.child(ui::col().w_full().max_w(px(700.0)).gap(px(10.0)).pt(px(16.0)).child(ui::rule_h()).child(links));
                }
            }
        }
        ui::col().size_full().child(top).child(ui::rule_h()).child(vx.scroll("doc-scroll", scroll).flex_1().min_h_0()).into_any_element()
    });
    // With nothing open, the project's README is one click away.
    let detail = detail.or_else(|| {
        let readme = ws.docs.iter().find(|d| d.eq_ignore_ascii_case("README.md"))?;
        let open = ui::btn(&format!("Open {readme}"), Some(Message::OpenDoc(readme.clone(), None)));
        Some(ui::empty_state_action("Select a document to read it.", open).into_any_element())
    });
    ui::master_detail(ws.list_width, list, detail, "Select a document to read it.").into_any_element()
}

/// Items with a link to `path` (with or without a `#heading`).
fn backlinks(ws: &Workspace, path: &str) -> Vec<(&'static str, String, String)> {
    let linked = |links: &[crate::items::Link]| {
        links.iter().any(|l| {
            matches!(l.link_type, crate::items::LinkType::Doc | crate::items::LinkType::File)
                && l.path.as_deref().is_some_and(|p| doclinks::link_path_candidates(p).iter().any(|c| c == path))
        })
    };
    let mut out = Vec::new();
    for t in &ws.data.tasks {
        if linked(&t.links) {
            out.push(("Task", t.id.clone(), t.title.clone()));
        }
    }
    for f in &ws.data.features {
        if linked(&f.links) {
            out.push(("Feature", f.id.clone(), f.title.clone()));
        }
    }
    for r in &ws.data.roadmap {
        if linked(&r.links) {
            out.push(("Roadmap", r.id.clone(), r.title.clone()));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::split_sections;

    #[test]
    fn splits_before_each_top_level_heading() {
        let (sections, headings) = split_sections("Intro text.\n\n# One\n\nBody [x][ref].\n\nTitle\n=====\n\n## `Code` two\n\n[ref]: https://example.com\n");
        assert_eq!(sections.len(), 4);
        assert!(sections[0].starts_with("Intro"));
        assert!(sections[1].starts_with("# One"));
        assert!(sections[2].starts_with("Title\n==="));
        assert!(sections[3].starts_with("## `Code` two"));
        assert_eq!(headings, vec![("one".to_string(), 1), ("title".to_string(), 2), ("code-two".to_string(), 3)]);
        // Reference definitions travel with every section.
        assert!(sections[1].contains("[ref]: https://example.com"));
    }

    #[test]
    fn a_document_without_headings_is_one_section() {
        let (sections, headings) = split_sections("Just text.");
        assert_eq!(sections, vec!["Just text.".to_string()]);
        assert!(headings.is_empty());
    }
}
