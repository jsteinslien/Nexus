//! Small reusable widgets shared by the views, and the view context.
//!
//! Views are functions from state to GPUI elements. They get a [`Vx`]: the
//! window and app (to create text inputs) plus [`UiState`], the shell's
//! UI-only state (text input entities, scroll handles, row indices). Clicks
//! become [`Message`]s through [`send`], so a view never needs the shell.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::rc::Rc;
use std::time::Instant;

use gpui::prelude::*;
use gpui::Focusable;
use gpui::{
    div, px, relative, AnyElement, CursorStyle, Div, ElementId, Entity, FontWeight, Interactivity, MouseButton, ScrollHandle, SharedString,
    Stateful, StyleRefinement, Subscription, Window,
};
use gpui_kit::base::InteractiveElementExt;
use gpui_kit::base::input::{InputBaseState, InputModeKind};
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::scroll::{Scrollbar, ScrollbarMode};
use gpui_kit::component::Selectable;
use gpui_kit::TestSupportExt;

use super::icons::{self, Icon};
use super::motion;
use super::task::{Field, Pane};
use super::theme::{self, hsla, Btn, BtnLook, BtnState, Color, Look, Surface, Tone};
use super::{EdMsg, Message};

pub type El = AnyElement;

// ---- dispatch ------------------------------------------------------------------

type Dispatch = Rc<dyn Fn(Message, &mut gpui::App)>;

thread_local! {
    static DISPATCH: RefCell<Option<Dispatch>> = const { RefCell::new(None) };
}

/// Installs where [`send`] delivers messages (the shell, at startup).
pub fn set_dispatch(f: impl Fn(Message, &mut gpui::App) + 'static) {
    DISPATCH.with(|d| *d.borrow_mut() = Some(Rc::new(f)));
}

/// Hands `msg` to the app once the current event is done.
pub fn send(msg: Message, cx: &mut gpui::App) {
    if let Some(f) = DISPATCH.with(|d| d.borrow().clone()) {
        cx.defer(move |cx| f(msg, cx));
    }
}

/// A stable element id from a label and the message a control sends.
pub fn auto_id(label: &str, msg: &Option<Message>) -> ElementId {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    label.hash(&mut h);
    format!("{msg:?}").hash(&mut h);
    ElementId::Integer(h.finish())
}

// ---- view context ----------------------------------------------------------------

type OnChange = Rc<dyn Fn(String) -> Message>;

#[derive(Default)]
struct Handlers {
    change: Option<OnChange>,
    submit: Option<Message>,
}

struct Slot<M: InputModeKind> {
    entity: Entity<InputBaseState<M>>,
    handlers: Rc<RefCell<Handlers>>,
    _sub: Subscription,
}

/// What a [`Field`] focuses this frame.
#[derive(Clone)]
pub enum FieldTarget {
    Input(Entity<InputState>),
    Area(Entity<TextareaState>),
}

/// The shell's UI-only state.
#[derive(Default)]
pub struct UiState {
    inputs: HashMap<String, Slot<gpui_kit::component::input::InputMode>>,
    areas: HashMap<String, Slot<gpui_kit::component::input::TextareaMode>>,
    /// Which input each field is this frame (rebuilt every frame).
    pub fields: HashMap<Field, FieldTarget>,
    /// The keys of the direct children of each tracked scroll area, in order (rebuilt every frame).
    pub rows: HashMap<Pane, Vec<String>>,
    scrolls: HashMap<&'static str, Rc<ScrollArea>>,
    list_scroll: Option<&'static str>,
    /// The Code view's source viewer (owned by the shell).
    pub code: Option<Entity<gpui_kit::component::input::EditorState>>,
}

impl UiState {
    /// Forgets what the previous frame registered.
    pub fn begin_frame(&mut self) {
        self.fields.clear();
        self.rows.clear();
        for area in self.scrolls.values() {
            area.places.borrow_mut().clear();
        }
        self.list_scroll = None;
    }

    pub fn row_index(&self, pane: Pane, key: &str) -> Option<usize> {
        self.rows.get(&pane)?.iter().position(|k| k == key)
    }

    /// Whether one of the app's single-line inputs has focus.
    pub fn single_line_focused(&self, window: &Window, cx: &gpui::App) -> bool {
        self.inputs.values().any(|s| s.entity.read(cx).focus_handle(cx).is_focused(window))
    }

    /// Whether one of the app's multi-line inputs (or the code viewer) has focus.
    pub fn multi_line_focused(&self, window: &Window, cx: &gpui::App) -> bool {
        self.areas.values().any(|s| s.entity.read(cx).focus_handle(cx).is_focused(window))
            || self.code.as_ref().is_some_and(|c| c.read(cx).focus_handle(cx).is_focused(window))
    }

    /// Explicit jumps supersede any unfinished wheel movement.
    pub fn jump_handle(&self, id: &str) -> Option<&ScrollHandle> {
        let area = self.scrolls.get(id)?;
        area.wheel.set(None);
        Some(&area.handle)
    }

    /// Scrolls `key` of the list into view. `false`: its place was only an
    /// estimate, so ask again on the next frame.
    pub fn reveal(&self, pane: Pane, key: &str) -> bool {
        let Some(handle) = self.scroll(pane) else { return true };
        if let Some(index) = self.row_index(pane, key) {
            handle.scroll_to_item(index);
            return true;
        }
        // Rows in columns (the board) are not direct children of the scroll area.
        let Some(area) = self.list_scroll.and_then(|id| self.scrolls.get(id)) else { return true };
        let Some((top, height)) = area.places.borrow().get(key).copied() else { return true };
        let (offset, view) = (handle.offset(), f32::from(handle.bounds().size.height));
        let shown = -f32::from(offset.y);
        let to = if top < shown || height > view { top } else { shown.max(top + height - view) };
        handle.set_offset(gpui::point(offset.x, px(-to)));
        area.heights.borrow().contains_key(key)
    }

    pub fn scroll(&self, pane: Pane) -> Option<&ScrollHandle> {
        self.jump_handle(match pane {
            Pane::List => self.list_scroll?,
            Pane::Palette => "palette-scroll",
        })
    }
}

