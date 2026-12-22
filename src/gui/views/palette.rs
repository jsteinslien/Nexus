//! Command palette (Ctrl/Cmd+K or +P): fuzzy jump across items, docs and files.

use std::collections::HashSet;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{div, px, MouseButton};
use gpui_kit::component::input::Input;

use crate::gui::icons::{self, Icon};
use crate::gui::state::{PaletteState, View, Workspace};
use crate::gui::task::{Field, Pane};
use crate::gui::theme::{self, hsla, Btn, Surface, Look};
use crate::gui::ui::{self, El, Vx};
use crate::gui::Message;

/// Key of result row `index` (see `Effect::Reveal`).
pub fn row_key(index: usize) -> String {
    format!("palette-{index}")
}

#[derive(Debug, Clone, PartialEq)]
pub enum PaletteAction {
    Go(View),
    Item(String),
    Doc(String),
    File(String),
    Command(Command),
}

/// Actions the palette offers besides jumping somewhere.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    NewIssue,
    NewFeature,
    NewRoadmapItem,
    Search,
    Save,
    CopyContext,
    OpenInEditor,
    Reload,
    ToggleSidebar,
    EditorCommand,
    OpenProject,
    CloseProject,
    Quit,
}

impl Command {
    pub const ALL: [Command; 13] = [
        Command::NewIssue,
        Command::NewFeature,
        Command::NewRoadmapItem,
        Command::Search,
        Command::Save,
        Command::CopyContext,
        Command::OpenInEditor,
        Command::Reload,
        Command::ToggleSidebar,
        Command::EditorCommand,
        Command::OpenProject,
        Command::CloseProject,
        Command::Quit,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Command::NewIssue => "New issue",
            Command::NewFeature => "New feature",
            Command::NewRoadmapItem => "New roadmap item",
            Command::Search => "Search the current list",
            Command::Save => "Save",
            Command::CopyContext => "Copy context of the open item",
            Command::OpenInEditor => "Open in editor",
            Command::Reload => "Reload project data",
            Command::ToggleSidebar => "Toggle sidebar",
            Command::EditorCommand => "Set editor command",
            Command::OpenProject => "Open another project…",
            Command::CloseProject => "Close project",
            Command::Quit => "Quit Nexus",
        }
    }

    pub fn shortcut(self) -> String {
        match self {
            Command::NewIssue => ui::shortcut("N"),
            Command::Search => ui::shortcut("F"),
            Command::Save => ui::shortcut("S"),
            Command::ToggleSidebar => ui::shortcut("B"),
            Command::Quit => ui::shortcut("Q"),
            _ => String::new(),
        }
    }
}

#[derive(Clone)]
pub struct PaletteEntry {
    pub group: String,
    pub title: String,
    pub detail: String,
    pub haystack: String,
    pub action: PaletteAction,
    /// `title` and `haystack` in lower case, ready to be matched on every keystroke.
    search: (String, String),
}

impl PaletteEntry {
    fn new(group: impl Into<String>, title: impl Into<String>, detail: impl Into<String>, haystack: impl Into<String>, action: PaletteAction) -> Self {
        let (title, haystack) = (title.into(), haystack.into());
        let search = (title.to_lowercase(), haystack.to_lowercase());
        PaletteEntry { group: group.into(), title, detail: detail.into(), haystack, action, search }
    }
}

/// Subsequence match score of `q` in `t` (both in lower case); higher is
/// better, `None` means no match.
pub fn fuzzy_score(q: &str, t: &str) -> Option<f32> {
    if q.is_empty() {
        return Some(0.0);
    }
    if let Some(i) = t.find(q) {
        return Some(1000.0 - i as f32 - t.len() as f32 * 0.01);
    }
    let mut score = 0.0;
    let mut chars = t.chars();
    let mut first = true;
    for qc in q.chars() {
        let skipped = chars.position(|c| c == qc)?;
        score += if skipped == 0 && !first { 5.0 } else { 1.0 };
        first = false;
    }
    Some(score)
}

