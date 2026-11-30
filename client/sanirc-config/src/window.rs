//! `state/window.toml`: the main window's placement and the sizes of its
//! panes, as they were when sanirc last quit, so the next start looks the same.
//! Machine-managed: written on exit.
//!
//! Plain data, no UI types: coordinates and sizes are logical pixels; window
//! coordinates are in the desktop's global space, as the UI toolkit reports them.

use std::path::Path;

use serde::{Deserialize, Serialize};

const VERSION: u32 = 1;

/// The whole file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WindowState {
    #[serde(default = "version")]
    pub version: u32,
    /// Where the window was; `None` until it has been recorded once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<WindowPlacement>,
    #[serde(default)]
    pub layout: Layout,
}

/// How the window is shown, apart from being minimized.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WindowMode {
    #[default]
    Windowed,
    Maximized,
    Fullscreen,
}

/// A rectangle in logical pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Rect {
    pub fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    fn center(&self) -> (f32, f32) {
        (self.x + self.width / 2., self.y + self.height / 2.)
    }

    fn contains(&self, (px, py): (f32, f32)) -> bool {
        px >= self.x && px < self.x + self.width && py >= self.y && py < self.y + self.height
    }

    fn is_valid(&self) -> bool {
        [self.x, self.y, self.width, self.height]
            .iter()
            .all(|v| v.is_finite())
            && self.width >= 1.
            && self.height >= 1.
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WindowPlacement {
    #[serde(default)]
    pub mode: WindowMode,
    /// Minimized to the taskbar/dock; `mode` is what it restores to.
    #[serde(default)]
    pub minimized: bool,
    /// The window's normal (restored) bounds; for a maximized or fullscreen
    /// window, where it goes when un-maximized.
    #[serde(flatten)]
    pub bounds: Rect,
    /// Stable identifier of the display the window was on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display: Option<String>,
}

/// Widths of the resizable parts of the main window.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Layout {
    /// The buffer list on the left.
    pub sidebar_width: f32,
    /// The channel user list on the right.
    pub userlist_width: f32,
    /// The nick column of the scrollback, left of the messages.
    pub nick_width: f32,
}

/// One resizable width: its default and the range it is kept in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pane {
    Sidebar,
    Userlist,
    Nick,
}

impl Pane {
    pub fn default_width(self) -> f32 {
        match self {
            Pane::Sidebar => 190.,
            Pane::Userlist => 180.,
            Pane::Nick => 120.,
        }
    }

    pub fn clamp(self, width: f32) -> f32 {
        let (min, max) = match self {
            Pane::Sidebar => (100., 600.),
            Pane::Userlist => (100., 600.),
            Pane::Nick => (40., 400.),
        };
        if width.is_finite() {
            width.clamp(min, max)
        } else {
            self.default_width()
        }
    }
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            sidebar_width: Pane::Sidebar.default_width(),
            userlist_width: Pane::Userlist.default_width(),
            nick_width: Pane::Nick.default_width(),
        }
    }
}

impl Layout {
    pub fn width(&self, pane: Pane) -> f32 {
        match pane {
            Pane::Sidebar => self.sidebar_width,
            Pane::Userlist => self.userlist_width,
            Pane::Nick => self.nick_width,
        }
    }

    /// Set a width, kept within the pane's range.
    pub fn set_width(&mut self, pane: Pane, width: f32) {
        let width = pane.clamp(width);
        match pane {
            Pane::Sidebar => self.sidebar_width = width,
            Pane::Userlist => self.userlist_width = width,
            Pane::Nick => self.nick_width = width,
        }
    }

    fn clamped(mut self) -> Self {
        for pane in [Pane::Sidebar, Pane::Userlist, Pane::Nick] {
            self.set_width(pane, self.width(pane));
        }
        self
    }
}

fn version() -> u32 {
    VERSION
}

impl Default for WindowState {
    fn default() -> Self {
        Self {
            version: VERSION,
            window: None,
            layout: Layout::default(),
        }
    }
}

impl WindowPlacement {
    pub fn new(mode: WindowMode, minimized: bool, bounds: Rect, display: Option<String>) -> Self {
        Self {
            mode,
            minimized,
            bounds,
            display,
        }
    }
}

impl WindowState {
    /// Read the file. It is only a cache: a missing or unreadable file yields
    /// the defaults, nonsensical bounds are dropped, widths are kept in range.
    pub fn load(path: &Path) -> Self {
        let Some(mut state) = std::fs::read_to_string(path)
            .ok()
            .and_then(|text| crate::parse::<Self>(&text, path).ok())
            .map(|l| l.value)
        else {
            return Self::default();
        };
        if state.window.as_ref().is_some_and(|w| !w.bounds.is_valid()) {
            state.window = None;
        }
        state.layout = state.layout.clamped();
        state
    }

    pub fn to_toml(&self) -> String {
        let header = "# Main window placement and pane sizes, restored on start. Written by \
                      sanirc on exit; delete it to reset them.\n";
        let body = toml::to_string(self).expect("plain data always serialises");
        format!("{header}{body}")
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        crate::write_atomic(path, &self.to_toml())
    }
}