/// What a view draws with.
pub struct Vx<'a> {
    pub window: &'a mut Window,
    pub cx: &'a mut gpui::App,
    pub ui: &'a mut UiState,
}

impl Vx<'_> {
    /// Notes the key of the next direct child of `pane`'s scroll area.
    pub fn row(&mut self, pane: Pane, key: &str) {
        self.ui.rows.entry(pane).or_default().push(key.to_string());
    }

    /// The single-line input `key`, created on first use, showing `value`.
    pub fn input(&mut self, key: &str, placeholder: &str, value: &str, on_change: OnChange, submit: Option<Message>) -> Entity<InputState> {
        let window = &mut *self.window;
        let slot = self.ui.inputs.entry(key.to_string()).or_insert_with(|| {
            let placeholder = SharedString::from(placeholder.to_string());
            let entity = self.cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
            make_slot(entity, self.cx)
        });
        *slot.handlers.borrow_mut() = Handlers { change: Some(on_change), submit };
        let entity = slot.entity.clone();
        // A single-line input drops line breaks and tabs (a hand-written title
        // can have them). Comparing with the raw text would set it again on
        // every frame, throwing the cursor to the end each time.
        if value.contains(['\n', '\r', '\t']) {
            sync_value(&entity, &single_line(value), self.window, self.cx);
        } else {
            sync_value(&entity, value, self.window, self.cx);
        }
        entity
    }

    /// The multi-line input `key`, created on first use, showing `value`.
    pub fn area(&mut self, key: &str, placeholder: &str, value: &str, on_change: OnChange) -> Entity<TextareaState> {
        let window = &mut *self.window;
        let slot = self.ui.areas.entry(key.to_string()).or_insert_with(|| {
            let placeholder = SharedString::from(placeholder.to_string());
            let entity = self.cx.new(|cx| TextareaState::new(window, cx).auto_grow(8, 400).placeholder(placeholder));
            make_slot(entity, self.cx)
        });
        *slot.handlers.borrow_mut() = Handlers { change: Some(on_change), submit: None };
        let entity = slot.entity.clone();
        sync_value(&entity, value, self.window, self.cx);
        entity
    }
}

/// `text` on one line: each run of line breaks and tabs becomes a space.
fn single_line(text: &str) -> String {
    text.split(['\n', '\r', '\t']).filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" ")
}

fn make_slot<M: InputModeKind + 'static>(entity: Entity<InputBaseState<M>>, cx: &mut gpui::App) -> Slot<M> {
    let handlers: Rc<RefCell<Handlers>> = Rc::default();
    let sub = cx.subscribe(&entity, {
        let handlers = handlers.clone();
        move |entity, event: &InputEvent, cx| match event {
            InputEvent::Change => {
                let value = entity.read(cx).value().to_string();
                let change = handlers.borrow().change.clone();
                if let Some(f) = change {
                    send(f(value), cx);
                }
            }
            InputEvent::PressEnter { .. } => {
                let submit = handlers.borrow().submit.clone();
                if let Some(m) = submit {
                    send(m, cx);
                }
            }
            _ => {}
        }
    });
    Slot { entity, handlers, _sub: sub }
}

#[cfg(test)]
thread_local! {
    /// How often [`sync_value`] replaced an input's text.
    pub(super) static VALUE_SYNCS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Puts `value` into the input when the app's state moved away from what it shows.
fn sync_value<M: InputModeKind + 'static>(entity: &Entity<InputBaseState<M>>, value: &str, window: &mut Window, cx: &mut gpui::App) {
    if entity.read(cx).value().as_ref() != value {
        #[cfg(test)]
        VALUE_SYNCS.set(VALUE_SYNCS.get() + 1);
        let value = value.to_string();
        entity.update(cx, |s, cx| {
            s.set_value(value.clone(), window, cx);
            // Keep typing at the end, as a fresh field would.
            let end = value.len();
            s.set_selected_range(end..end, cx);
        });
    }
}

// ---- text ----------------------------------------------------------------------

pub fn text(s: impl Into<SharedString>, size: f32, color: Color) -> Div {
    div().text_size(px(size)).text_color(hsla(color)).child(s.into())
}

/// Small field/section label, sentence case (no tracked all-caps).
pub fn label(s: impl Into<SharedString>) -> Div {
    text(s, theme::SIZE_META, theme::TEXT_MUTED)
}

pub fn muted(s: impl Into<SharedString>) -> Div {
    text(s, theme::SIZE_META, theme::TEXT_MUTED)
}

pub fn secondary(s: impl Into<SharedString>) -> Div {
    text(s, theme::SIZE_META, theme::TEXT_SECONDARY)
}

pub fn body_text(s: impl Into<SharedString>) -> Div {
    text(s, theme::SIZE_BASE, theme::TEXT)
}

pub fn semibold(s: impl Into<SharedString>, size: f32) -> Div {
    text(s, size, theme::TEXT).font_weight(FontWeight::SEMIBOLD)
}

/// A single line of text that fills the space left and is cut off at its
/// edge instead of running into what follows.
pub fn line(s: impl Into<SharedString>) -> Div {
    body_text(s).flex_1().min_w_0().truncate()
}

/// An item id as it is shown: monospace, short ids in capitals (`ISS-01`).
pub fn id_text(id: &str) -> Div {
    let shown = if id.len() <= 12 { id.to_uppercase() } else { id.to_string() };
    text(shown, 11.0, theme::TEXT_MUTED).font_family(theme::mono()).whitespace_nowrap().flex_none()
}

/// A file path or other literal: monospace.
pub fn path_text(path: impl Into<SharedString>) -> Div {
    text(path, theme::SIZE_META, theme::TEXT_SECONDARY).font_family(theme::mono())
}

// ---- layout --------------------------------------------------------------------

pub fn row() -> Div {
    div().flex().flex_row().items_center()
}

pub fn col() -> Div {
    div().flex().flex_col()
}

/// Takes the space left in a row or column.
pub fn fill() -> Div {
    div().flex_1()
}

