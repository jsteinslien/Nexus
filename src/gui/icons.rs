//! The app's icons, drawn as inline SVG. Line icons are white strokes tinted
//! at use; status icons carry their own colors (see `theme::StatusKind`).
//!
//! Line icons are served to GPUI as assets under `nexus/icons/` (see
//! [`NexusAssets`]); status icons are full-color images.

use std::borrow::Cow;
use std::sync::{Arc, LazyLock};

use gpui::{img, px, svg, AnyElement, AssetSource, Image, ImageFormat, IntoElement, SharedString, Styled};

use super::theme::{self, hsla, Color, StatusKind};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Overview,
    Issues,
    Features,
    Roadmap,
    Docs,
    Code,
    Search,
    Warning,
    Close,
    Expand,
    ChevronDown,
    ChevronUp,
    ChevronRight,
    More,
    Grip,
    Plus,
    File,
    PanelRight,
    Filter,
    PanelLeft,
}

impl Icon {
    pub const ALL: [Icon; 20] = [
        Icon::Overview,
        Icon::Issues,
        Icon::Features,
        Icon::Roadmap,
        Icon::Docs,
        Icon::Code,
        Icon::Search,
        Icon::Warning,
        Icon::Close,
        Icon::Expand,
        Icon::ChevronDown,
        Icon::ChevronUp,
        Icon::ChevronRight,
        Icon::More,
        Icon::Grip,
        Icon::Plus,
        Icon::File,
        Icon::PanelRight,
        Icon::Filter,
        Icon::PanelLeft,
    ];

    /// The shapes inside a 24x24 box, stroked.
    fn shapes(self) -> &'static str {
        match self {
            Icon::Overview => {
                r#"<rect x="3.5" y="3.5" width="7" height="7" rx="1.5"/><rect x="13.5" y="3.5" width="7" height="7" rx="1.5"/><rect x="3.5" y="13.5" width="7" height="7" rx="1.5"/><rect x="13.5" y="13.5" width="7" height="7" rx="1.5"/>"#
            }
            Icon::Issues => r##"<circle cx="12" cy="12" r="8.5"/><circle cx="12" cy="12" r="2.6" fill="#fff" stroke="none"/>"##,
            Icon::Features => r#"<path d="M12 3.5 3.5 8l8.5 4.5L20.5 8z"/><path d="m3.5 12.5 8.5 4.5 8.5-4.5"/>"#,
            Icon::Roadmap => r#"<path d="M5.5 21V4"/><path d="M5.5 4.5h12l-2.6 3.75 2.6 3.75h-12"/>"#,
            Icon::Docs => {
                r#"<path d="M14 3H7.5a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h9a2 2 0 0 0 2-2V7.5z"/><path d="M14 3v4.5h4.5"/><path d="M9 13h6"/><path d="M9 16.5h6"/>"#
            }
            Icon::Code => r#"<path d="m8.5 7.5-4.5 4.5 4.5 4.5"/><path d="m15.5 7.5 4.5 4.5-4.5 4.5"/>"#,
            Icon::Search => r#"<circle cx="11" cy="11" r="6.5"/><path d="m20 20-4.2-4.2"/>"#,
            Icon::Warning => r#"<path d="M12 4.5 3 19.5h18z"/><path d="M12 10.5v4"/><path d="M12 17v.2"/>"#,
            Icon::Close => r#"<path d="m6.5 6.5 11 11"/><path d="m17.5 6.5-11 11"/>"#,
            Icon::Expand => r#"<path d="M14 4.5h5.5V10"/><path d="m19.5 4.5-6.5 6.5"/><path d="M10 19.5H4.5V14"/><path d="m4.5 19.5 6.5-6.5"/>"#,
            Icon::ChevronDown => r#"<path d="m6.5 9.5 5.5 5.5 5.5-5.5"/>"#,
            Icon::ChevronUp => r#"<path d="m6.5 14.5 5.5-5.5 5.5 5.5"/>"#,
            Icon::ChevronRight => r#"<path d="m9.5 6.5 5.5 5.5-5.5 5.5"/>"#,
            Icon::Grip => r#"<path d="M9 5h.1M15 5h.1M9 12h.1M15 12h.1M9 19h.1M15 19h.1" stroke-width="3"/>"#,
            Icon::More => {
                r##"<circle cx="5.5" cy="12" r="1.6" fill="#fff" stroke="none"/><circle cx="12" cy="12" r="1.6" fill="#fff" stroke="none"/><circle cx="18.5" cy="12" r="1.6" fill="#fff" stroke="none"/>"##
            }
            Icon::Plus => r#"<path d="M12 5.5v13"/><path d="M5.5 12h13"/>"#,
            Icon::File => r#"<path d="M14 3H7.5a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h9a2 2 0 0 0 2-2V7.5z"/><path d="M14 3v4.5h4.5"/>"#,
            Icon::PanelRight => r#"<rect x="3.5" y="4.5" width="17" height="15" rx="2.5"/><path d="M14.5 4.5v15"/>"#,
            Icon::Filter => r#"<path d="M4.5 7h15"/><path d="M7.5 12h9"/><path d="M10.5 17h3"/>"#,
            Icon::PanelLeft => r#"<rect x="3.5" y="4.5" width="17" height="15" rx="2.5"/><path d="M9.5 4.5v15"/>"#,
        }
    }

    /// The asset path GPUI loads this icon from.
    pub fn path(self) -> SharedString {
        format!("nexus/icons/{}.svg", Icon::ALL.iter().position(|i| *i == self).unwrap_or(0)).into()
    }

    fn source(self) -> String {
        format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#fff" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round">{}</svg>"##,
            self.shapes()
        )
    }
}

