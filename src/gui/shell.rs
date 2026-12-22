//! The GPUI side of the app: one entity that owns [`App`], runs the tasks
//! `update` returns, turns window events and keys into messages and draws
//! the views.

use std::time::Instant;

use gpui::prelude::*;
use gpui::Focusable;
use gpui::{
    canvas, div, px, size, AnyElement, Bounds, ClipboardItem, Context, Entity, KeystrokeEvent, MouseButton, MouseMoveEvent, MouseUpEvent,
    Subscription, Window, WindowBounds, WindowOptions,
};
use gpui_kit::component::input::{EditorState, Position};
use gpui_kit::component::Theme;

use super::icons::NexusAssets;
use super::state::Dialog;
use super::task::{Effect, Field};
use super::theme::{self, hsla};
use super::ui::{self, FieldTarget, UiState, Vx};
use super::{motion, update, views, App, Message, Point, Screen, Shortcut, StartOptions, Task};

pub struct Shell {
    app: App,
    ui: UiState,
    rt: tokio::runtime::Runtime,
    /// Effects that need the window, applied at the next frame.
    pending: Vec<Effect>,
    /// The project the file watcher watches, and the watcher.
    watcher: Option<(String, crate::watcher::ProjectWatcher)>,
    /// The `CodeView::load_id` shown in the code viewer.
    code_load: u64,
    /// The code viewer's last selection and line, as reported (or set) last.
    code_reported: (Option<(usize, usize)>, usize),
    code_sub: Option<Subscription>,
    title: String,
    /// What had focus before a question took over the keyboard.
    focus_before: Option<Option<gpui::FocusHandle>>,
    _subs: Vec<Subscription>,
}

/// Opens the window and runs until the app quits.
pub fn run(options: StartOptions) {
    theme::detect_fonts();
    motion::detect();
    gpui_kit::application().with_assets(NexusAssets).run(move |cx| {
        gpui_kit::init(cx);
        apply_theme(cx);
        let bounds = Bounds::centered(None, size(px(1400.0), px(800.0)), cx);
        let window_options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(960.0), px(640.0))),
            app_id: Some("nexus".into()),
            ..Default::default()
        };
        let options = options.clone();
        gpui_kit::open_window(window_options, cx, move |window, cx| {
            let shell = cx.new(|cx| Shell::new(options, window, cx));
            let weak = shell.downgrade();
            ui::set_dispatch(move |msg, cx| {
                let _ = weak.update(cx, |shell, cx| shell.dispatch(msg, cx));
            });
            shell
        })
        .detach_and_log_err(cx);
    });
}

/// The component library's colors and fonts, set to the Nexus look.
fn apply_theme(cx: &mut gpui::App) {
    Theme::change(gpui_kit::component::ThemeMode::Dark, None, cx);
    Theme::update(cx, |t| {
        t.scrollbar_mode = gpui_kit::component::scroll::ScrollbarMode::Always;
        t.font_family = theme::ui_font();
        t.mono_font_family = theme::mono();
        t.font_size = px(theme::SIZE_BASE);
        t.mono_font_size = px(theme::SIZE_META);
        t.radius = px(theme::RADIUS_CONTROL);
        t.radius_lg = px(theme::RADIUS_PANEL);
        // Line numbers use the app's background, not the library's near-black.
        std::sync::Arc::make_mut(&mut t.highlight_theme).style.editor_gutter_background = Some(hsla(theme::BG));
        let c = &mut t.colors;
        c.background = hsla(theme::BG);
        c.foreground = hsla(theme::TEXT);
        c.muted_foreground = hsla(theme::TEXT_MUTED);
        c.border = hsla(theme::EDGE);
        c.input = hsla(theme::EDGE);
        c.ring = hsla(theme::alpha(theme::ACCENT, 0.6));
        c.primary = hsla(theme::ACCENT);
        c.primary_foreground = hsla(theme::ON_ACCENT);
        c.accent = hsla(theme::SURFACE_ACTIVE);
        c.accent_foreground = hsla(theme::TEXT);
        c.popover = hsla(theme::WINDOW_SOLID);
        c.popover_foreground = hsla(theme::TEXT);
        c.selection = hsla(theme::alpha(theme::ACCENT, 0.35));
        c.caret = hsla(theme::ACCENT_BRIGHT);
        c.link = hsla(theme::LINK);
        c.link_hover = hsla(theme::LINK_BRIGHT);
        c.danger = hsla(theme::ERROR);
        c.warning = hsla(theme::WARNING);
        c.success = hsla(theme::SUCCESS);
        c.list_active = hsla(theme::SURFACE_ACTIVE);
        c.list_hover = hsla(theme::SURFACE_HOVER);
    });
}