pub fn gap_w(w: f32) -> Div {
    div().w(px(w)).flex_none()
}

pub fn gap_h(h: f32) -> Div {
    div().h(px(h)).flex_none()
}

// ---- surfaces ------------------------------------------------------------------

pub fn surface(kind: Surface, content: impl IntoElement) -> Div {
    surface_at(kind, 1.0, content)
}

pub fn surface_at(kind: Surface, presence: f32, content: impl IntoElement) -> Div {
    div().relative().surface(kind, presence).child(content)
}

pub fn rule_h() -> Div {
    div().w_full().h(px(1.0)).flex_none().fill(theme::DIVIDER)
}

pub fn rule_v() -> Div {
    div().w(px(1.0)).h_full().flex_none().fill(theme::DIVIDER)
}

pub fn badge(s: impl Into<SharedString>, tone: Tone) -> Div {
    div().flex_none().px(px(6.0)).py(px(1.0)).text_size(px(11.0)).badge(tone).child(s.into())
}

pub fn dot(color: Color) -> Div {
    div().size(px(7.0)).flex_none().fill(color).rounded_full()
}

// ---- buttons -------------------------------------------------------------------

fn apply<S: Styled>(s: S, l: BtnLook) -> S {
    s.text_color(hsla(l.fg))
        .border_1()
        .border_color(hsla(l.border))
        .rounded(px(l.radius))
        .bg(hsla(l.bg.unwrap_or(Color::TRANSPARENT)))
}

pub fn apply_refinement(s: StyleRefinement, l: BtnLook) -> StyleRefinement {
    apply(s, l)
}

/// A clickable surface in the look of `kind`; disabled without a message.
pub fn button_base(id: impl Into<ElementId>, kind: Btn, on_press: Option<Message>) -> Stateful<Div> {
    let state = if on_press.is_some() { BtnState::Active } else { BtnState::Disabled };
    let base = apply(div().id(id).flex().flex_row().items_center().flex_none(), theme::button(kind, state));
    match on_press {
        Some(m) => {
            let hovered = theme::button(kind, BtnState::Hovered);
            let pressed = theme::button(kind, BtnState::Pressed);
            base.cursor_pointer()
                .hover(move |s| apply_refinement(s, hovered))
                .active(move |s| apply_refinement(s, pressed))
                .on_click(move |_, _, cx| send(m.clone(), cx))
        }
        None => base,
    }
}

/// A button with a text label.
pub fn btn_kind(kind: Btn, label: &str, on_press: Option<Message>) -> Stateful<Div> {
    let (x, y) = match kind {
        Btn::Primary => (12.0, 5.0),
        Btn::Ghost => (9.0, 5.0),
        Btn::Link => (2.0, 1.0),
        _ => (11.0, 5.0),
    };
    button_base(auto_id(label, &on_press), kind, on_press)
        .px(px(x))
        .py(px(y))
        .text_size(px(theme::SIZE_BASE))
        .whitespace_nowrap()
        .child(label.to_string())
}

pub fn btn(label: &str, on_press: Option<Message>) -> Stateful<Div> {
    btn_kind(Btn::Default, label, on_press)
}

pub fn btn_primary(label: &str, on_press: Option<Message>) -> Stateful<Div> {
    btn_kind(Btn::Primary, label, on_press)
}

/// Accent button with a leading icon (`+ New issue`).
pub fn btn_primary_icon(icon: Icon, label: &str, on_press: Option<Message>) -> Stateful<Div> {
    button_base(auto_id(label, &on_press), Btn::Primary, on_press)
        .px(px(12.0))
        .py(px(5.0))
        .gap(px(6.0))
        .text_size(px(theme::SIZE_BASE))
        .whitespace_nowrap()
        .child(icons::icon(icon, 14.0, theme::ON_ACCENT))
        .child(label.to_string())
}

pub fn btn_danger(label: &str, on_press: Option<Message>) -> Stateful<Div> {
    btn_kind(Btn::Danger, label, on_press)
}

pub fn btn_ghost(label: &str, on_press: Option<Message>) -> Stateful<Div> {
    btn_kind(Btn::Ghost, label, on_press)
}

pub fn btn_link(label: impl Into<String>, on_press: Message) -> Stateful<Div> {
    btn_kind(Btn::Link, &label.into(), Some(on_press))
}

/// An icon-only button; `name` is what it does, shown as its tooltip.
pub fn icon_btn(icon: Icon, name: &str, on_press: Option<Message>) -> Stateful<Div> {
    let b = button_base(auto_id(name, &on_press), Btn::Ghost, on_press).size(px(28.0)).justify_center().child(icons::icon(icon, 16.0, theme::TEXT_SECONDARY));
    tip(b, name)
}

/// One entry of a floating menu.
pub fn menu_item(label: &str, tone: Tone, on_press: Option<Message>) -> Stateful<Div> {
    let enabled = on_press.is_some();
    let color = match tone {
        Tone::Error => theme::ERROR,
        _ if enabled => theme::TEXT,
        _ => theme::alpha(theme::TEXT_MUTED, 0.6),
    };
    button_base(auto_id(label, &on_press), Btn::Row(false), on_press).w_full().px(px(10.0)).py(px(6.0)).text_size(px(theme::SIZE_BASE)).child(text(label.to_string(), theme::SIZE_BASE, color))
}

/// Shows `hint` while the pointer rests on `content`.
pub fn tip(content: Stateful<Div>, hint: impl Into<SharedString>) -> Stateful<Div> {
    let hint: SharedString = hint.into();
    content.tooltip(move |window, cx| Tooltip::new(hint.clone()).build(window, cx))
}

// ---- fields --------------------------------------------------------------------

/// The look of the app's text fields on an input element.
fn field_look<E: Styled>(e: E) -> E {
    e.text_size(px(theme::SIZE_BASE)).bg(hsla(theme::SURFACE_INSET)).border_color(hsla(theme::EDGE)).rounded(px(theme::RADIUS_CONTROL))
}

