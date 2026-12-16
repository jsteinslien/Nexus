//! Colors, typography and GPUI styles shared by the views.

use gpui::{px, BoxShadow, Hsla, Rgba, SharedString, Styled};

/// A color in sRGB with alpha, all components 0..=1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Color {
    pub const TRANSPARENT: Color = Color { r: 0.0, g: 0.0, b: 0.0, a: 0.0 };

    pub const fn from_rgb(r: f32, g: f32, b: f32) -> Color {
        Color { r, g, b, a: 1.0 }
    }

    pub const fn from_rgba(r: f32, g: f32, b: f32, a: f32) -> Color {
        Color { r, g, b, a }
    }

    /// `#RRGGBB` (for SVG sources).
    pub fn hex(self) -> String {
        let c = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        format!("#{:02X}{:02X}{:02X}", c(self.r), c(self.g), c(self.b))
    }
}

impl From<Color> for Hsla {
    fn from(c: Color) -> Hsla {
        Rgba { r: c.r, g: c.g, b: c.b, a: c.a }.into()
    }
}

/// Shorthand for converting a token at a styling call.
pub fn hsla(c: Color) -> Hsla {
    c.into()
}

const fn rgb(r: u8, g: u8, b: u8) -> Color {
    Color::from_rgb(r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0)
}

pub const fn white(a: f32) -> Color {
    Color::from_rgba(1.0, 1.0, 1.0, a)
}

const fn black(a: f32) -> Color {
    Color::from_rgba(0.0, 0.0, 0.0, a)
}

pub const fn alpha(c: Color, a: f32) -> Color {
    Color { a, ..c }
}

/// `c` with its alpha multiplied by `k` (fading a surface in or out).
pub fn fade(c: Color, k: f32) -> Color {
    Color { a: c.a * k.clamp(0.0, 1.0), ..c }
}

// ---- color tokens ------------------------------------------------------------

pub const BG: Color = rgb(0x15, 0x17, 0x19);
pub const TEXT: Color = rgb(0xF2, 0xF3, 0xF4);
pub const TEXT_SECONDARY: Color = rgb(0xCC, 0xCF, 0xD2);
pub const TEXT_MUTED: Color = rgb(0xAB, 0xB0, 0xB5);

pub const ACCENT: Color = rgb(0x91, 0xDF, 0xCA);
pub const ACCENT_BRIGHT: Color = rgb(0xB2, 0xEF, 0xDE);
pub const ON_ACCENT: Color = BG;
pub const LINK: Color = ACCENT;
pub const LINK_BRIGHT: Color = ACCENT_BRIGHT;
pub const ERROR: Color = rgb(0xFF, 0x94, 0x8B);
pub const WARNING: Color = ACCENT;
pub const SUCCESS: Color = TEXT_SECONDARY;
pub const DEFERRED: Color = TEXT_MUTED;

pub const WARN_CHIP_BG: Color = alpha(ERROR, 0.08);
pub const WARN_CHIP_BORDER: Color = alpha(ERROR, 0.18);
pub const WARN_CHIP_TEXT: Color = ERROR;

/// Internal dividers.
pub const DIVIDER: Color = white(0.07);
/// Edge of inputs and neutral buttons.
pub const EDGE: Color = white(0.10);

// ---- shape -------------------------------------------------------------------

pub const RADIUS_PANEL: f32 = 12.0;
pub const RADIUS_CARD: f32 = 8.0;
pub const RADIUS_CONTROL: f32 = 6.0;
pub const RADIUS_CHIP: f32 = 4.0;

// ---- type --------------------------------------------------------------------

pub const SIZE_BASE: f32 = 13.0;
pub const SIZE_META: f32 = 12.0;
pub const SIZE_PAGE_TITLE: f32 = 20.0;
pub const SIZE_WINDOW_TITLE: f32 = 21.0;
pub const SIZE_ITEM_TITLE: f32 = 26.0;

const SIDE_SOLID: Color = BG;
const MAIN_SOLID: Color = rgb(0x1B, 0x1D, 0x20);
pub const WINDOW_SOLID: Color = rgb(0x25, 0x28, 0x2C);
pub const SURFACE_INSET: Color = black(0.16);
pub const SURFACE_CARD: Color = white(0.035);
pub const SURFACE_CARD_HOVER: Color = white(0.065);
pub const SURFACE_HOVER: Color = white(0.05);
pub const SURFACE_ACTIVE: Color = alpha(ACCENT, 0.11);

