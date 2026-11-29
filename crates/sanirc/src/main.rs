//! sanirc — desktop IRC client.

mod actions;
mod buffer;
mod form;
mod input;
mod menu;
mod network;
mod router;
mod selection;
mod settings;
mod testbuffer;
mod theme;
mod window_state;
mod workspace;

use std::path::PathBuf;

use gpui::{App, Application, TitlebarOptions, WindowOptions, prelude::*};

use window_state::WindowMemory;
use workspace::Workspace;

fn main() {
    // `--config-dir <path>` overrides the configuration directory; anything else
    // is `/server` arguments.
    let mut config_dir = None;
    let mut server_args = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--config-dir" => config_dir = args.next().map(PathBuf::from),
            _ => server_args.push(arg),
        }
    }
    let paths = sanirc_config::Paths::resolve(config_dir);

    Application::new().run(move |cx: &mut App| {
        actions::bind_keys(cx);
        menu::bind_keys(cx);
        cx.on_window_closed(|cx| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();

        let memory = WindowMemory::load(paths.as_ref());
        memory.save_on_quit(cx);
        let placement = memory.placement(cx);
        let options = WindowOptions {
            window_bounds: Some(placement.bounds),
            display_id: placement.display,
            titlebar: Some(TitlebarOptions {
                title: Some("sanirc".into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        let window = cx
            .open_window(options, |window, cx| {
                let ws = cx.new(|cx| Workspace::new(paths.clone(), memory.clone(), window, cx));
                ws.update(cx, |ws, cx| ws.focus_input(window, cx));
                memory.track(&ws, window, cx);
                ws
            })
            .expect("failed to open window");
        if placement.minimized {
            let _ = window.update(cx, |_, window, _| window.minimize_window());
        }

        // `sanirc <host|network> [port] [-plain|-insecure]` connects right away;
        // otherwise the networks marked `autoconnect` do.
        let _ = window.update(cx, |ws, _window, cx| {
            if server_args.is_empty() {
                ws.autoconnect(cx);
            } else {
                ws.execute(&format!("/server {}", server_args.join(" ")), cx);
            }
        });
        cx.activate(true);
    });
}
