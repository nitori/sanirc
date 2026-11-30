//! Colours. A proper theming system comes later; this is a single dark theme.

use gpui::{Hsla, hsla, rgb};

use crate::buffer::Activity;

/// Default UI font: a monospace font that ships with the platform.
pub fn font_family() -> &'static str {
    if cfg!(target_os = "windows") {
        "Consolas"
    } else if cfg!(target_os = "macos") {
        "Menlo"
    } else {
        "DejaVu Sans Mono"
    }
}

pub fn background() -> Hsla {
    rgb(0x1e1f22).into()
}

pub fn panel() -> Hsla {
    rgb(0x2b2d31).into()
}

pub fn border() -> Hsla {
    rgb(0x3a3c41).into()
}

pub fn selection() -> Hsla {
    rgb(0x404249).into()
}

/// Background of selected scrollback text.
pub fn text_selection() -> Hsla {
    hsla(0.65, 0.6, 0.55, 0.45)
}

pub fn text() -> Hsla {
    rgb(0xdbdee1).into()
}

pub fn dim() -> Hsla {
    rgb(0x80848e).into()
}

pub fn accent() -> Hsla {
    rgb(0x5865f2).into()
}

pub fn error() -> Hsla {
    rgb(0xf23f43).into()
}

/// Detected links in messages.
pub fn link() -> Hsla {
    rgb(0x00a8fc).into()
}

/// The marker line above the first unseen line.
pub fn marker() -> Hsla {
    rgb(0xf23f43).into()
}

pub fn warning() -> Hsla {
    rgb(0xf0b232).into()
}

pub fn highlight_bg() -> Hsla {
    hsla(0.11, 0.8, 0.5, 0.12)
}

pub fn activity(a: Activity) -> Hsla {
    match a {
        Activity::None => dim(),
        Activity::Events => rgb(0xa0a4ad).into(),
        Activity::Messages => rgb(0xffffff).into(),
        Activity::Highlight => rgb(0xf0b232).into(),
    }
}

/// The 16 base IRC colours. Indices 16–98 (extended palette) are not mapped yet.
pub fn irc_color(index: u8) -> Option<Hsla> {
    const BASE: [u32; 16] = [
        0xffffff, 0x000000, 0x00007f, 0x009300, 0xff0000, 0x7f0000, 0x9c009c, 0xfc7f00, 0xffff00,
        0x00fc00, 0x009393, 0x00ffff, 0x0000fc, 0xff00ff, 0x7f7f7f, 0xd2d2d2,
    ];
    BASE.get(index as usize).map(|&c| rgb(c).into())
}

pub fn rgb_color(c: u32) -> Hsla {
    rgb(c).into()
}

/// Stable per-nick colour (FNV-1a over the rfc1459-folded nick).
pub fn nick_color(nick: &[u8]) -> Hsla {
    let cm = sanirc_client::proto::Casemapping::Rfc1459;
    let mut hash: u32 = 0x811c_9dc5;
    for &b in nick {
        hash ^= u32::from(cm.fold_byte(b));
        hash = hash.wrapping_mul(0x0100_0193);
    }
    let hue = (hash % 360) as f32 / 360.0;
    hsla(hue, 0.55, 0.68, 1.0)
}