/// A drop shadow: (color, y offset, blur).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shadow {
    pub color: Color,
    pub y: f32,
    pub blur: f32,
}

impl Shadow {
    pub fn faded(self, k: f32) -> Shadow {
        Shadow { color: fade(self.color, k), ..self }
    }

    pub fn to_gpui(self) -> Vec<BoxShadow> {
        if self.color.a <= 0.0 {
            return Vec::new();
        }
        vec![BoxShadow { color: self.color.into(), offset: gpui::point(px(0.0), px(self.y)), blur_radius: px(self.blur), spread_radius: px(0.0), inset: false }]
    }
}

const SHADOW_WINDOW: Shadow = Shadow { color: black(0.32), y: 12.0, blur: 36.0 };
pub const SHADOW_MENU: Shadow = Shadow { color: black(0.26), y: 6.0, blur: 18.0 };

/// Font families found on this system: (UI, code). Filled once by
/// [`detect_fonts`] at startup; unset (tests, or fonts not installed) means
/// the platform's defaults.
static FONTS: std::sync::OnceLock<(Option<&'static str>, Option<&'static str>)> = std::sync::OnceLock::new();

/// Looks for the design fonts (Inter, JetBrains Mono) among the installed
/// ones via fontconfig. A family is only used when it is really installed:
/// naming a missing font could make code fall back to a proportional face.
pub fn detect_fonts() {
    let families: Vec<String> = std::process::Command::new("fc-list")
        .args([":", "family"])
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).lines().flat_map(|l| l.split(',').map(|f| f.trim().to_string())).collect())
        .unwrap_or_default();
    let pick = |wanted: &[&str]| -> Option<&'static str> {
        wanted
            .iter()
            .find(|w| families.iter().any(|f| f == *w))
            .map(|w| &*Box::leak(w.to_string().into_boxed_str()))
    };
    let ui = pick(&["Inter", "Inter Variable", "Cantarell", "Noto Sans", "DejaVu Sans"]);
    let mono = pick(&["JetBrains Mono", "JetBrainsMono Nerd Font Mono", "JetBrainsMono NFM", "DejaVu Sans Mono", "Liberation Mono"]);
    let _ = FONTS.set((ui, mono));
}

/// The UI font family (Inter when installed, else the system's UI font).
pub fn ui_font() -> SharedString {
    match FONTS.get().and_then(|f| f.0) {
        Some(name) => name.into(),
        None => ".SystemUIFont".into(),
    }
}

/// The code font (JetBrains Mono when installed, else a monospace face).
pub fn mono() -> SharedString {
    match FONTS.get().and_then(|f| f.1) {
        Some(name) => name.into(),
        None => MONO_FALLBACK.into(),
    }
}

const MONO_FALLBACK: &str = if cfg!(target_os = "macos") { "Menlo" } else if cfg!(target_os = "windows") { "Consolas" } else { "DejaVu Sans Mono" };

/// Tone for badges and indicators.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Neutral,
    Success,
    Warning,
    Error,
    Muted,
    Accent,
}

impl Tone {
    pub fn color(self) -> Color {
        match self {
            Tone::Neutral => TEXT_SECONDARY,
            Tone::Success => SUCCESS,
            Tone::Warning => WARNING,
            Tone::Error => ERROR,
            Tone::Muted => DEFERRED,
            Tone::Accent => ACCENT,
        }
    }

}

/// The five shapes a status can take; status itself is a free string.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StatusKind {
    Todo,
    Progress,
    Done,
    Deferred,
    Blocked,
}

impl StatusKind {
    pub fn of(status: &str) -> StatusKind {
        match status.to_lowercase().as_str() {
            "done" | "shipped" | "resolved" | "closed" => StatusKind::Done,
            "in_progress" | "wip" => StatusKind::Progress,
            "blocked" => StatusKind::Blocked,
            "dropped" | "deferred" | "wontfix" => StatusKind::Deferred,
            _ => StatusKind::Todo,
        }
    }

    pub fn tone(self) -> Tone {
        match self {
            StatusKind::Todo => Tone::Neutral,
            StatusKind::Progress => Tone::Warning,
            StatusKind::Done => Tone::Success,
            StatusKind::Deferred => Tone::Muted,
            StatusKind::Blocked => Tone::Error,
        }
    }
}