/// Where to put saved `bounds` now.
///
/// `display` is the saved display's area if it is still connected, `fallback`
/// the area to use otherwise (the primary display). Bounds whose centre is still
/// on their display are kept exactly; bounds that no longer fit it (resolution
/// changed) are shrunk and moved onto it; bounds whose display is gone keep
/// their size and are centred on the fallback.
pub fn place(bounds: Rect, display: Option<Rect>, fallback: Rect) -> Rect {
    match display {
        Some(area) if area.contains(bounds.center()) => bounds,
        Some(area) => clamp_into(bounds, area),
        None => centre_in(bounds, fallback),
    }
}

fn clamp_into(b: Rect, area: Rect) -> Rect {
    let width = b.width.min(area.width);
    let height = b.height.min(area.height);
    Rect {
        x: b.x.clamp(area.x, area.x + area.width - width),
        y: b.y.clamp(area.y, area.y + area.height - height),
        width,
        height,
    }
}

fn centre_in(b: Rect, area: Rect) -> Rect {
    let width = b.width.min(area.width);
    let height = b.height.min(area.height);
    Rect {
        x: area.x + (area.width - width) / 2.,
        y: area.y + (area.height - height) / 2.,
        width,
        height,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAIN: Rect = Rect {
        x: 0.,
        y: 0.,
        width: 1920.,
        height: 1080.,
    };
    const LEFT: Rect = Rect {
        x: -1280.,
        y: 0.,
        width: 1280.,
        height: 1024.,
    };

    fn temp_file(name: &str) -> (std::path::PathBuf, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("sanirc-window-{name}-{}", std::process::id()));
        let path = dir.join("state").join("window.toml");
        (dir, path)
    }

    #[test]
    fn toml_round_trip() {
        let s = WindowState {
            window: Some(WindowPlacement::new(
                WindowMode::Maximized,
                true,
                Rect::new(-1200., 40.5, 1100., 700.),
                Some("abc-123".into()),
            )),
            layout: Layout {
                sidebar_width: 220.,
                userlist_width: 150.,
                nick_width: 90.5,
            },
            ..Default::default()
        };
        let text = s.to_toml();
        let back: WindowState = crate::parse(&text, Path::new("window.toml")).unwrap().value;
        assert_eq!(back, s);
        assert!(text.contains("[window]\nmode = \"maximized\""), "{text}");
        assert!(text.contains("minimized = true"), "{text}");
        assert!(text.contains("width = 1100"), "{text}");
        assert!(text.contains("[layout]\nsidebar_width = 220"), "{text}");
    }

    #[test]
    fn load_missing_and_broken_yield_defaults() {
        let (dir, path) = temp_file("load");
        assert_eq!(WindowState::load(&path), WindowState::default());

        let s = WindowState {
            window: Some(WindowPlacement::new(
                WindowMode::Windowed,
                false,
                Rect::new(10., 20., 800., 600.),
                None,
            )),
            ..Default::default()
        };
        s.save(&path).unwrap();
        assert_eq!(WindowState::load(&path), s);

        std::fs::write(&path, "not toml [").unwrap();
        assert_eq!(WindowState::load(&path), WindowState::default());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn load_drops_bad_bounds_and_clamps_widths() {
        let (dir, path) = temp_file("clamp");
        let text = "[window]\nx = 1\ny = 2\nwidth = 0\nheight = 600\n\n\
                    [layout]\nsidebar_width = 5\nnick_width = 9000\n";
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        let s = WindowState::load(&path);
        assert_eq!(s.window, None, "zero width");
        assert_eq!(s.layout.sidebar_width, 100.);
        assert_eq!(s.layout.userlist_width, Pane::Userlist.default_width());
        assert_eq!(s.layout.nick_width, 400.);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn defaults_for_missing_keys() {
        let text = "[window]\nx = 1\ny = 2\nwidth = 300\nheight = 200\n";
        let s: WindowState = crate::parse(text, Path::new("w")).unwrap().value;
        let w = s.window.unwrap();
        assert_eq!(w.mode, WindowMode::Windowed);
        assert!(!w.minimized);
        assert_eq!(w.display, None);
        assert_eq!(s.version, VERSION);
        assert_eq!(s.layout, Layout::default());
    }

    #[test]
    fn set_width_clamps() {
        let mut l = Layout::default();
        l.set_width(Pane::Nick, 10.);
        assert_eq!(l.nick_width, 40.);
        l.set_width(Pane::Sidebar, 250.);
        assert_eq!(l.width(Pane::Sidebar), 250.);
        l.set_width(Pane::Userlist, f32::NAN);
        assert_eq!(l.userlist_width, Pane::Userlist.default_width());
    }

    #[test]
    fn kept_exactly_when_on_its_display() {
        // Partly off-screen, but centred on the left display: untouched.
        let b = Rect::new(-1500., 100., 1000., 700.);
        assert_eq!(place(b, Some(LEFT), MAIN), b);
    }

    #[test]
    fn clamped_when_display_shrank() {
        let b = Rect::new(1500., 900., 1000., 700.);
        let small = Rect::new(0., 0., 1280., 720.);
        assert_eq!(
            place(b, Some(small), MAIN),
            Rect::new(280., 20., 1000., 700.)
        );
        let huge = Rect::new(0., 0., 3000., 2000.);
        assert_eq!(place(huge, Some(small), MAIN), small);
    }

    #[test]
    fn centred_on_fallback_when_display_gone() {
        let b = Rect::new(-1200., 100., 1000., 600.);
        assert_eq!(place(b, None, MAIN), Rect::new(460., 240., 1000., 600.));
    }
}