/// Plain text field. `key` names the field across frames; it must be unique on screen.
pub fn field(vx: &mut Vx, key: &str, placeholder: &str, value: &str, on_change: impl Fn(String) -> Message + 'static) -> El {
    field_ex(vx, key, placeholder, value, on_change, None, None)
}

/// A text field that sends `submit` on Enter and that `tag` focuses.
pub fn field_ex(
    vx: &mut Vx,
    key: &str,
    placeholder: &str,
    value: &str,
    on_change: impl Fn(String) -> Message + 'static,
    submit: Option<Message>,
    tag: Option<Field>,
) -> El {
    let entity = vx.input(key, placeholder, value, Rc::new(on_change), submit);
    if let Some(tag) = tag {
        vx.ui.fields.insert(tag, FieldTarget::Input(entity.clone()));
    }
    field_look(Input::new(&entity).id(ElementId::Name(SharedString::from(key.to_string())))).w_full().into_any_element()
}

/// A multi-line text field that grows with its text.
pub fn area(vx: &mut Vx, key: &str, placeholder: &str, value: &str, on_change: impl Fn(String) -> Message + 'static, tag: Option<Field>) -> El {
    let entity = vx.area(key, placeholder, value, Rc::new(on_change));
    if let Some(tag) = tag {
        vx.ui.fields.insert(tag, FieldTarget::Area(entity.clone()));
    }
    field_look(Textarea::new(&entity)).w_full().into_any_element()
}

/// A bare single-line input (no box): the title of the item window.
pub fn bare_input(vx: &mut Vx, key: &str, placeholder: &str, value: &str, size: f32, on_change: impl Fn(String) -> Message + 'static) -> El {
    let entity = vx.input(key, placeholder, value, Rc::new(on_change), None);
    // The input's line and control heights are sized for body text, which
    // would clip the descenders of a large title. (`Input::h` only applies to
    // multi-line inputs, hence the explicit `Styled::h`.)
    let line = (size * 1.3).ceil();
    // No inner padding: the text lines up with the text around it.
    let input = Input::new(&entity).appearance(false).text_size(px(size)).font_weight(FontWeight::SEMIBOLD).w_full().px(px(0.0)).line_height(px(line));
    Styled::h(input, px(line + 8.0)).into_any_element()
}

/// A labelled form control (label above).
pub fn labeled(name: &str, control: impl IntoElement) -> Div {
    col().gap(px(4.0)).child(label(name.to_string())).child(control)
}

/// A property line: the label at the left, its value beside it.
pub fn prop(name: &str, value: impl IntoElement) -> Div {
    div().flex().flex_row().items_start().child(label(name.to_string()).w(px(78.0)).flex_none().pt(px(5.0))).child(div().flex_1().min_w_0().child(value))
}

/// Heading of a group of properties.
pub fn group_title(title: &str) -> Div {
    text(title.to_string(), 11.0, theme::TEXT_SECONDARY).font_weight(FontWeight::SEMIBOLD)
}

// ---- pickers -------------------------------------------------------------------

/// A pick-list trigger: any content, styled as a button, that opens a menu.
#[derive(IntoElement)]
pub struct Trigger {
    base: Stateful<Div>,
    selected: bool,
}

impl Styled for Trigger {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl InteractiveElement for Trigger {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.base.interactivity()
    }
}

impl Selectable for Trigger {
    fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    fn is_selected(&self) -> bool {
        self.selected
    }
}

impl RenderOnce for Trigger {
    fn render(self, _: &mut Window, _: &mut gpui::App) -> impl IntoElement {
        let open = self.selected;
        self.base.when(open, |b| b.bg(hsla(theme::SURFACE_ACTIVE))).test_support()
    }
}

impl DropdownMenu for Trigger {}

/// A pick list: `content` is what the closed picker shows; `options` are
/// (value, label) pairs; `on_select` gets the value picked.
pub fn picker(
    id: impl Into<SharedString>,
    kind: Btn,
    content: impl IntoElement,
    options: Vec<(String, String)>,
    selected: &str,
    on_select: impl Fn(String) -> Message + 'static,
) -> El {
    let id: SharedString = id.into();
    let active = theme::button(kind, BtnState::Active);
    let hovered = theme::button(kind, BtnState::Hovered);
    let base = apply(div().id(ElementId::Name(id.clone())).flex().flex_row().items_center().flex_none().cursor_pointer(), active)
        .hover(move |s| apply_refinement(s, hovered))
        .text_size(px(theme::SIZE_BASE))
        .child(content);
    let on_select: OnChange = Rc::new(on_select);
    let selected = selected.to_string();
    Trigger { base, selected: false }
        .dropdown_menu(move |mut menu, _, _| {
            menu = menu.min_w(px(160.0)).max_h(px(360.0)).scrollable(true);
            for (value, label) in &options {
                let f = on_select.clone();
                let value = value.clone();
                let checked = value == selected;
                menu = menu.item(PopupMenuItem::new(label.clone()).checked(checked).on_click(move |_, _, cx| send(f(value.clone()), cx)));
            }
            menu
        })
        .into_any_element()
}

/// One entry of a [`menu_button`]'s menu.
pub enum MenuEntry {
    Item { label: String, msg: Box<Message>, danger: bool },
    /// A muted line that cannot be picked (a path, a heading).
    Label(String),
    Separator,
}

impl MenuEntry {
    pub fn item(label: impl Into<String>, msg: Message) -> Self {
        MenuEntry::Item { label: label.into(), msg: Box::new(msg), danger: false }
    }

    pub fn danger(label: impl Into<String>, msg: Message) -> Self {
        MenuEntry::Item { label: label.into(), msg: Box::new(msg), danger: true }
    }
}

/// A clickable surface in the look of `kind` that opens something by itself
/// (a menu, see [`with_menu`]) instead of sending a message.
pub fn trigger_base(id: impl Into<SharedString>, kind: Btn) -> Stateful<Div> {
    let id: SharedString = id.into();
    let active = theme::button(kind, BtnState::Active);
    let hovered = theme::button(kind, BtnState::Hovered);
    apply(div().id(ElementId::Name(id)).flex().flex_row().items_center().flex_none().cursor_pointer(), active).hover(move |s| apply_refinement(s, hovered))
}