pub fn status_tone(status: &str) -> Tone {
    StatusKind::of(status).tone()
}

/// P0 is the urgent one.
pub fn is_urgent(priority: &str) -> bool {
    priority.eq_ignore_ascii_case("p0") || priority.eq_ignore_ascii_case("urgent")
}

// ---- panels ------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Surface {
    Side,
    Main,
    Window,
    Menu,
}

/// The app's surfaces, as styling methods on any GPUI element.
pub trait Look: Styled + Sized {
    fn fill(self, c: Color) -> Self {
        self.bg(hsla(c))
    }

    fn edge(self, c: Color) -> Self {
        self.border_1().border_color(hsla(c))
    }

    fn radius(self, r: f32) -> Self {
        self.rounded(px(r))
    }

    fn shadowed(self, s: Shadow) -> Self {
        self.shadow(s.to_gpui())
    }

    fn surface(self, kind: Surface, presence: f32) -> Self {
        let pane = |c| self.fill(fade(c, presence)).text_color(hsla(TEXT));
        match kind {
            Surface::Side => pane(SIDE_SOLID),
            Surface::Main => pane(MAIN_SOLID),
            Surface::Window | Surface::Menu => {
                let (radius, shadow) = match kind {
                    Surface::Menu => (RADIUS_CARD, SHADOW_MENU),
                    _ => (RADIUS_PANEL, SHADOW_WINDOW),
                };
                pane(WINDOW_SOLID).edge(fade(EDGE, presence)).radius(radius).shadowed(shadow.faded(presence))
            }
        }
    }

    /// Card surface: board cards and link rows.
    fn card(self) -> Self {
        self.fill(SURFACE_CARD).edge(DIVIDER).radius(RADIUS_CARD).text_color(hsla(TEXT))
    }

    /// A board card. `hover` and `selected` are 0..=1 so both can be animated.
    fn board_card(self, hover: f32, selected: f32) -> Self {
        let lerp = |a: f32, b: f32| a + (b - a) * hover.clamp(0.0, 1.0);
        let selected = selected.clamp(0.0, 1.0);
        let edge = if selected > 0.0 {
            Color {
                a: 0.07 + (1.0 - 0.07) * selected,
                r: 1.0 + (ACCENT.r - 1.0) * selected,
                g: 1.0 + (ACCENT.g - 1.0) * selected,
                b: 1.0 + (ACCENT.b - 1.0) * selected,
            }
        } else {
            white(lerp(0.07, 0.12))
        };
        self.fill(white(lerp(SURFACE_CARD.a, SURFACE_CARD_HOVER.a)))
            .edge(edge)
            .radius(RADIUS_CARD)
            .text_color(hsla(TEXT))
    }

    /// An empty board column's drop area; brighter while a card is dragged over it.
    fn drop_zone(self, over: bool) -> Self {
        let s = self.edge(if over { alpha(ACCENT, 0.6) } else { white(0.08) }).radius(RADIUS_CARD).text_color(hsla(TEXT_MUTED));
        if over { s.fill(SURFACE_HOVER) } else { s }
    }

    /// Inset surface: segmented controls, static field-like boxes.
    fn inset_box(self) -> Self {
        self.fill(SURFACE_INSET).edge(DIVIDER).radius(RADIUS_CONTROL)
    }

    /// Outline only (chips of related items).
    fn outlined(self) -> Self {
        self.edge(EDGE).radius(RADIUS_CHIP)
    }

    /// The sliding highlight behind the active navigation row.
    fn nav_highlight(self) -> Self {
        self.fill(SURFACE_ACTIVE).radius(RADIUS_CONTROL)
    }

    /// Small bordered label in a tone.
    fn badge(self, tone: Tone) -> Self {
        let c = tone.color();
        self.fill(alpha(c, 0.12)).edge(alpha(c, 0.35)).radius(RADIUS_CHIP).text_color(hsla(c))
    }

    /// Inline notice inside a panel (stale item, lost anchor).
    fn notice(self, tone: Tone) -> Self {
        let c = tone.color();
        self.fill(alpha(c, 0.10)).edge(alpha(c, 0.30)).radius(RADIUS_CONTROL).text_color(hsla(TEXT))
    }

    fn urgent_mark(self) -> Self {
        self.fill(ERROR).text_color(hsla(ON_ACCENT)).radius(RADIUS_CHIP)
    }