/// `bug` -> `Bug`.
fn sentence(word: &str) -> String {
    ui::status_text(word)
}

fn all_entries(ws: &Workspace) -> Vec<PaletteEntry> {
    let mut out = Vec::new();
    for (i, v) in View::NAV.into_iter().enumerate() {
        out.push(PaletteEntry::new("Go to", v.label(), ui::shortcut(&(i + 1).to_string()), "", PaletteAction::Go(v)));
    }
    for c in Command::ALL {
        out.push(PaletteEntry::new("Command", c.label(), c.shortcut(), "", PaletteAction::Command(c)));
    }
    for t in &ws.data.tasks {
        let hay = format!("{} {}", t.id, t.summary);
        out.push(PaletteEntry::new(sentence(&t.kind), &t.title, ui::status_text(&t.status.0), hay, PaletteAction::Item(t.id.clone())));
    }
    for f in &ws.data.features {
        let hay = format!("{} {}", f.id, f.summary);
        out.push(PaletteEntry::new("Feature", &f.title, ui::status_text(&f.status), hay, PaletteAction::Item(f.id.clone())));
    }
    for r in &ws.data.roadmap {
        out.push(PaletteEntry::new(sentence(&r.kind), &r.title, ui::status_text(&r.status), &r.id, PaletteAction::Item(r.id.clone())));
    }
    for d in &ws.docs {
        out.push(PaletteEntry::new("Doc", d.rsplit('/').next().unwrap_or(d), d, d, PaletteAction::Doc(d.clone())));
    }
    if let Some(structure) = &ws.structure.data {
        fn walk(dirs: &[crate::structure::DirectorySummary], docs: &HashSet<&str>, out: &mut Vec<PaletteEntry>) {
            for d in dirs {
                // Documents are listed above; "View source" opens their text.
                for f in d.files.iter().filter(|f| !docs.contains(f.path.as_str())) {
                    out.push(PaletteEntry::new("File", &f.name, &f.path, &f.path, PaletteAction::File(f.path.clone())));
                }
                walk(&d.subdirectories, docs, out);
            }
        }
        let docs: HashSet<&str> = ws.docs.iter().map(String::as_str).collect();
        walk(&structure.directories, &docs, &mut out);
    }
    out
}

/// Most results the palette shows.
const LIMIT: usize = 60;

/// A palette with everything it can jump to, gathered once.
pub fn open(ws: &Workspace) -> PaletteState {
    let mut p = PaletteState { query: String::new(), selected: 0, entries: all_entries(ws), matches: Vec::new() };
    refilter(&mut p);
    p
}

/// Gathers the entries again (the project data changed while the palette was open).
pub fn refresh(ws: &mut Workspace) {
    let Some(entries) = ws.palette.as_ref().map(|_| all_entries(ws)) else { return };
    if let Some(p) = &mut ws.palette {
        p.entries = entries;
        refilter(p);
        p.selected = p.selected.min(p.matches.len().saturating_sub(1));
    }
}

/// Scores the entries against the query: best first, at most [`LIMIT`].
pub fn refilter(p: &mut PaletteState) {
    let q = p.query.trim().to_lowercase();
    if q.is_empty() {
        p.matches = (0..p.entries.len().min(LIMIT)).collect();
        return;
    }
    let mut scored: Vec<(f32, usize)> = p
        .entries
        .iter()
        .enumerate()
        .filter_map(|(i, e)| {
            let by_title = fuzzy_score(&q, &e.search.0);
            let by_hay = fuzzy_score(&q, &e.search.1).map(|s| s - 200.0);
            by_title.into_iter().chain(by_hay).fold(None, |a: Option<f32>, s| Some(a.map_or(s, |x| x.max(s)))).map(|s| (s, i))
        })
        .collect();
    scored.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    p.matches = scored.into_iter().take(LIMIT).map(|(_, i)| i).collect();
}