/// Opens a menu of `entries` from `base`, anchored to it at `anchor`.
pub fn with_menu(base: Stateful<Div>, anchor: gpui::Anchor, entries: Vec<MenuEntry>) -> El {
    let entries = Rc::new(entries);
    Trigger { base, selected: false }
        .dropdown_menu_with_anchor(anchor, move |mut menu, _, _| {
            menu = menu.min_w(px(200.0)).max_h(px(420.0)).scrollable(true);
            for entry in entries.iter() {
                menu = match entry {
                    MenuEntry::Separator => menu.separator(),
                    MenuEntry::Label(text) => menu.label(text.clone()),
                    MenuEntry::Item { label, msg, danger } => {
                        let m = msg.clone();
                        let mut item = PopupMenuItem::new(label.clone()).on_click(move |_, _, cx| send((*m).clone(), cx));
                        if *danger {
                            item = item.danger();
                        }
                        menu.item(item)
                    }
                };
            }
            menu
        })
        .into_any_element()
}

/// An icon button that opens a menu (the item's "More" menu).
pub fn menu_button(id: impl Into<SharedString>, icon: Icon, name: &str, entries: Vec<MenuEntry>) -> El {
    let base = trigger_base(id, Btn::Ghost).size(px(28.0)).justify_center().child(icons::icon(icon, 16.0, theme::TEXT_SECONDARY));
    with_menu(tip(base, name.to_string()), gpui::Anchor::TopRight, entries)
}

/// A picker that matches the text inputs; shows the selected option's label (or `placeholder`).
pub fn pick(id: impl Into<SharedString>, options: Vec<(String, String)>, selected: &str, placeholder: &str, on_select: impl Fn(String) -> Message + 'static) -> El {
    let shown = options.iter().find(|(v, _)| v == selected).map(|(_, l)| l.clone()).unwrap_or_else(|| placeholder.to_string());
    let content = row()
        .w_full()
        .gap(px(6.0))
        .px(px(9.0))
        .py(px(5.0))
        .child(div().flex_1().min_w_0().truncate().child(shown))
        .child(icons::icon(Icon::ChevronDown, 12.0, theme::TEXT_MUTED));
    picker(id, Btn::Pick, content, options, selected, on_select)
}

/// Options whose values are their labels.
pub fn same(options: impl IntoIterator<Item = String>) -> Vec<(String, String)> {
    options.into_iter().map(|o| (o.clone(), o)).collect()
}

/// A borderless pick list for a property value: text until hovered, no arrow.
pub fn pick_bare(id: impl Into<SharedString>, options: Vec<(String, String)>, selected: &str, placeholder: &str, on_select: impl Fn(String) -> Message + 'static) -> El {
    let shown = options.iter().find(|(v, _)| v == selected).map(|(_, l)| l.clone()).unwrap_or_else(|| placeholder.to_string());
    let content = div().px(px(8.0)).py(px(4.0)).truncate().child(shown);
    picker(id, Btn::PickBare, content, options, selected, on_select)
}

// ---- status --------------------------------------------------------------------

/// `in_progress` -> `In progress`.
pub fn status_text(status: &str) -> String {
    let label = crate::plan::status_label(status);
    let mut chars = label.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => label,
    }
}

/// The status indicator, read-only: icon plus label.
pub fn status_mark(status: &str) -> Div {
    row().gap(px(7.0)).child(icons::status(status, 14.0)).child(body_text(status_text(status)))
}

/// Just the status icon (dense rows that already say the status elsewhere).
pub fn status_icon(status: &str) -> El {
    icons::status(status, 14.0)
}

/// The status indicator as a control: icon plus label; clicking it opens the
/// list of statuses. Values stay the raw strings, only the labels are prettier.
pub fn status_control(id: impl Into<SharedString>, options: Vec<String>, current: &str, on_select: impl Fn(String) -> Message + 'static) -> El {
    let options: Vec<(String, String)> = options.into_iter().map(|s| (s.clone(), status_text(&s))).collect();
    let content = row().gap(px(7.0)).pl(px(7.0)).pr(px(8.0)).py(px(4.0)).child(icons::status(current, 14.0)).child(div().text_color(hsla(theme::TEXT)).child(status_text(current)));
    picker(id, Btn::PickBare, content, options, current, on_select)
}

/// A status filter value in a filter panel (plain field look).
pub fn status_pick(id: impl Into<SharedString>, options: Vec<String>, current: &str, on_select: impl Fn(String) -> Message + 'static) -> El {
    let options: Vec<(String, String)> = options.into_iter().map(|s| (s.clone(), status_text(&s))).collect();
    pick(id, options, current, "", on_select)
}

// ---- priority ------------------------------------------------------------------

/// The urgent marker: a small red rounded square with "!".
fn urgent_square() -> Div {
    div()
        .size(px(14.0))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .urgent_mark()
        .text_size(px(10.0))
        .font_weight(FontWeight::BOLD)
        .child("!")
}

/// The priority marker of a row or card: the urgent square for P0, `P1`/`P2`
/// otherwise, a muted dash when unset.
pub fn priority_mark(priority: &str) -> Div {
    if theme::is_urgent(priority) {
        return div().w(px(22.0)).flex_none().child(urgent_square());
    }
    let (label, color) = if priority.is_empty() { ("—".to_string(), theme::alpha(theme::TEXT_MUTED, 0.7)) } else { (priority.to_uppercase(), theme::TEXT_SECONDARY) };
    text(label, 11.0, color).w(px(22.0)).flex_none().truncate()
}

/// How a priority value reads (`p0` -> `Urgent`, `` -> `None`).
pub fn priority_text(priority: &str) -> String {
    if theme::is_urgent(priority) {
        "Urgent".to_string()
    } else if priority.is_empty() || priority == "none" {
        "None".to_string()
    } else {
        priority.to_uppercase()
    }
}

