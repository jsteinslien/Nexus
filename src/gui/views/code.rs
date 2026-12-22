//! Code view: read-only highlighted source; selecting code offers to create an anchored task.
//!
//! The source viewer is a code editor entity owned by the shell (see
//! `shell::sync_code`), which reports selection changes as `Message::CodeCursor`.

use gpui::prelude::*;
use gpui::{div, px};
use gpui_kit::component::input::Editor;
use gpui_kit::TestSupportExt;

use crate::gui::state::Workspace;
use crate::gui::theme::{self, hsla, Btn, Look};
use crate::gui::ui::{self, El, Vx};
use crate::gui::Message;
use crate::tree_sitter::AnchorPreview;

/// "lines 3–9" for 0-based rows.
fn lines_label(start: usize, end: usize) -> String {
    if start == end {
        format!("line {}", start + 1)
    } else {
        format!("lines {}–{}", start + 1, end + 1)
    }
}

/// Human name for a tree-sitter node kind in the preview.
fn kind_label(node_type: &str) -> &'static str {
    match node_type {
        "function_declaration" | "function_definition" | "function_item" | "generator_function_declaration" | "function_signature"
        | "function_expression" | "arrow_function" | "generator_function" => "function",
        "method_definition" | "method_signature" | "abstract_method_signature" => "method",
        "class_declaration" | "class_definition" | "abstract_class_declaration" | "class_specifier" | "class" => "class",
        "interface_declaration" => "interface",
        "type_alias_declaration" | "type_alias_statement" | "type_item" | "type_definition" | "alias_declaration" => "type",
        "enum_declaration" | "enum_item" | "enum_specifier" => "enum",
        "struct_item" | "struct_specifier" => "struct",
        "union_item" | "union_specifier" => "union",
        "concept_definition" => "concept",
        "namespace_definition" | "internal_module" | "module" => "namespace",
        "impl_item" => "impl",
        "trait_item" => "trait",
        "mod_item" => "module",
        "variable_declarator" | "public_field_definition" | "field_definition" | "assignment" | "assignment_expression" | "pair" | "declaration" => "",
        "const_item" | "static_item" => "constant",
        "macro_definition" | "preproc_def" | "preproc_function_def" => "macro",
        _ => "code",
    }
}

/// The Code view: file tree beside the open file.
pub fn view(ws: &Workspace, vx: &mut Vx) -> El {
    let detail = match &ws.code {
        None => None,
        Some(code) if code.opening => Some(ui::empty_state("Opening…").into_any_element()),
        Some(_) => Some(file_view(ws, vx)),
    };
    let list = super::structure::file_list(ws, vx);
    ui::master_detail(ws.list_width, list, detail, "Pick a file to read it and anchor tasks to its code.").into_any_element()
}