impl Shell {
    fn new(options: StartOptions, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().expect("start the background runtime");
        let (app, task) = App::boot_with(options);
        let mut subs = Vec::new();

        // Shortcuts are taken before any input or menu sees the key.
        let weak = cx.entity().downgrade();
        subs.push(cx.intercept_keystrokes(move |event: &KeystrokeEvent, window, cx| {
            let Some(shell) = weak.upgrade() else { return };
            if let Some(shortcut) = shortcut_for(&shell, event, window, cx) {
                cx.stop_propagation();
                ui::send(Message::Key(shortcut), cx);
            }
        }));
        subs.push(cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                this.dispatch(Message::WindowFocused, cx);
            }
        }));
        let weak = cx.entity().downgrade();
        window.on_window_should_close(cx, move |_, cx| {
            let _ = weak.update(cx, |this, cx| this.dispatch(Message::CloseRequested, cx));
            false
        });

        let mut shell = Shell {
            app,
            ui: UiState::default(),
            rt,
            pending: Vec::new(),
            watcher: None,
            code_load: 0,
            code_reported: (None, 0),
            code_sub: None,
            title: String::new(),
            focus_before: None,
            _subs: subs,
        };
        shell.run(task, cx);
        shell
    }

    /// Hands `msg` to `update` and runs what it returns.
    pub fn dispatch(&mut self, msg: Message, cx: &mut Context<Self>) {
        let task = update::update(&mut self.app, msg);
        self.run(task, cx);
        self.sync_watcher(cx);
        cx.notify();
    }

    fn run(&mut self, task: Task, cx: &mut Context<Self>) {
        let (futures, effects) = task.into_parts();
        for future in futures {
            let handle = self.rt.spawn(future);
            cx.spawn(async move |this, cx| {
                if let Ok(msg) = handle.await {
                    let _ = this.update(cx, |this, cx| this.dispatch(msg, cx));
                }
            })
            .detach();
        }
        for effect in effects {
            match effect {
                Effect::Copy(text) => cx.write_to_clipboard(ClipboardItem::new_string(text)),
                Effect::Exit => cx.quit(),
                other => self.pending.push(other),
            }
        }
        if !self.pending.is_empty() {
            cx.notify();
        }
    }

    /// Watches the open project's files (and stops when it closes).
    fn sync_watcher(&mut self, cx: &mut Context<Self>) {
        let path = match &self.app.screen {
            Screen::Workspace(ws) => Some(ws.project.path.clone()),
            Screen::Start(_) => None,
        };
        if self.watcher.as_ref().map(|(p, _)| p) == path.as_ref() {
            return;
        }
        self.watcher = None;
        let Some(path) = path else { return };
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Message>();
        if let Some(w) = update::watch(&path, move |msg| {
            let _ = tx.send(msg);
        }) {
            self.watcher = Some((path, w));
            cx.spawn(async move |this, cx| {
                while let Some(msg) = rx.recv().await {
                    if this.update(cx, |this, cx| this.dispatch(msg, cx)).is_err() {
                        break;
                    }
                }
            })
            .detach();
        }
    }

    /// Shows the open file in the code viewer when another text was loaded,
    /// and drops the viewer when no file is open.
    fn sync_code(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let code = match &self.app.screen {
            Screen::Workspace(ws) => ws.code.as_ref().filter(|c| !c.opening),
            Screen::Start(_) => None,
        };
        let Some(code) = code else {
            self.ui.code = None;
            self.code_sub = None;
            self.code_load = 0;
            return;
        };
        if code.load_id == self.code_load && self.ui.code.is_some() {
            return;
        }
        self.code_load = code.load_id;
        let language = code.language.clone();
        let source = code.source.clone();
        let selection = code.initial_selection.filter(|(a, b)| a <= b && *b <= source.len() && source.is_char_boundary(*a) && source.is_char_boundary(*b));
        let line = selection.map(|(a, _)| views::code::line_of(&source, a)).unwrap_or(code.cursor_line);
        let entity: Entity<EditorState> = cx.new(|cx| {
            let mut state = EditorState::new(window, cx).language(language).line_number(true).soft_wrap(false);
            state.set_value(source.clone(), window, cx);
            state.set_readonly(true, cx);
            let at = views::code::line_start(&source, line);
            state.set_cursor_position(Position { line: line as u32, character: 0 }, window, cx);
            match selection {
                Some((a, b)) => state.set_selected_range(a..b, cx),
                None => state.set_selected_range(at..at, cx),
            }
            state
        });
        self.code_reported = (selection, line);
        self.code_sub = Some(cx.observe(&entity, |this, entity, cx| this.code_changed(&entity, cx)));
        self.ui.code = Some(entity);
    }

    /// Reports the code viewer's selection and cursor line when they changed.
    fn code_changed(&mut self, entity: &Entity<EditorState>, cx: &mut Context<Self>) {
        let state = entity.read(cx);
        let range = state.selected_range();
        let cursor = state.cursor();
        let Screen::Workspace(ws) = &self.app.screen else { return };
        let Some(code) = ws.code.as_ref() else { return };
        let selection = (!range.is_empty()).then_some((range.start, range.end));
        let line = views::code::line_of(&code.source, cursor);
        if (selection, line) != self.code_reported {
            self.code_reported = (selection, line);
            self.dispatch(Message::CodeCursor { selection, line }, cx);
        }
    }

    /// Applies the effects that needed the window, now that this frame's inputs exist.
    fn apply_effects(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for effect in std::mem::take(&mut self.pending) {
            match effect {
                Effect::Focus(Field::Code) => {
                    if let Some(entity) = self.ui.code.clone() {
                        window.defer(cx, move |window, cx| entity.update(cx, |s, cx| s.focus(window, cx)));
                    }
                }
                Effect::Focus(field) => match self.ui.fields.get(&field).cloned() {
                    Some(FieldTarget::Input(entity)) => window.defer(cx, move |window, cx| entity.update(cx, |s, cx| s.focus(window, cx))),
                    Some(FieldTarget::Area(entity)) => window.defer(cx, move |window, cx| entity.update(cx, |s, cx| s.focus(window, cx))),
                    // Not on screen yet (it appears with this frame's state): try again next frame.
                    None if self.ui.fields.is_empty() => self.pending.push(Effect::Focus(field)),
                    None => {}
                },
                Effect::FocusNext => window.defer(cx, |window, cx| window.focus_next(cx)),
                Effect::FocusPrevious => window.defer(cx, |window, cx| window.focus_prev(cx)),
                Effect::Reveal(pane, key) => {
                    if !self.ui.reveal(pane, &key) {
                        self.pending.push(Effect::Reveal(pane, key));
                    }
                    // Rows around the new position are drawn next frame (`LazyRows`).
                    window.request_animation_frame();
                }
                Effect::ScrollTop(pane) => {
                    if let Some(scroll) = self.ui.scroll(pane) {
                        scroll.set_offset(gpui::point(px(0.0), px(0.0)));
                    }
                }
                Effect::DocSection(index) => {
                    if let Some(scroll) = self.ui.jump_handle("doc-scroll") {
                        scroll.scroll_to_top_of_item(index);
                    }
                }
                Effect::Copy(_) | Effect::Exit => {}
            }
        }
    }

    /// While a yes/no question is up, typing must not reach the field behind
    /// it; the field gets its focus back when the question is answered.
    fn sync_question_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let asking = matches!(&self.app.screen, Screen::Workspace(ws) if matches!(ws.dialog, Some(Dialog::DiscardDraft { .. } | Dialog::DeleteItem { .. })));
        if asking && self.focus_before.is_none() {
            self.focus_before = Some(window.focused(cx));
            window.blur(cx);
        } else if !asking {
            if let Some(Some(handle)) = self.focus_before.take() {
                window.focus(&handle, cx);
            }
        }
    }

    /// Follows pointer moves and releases anywhere in the window while a
    /// divider or a board card is held.
    fn drag_tracker(&self) -> Option<AnyElement> {
        let Screen::Workspace(ws) = &self.app.screen else { return None };
        let divider = ws.drag.is_some();
        let card = ws.card_drag.is_some();
        if !divider && !card {
            return None;
        }
        Some(
            canvas(
                |_, _, _| {},
                move |_, _, window, _| {
                    window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                        if phase != gpui::DispatchPhase::Bubble {
                            return;
                        }
                        let (x, y) = (f32::from(event.position.x), f32::from(event.position.y));
                        if divider {
                            ui::send(Message::DragMove(x), cx);
                        }
                        if card {
                            ui::send(Message::CardDragMove(Point::new(x, y)), cx);
                        }
                    });
                    window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                        if phase != gpui::DispatchPhase::Bubble || event.button != MouseButton::Left {
                            return;
                        }
                        if divider {
                            ui::send(Message::DragEnd, cx);
                        }
                        if card {
                            ui::send(Message::CardDrop, cx);
                        }
                    });
                },
            )
            .absolute()
            .size_full()
            .into_any_element(),
        )
    }
}

