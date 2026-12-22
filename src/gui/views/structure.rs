//! The file tree shown as the Code view's list column.

use gpui::prelude::*;
use gpui::{div, px};

use crate::gui::icons::{self, Icon};
use crate::gui::state::Workspace;
use crate::gui::task::Pane;
use crate::gui::theme::{self, Btn};
use crate::gui::ui::{self, El, Vx};
use crate::gui::Message;
use crate::structure::{DirectorySummary, FileSummary};

const INDENT: f32 = 14.0;

/// A file row. `indent` is in pixels; files sit 16px right of their folder's
/// arrow so names line up with folder names.
fn file_row(ws: &Workspace, file: &FileSummary, label: String, indent: f32, vx: &mut Vx) -> El {
    let open = ws.code.as_ref().is_some_and(|c| c.path == file.path);
    vx.row(Pane::List, &file.path);
    ui::button_base(gpui::ElementId::Name(format!("file-{}", file.path).into()), Btn::Row(open), Some(Message::OpenFile(file.path.clone(), None)))
        .w_full()
        .pt(px(4.0))
        .pb(px(4.0))
        .pl(px(10.0 + indent))
        .pr(px(8.0))
        .text_size(px(theme::SIZE_BASE))
        .child(div().truncate().child(label))
        .into_any_element()
}

/// Rows for the contents of `dir` at nesting `depth` (the root's contents are depth 0).
fn dir_rows(ws: &Workspace, dir: &DirectorySummary, depth: usize, out: &mut Vec<El>, vx: &mut Vx) {
    for sub in &dir.subdirectories {
        let open = ws.structure.expanded.contains(&sub.path);
        vx.row(Pane::List, "");
        out.push(
            ui::button_base(gpui::ElementId::Name(format!("dir-{}", sub.path).into()), Btn::Row(false), Some(Message::ToggleDir(sub.path.clone())))
                .w_full()
                .pt(px(4.0))
                .pb(px(4.0))
                .pl(px(10.0 + depth as f32 * INDENT))
                .pr(px(8.0))
                .gap(px(4.0))
                .text_size(px(theme::SIZE_BASE))
                .child(icons::icon(if open { Icon::ChevronDown } else { Icon::ChevronRight }, 12.0, theme::TEXT_MUTED))
                .child(div().truncate().child(sub.name.clone()))
                .into_any_element(),
        );
        if open {
            dir_rows(ws, sub, depth + 1, out, vx);
        }
    }
    for file in &dir.files {
        out.push(file_row(ws, file, file.name.clone(), depth as f32 * INDENT + 16.0, vx));
    }
}

/// Most paths shown while filtering.
const MATCH_LIMIT: usize = 300;

fn matching<'a>(ws: &'a Workspace, query: &str) -> Vec<&'a FileSummary> {
    let mut files = Vec::new();
    if let Some(data) = &ws.structure.data {
        all_files(&data.directories, &mut files);
    }
    files.retain(|f| f.path.to_lowercase().contains(query));
    files
}

/// The files on screen, in display order (for the arrow keys): the expanded
/// part of the tree or, while filtering, the matching paths.
pub fn visible_files(ws: &Workspace) -> Vec<&FileSummary> {
    fn walk<'a>(ws: &'a Workspace, dir: &'a DirectorySummary, out: &mut Vec<&'a FileSummary>) {
        for sub in dir.subdirectories.iter().filter(|d| ws.structure.expanded.contains(&d.path)) {
            walk(ws, sub, out);
        }
        out.extend(&dir.files);
    }
    let q = ws.structure.query.trim().to_lowercase();
    if !q.is_empty() {
        let mut files = matching(ws, &q);
        files.truncate(MATCH_LIMIT);
        return files;
    }
    let mut out = Vec::new();
    for dir in ws.structure.data.iter().flat_map(|d| &d.directories) {
        walk(ws, dir, &mut out);
    }
    out
}

fn all_files<'a>(dirs: &'a [DirectorySummary], out: &mut Vec<&'a FileSummary>) {
    for d in dirs {
        out.extend(d.files.iter());
        all_files(&d.subdirectories, out);
    }
}

/// The list column: filter box and the tree (or, while filtering, matching paths).
pub fn file_list(ws: &Workspace, vx: &mut Vx) -> El {
    let q = ws.structure.query.trim().to_lowercase();
    let mut rows: Vec<El> = Vec::new();
    let mut count = 0;
    let body: El = match (&ws.structure.data, &ws.structure.error) {
        (_, Some(err)) => ui::col()
            .gap(px(10.0))
            .p(px(16.0))
            .items_start()
            .child(ui::text(err.clone(), theme::SIZE_BASE, theme::ERROR))
            .child(ui::btn("Retry", Some(Message::RetryStructure)))
            .into_any_element(),
        (None, None) => ui::empty_state("Reading the project…").into_any_element(),
        (Some(data), None) => {
            let files = matching(ws, &q);
            count = files.len();
            if q.is_empty() {
                for dir in &data.directories {
                    dir_rows(ws, dir, 0, &mut rows, vx);
                }
            } else {
                for f in files.iter().take(MATCH_LIMIT) {
                    rows.push(file_row(ws, f, f.path.clone(), 0.0, vx));
                }
                if count > MATCH_LIMIT {
                    let note = format!("Showing {MATCH_LIMIT} of {count} matches. Type more to narrow them down.");
                    rows.push(div().px(px(10.0)).py(px(8.0)).child(ui::muted(note)).into_any_element());
                }
            }
            if rows.is_empty() {
                ui::empty_state(if q.is_empty() { "No files found." } else { "No file paths match." }).into_any_element()
            } else {
                vx.scroll_list("files-list", ui::col().px(px(8.0)).pb(px(8.0)).children(rows)).into_any_element()
            }
        }
    };
    let search = ui::search(vx, "files-search", "Filter files", &ws.structure.query, Message::FilesQuery);
    ui::col()
        .size_full()
        .child(ui::list_header("Code", count, vec![search]))
        .child(ui::rule_h())
        .child(div().flex_1().min_h_0().flex().flex_col().child(body))
        .into_any_element()
}