/// The priority as a control: marker plus label, opening the list of priorities.
pub fn priority_control(id: impl Into<SharedString>, options: Vec<String>, current: &str, on_select: impl Fn(String) -> Message + 'static) -> El {
    let options: Vec<(String, String)> = options.into_iter().map(|p| (p.clone(), priority_text(&p))).collect();
    let content = row()
        .gap(px(7.0))
        .pl(px(if theme::is_urgent(current) { 7.0 } else { 8.0 }))
        .pr(px(8.0))
        .py(px(4.0))
        .when(theme::is_urgent(current), |r| r.child(urgent_square()))
        .child(div().text_color(hsla(theme::TEXT)).child(priority_text(current)));
    picker(id, Btn::PickBare, content, options, current, on_select)
}

// ---- lists ---------------------------------------------------------------------

/// Top of a list column (Docs, Code): the title and count, then controls.
pub fn list_header(title: &str, count: usize, controls: Vec<El>) -> Div {
    col().w_full().gap(px(10.0)).pt(px(16.0)).pb(px(12.0)).px(px(14.0)).child(page_title(title, Some(count))).children(controls)
}

/// A page title with its count beside it.
pub fn page_title(title: &str, count: Option<usize>) -> Div {
    row()
        .gap(px(8.0))
        .flex_none()
        .child(semibold(title.to_string(), theme::SIZE_PAGE_TITLE).whitespace_nowrap())
        .when_some(count, |r, n| r.child(muted(n.to_string())))
}

/// The toolbar of a main panel: title at the left, controls after it,
/// `trailing` pushed to the right edge.
pub fn toolbar(title: &str, count: Option<usize>, controls: Vec<El>, trailing: Vec<El>) -> Div {
    row()
        .w_full()
        .gap(px(10.0))
        .py(px(12.0))
        .px(px(20.0))
        .flex_none()
        .child(page_title(title, count))
        .child(gap_w(6.0))
        .children(controls)
        .child(fill())
        .children(trailing)
}

pub fn empty_state(message: &str) -> Div {
    div().size_full().flex().items_center().justify_center().p(px(24.0)).child(text(message.to_string(), theme::SIZE_BASE, theme::TEXT_MUTED))
}

/// An empty state with the action that fills it.
pub fn empty_state_action(message: &str, action: impl IntoElement) -> Div {
    div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(12.0))
        .p(px(24.0))
        .child(text(message.to_string(), theme::SIZE_BASE, theme::TEXT_MUTED))
        .child(action)
}

/// A keyboard shortcut as this platform writes it (`⌘K` on macOS, `Ctrl+K` elsewhere).
pub fn shortcut(key: &str) -> String {
    if cfg!(target_os = "macos") {
        format!("⌘{key}")
    } else {
        format!("Ctrl+{key}")
    }
}

/// Each pane retains its own position. The scrollbar is a sibling so that
/// keyboard reveals and document jumps still index the original children.
#[derive(Default)]
struct ScrollArea {
    handle: ScrollHandle,
    wheel: Cell<Option<motion::Tween>>,
    displayed: Cell<gpui::Pixels>,
    /// Heights of the [`LazyRows`] drawn so far, by key.
    heights: RefCell<HashMap<String, f32>>,
    /// Top and height of every one of this frame's lazy rows.
    places: RefCell<HashMap<String, (f32, f32)>>,
    /// A lazy row turned out taller or shorter than assumed this frame.
    remeasured: Cell<bool>,
    /// The lowest offset as of the previous frame.
    end: Cell<gpui::Pixels>,
}

impl ScrollArea {
    fn advance(&self, window: &mut Window) {
        let Some(tween) = self.wheel.get() else { return };
        let now = Instant::now();
        // Thumb drags, keyboard navigation and layout changes take precedence.
        if self.handle.offset().y != self.displayed.get() {
            self.wheel.set(None);
            return;
        }
        self.handle.set_offset(gpui::point(px(0.), px(tween.value(now))));
        if tween.active(now) {
            window.request_animation_frame();
        } else {
            self.wheel.set(None);
        }
    }

    /// After layout. Lazy rows can make the content longer as they are drawn:
    /// whoever scrolled to the very end stays there.
    fn painted(&self, window: &mut Window) {
        let (offset, end) = (self.handle.offset(), -self.handle.max_offset().y);
        let was_at_end = self.end.replace(end) == offset.y && offset.y < px(0.);
        if self.remeasured.take() {
            if was_at_end && end < offset.y {
                self.handle.set_offset(gpui::point(offset.x, end));
            }
            window.request_animation_frame();
        }
        self.displayed.set(self.handle.offset().y);
    }

    fn wheel(&self, delta: gpui::ScrollDelta) {
        // GPUI already applied the native delta. Keep precise trackpad motion
        // direct and interpolate only discrete wheel steps from the painted offset.
        if delta.precise() || !motion::moves() {
            self.wheel.set(None);
            return;
        }
        let from = self.displayed.get();
        let step = self.handle.offset().y - from;
        if step == px(0.) {
            return;
        }
        let pending = self.wheel.take().map_or(px(0.), |t| px(t.target()) - from);
        let carry = if (pending > px(0.)) == (step > px(0.)) { pending } else { px(0.) };
        let to = (from + step + carry).clamp(-self.handle.max_offset().y, px(0.));
        self.handle.set_offset(gpui::point(px(0.), from));
        if to != from {
            let mut tween = motion::Tween::at(from.into());
            tween.go(to.into(), Instant::now(), motion::QUICK, motion::Ease::Appear);
            self.wheel.set(Some(tween));
        }
    }
}

/// Builds a long scrolled column without building every row: rows further than
/// a window's height from the visible part become empty boxes of the same
/// height, so the scrollbar and row indices stay as they are.
pub struct LazyRows {
    /// The part of the column to draw, from the top of the scrolled content.
    draw: std::ops::Range<f32>,
    /// Where the next row starts.
    y: f32,
    gap: f32,
    /// Assumed height of rows that were never drawn.
    nominal: f32,
    area: Rc<ScrollArea>,
    keys: Vec<Option<String>>,
}

