//! Pane sizes the user can drag, remembered between runs
//! (`$XDG_CONFIG_HOME/nexus/layout.json`).

use std::path::{Path, PathBuf};

pub const SIDEBAR_DEFAULT: f32 = 220.0;
pub const LIST_DEFAULT: f32 = 330.0;
pub const SIDEBAR_MIN: f32 = 180.0;
pub const LIST_MIN: f32 = 240.0;
/// The detail pane never shrinks below this when the other panes are dragged wider.
pub const DETAIL_MIN: f32 = 420.0;
/// Width of the draggable divider between panes.
pub const DIVIDER: f32 = 6.0;
/// Width of the icon rail (a collapsed sidebar, or beside an item page).
pub const RAIL: f32 = 56.0;
/// Content width below which an open item fills the page: its floating
/// window would cover most of the list.
pub const WINDOW_FIT: f32 = 1000.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Layout {
    pub sidebar: f32,
    pub list: f32,
}

impl Default for Layout {
    fn default() -> Self {
        Layout { sidebar: SIDEBAR_DEFAULT, list: LIST_DEFAULT }
    }
}

impl Layout {
    /// Keeps both panes within their limits for a window of `window_width`.
    pub fn clamped(self, window_width: f32) -> Layout {
        let sidebar_max = (window_width - LIST_MIN - DETAIL_MIN - 2.0 * DIVIDER).max(SIDEBAR_MIN);
        let sidebar = self.sidebar.clamp(SIDEBAR_MIN, sidebar_max);
        let list_max = (window_width - sidebar - DETAIL_MIN - 2.0 * DIVIDER).max(LIST_MIN);
        Layout { sidebar, list: self.list.clamp(LIST_MIN, list_max) }
    }
}

fn config_file() -> Option<PathBuf> {
    // Tests must not depend on (or change) the user's own pane sizes.
    if cfg!(test) {
        return None;
    }
    dirs::config_dir().map(|d| d.join("nexus").join("layout.json"))
}

pub fn load() -> Layout {
    config_file().map(|p| load_from(&p)).unwrap_or_default()
}

pub fn save(layout: Layout) {
    if let Some(p) = config_file() {
        let _ = save_to(&p, layout);
    }
}

pub fn load_from(path: &Path) -> Layout {
    let parsed = std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok());
    let read = |key: &str, default: f32| {
        parsed
            .as_ref()
            .and_then(|v| v.get(key))
            .and_then(|v| v.as_f64())
            .map(|v| v as f32)
            .filter(|v| v.is_finite())
            .unwrap_or(default)
    };
    Layout { sidebar: read("sidebar", SIDEBAR_DEFAULT), list: read("list", LIST_DEFAULT) }
}

pub fn save_to(path: &Path, layout: Layout) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let text = serde_json::json!({ "sidebar": layout.sidebar, "list": layout.list }).to_string();
    crate::items::write_atomic(path, &text).map_err(std::io::Error::other)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamping_keeps_room_for_the_detail_pane() {
        let l = Layout { sidebar: 900.0, list: 900.0 }.clamped(1000.0);
        assert!(l.sidebar + l.list + DETAIL_MIN + 2.0 * DIVIDER <= 1000.0 + 0.5 || (l.sidebar == SIDEBAR_MIN && l.list == LIST_MIN));
        let l = Layout { sidebar: 10.0, list: 10.0 }.clamped(1400.0);
        assert_eq!((l.sidebar, l.list), (SIDEBAR_MIN, LIST_MIN));
        let d = Layout::default().clamped(1400.0);
        assert_eq!(d, Layout::default());
    }

    #[test]
    fn layout_round_trips_and_tolerates_garbage() {
        let dir = std::env::temp_dir().join(format!("nexus_layout_{}", std::process::id()));
        let file = dir.join("layout.json");
        save_to(&file, Layout { sidebar: 300.0, list: 400.0 }).unwrap();
        assert_eq!(load_from(&file), Layout { sidebar: 300.0, list: 400.0 });
        std::fs::write(&file, "not json").unwrap();
        assert_eq!(load_from(&file), Layout::default());
        assert_eq!(load_from(&dir.join("missing.json")), Layout::default());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
