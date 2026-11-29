//! Remembering the main window across restarts (`state/window.toml`): its
//! position, size, maximized/fullscreen, minimized, which display it was on, and
//! the widths of its panes.
//!
//! The saved state is applied when the window opens, kept up to date while it
//! moves and resizes, and written when the app quits.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use gpui::{App, Bounds, DisplayId, Entity, Pixels, Window, WindowBounds, point, px, size};
use sanirc_config::{Layout, Paths, Rect, WindowMode, WindowPlacement, WindowState, place_window};

/// Size of the window when there is nothing saved.
const DEFAULT_SIZE: (f32, f32) = (1100., 700.);

/// Where and how to open the window.
pub struct Placement {
    pub bounds: WindowBounds,
    pub display: Option<DisplayId>,
    /// Minimize right after opening.
    pub minimized: bool,
}

/// The main window's last known state, shared between the bounds observer, the
/// workspace (pane widths) and the quit handler.
#[derive(Clone)]
pub struct WindowMemory {
    path: Option<PathBuf>,
    state: Rc<RefCell<WindowState>>,
}

impl WindowMemory {
    pub fn load(paths: Option<&Paths>) -> Self {
        let path = paths.map(Paths::window);
        let state = path.as_deref().map(WindowState::load).unwrap_or_default();
        Self {
            path,
            state: Rc::new(RefCell::new(state)),
        }
    }

    /// The saved placement, fitted to the displays connected now; the default
    /// size centred on the primary display if nothing was saved.
    pub fn placement(&self, cx: &App) -> Placement {
        let Some(saved) = self.state.borrow().window.clone() else {
            let (w, h) = DEFAULT_SIZE;
            return Placement {
                bounds: WindowBounds::Windowed(Bounds::centered(None, size(px(w), px(h)), cx)),
                display: None,
                minimized: false,
            };
        };
        let found = saved.display.as_deref().and_then(|uuid| {
            cx.displays()
                .into_iter()
                .find(|d| d.uuid().is_ok_and(|u| u.to_string() == uuid))
        });
        let fallback = cx.primary_display();
        let target = found.clone().or(fallback);
        let rect = match &target {
            Some(t) => place_window(
                saved.bounds,
                found.map(|d| to_rect(d.bounds())),
                to_rect(t.bounds()),
            ),
            None => saved.bounds,
        };
        let bounds = to_bounds(rect);
        Placement {
            bounds: match saved.mode {
                WindowMode::Windowed => WindowBounds::Windowed(bounds),
                WindowMode::Maximized => WindowBounds::Maximized(bounds),
                WindowMode::Fullscreen => WindowBounds::Fullscreen(bounds),
            },
            display: target.map(|d| d.id()),
            minimized: saved.minimized,
        }
    }

    pub fn layout(&self) -> Layout {
        self.state.borrow().layout
    }

    pub fn set_layout(&self, layout: Layout) {
        self.state.borrow_mut().layout = layout;
    }

    /// Follow the window's moves and resizes for as long as `owner` (its root
    /// view) lives.
    pub fn track<T: 'static>(&self, owner: &Entity<T>, window: &mut Window, cx: &mut App) {
        let memory = self.clone();
        owner.update(cx, |_, cx| {
            cx.observe_window_bounds(window, move |_, window, cx| memory.record(window, cx))
                .detach();
        });
    }

    /// Write the file on quit.
    pub fn save_on_quit(&self, cx: &App) {
        let memory = self.clone();
        cx.on_app_quit(move |_| {
            memory.save();
            async {}
        })
        .detach();
    }

    fn record(&self, window: &Window, cx: &App) {
        let mut state = self.state.borrow_mut();
        // There is no "is minimized" query; a minimized window is moved off every
        // display (Windows parks it at -32000,-32000). Keep what it restores to.
        let live = window.bounds();
        let on_screen = cx.displays().iter().any(|d| d.bounds().intersects(&live));
        if !on_screen {
            if let Some(w) = state.window.as_mut() {
                w.minimized = true;
            }
            return;
        }
        let (mode, bounds) = match window.window_bounds() {
            WindowBounds::Windowed(b) => (WindowMode::Windowed, b),
            WindowBounds::Maximized(b) => (WindowMode::Maximized, b),
            WindowBounds::Fullscreen(b) => (WindowMode::Fullscreen, b),
        };
        let display = window
            .display(cx)
            .and_then(|d| d.uuid().ok())
            .map(|u| u.to_string());
        state.window = Some(WindowPlacement::new(mode, false, to_rect(bounds), display));
    }

    fn save(&self) {
        let Some(path) = &self.path else { return };
        if let Err(e) = self.state.borrow().save(path) {
            eprintln!("sanirc: could not save {}: {e}", path.display());
        }
    }
}

fn to_rect(b: Bounds<Pixels>) -> Rect {
    Rect::new(
        b.origin.x.into(),
        b.origin.y.into(),
        b.size.width.into(),
        b.size.height.into(),
    )
}

fn to_bounds(r: Rect) -> Bounds<Pixels> {
    Bounds::new(point(px(r.x), px(r.y)), size(px(r.width), px(r.height)))
}