impl LazyRows {
    /// Notes a child that is always drawn (a heading), `height` tall.
    pub fn fixed(&mut self, height: f32) {
        self.keys.push(None);
        self.y += height + self.gap;
    }

    /// The next row: what `build` makes, or an empty box while it is far away.
    pub fn row(&mut self, key: &str, build: impl FnOnce() -> El) -> El {
        let height = self.area.heights.borrow().get(key).copied().unwrap_or(self.nominal);
        let (top, bottom) = (self.y, self.y + height);
        self.area.places.borrow_mut().insert(key.to_string(), (top, height));
        self.y = bottom + self.gap;
        if bottom < self.draw.start || top > self.draw.end {
            self.keys.push(None);
            return div().h(px(height)).w_full().flex_none().into_any_element();
        }
        self.keys.push(Some(key.to_string()));
        build()
    }

    /// Draws every row, however far away (their heights are still noted).
    pub fn draw_all(&mut self) {
        self.draw = f32::MIN..f32::MAX;
    }

    /// Finishes `column`, whose children are exactly the rows noted here, in
    /// order: remembers how tall the drawn ones turn out.
    pub fn measured(self, column: Div) -> Div {
        let LazyRows { area, keys, .. } = self;
        column.on_children_prepainted(move |bounds, _, _| {
            let mut heights = area.heights.borrow_mut();
            for (key, bounds) in keys.iter().zip(&bounds) {
                if let Some(key) = key {
                    let height = f32::from(bounds.size.height);
                    if heights.get(key) != Some(&height) {
                        heights.insert(key.clone(), height);
                        area.remeasured.set(true);
                    }
                }
            }
        })
    }
}

impl Vx<'_> {
    /// Rows for the scroll area `id`, the first one `start` below the top of
    /// its content and `gap` between them (see [`LazyRows`]).
    pub fn lazy_rows(&mut self, id: &'static str, start: f32, gap: f32, nominal: f32) -> LazyRows {
        let area = self.ui.scrolls.entry(id).or_default().clone();
        let offset = -f32::from(area.handle.offset().y);
        // The area is never taller than the window.
        let window = f32::from(self.window.viewport_size().height);
        LazyRows { draw: offset - window..offset + 2.0 * window, y: start, gap, nominal, area, keys: Vec::new() }
    }

    pub fn scroll_list(&mut self, id: &'static str, rows: Div) -> Div {
        self.ui.list_scroll = Some(id);
        self.scroll(id, rows).size_full()
    }

    pub fn scroll(&mut self, id: &'static str, content: Div) -> Div {
        let area = self.ui.scrolls.entry(id).or_default().clone();
        area.advance(self.window);
        let handle = area.handle.clone();
        let painted = area.clone();
        let viewport = content
            .id(id)
            .flex_auto()
            .min_h_0()
            .overflow_y_scroll()
            .lock_scroll_axis()
            .track_scroll(&handle);
        col()
            .relative()
            .overflow_hidden()
            .child(viewport.test_support())
            .child(Scrollbar::vertical(&handle).id((ElementId::from(id), "bar")).mode(ScrollbarMode::Always))
            .on_children_prepainted(move |_, window, _| painted.painted(window))
            .on_scroll(move |event, _, cx| {
                area.wheel(event.delta);
                cx.stop_propagation();
            })
    }
}

/// "type a title, press Enter" creator. `tag` is [`Field::QuickAdd`] for a
/// list, [`Field::ChildAdd`] inside the editor.
pub fn quick_add(vx: &mut Vx, key: &str, tag: Field, placeholder: &str, value: &str, on_input: impl Fn(String) -> Message + 'static, on_submit: Message) -> Div {
    let enabled = !value.trim().is_empty();
    let input = field_ex(vx, key, placeholder, value, on_input, Some(on_submit.clone()), Some(tag));
    row().w_full().gap(px(8.0)).child(div().flex_1().child(input)).child(btn_primary("Add", enabled.then_some(on_submit)))
}

/// The quick-add row of a list page: the box, Add, and a way out (Esc).
pub fn quick_add_row(vx: &mut Vx, key: &str, placeholder: &str, value: &str, on_input: impl Fn(String) -> Message + 'static, on_submit: Message) -> Div {
    quick_add(vx, key, Field::QuickAdd, placeholder, value, on_input, on_submit)
        .child(tip(btn_ghost("Cancel", Some(Message::CloseQuickAdd)), "Esc"))
}

/// A thin bar: the done share in the success color, the rest in the divider color.
pub fn progress_bar(done: usize, total: usize) -> Div {
    let share = done.min(total) as f32 / total.max(1) as f32;
    div().w_full().h(px(2.0)).fill(theme::white(0.12)).child(div().h_full().w(relative(share)).fill(theme::SUCCESS))
}

/// Search box of a list (Ctrl+F focuses it): a search icon, and a clear
/// button while there is text. Clearing goes through `on_input` like typing.
pub fn search(vx: &mut Vx, key: &str, placeholder: &str, value: &str, on_input: impl Fn(String) -> Message + 'static) -> El {
    let clear = (!value.is_empty()).then(|| on_input(String::new()));
    let entity = vx.input(key, placeholder, value, Rc::new(on_input), None);
    vx.ui.fields.insert(Field::Search, FieldTarget::Input(entity.clone()));
    let mut input = Input::new(&entity).id(ElementId::Name(SharedString::from(key.to_string()))).prefix(icons::icon(Icon::Search, 14.0, theme::TEXT_MUTED));
    if let Some(msg) = clear {
        let button = button_base(ElementId::Name(format!("{key}-clear").into()), Btn::Ghost, Some(msg))
            .size(px(18.0))
            .justify_center()
            .rounded(px(theme::RADIUS_CHIP))
            .child(icons::icon(Icon::Close, 12.0, theme::TEXT_MUTED));
        input = input.suffix(tip(button, "Clear"));
    }
    field_look(input).w_full().into_any_element()
}

/// Segmented control: one button per option, the current one highlighted.
/// The options share the available width.
pub fn segmented(options: &[(&str, &str)], current: &str, on_pick: impl Fn(String) -> Message) -> Div {
    segmented_sized(options, current, on_pick, true)
}

