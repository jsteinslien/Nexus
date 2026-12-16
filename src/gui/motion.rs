//! Timing, easing and reduced-motion settings for view transitions.

use std::sync::atomic::{AtomicU8, Ordering};
use std::time::{Duration, Instant};

// ---- durations (milliseconds) --------------------------------------------------

/// Hovers and other small changes.
pub const QUICK: u64 = 90;
/// The selection border.
pub const SELECT: u64 = 110;
/// Panels and windows appearing.
pub const PANEL: u64 = 150;
/// Exit transitions.
pub const LEAVE: u64 = 100;
/// A card gliding to another column, sliding highlights.
pub const GLIDE: u64 = 150;
/// One row of a list entering; rows start [`STAGGER`] apart.
pub const ROW: u64 = 90;
pub const STAGGER: u64 = 8;
/// Only the first rows of a list are staggered.
pub const STAGGER_ROWS: usize = 8;

// ---- mode ------------------------------------------------------------------------

/// How much the interface may move.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Movement, scaling and fades.
    Full,
    /// Short fades only (the desktop asks for reduced motion).
    Reduced,
    /// Nothing is timed: every value is at its target at once (tests).
    Off,
}

static MODE: AtomicU8 = AtomicU8::new(0);

// Headless tests normally skip transitions. Allow one test to exercise
// timed frames without affecting snapshots running on other threads.
#[cfg(test)]
thread_local! {
    pub(super) static TEST_MODE: std::cell::Cell<Mode> = const { std::cell::Cell::new(Mode::Off) };
}

pub fn mode() -> Mode {
    #[cfg(test)]
    { TEST_MODE.get() }
    #[cfg(not(test))]
    match MODE.load(Ordering::Relaxed) {
        1 => Mode::Reduced,
        2 => Mode::Off,
        _ => Mode::Full,
    }
}

pub fn set_mode(mode: Mode) {
    MODE.store(
        match mode {
            Mode::Full => 0,
            Mode::Reduced => 1,
            Mode::Off => 2,
        },
        Ordering::Relaxed,
    );
}

/// Whether things may move and scale (false: fades only).
pub fn moves() -> bool {
    mode() == Mode::Full
}

/// Reads the reduced-motion preference once at startup: `NEXUS_REDUCED_MOTION`
/// (`1`/`0`) wins, otherwise the desktop's own setting where one can be read.
pub fn detect() {
    let reduced = match std::env::var("NEXUS_REDUCED_MOTION").ok().as_deref() {
        Some("1") | Some("true") => true,
        Some(_) => false,
        None => desktop_reduces_motion(),
    };
    set_mode(if reduced { Mode::Reduced } else { Mode::Full });
}

fn desktop_reduces_motion() -> bool {
    let run = |cmd: &str, args: &[&str]| {
        std::process::Command::new(cmd)
            .args(args)
            .stderr(std::process::Stdio::null())
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
    };
    if cfg!(target_os = "macos") {
        run("defaults", &["read", "com.apple.universalaccess", "reduceMotion"]).is_some_and(|v| v == "1")
    } else if cfg!(target_os = "linux") {
        run("gsettings", &["get", "org.gnome.desktop.interface", "enable-animations"]).is_some_and(|v| v == "false")
    } else {
        false
    }
}

// ---- easing ----------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ease {
    /// `cubic-bezier(0.2, 0.8, 0.2, 1)`: things appearing.
    Appear,
    /// A symmetric glide between two visible positions.
    Travel,
    /// `cubic-bezier(0.4, 0, 1, 1)`: things leaving.
    Leave,
}

impl Ease {
    pub fn apply(self, t: f32) -> f32 {
        match self {
            Ease::Appear => cubic_bezier(0.2, 0.8, 0.2, 1.0, t),
            Ease::Travel => t * t * (3.0 - 2.0 * t),
            Ease::Leave => cubic_bezier(0.4, 0.0, 1.0, 1.0, t),
        }
    }
}