/// The app's assets: its own icons, then everything the component library bundles.
pub struct NexusAssets;

impl AssetSource for NexusAssets {
    fn load(&self, path: &str) -> anyhow::Result<Option<Cow<'static, [u8]>>> {
        if let Some(index) = path.strip_prefix("nexus/icons/").and_then(|p| p.strip_suffix(".svg")).and_then(|i| i.parse::<usize>().ok()) {
            return Ok(Icon::ALL.get(index).map(|icon| Cow::Owned(icon.source().into_bytes())));
        }
        gpui_kit::assets::Assets.load(path)
    }

    fn list(&self, path: &str) -> anyhow::Result<Vec<SharedString>> {
        gpui_kit::assets::Assets.list(path)
    }
}

/// A line icon `size` pixels square in `color`.
pub fn icon(icon: Icon, size: f32, color: Color) -> gpui::Svg {
    svg().path(icon.path()).size(px(size)).flex_none().text_color(hsla(color))
}

fn status_image(kind: StatusKind) -> Arc<Image> {
    static IMAGES: LazyLock<[Arc<Image>; 5]> = LazyLock::new(|| {
        let hex = |c: Color| c.hex();
        let wrap = |inner: String| {
            Arc::new(Image::from_bytes(
                ImageFormat::Svg,
                format!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" width="64" height="64" fill="none">{inner}</svg>"#).into_bytes(),
            ))
        };
        let ring = |c: Color, extra: &str| format!(r#"<circle cx="8" cy="8" r="6.1" stroke="{}" stroke-width="1.6"{extra}/>"#, hex(c));
        [
            // Todo: an empty circle.
            wrap(ring(theme::TEXT_SECONDARY, "")),
            // In progress: half filled.
            wrap(format!(r#"{}<path d="M8 4.3a3.7 3.7 0 0 0 0 7.4z" fill="{}"/>"#, ring(theme::WARNING, ""), hex(theme::WARNING))),
            // Done: a filled circle with a check.
            wrap(format!(
                r#"<circle cx="8" cy="8" r="6.9" fill="{}"/><path d="m4.9 8.3 2.1 2.1 4.1-4.5" stroke="{}" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/>"#,
                hex(theme::SUCCESS),
                hex(theme::BG)
            )),
            // Deferred: a dashed circle.
            wrap(ring(theme::DEFERRED, r#" stroke-dasharray="2.3 2.5" stroke-linecap="round""#)),
            // Blocked: a barred circle.
            wrap(format!(r#"{}<path d="M5.3 8h5.4" stroke="{}" stroke-width="1.8" stroke-linecap="round"/>"#, ring(theme::ERROR, ""), hex(theme::ERROR))),
        ]
    });
    IMAGES[match kind {
        StatusKind::Todo => 0,
        StatusKind::Progress => 1,
        StatusKind::Done => 2,
        StatusKind::Deferred => 3,
        StatusKind::Blocked => 4,
    }]
    .clone()
}

/// Each state has its own silhouette, even when two share a color.
pub fn status(status: &str, size: f32) -> AnyElement {
    img(status_image(StatusKind::of(status))).size(px(size)).flex_none().into_any_element()
}