/// Segmented control that is only as wide as its labels (toolbars).
pub fn segmented_compact(options: &[(&str, &str)], current: &str, on_pick: impl Fn(String) -> Message) -> Div {
    segmented_sized(options, current, on_pick, false)
}

fn segmented_sized(options: &[(&str, &str)], current: &str, on_pick: impl Fn(String) -> Message, fill: bool) -> Div {
    let mut r = row().gap(px(2.0)).p(px(2.0)).inset_box().flex_none().when(fill, |r| r.w_full());
    for (value, label) in options {
        let active = *value == current;
        let msg = Some(on_pick(value.to_string()));
        let b = button_base(auto_id(label, &msg), Btn::Segment(active), msg)
            .px(px(11.0))
            .py(px(3.0))
            .justify_center()
            .text_size(px(theme::SIZE_BASE))
            .whitespace_nowrap()
            .child(label.to_string())
            .when(fill, |b| b.flex_1());
        r = r.child(b);
    }
    r
}

/// A selectable list row: `content` selects on click, `trailing` (e.g. a
/// status control) sits beside it so using it never also selects the row.
pub fn list_row(key: &str, content: impl IntoElement, on_select: Message, active: bool, trailing: Option<El>) -> Div {
    let select = button_base(ElementId::Name(format!("row-{key}").into()), Btn::Row(active), Some(on_select))
        .flex_1()
        .min_w_0()
        .px(px(12.0))
        .py(px(8.0))
        .child(content);
    row().w_full().flex_none().rounded(px(theme::RADIUS_CONTROL)).child(select.test_support()).when_some(trailing, |r, t| r.child(div().px(px(6.0)).flex_none().child(t)))
}

/// Wraps row `index` of a list so it rises and fades in when the list is
/// first shown (the first rows only, a moment apart).
pub fn entering(ws: &super::state::Workspace, index: usize, content: impl IntoElement) -> El {
    let elapsed = ws.now.saturating_duration_since(ws.anim.entered);
    if motion::mode() == motion::Mode::Off || elapsed.as_millis() >= motion::entrance_millis() as u128 {
        return content.into_any_element();
    }
    let progress = motion::row_progress(index, elapsed);
    if progress >= 1.0 {
        return content.into_any_element();
    }
    let rise = if motion::moves() { (1.0 - progress) * 4.0 } else { 0.0 };
    div().flex_none().relative().top(px(rise)).opacity(progress).child(content).into_any_element()
}

/// A thin vertical line that can be dragged to resize the panes beside it.
pub fn divider(which: super::state::Divider) -> Div {
    div()
        .w(px(super::layout::DIVIDER))
        .h_full()
        .flex_none()
        .flex()
        .justify_center()
        .cursor(CursorStyle::ResizeLeftRight)
        .on_mouse_down(MouseButton::Left, move |_, _, cx| send(Message::DragStart(which), cx))
        .child(rule_v())
}

/// List column beside a detail column; the divider between them is draggable.
pub fn master_detail(list_width: f32, list: El, detail: Option<El>, empty: &str) -> Div {
    let detail = detail.unwrap_or_else(|| empty_state(empty).into_any_element());
    row()
        .size_full()
        .items_stretch()
        .child(div().w(px(list_width)).h_full().flex_none().flex().flex_col().child(list))
        .child(divider(super::state::Divider::List))
        .child(div().flex_1().min_w_0().h_full().flex().flex_col().child(detail))
}

// ---- unsaved changes -------------------------------------------------------------

/// The contents of the unsaved-changes bar: dot, note, Revert, Save.
/// `stretch` puts the buttons at the far right (the item window's footer).
pub fn unsaved_controls(ed: &super::state::EditorState, stretch: bool) -> Div {
    let titled = !ed.draft.title().trim().is_empty();
    let note = if let Some(err) = &ed.error {
        text(err.clone(), theme::SIZE_BASE, theme::ERROR)
    } else if !titled {
        text("A title is needed to save", theme::SIZE_BASE, theme::TEXT_SECONDARY)
    } else {
        body_text("Unsaved changes")
    };
    let save_msg = (ed.dirty() && !ed.saving && titled).then_some(Message::Ed(EdMsg::Save));
    let save = button_base("unsaved-save", Btn::Primary, save_msg)
        .px(px(12.0))
        .py(px(5.0))
        .gap(px(6.0))
        .text_size(px(theme::SIZE_BASE))
        .whitespace_nowrap()
        .child(if ed.saving { "Saving…" } else { "Save" })
        .child(text(shortcut("S"), 11.0, theme::alpha(theme::ON_ACCENT, 0.75)));
    row()
        .gap(px(9.0))
        .when(stretch, |r| r.w_full())
        .child(dot(theme::WARNING))
        .child(note)
        .child(if stretch { fill() } else { gap_w(10.0) })
        .child(btn_ghost("Revert", (ed.dirty() && !ed.saving).then_some(Message::Ed(EdMsg::Revert))))
        .child(save)
}

/// Shown in place of a list's item window when the edits in progress belong
/// to an item of another list, so they are never out of sight.
pub fn unsaved_elsewhere(ws: &super::state::Workspace) -> Option<El> {
    let ed = ws.editor.as_ref().filter(|e| e.dirty() && super::state::View::for_kind(e.base.kind()) != ws.view)?;
    Some(
        surface(
            Surface::Menu,
            row()
                .gap(px(10.0))
                .px(px(12.0))
                .py(px(8.0))
                .child(dot(theme::WARNING))
                .child(body_text(format!("Unsaved changes in \"{}\"", ed.draft.title())))
                .child(btn("Go back to it", Some(Message::OpenItem(ed.base.id().to_string()))).test_support())
                .child(tip(btn_primary("Save", (!ed.saving).then_some(Message::Key(super::Shortcut::Save))), shortcut("S"))),
        )
        .into_any_element(),
    )
}

/// Line height of body text, relative to its size.
pub fn line_height() -> gpui::DefiniteLength {
    relative(1.35)
}