/// The CSS `cubic-bezier(x1, y1, x2, y2)` timing function at progress `x`.
pub fn cubic_bezier(x1: f32, y1: f32, x2: f32, y2: f32, x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    let curve = |a: f32, b: f32, t: f32| {
        let u = 1.0 - t;
        3.0 * u * u * t * a + 3.0 * u * t * t * b + t * t * t
    };
    // The x curve is monotonic for control points in 0..=1: bisect for t.
    let (mut lo, mut hi) = (0.0f32, 1.0f32);
    for _ in 0..24 {
        let mid = (lo + hi) / 2.0;
        if curve(x1, x2, mid) < x {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    curve(y1, y2, (lo + hi) / 2.0)
}

// ---- tween -----------------------------------------------------------------------

/// A number that travels to its target over a duration.
#[derive(Debug, Clone, Copy)]
pub struct Tween {
    from: f32,
    to: f32,
    start: Instant,
    duration: Duration,
    ease: Ease,
}

impl Tween {
    /// A value at rest.
    pub fn at(value: f32) -> Self {
        Tween { from: value, to: value, start: Instant::now(), duration: Duration::ZERO, ease: Ease::Appear }
    }

    pub fn target(&self) -> f32 {
        self.to
    }

    /// Heads for `to` from wherever the value is at `now`. Does nothing if it
    /// is already heading there.
    pub fn go(&mut self, to: f32, now: Instant, millis: u64, ease: Ease) {
        if self.to == to {
            return;
        }
        let from = self.value(now);
        self.start_at(from, to, now, millis, ease);
    }

    /// Restarts from `from` towards `to`.
    pub fn restart(&mut self, from: f32, to: f32, now: Instant, millis: u64, ease: Ease) {
        self.start_at(from, to, now, millis, ease);
    }

    fn start_at(&mut self, from: f32, to: f32, now: Instant, millis: u64, ease: Ease) {
        let millis = match mode() {
            Mode::Off => 0,
            // Fades stay, but short.
            Mode::Reduced => millis.min(120),
            Mode::Full => millis,
        };
        *self = Tween { from: if millis == 0 { to } else { from }, to, start: now, duration: Duration::from_millis(millis), ease };
    }

    /// Jumps to `value`.
    pub fn set(&mut self, value: f32) {
        *self = Tween::at(value);
    }

    pub fn value(&self, now: Instant) -> f32 {
        if self.duration.is_zero() {
            return self.to;
        }
        let t = now.saturating_duration_since(self.start).as_secs_f32() / self.duration.as_secs_f32();
        if t >= 1.0 {
            self.to
        } else {
            self.from + (self.to - self.from) * self.ease.apply(t)
        }
    }

    pub fn active(&self, now: Instant) -> bool {
        !self.duration.is_zero() && now.saturating_duration_since(self.start) < self.duration
    }
}

/// Progress (0..=1, eased) of row `index` of a list whose entrance started
/// `elapsed` ago: rows start [`STAGGER`] ms apart, and rows past
/// [`STAGGER_ROWS`] are there from the start.
pub fn row_progress(index: usize, elapsed: Duration) -> f32 {
    if index >= STAGGER_ROWS {
        return 1.0;
    }
    let local = elapsed.as_millis() as f32 - (index as u64 * STAGGER) as f32;
    Ease::Appear.apply((local / ROW as f32).clamp(0.0, 1.0))
}

/// How long a staggered entrance takes in all.
pub fn entrance_millis() -> u64 {
    (STAGGER_ROWS as u64 - 1) * STAGGER + ROW
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn easing_curves_start_end_and_lean_the_right_way() {
        for ease in [Ease::Appear, Ease::Travel, Ease::Leave] {
            assert!(ease.apply(0.0).abs() < 0.001);
            assert!((ease.apply(1.0) - 1.0).abs() < 0.001);
        }
        // Appearing is fast first, leaving is slow first.
        assert!(Ease::Appear.apply(0.3) > 0.6);
        assert!(Ease::Leave.apply(0.3) < 0.2);
        // Never overshoots (no bounce).
        for i in 0..=100 {
            let v = Ease::Appear.apply(i as f32 / 100.0);
            assert!((0.0..=1.0001).contains(&v));
        }
    }

    #[test]
    fn rows_enter_in_order_and_late_rows_do_not_wait() {
        let at = Duration::from_millis(STAGGER * 2 + 1);
        assert!(row_progress(0, at) > row_progress(2, at));
        assert!(row_progress(3, at) < 0.001);
        assert_eq!(row_progress(STAGGER_ROWS, Duration::ZERO), 1.0);
        assert_eq!(row_progress(STAGGER_ROWS - 1, Duration::from_millis(entrance_millis())), 1.0);
    }

    #[test]
    fn tweens_are_instant_when_motion_is_off() {
        // Tests run with motion off, so snapshots never catch a half-open window.
        let mut t = Tween::at(0.0);
        let now = Instant::now();
        t.go(1.0, now, PANEL, Ease::Appear);
        assert_eq!(t.value(now), 1.0);
        assert!(!t.active(now));
    }
}