fn file_view(ws: &Workspace, vx: &mut Vx) -> El {
    let Some(code) = &ws.code else { return ui::empty_state("").into_any_element() };

    // Tasks anchored in this file, as chips that open them.
    let anchored = code.anchored_tasks(&ws.data);
    let mut chips = ui::row().gap(px(6.0));
    for t in anchored.iter().take(12) {
        let lost = ws.anchor_ok.get(&t.id) == Some(&false);
        let label = if lost { format!("{} (anchor lost)", t.title) } else { t.title.clone() };
        chips = chips.child(
            ui::button_base(gpui::ElementId::Name(format!("chip-{}", t.id).into()), Btn::Default, Some(Message::OpenItem(t.id.clone())))
                .px(px(9.0))
                .py(px(3.0))
                .child(ui::text(label, theme::SIZE_META, if lost { theme::ERROR } else { theme::TEXT_SECONDARY }).whitespace_nowrap()),
        );
    }
    let supported = crate::tree_sitter::SupportedLanguage::from_path(std::path::Path::new(&code.path))
        != crate::tree_sitter::SupportedLanguage::Unknown;
    let hint = match &code.reanchor {
        Some(_) => "",
        None if code.tree.is_some() => "Select code to create an anchored task",
        None if supported => "Too large to anchor tasks to",
        None => "Plain-text file: select text to create a task",
    };
    // The file name first; its folder gives way when the pane is narrow, and
    // so does the hint. The close button always stays.
    let (dir, name) = match code.path.rsplit_once('/') {
        Some((dir, name)) => (dir.to_string(), name.to_string()),
        None => (String::new(), code.path.clone()),
    };
    let pane = super::workspace::content_width(ws) - ws.list_width - crate::gui::layout::DIVIDER;
    let path = ui::row()
        .gap(px(8.0))
        .min_w_0()
        .flex_shrink(1.0)
        .child(ui::text(name, theme::SIZE_META, theme::TEXT).font_family(theme::mono()).whitespace_nowrap().flex_none())
        .when(!dir.is_empty(), |r| r.child(ui::path_text(dir).text_color(hsla(theme::TEXT_MUTED)).min_w_0().truncate()));
    let top = ui::row()
        .gap(px(12.0))
        .pt(px(8.0))
        .pb(px(8.0))
        .pl(px(20.0))
        .pr(px(12.0))
        .child(path)
        .child(div().id("code-chips").flex_1().min_w_0().overflow_x_scroll().child(chips))
        .when(pane >= 640.0 && !hint.is_empty(), |r| r.child(ui::muted(hint).whitespace_nowrap().flex_none()))
        .child(
            ui::tip(ui::btn("Open in editor", Some(Message::OpenFileInEditor)), format!("Opens line {} in your editor", code.cursor_line + 1))
                .whitespace_nowrap()
                .flex_none()
                .test_support(),
        )
        .child(div().flex_none().child(ui::icon_btn(crate::gui::icons::Icon::Close, "Close file", Some(Message::CloseFile))));

    let mut col = ui::col().size_full().child(top).child(ui::rule_h());

    let reanchor_title = code
        .reanchor
        .as_ref()
        .map(|id| ws.data.tasks.iter().find(|t| &t.id == id).map(|t| t.title.clone()).unwrap_or_else(|| id.clone()));
    // A task that never had an anchor is being anchored for the first time.
    let fresh_anchor = code.reanchor.as_ref().is_some_and(|id| ws.data.tasks.iter().any(|t| &t.id == id && t.anchor.is_none()));
    if let Some(title) = &reanchor_title {
        let note = if fresh_anchor {
            format!("Select the code \"{title}\" belongs to, then click Anchor.")
        } else {
            format!("The code \"{title}\" was anchored to is no longer found. Select its new location and click Re-anchor.")
        };
        col = col.child(
            div().pt(px(10.0)).px(px(14.0)).child(
                ui::row().gap(px(10.0)).px(px(12.0)).py(px(8.0)).notice(theme::Tone::Warning).child(ui::body_text(note).flex_1()).child(ui::btn("Not now", Some(Message::CancelReanchor))),
            ),
        );
    }
    let editor: El = match &vx.ui.code {
        Some(entity) => Editor::new(entity)
            .appearance(false)
            .font_family(theme::mono())
            .text_size(px(theme::SIZE_META))
            .size_full()
            .into_any_element(),
        None => div().into_any_element(),
    };
    col = col.child(div().flex_1().min_h_0().p(px(6.0)).text_color(hsla(theme::TEXT)).child(editor));

    if let Some(form) = &code.create {
        let (summary, warn) = match &form.preview {
            Ok(AnchorPreview::Node { node_type, name, start_line, end_line }) => {
                let what = match (kind_label(node_type), name) {
                    ("", Some(n)) => n.clone(),
                    (k, Some(n)) => format!("{k} {n}"),
                    (k, None) => k.to_string(),
                };
                (format!("Anchors to {what} · {}", lines_label(*start_line, *end_line)), false)
            }
            Ok(AnchorPreview::PlainText) => {
                let lines = form
                    .range
                    .map(|(a, b)| lines_label(code.source[..a].matches('\n').count(), code.source[..b].matches('\n').count()))
                    .unwrap_or_default();
                (format!("Plain-text anchor ({lines}): breaks if lines above it change"), true)
            }
            Err(e) => (e.clone(), true),
        };
        let ready = form.range.is_some() && form.preview.is_ok() && !form.busy;
        let summary = ui::text(summary, theme::SIZE_BASE, if warn { theme::WARNING } else { theme::TEXT_SECONDARY });
        let mut bar = ui::row().gap(px(10.0)).w_full();
        match &reanchor_title {
            Some(title) => {
                bar = bar.child(ui::fill()).child(ui::btn_primary(
                    &match (form.busy, fresh_anchor) {
                        (true, _) => "Anchoring…".to_string(),
                        (false, true) => format!("Anchor \"{}\"", truncate(title, 40)),
                        (false, false) => format!("Re-anchor \"{}\"", truncate(title, 40)),
                    },
                    ready.then_some(Message::CodeCreateSubmit),
                ));
            }
            None => {
                let title = ui::field_ex(vx, "code-create-title", "Task title", &form.title, Message::CodeCreateTitle, Some(Message::CodeCreateSubmit), None);
                bar = bar.child(div().flex_1().child(title)).child(ui::btn_primary(
                    if form.busy { "Creating…" } else { "Create task" },
                    (ready && !form.title.trim().is_empty()).then_some(Message::CodeCreateSubmit),
                ));
            }
        }
        bar = bar.child(ui::btn("Cancel", Some(Message::CodeCreateCancel)));
        col = col.child(ui::rule_h()).child(ui::col().gap(px(8.0)).px(px(20.0)).py(px(12.0)).child(summary).child(bar));
    }
    col.into_any_element()
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(max - 1).collect::<String>())
    }
}

/// The 0-based line `offset` (a byte offset of `text`) is on.
pub fn line_of(text: &str, offset: usize) -> usize {
    text.as_bytes()[..offset.min(text.len())].iter().filter(|b| **b == b'\n').count()
}

/// Byte offset where 0-based line `line` of `text` starts (the end for lines past it).
pub fn line_start(text: &str, line: usize) -> usize {
    if line == 0 {
        return 0;
    }
    text.match_indices('\n').nth(line - 1).map(|(i, _)| i + 1).unwrap_or(text.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_and_offsets() {
        let text = "fn a() {}\r\nfn bé() {}\r\nlast";
        assert_eq!(line_of(text, 0), 0);
        assert_eq!(line_of(text, text.find("fn bé").unwrap()), 1);
        assert_eq!(line_of(text, text.len()), 2);
        assert_eq!(line_start(text, 1), text.find("fn bé").unwrap());
        assert_eq!(line_start(text, 2), text.find("last").unwrap());
        assert_eq!(line_start(text, 9), text.len());
    }

    #[test]
    fn labels() {
        assert_eq!(lines_label(2, 2), "line 3");
        assert_eq!(lines_label(2, 8), "lines 3–9");
        assert_eq!(truncate("abcdef", 4), "abc…");
        assert_eq!(kind_label("function_item"), "function");
        assert_eq!(kind_label("struct_specifier"), "struct");
        assert_eq!(kind_label("preproc_def"), "macro");
    }
}