/// Entries matching the current query, best first (at most 60).
pub fn palette_actions(ws: &Workspace) -> Vec<&PaletteEntry> {
    let Some(p) = &ws.palette else { return Vec::new() };
    p.matches.iter().filter_map(|i| p.entries.get(*i)).collect()
}

/// Height of one result row; fixed so the highlight can slide between rows.
const ROW: f32 = 34.0;

pub fn view(ws: &Workspace, p: &PaletteState, vx: &mut Vx) -> El {
    let results = palette_actions(ws);
    let mut list = ui::col().relative().p(px(6.0)).pr(px(14.0));
    if results.is_empty() {
        list = list.child(div().p(px(20.0)).flex().justify_center().child(ui::muted("No matches")));
    }
    for (i, e) in results.iter().enumerate() {
        let active = i == p.selected;
        vx.row(Pane::Palette, &row_key(i));
        list = list.child(
            // The selection highlight is a separate layer that slides.
            ui::button_base(gpui::ElementId::Name(format!("palette-row-{i}").into()), Btn::Nav(active), Some(Message::PaletteRunIndex(i)))
                .w_full()
                .h(px(ROW))
                .flex_none()
                .px(px(12.0))
                .gap(px(10.0))
                .text_size(px(theme::SIZE_BASE))
                .child(ui::muted(e.group.clone()).w(px(78.0)).flex_none().truncate())
                .child(ui::line(e.title.clone()))
                .child(ui::path_text(e.detail.clone()).text_size(px(11.0)).text_color(hsla(theme::TEXT_MUTED)).whitespace_nowrap().flex_none()),
        );
    }
    if !results.is_empty() {
        // Last, so the rows keep their indices among the scrolled children.
        list = list.child(div().absolute().left(px(6.0)).right(px(6.0)).top(px(6.0 + ws.anim.palette_row.value(ws.now) * ROW)).h(px(ROW)).nav_highlight());
    }
    let input = vx.input("palette", "Jump to an issue, feature, doc or file, or run a command…", &p.query, Rc::new(Message::PaletteQuery), Some(Message::PaletteRun));
    vx.ui.fields.insert(Field::Palette, ui::FieldTarget::Input(input.clone()));
    let presence = ws.anim.palette.value(ws.now);
    let card = ui::surface_at(
        Surface::Window,
        presence,
        ui::col()
            .w(px(600.0))
            .child(
                ui::row()
                    .gap(px(10.0))
                    .px(px(16.0))
                    .py(px(10.0))
                    .child(icons::icon(Icon::Search, 16.0, theme::TEXT_MUTED))
                    .child(div().flex_1().child(Input::new(&input).appearance(false).text_size(px(15.0)))),
            )
            .child(ui::rule_h())
            // Capped here (not on the card) so the hint line below always shows.
            .child(vx.scroll("palette-scroll", list).max_h(px(380.0)))
            .child(ui::rule_h())
            .child(div().px(px(16.0)).py(px(8.0)).child(ui::muted("↑↓ move  ·  Enter open  ·  Esc close"))),
    )
    .opacity(presence)
    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());

    // Floats over the page without dimming it; a press outside closes it.
    div()
        .absolute()
        .inset_0()
        .occlude()
        .flex()
        .justify_center()
        .items_start()
        .pt(px(90.0))
        .on_mouse_down(MouseButton::Left, |_, _, cx| ui::send(Message::ClosePalette, cx))
        .child(card)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fuzzy_prefers_substring_then_subsequence() {
        assert!(fuzzy_score("orph", "orphan feature").unwrap() > fuzzy_score("ofe", "orphan feature").unwrap());
        assert!(fuzzy_score("zzz", "orphan").is_none());
        // Letters that follow each other count for more than scattered ones.
        assert!(fuzzy_score("xab", "x-ab").unwrap() > fuzzy_score("xab", "x-a-b").unwrap());
        assert_eq!(fuzzy_score("", "anything"), Some(0.0));
    }
}