    fn logo(self) -> Self {
        self.fill(ACCENT).text_color(hsla(ON_ACCENT)).radius(RADIUS_CONTROL)
    }

    /// Small floating hint.
    fn tooltip_look(self) -> Self {
        self.fill(WINDOW_SOLID).text_color(hsla(TEXT)).edge(white(0.20)).radius(RADIUS_CHIP).shadowed(SHADOW_MENU)
    }

    /// Light scrim behind a confirm dialog.
    fn scrim(self) -> Self {
        self.fill(black(0.35))
    }

    /// The drop-down of a picker: a small floating window.
    fn menu_look(self) -> Self {
        self.fill(WINDOW_SOLID).edge(white(0.20)).radius(RADIUS_CONTROL).shadowed(SHADOW_MENU).text_color(hsla(TEXT_SECONDARY))
    }
}

impl<T: Styled> Look for T {}

// ---- buttons -----------------------------------------------------------------

/// The kinds of buttons.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Btn {
    /// Neutral button on a card surface.
    Default,
    /// Accent button: filled with the primary action color.
    Primary,
    Danger,
    /// Borderless button for icon controls and quiet actions.
    Ghost,
    Link,
    /// A dashed-looking "add" target (Anchor to code…): outline only until hovered.
    Outline,
    /// A card that is also a button (tiles, start choices); `true` rings it in accent.
    Card(bool),
    /// List row, menu entry, file row; active rows are highlighted.
    Row(bool),
    /// Navigation row. The active highlight is a separate sliding layer, so the
    /// row itself only brightens under the pointer.
    Nav(bool),
    /// One option of a segmented control.
    Segment(bool),
    /// The problem chip.
    WarnChip,
    /// The sidebar's search field look-alike.
    SearchField,
    /// A borderless picker (status and property values): text until hovered.
    PickBare,
    /// A picker that matches the text inputs.
    Pick,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BtnState {
    Active,
    Hovered,
    Pressed,
    Disabled,
}

/// How a button looks in one state.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BtnLook {
    pub bg: Option<Color>,
    pub fg: Color,
    pub border: Color,
    pub radius: f32,
}

fn look(bg: Option<Color>, fg: Color, border: Color) -> BtnLook {
    BtnLook { bg, fg, border, radius: RADIUS_CONTROL }
}

pub fn button(kind: Btn, state: BtnState) -> BtnLook {
    use BtnState::*;
    let engaged = matches!(state, Hovered | Pressed);
    match kind {
        Btn::Default => match state {
            Pressed => look(Some(white(0.06)), TEXT, EDGE),
            Hovered => look(Some(white(0.12)), TEXT, white(0.16)),
            Disabled => look(Some(white(0.03)), alpha(TEXT_MUTED, 0.6), DIVIDER),
            Active => look(Some(white(0.08)), TEXT, EDGE),
        },
        Btn::Primary => match state {
            Hovered => look(Some(ACCENT_BRIGHT), ON_ACCENT, Color::TRANSPARENT),
            Active => look(Some(ACCENT), ON_ACCENT, Color::TRANSPARENT),
            Pressed => look(Some(alpha(ACCENT, 0.88)), ON_ACCENT, Color::TRANSPARENT),
            Disabled => look(Some(SURFACE_HOVER), TEXT_MUTED, DIVIDER),
        },
        Btn::Danger => match state {
            Hovered | Pressed => look(Some(alpha(ERROR, 0.16)), ERROR, alpha(ERROR, 0.45)),
            Disabled => look(Some(white(0.03)), alpha(TEXT_MUTED, 0.6), DIVIDER),
            Active => look(Some(white(0.08)), ERROR, EDGE),
        },
        Btn::Ghost => match state {
            Hovered => look(Some(SURFACE_ACTIVE), TEXT, Color::TRANSPARENT),
            Pressed => look(Some(SURFACE_HOVER), TEXT, Color::TRANSPARENT),
            Disabled => look(None, alpha(TEXT_MUTED, 0.6), Color::TRANSPARENT),
            Active => look(None, TEXT_SECONDARY, Color::TRANSPARENT),
        },
        Btn::Link => look(None, if engaged { LINK_BRIGHT } else { LINK }, Color::TRANSPARENT),
        Btn::Outline => look(engaged.then_some(SURFACE_HOVER), if engaged { TEXT } else { TEXT_SECONDARY }, white(if engaged { 0.2 } else { 0.12 })),
        Btn::Card(selected) => BtnLook {
            bg: Some(if engaged { SURFACE_CARD_HOVER } else { SURFACE_CARD }),
            fg: TEXT,
            border: if selected { ACCENT } else if engaged { white(0.14) } else { DIVIDER },
            radius: RADIUS_CARD,
        },
        Btn::Row(active) => look(
            if active { Some(SURFACE_ACTIVE) } else if engaged { Some(SURFACE_HOVER) } else { None },
            if active || engaged { TEXT } else { TEXT_SECONDARY },
            Color::TRANSPARENT,
        ),
        Btn::Nav(active) => look((engaged && !active).then_some(SURFACE_HOVER), if active || engaged { TEXT } else { TEXT_SECONDARY }, Color::TRANSPARENT),
        Btn::Segment(active) => BtnLook {
            radius: RADIUS_CHIP,
            ..look(
                if active { Some(SURFACE_ACTIVE) } else { engaged.then_some(SURFACE_HOVER) },
                if active || engaged { TEXT } else { TEXT_SECONDARY },
                if active { white(0.08) } else { Color::TRANSPARENT },
            )
        },
        Btn::WarnChip => BtnLook {
            bg: Some(if engaged { alpha(WARN_CHIP_BG, 0.2) } else { WARN_CHIP_BG }),
            fg: WARN_CHIP_TEXT,
            border: WARN_CHIP_BORDER,
            radius: RADIUS_CONTROL,
        },
        Btn::SearchField => look(Some(SURFACE_INSET), TEXT_MUTED, if engaged { white(0.16) } else { DIVIDER }),
        Btn::PickBare => BtnLook { radius: RADIUS_CHIP, ..look(engaged.then_some(SURFACE_ACTIVE), TEXT, Color::TRANSPARENT) },
        Btn::Pick => look(Some(if engaged { black(0.14) } else { SURFACE_INSET }), TEXT, EDGE),
    }
}

