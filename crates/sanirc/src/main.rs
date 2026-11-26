//! sanirc — desktop IRC client.

mod buffer;
mod input;
mod network;
mod theme;
mod workspace;

use gpui::{
    App, Application, Bounds, TitlebarOptions, WindowBounds, WindowOptions, prelude::*, px, size,
};

use workspace::Workspace;

fn main() {
    Application::new().run(|cx: &mut App| {
        workspace::bind_keys(cx);
        cx.on_window_closed(|cx| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();

        let bounds = Bounds::centered(None, size(px(1100.), px(700.)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some("sanirc".into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        let window = cx
            .open_window(options, |window, cx| {
                let ws = cx.new(Workspace::new);
                ws.update(cx, |ws, cx| ws.focus_input(window, cx));
                ws
            })
            .expect("failed to open window");

        // `sanirc <host> [port] [-plain|-insecure]` connects right away.
        let args: Vec<String> = std::env::args().skip(1).collect();
        if !args.is_empty() {
            let _ = window.update(cx, |ws, _window, cx| {
                ws.execute(&format!("/server {}", args.join(" ")), cx)
            });
        }
        cx.activate(true);
    });
}