/// The app shortcut a key press is, if any. Command keys are always taken;
/// Escape, arrows and Tab only while focus is on one of the app's own
/// single-line fields (or nowhere), so menus and editors keep theirs.
fn shortcut_for(shell: &Entity<Shell>, event: &KeystrokeEvent, window: &mut Window, cx: &mut gpui::App) -> Option<Shortcut> {
    let ks = &event.keystroke;
    let m = &ks.modifiers;
    let key = ks.key.as_str();
    if m.secondary(cx) && !m.alt {
        return match key {
            "k" | "p" => Some(Shortcut::Palette),
            "s" => Some(Shortcut::Save),
            "n" => Some(Shortcut::New),
            "f" => Some(Shortcut::Find),
            "q" => Some(Shortcut::Quit),
            "b" => Some(Shortcut::ToggleSidebar),
            "1" | "2" | "3" | "4" | "5" | "6" => key.parse::<usize>().ok().map(|n| Shortcut::View(n - 1)),
            _ => None,
        };
    }
    if m.control || m.alt || m.platform || m.function {
        return None;
    }
    let shell = shell.read(cx);
    let focused = window.focused(cx);
    let single_line = shell.ui.fields.values().any(|t| match t {
        FieldTarget::Input(e) => focused.as_ref() == Some(&e.focus_handle(cx)),
        FieldTarget::Area(_) => false,
    }) || shell.ui.single_line_focused(window, cx);
    let multi_line = shell.ui.multi_line_focused(window, cx);
    let ours = focused.is_none() || single_line || multi_line;
    // Enter opens the item in the window as a page, or answers "Save changes first?".
    let window_open = matches!(&shell.app.screen, Screen::Workspace(ws) if ws.palette.is_none()
        && match &ws.dialog {
            None => ws.window_shown(),
            Some(dialog) => matches!(dialog, Dialog::DiscardDraft { .. }),
        });
    match key {
        "escape" if ours => Some(Shortcut::Escape),
        "up" | "down" if focused.is_none() || single_line => Some(if key == "up" { Shortcut::Up } else { Shortcut::Down }),
        "tab" if focused.is_none() || single_line => Some(if m.shift { Shortcut::FocusPrevious } else { Shortcut::FocusNext }),
        "enter" if focused.is_none() && !m.shift && window_open => Some(Shortcut::Open),
        _ => None,
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Window state the app keeps: its width (pane limits) and title.
        let width = f32::from(window.viewport_size().width);
        if let Screen::Workspace(ws) = &self.app.screen {
            if (ws.window_width - width).abs() > 0.5 {
                let task = update::update(&mut self.app, Message::WindowResized(width));
                self.run(task, cx);
            }
        }
        // Check the last *drawn* time first. Even a slow frame must paint
        // the endpoint after a tween expires, including the final nav position.
        if matches!(&self.app.screen, Screen::Workspace(ws) if ws.anim.window_closing || ws.anim.active(ws.now)) {
            let now = Instant::now();
            let task = update::update(&mut self.app, Message::Frame(now));
            self.run(task, cx);
            if matches!(&self.app.screen, Screen::Workspace(ws) if ws.anim.active(now)) {
                window.request_animation_frame();
            }
        }
        let title = self.app.title();
        if title != self.title {
            window.set_window_title(&title);
            self.title = title;
        }
        self.sync_code(window, cx);
        self.sync_question_focus(window, cx);

        self.ui.begin_frame();
        let root = {
            let mut vx = Vx { window, cx, ui: &mut self.ui };
            views::root(&self.app, &mut vx)
        };
        self.apply_effects(window, cx);
        div().size_full().child(root).children(self.drag_tracker())
    }
}
