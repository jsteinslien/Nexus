//! View functions: state in, GPUI elements out.

pub mod code;
pub mod docs;
pub mod editor;
pub mod features;
pub mod issues;
pub mod overview;
pub mod palette;
pub mod roadmap;
pub mod start;
pub mod structure;
pub mod workspace;

use gpui::prelude::*;
use gpui::{div, px, MouseButton};
use gpui_kit::TestSupportExt;

use super::state::Dialog;
use super::task::Field;
use super::theme::{self, Surface, Look};
use super::ui::{self, El, Vx};
use super::{App, Message, Screen};

pub fn root(app: &App, vx: &mut Vx) -> El {
    let content = match &app.screen {
        Screen::Start(s) => start::view(s, vx),
        Screen::Workspace(ws) => workspace::view(ws, vx),
    };
    let mut layers = div()
        .relative()
        .size_full()
        .bg(theme::hsla(theme::BG))
        .text_color(theme::hsla(theme::TEXT))
        .font_family(theme::ui_font())
        .text_size(px(theme::SIZE_BASE))
        .line_height(ui::line_height())
        .child(div().absolute().inset_0().flex().flex_col().child(content));

    if let Screen::Workspace(ws) = &app.screen {
        match &ws.dialog {
            Some(Dialog::DeleteItem { item, deleted, cleanups }) => layers = layers.child(modal(delete_dialog(item, *deleted, cleanups))),
            Some(Dialog::DiscardDraft { title, .. }) => layers = layers.child(modal(discard_dialog(title))),
            Some(Dialog::EditorCommand { value }) => layers = layers.child(modal(editor_command_dialog(value, vx))),
            None => {}
        }
        if let Some(p) = &ws.palette {
            layers = layers.child(palette::view(ws, p, vx));
        }
    }

    // Notices float at the bottom right: an error stays until dismissed, a
    // toast leaves by itself. There is no banner.
    if app.error.is_some() || app.toast.is_some() {
        let mut notices = ui::col().gap(px(8.0)).items_end();
        if let Some(error) = &app.error {
            notices = notices.child(
                ui::surface(
                    Surface::Menu,
                    div()
                        .flex()
                        .flex_row()
                        .items_start()
                        .gap(px(10.0))
                        .pt(px(8.0))
                        .pb(px(8.0))
                        .pl(px(14.0))
                        .pr(px(8.0))
                        .child(div().pt(px(6.0)).child(ui::dot(theme::ERROR)))
                        .child(ui::body_text(error.clone()).flex_1())
                        .child(ui::btn_ghost("Dismiss", Some(Message::DismissError))),
                )
                .w(px(420.0))
                .occlude(),
            );
        }
        if let Some(toast) = &app.toast {
            notices = notices.child(ui::surface(
                Surface::Menu,
                ui::row().gap(px(10.0)).px(px(14.0)).py(px(9.0)).child(ui::dot(theme::SUCCESS)).child(ui::body_text(toast.text.clone())),
            ));
        }
        layers = layers.child(div().absolute().right(px(20.0)).bottom(px(20.0)).child(notices));
    }
    layers.into_any_element()
}

/// A confirm dialog: a light scrim with a centered dialog; clicks
/// outside the window cancel.
pub fn modal(card: El) -> El {
    div()
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .scrim()
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, _, cx| ui::send(Message::CancelDialog, cx))
        .child(div().on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).child(card))
        .into_any_element()
}

fn dialog(title: String, body: impl IntoElement, width: f32) -> El {
    ui::surface(Surface::Window, ui::col().gap(px(10.0)).w(px(width)).p(px(20.0)).child(ui::semibold(title, 15.0)).child(ui::col().gap(px(10.0)).child(body)))
        .into_any_element()
}

fn buttons(items: Vec<El>) -> gpui::Div {
    ui::row().gap(px(8.0)).child(ui::fill()).children(items)
}

fn editor_command_dialog(value: &str, vx: &mut Vx) -> El {
    let input = ui::field_ex(vx, "editor-command", "code --goto {file}:{line}", value, Message::EditorCommandInput, Some(Message::SaveEditorCommand), Some(Field::EditorCommand));
    dialog(
        "Editor command".to_string(),
        ui::col()
            .gap(px(10.0))
            .child(ui::text(
                "Used by \"Open in editor\". {file} becomes the file's path and {line} the line number. Leave empty for the default (VS Code if installed, otherwise the system's default app).",
                theme::SIZE_BASE,
                theme::TEXT_SECONDARY,
            ))
            .child(input)
            .child(ui::path_text("zed {file}:{line} · subl {file}:{line} · idea --line {line} {file}").text_size(px(11.0)).text_color(theme::hsla(theme::TEXT_MUTED)))
            .child(buttons(vec![
                ui::btn("Cancel", Some(Message::CancelDialog)).into_any_element(),
                ui::btn_primary("Save", Some(Message::SaveEditorCommand)).into_any_element(),
            ])),
        480.0,
    )
}

fn discard_dialog(title: &str) -> El {
    dialog(
        "Save changes first?".to_string(),
        ui::col()
            .gap(px(10.0))
            .child(ui::text(format!("\"{title}\" has changes that are not saved."), theme::SIZE_BASE, theme::TEXT_SECONDARY))
            .child(ui::gap_h(4.0))
            .child(buttons(vec![
                ui::btn("Keep editing", Some(Message::CancelDialog)).into_any_element(),
                ui::btn_danger("Discard changes", Some(Message::ConfirmDiscard)).into_any_element(),
                ui::tip(ui::btn_primary("Save and continue", Some(Message::SaveAndContinue)), "Enter").test_support().into_any_element(),
            ])),
        460.0,
    )
}

fn delete_dialog(item: &crate::plan::Item, deleted: usize, cleanups: &[crate::plan::RefCleanup]) -> El {
    let kind = item.kind();
    let mut desc = format!("\"{}\" will be removed permanently.", item.title());
    if deleted > 1 {
        desc.push_str(&format!(" Its {} subtask(s) are deleted too.", deleted - 1));
    }
    let mut changes = ui::col().gap(px(2.0));
    if !cleanups.is_empty() {
        desc.push_str(&format!(" {} other item(s) refer to it; those references are removed:", cleanups.len()));
        for c in cleanups.iter().take(8) {
            changes = changes.child(ui::secondary(format!("• {} — {}", c.title, c.fields.join(", "))).truncate());
        }
        if cleanups.len() > 8 {
            changes = changes.child(ui::muted(format!("… and {} more", cleanups.len() - 8)));
        }
    }
    dialog(
        format!("Delete {}?", kind.label()),
        ui::col()
            .gap(px(10.0))
            .child(ui::text(desc, theme::SIZE_BASE, theme::TEXT_SECONDARY))
            .child(changes)
            .child(ui::gap_h(4.0))
            .child(buttons(vec![
                ui::btn("Cancel", Some(Message::CancelDialog)).into_any_element(),
                ui::btn_danger(&format!("Delete {}", kind.label()), Some(Message::ConfirmDelete)).into_any_element(),
            ])),
        420.0,
    )
}
