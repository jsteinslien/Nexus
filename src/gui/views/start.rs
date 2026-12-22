use gpui::prelude::*;
use gpui::{div, px};

use crate::gui::state::{StartMode, StartScreen};
use crate::gui::theme::{self, hsla, Btn, Look};
use crate::gui::ui::{self, El, Vx};
use crate::gui::Message;
use crate::gui::icons::{self, Icon};

pub fn view(s: &StartScreen, vx: &mut Vx) -> El {
    let busy = s.form.busy;
    let mut panel = ui::col().gap(px(20.0)).w_full().max_w(px(640.0))
        .child(ui::row().gap(px(12.0))
            .child(div().size(px(32.0)).flex().items_center().justify_center().logo().child("N"))
            .child(ui::semibold("Nexus", 26.0)));

    let choose = |icon: Icon, title: &'static str, mode: StartMode| -> El {
        let msg = busy.is_none().then_some(match mode {
            StartMode::Connect => Message::BrowseConnect,
            _ => Message::StartMode(mode),
        });
        let selected = s.mode == mode;
        ui::button_base(gpui::ElementId::Name(title.into()), Btn::Card(selected), msg)
            .flex_1()
            .min_w_0()
            .h(px(48.0))
            .justify_center()
            .gap(px(8.0))
            .child(icons::icon(icon, 16.0, if selected { theme::ACCENT } else { theme::TEXT_SECONDARY }))
            .child(ui::semibold(title, theme::SIZE_BASE))
            .into_any_element()
    };

    if !s.recent.is_empty() {
        let mut recent = ui::col().gap(px(6.0));
        for p in &s.recent {
            let subtitle = ui::row()
                .gap(px(8.0))
                .child(ui::path_text(p.info.path.clone()).text_size(px(11.0)).text_color(hsla(theme::TEXT_MUTED)))
                .when(p.missing, |r| r.child(ui::text("Not found", 11.0, theme::ERROR)));
            let msg = (!p.missing && busy.is_none()).then(|| Message::OpenRecent(p.info.path.clone()));
            let open = ui::button_base(gpui::ElementId::Name(format!("recent-{}", p.info.path).into()), Btn::Row(false), msg)
                .flex_1()
                .min_w_0()
                .px(px(12.0))
                .py(px(9.0))
                .flex_col()
                .items_start()
                .gap(px(3.0))
                .child(ui::body_text(p.info.name.clone()).max_w_full().truncate())
                .child(subtitle);
            let remove = ui::icon_btn(Icon::Close, "Remove from recent projects", Some(Message::RemoveRecent(p.info.path.clone())));
            recent = recent.child(ui::row().gap(px(4.0)).child(open).child(remove));
        }
        // Returning users come for a recent project: it leads, the choices follow.
        panel = panel.child(ui::label("Recent projects")).child(recent).child(ui::rule_h());
    }

    panel = panel.child(
        ui::row()
            .gap(px(10.0))
            .items_stretch()
            .child(choose(Icon::File, "Open folder", StartMode::Connect))
            .child(choose(Icon::Code, "Clone repository", StartMode::Git))
            .child(choose(Icon::Plus, "New project", StartMode::Create)),
    );

    if let Some(info) = &s.form.pending_init {
        let (heading, detail, action) = match s.form.pending_upgrade_from {
            Some(from) => (
                format!("Upgrade {}?", info.name),
                format!(
                    "Its .nexus/ folder uses format v{from}. Nexus upgrades it to v{} (adds features, roadmap and schemas) and keeps a copy of the old folder in .nexus.bak-v{from}/. Your source files are not changed.",
                    crate::nexus_folder::CURRENT_SCHEMA_VERSION
                ),
                "Upgrade and open",
            ),
            None => (
                format!("Initialize {}?", info.name),
                "This adds a .nexus/ folder (tasks, features, roadmap, schemas). Your source files are not changed.".to_string(),
                "Initialize and open",
            ),
        };
        panel = panel.child(
            ui::col()
                .gap(px(8.0))
                .p(px(14.0))
                .card()
                .child(ui::semibold(heading, 15.0))
                .child(ui::text(detail, theme::SIZE_BASE, theme::TEXT_SECONDARY))
                .child(
                    ui::row()
                        .gap(px(8.0))
                        .child(ui::btn_primary(action, busy.is_none().then_some(Message::ConfirmInitialize)))
                        .child(ui::btn("Cancel", Some(Message::CancelInitialize))),
                ),
        );
    } else {
        match s.mode {
            // Initializing or upgrading: its question (and button) are gone.
            StartMode::Choose | StartMode::Connect if busy.is_some() => panel = panel.child(ui::secondary(busy.unwrap_or_default())),
            StartMode::Choose => {}
            StartMode::Create => {
                let valid = !s.form.name.trim().is_empty() && !s.form.parent.trim().is_empty() && busy.is_none();
                let submit = valid.then_some(Message::CreateProject);
                let name = ui::field_ex(vx, "start-name", "my-project", &s.form.name, Message::StartName, submit.clone(), None);
                let parent = ui::field_ex(vx, "start-parent", "Choose a folder…", &s.form.parent, Message::StartParent, submit.clone(), None);
                panel = panel.child(
                    ui::col()
                        .gap(px(10.0))
                        .child(ui::labeled("Project name", name))
                        .child(ui::labeled("Location", ui::row().gap(px(6.0)).child(div().flex_1().child(parent)).child(ui::btn("Browse…", Some(Message::BrowseParent)))))
                        .child(ui::row().child(ui::btn_primary(busy.unwrap_or("Create project"), submit))),
                );
            }
            StartMode::Connect => {}
            StartMode::Git => {
                let valid = !s.form.git_url.trim().is_empty() && !s.form.parent.trim().is_empty() && !s.form.git_folder.trim().is_empty() && busy.is_none();
                let submit = valid.then_some(Message::CloneGit);
                let url = ui::field_ex(vx, "start-git-url", "git@host:team/repo.git", &s.form.git_url, Message::StartGitUrl, submit.clone(), None);
                let folder = ui::field_ex(vx, "start-git-folder", "repo", &s.form.git_folder, Message::StartGitFolder, submit.clone(), None);
                let parent = ui::field(vx, "start-git-parent", "Choose a folder…", &s.form.parent, Message::StartParent);
                panel = panel.child(
                    ui::col()
                        .gap(px(10.0))
                        .child(ui::labeled("Repository URL (HTTPS or SSH)", url))
                        .child(ui::labeled("Folder name", folder))
                        .child(ui::labeled("Clone into", ui::row().gap(px(6.0)).child(div().flex_1().child(parent)).child(ui::btn("Browse…", Some(Message::BrowseParent)))))
                        .child(ui::row().child(ui::btn_primary(busy.unwrap_or("Clone repository"), submit))),
                );
            }
        }
    }

    let centered = div().min_h_full().w_full().flex_none().flex().items_center().justify_center().p(px(24.0)).child(panel);
    vx.scroll("start-scroll", ui::col().child(centered)).size_full().into_any_element()
}