/// WCAG relative-luminance contrast ratio between two opaque colors.
#[cfg(test)]
fn contrast(a: Color, b: Color) -> f32 {
    fn lum(c: Color) -> f32 {
        let f = |v: f32| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
        0.2126 * f(c.r) + 0.7152 * f(c.g) + 0.0722 * f(c.b)
    }
    let (hi, lo) = if lum(a) > lum(b) { (lum(a), lum(b)) } else { (lum(b), lum(a)) };
    (hi + 0.05) / (lo + 0.05)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_keeps_its_contrast_on_every_surface() {
        // The lightest things text sits on: the opaque
        // surfaces, plus a hovered card on the side panel.
        let hovered_card = Color::from_rgb(
            SIDE_SOLID.r + (1.0 - SIDE_SOLID.r) * 0.10,
            SIDE_SOLID.g + (1.0 - SIDE_SOLID.g) * 0.10,
            SIDE_SOLID.b + (1.0 - SIDE_SOLID.b) * 0.10,
        );
        for surface in [BG, MAIN_SOLID, SIDE_SOLID, WINDOW_SOLID, hovered_card] {
            for text in [TEXT, TEXT_SECONDARY, TEXT_MUTED, LINK, WARN_CHIP_TEXT] {
                assert!(contrast(text, surface) >= 4.5, "{text:?} on {surface:?}: {}", contrast(text, surface));
            }
        }
        assert!(contrast(ON_ACCENT, ACCENT) >= 4.5);
        assert!(contrast(ON_ACCENT, ERROR) >= 4.5);
    }

    #[test]
    fn statuses_map_to_the_five_indicators() {
        assert_eq!(StatusKind::of("todo"), StatusKind::Todo);
        assert_eq!(StatusKind::of("planned"), StatusKind::Todo);
        assert_eq!(StatusKind::of("something new"), StatusKind::Todo);
        assert_eq!(StatusKind::of("in_progress"), StatusKind::Progress);
        assert_eq!(StatusKind::of("shipped"), StatusKind::Done);
        assert_eq!(StatusKind::of("deferred"), StatusKind::Deferred);
        assert_eq!(StatusKind::of("blocked"), StatusKind::Blocked);
        assert_eq!(StatusKind::Progress.tone().color(), ACCENT);
        assert_eq!(StatusKind::Done.tone().color(), TEXT_SECONDARY);
        assert_eq!(StatusKind::Blocked.tone().color(), ERROR);
    }
}
