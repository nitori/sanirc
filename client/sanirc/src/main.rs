//! sanirc — desktop IRC client.

// A GUI program on Windows: no console window when started. Output still
// reaches a parent that captures it (RustRover's run window); everything that
// matters is in the app log anyway.
#![cfg_attr(windows, windows_subsystem = "windows")]

mod actions;
mod banmask;
mod buffer;
mod certs;
mod dialog;
mod form;
mod input;
mod menu;
mod network;
mod passwords;
mod replay;
mod replies;
mod router;
mod scrollbar;
mod selection;
mod settings;
mod testbuffer;
mod text_nav;
mod theme;
mod typing;
mod ui;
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
    // A portable copy whose folder can't be used runs with defaults and
    // writes nothing; the workspace tells why.
    let (paths, portable_error) = match sanirc_config::Paths::resolve(config_dir) {
        Ok(paths) => (paths, None),
        Err(e) => (None, Some(e)),
    };
    // Kept alive until exit; dropping it stops file logging.
    let _app_log = paths.as_ref().and_then(|p| start_app_log(&p.logs_dir()));
    log::info!("sanirc {} starting", env!("CARGO_PKG_VERSION"));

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
                let ws = cx.new(|cx| {
                    Workspace::new(
                        paths.clone(),
                        portable_error.clone(),
                        memory.clone(),
                        window,
                        cx,
                    )
                });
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

/// The app log (`logs/sanirc_rCURRENT.log`): diagnostics of the app itself, not chat.
/// Level from `$SANIRC_LOG` (e.g. `debug`, `sanirc=debug,rustls=warn`), else
/// `info`; warnings also go to stderr. Rotated daily or at 5 MB, the last seven
/// rotated files kept gzipped. Panics are logged with a backtrace: a GUI build
/// on Windows has no console to show them.
fn start_app_log(dir: &std::path::Path) -> Option<flexi_logger::LoggerHandle> {
    use flexi_logger::{Age, Cleanup, Criterion, Duplicate, FileSpec, Logger, Naming};
    let spec = std::env::var("SANIRC_LOG").unwrap_or_else(|_| "info".into());
    let handle = Logger::try_with_str(&spec)
        .or_else(|_| Logger::try_with_str("info"))
        .ok()?
        .log_to_file(FileSpec::default().directory(dir).basename("sanirc"))
        .rotate(
            Criterion::AgeOrSize(Age::Day, 5 * 1024 * 1024),
            Naming::Timestamps,
            Cleanup::KeepCompressedFiles(7),
        )
        .append()
        .duplicate_to_stderr(Duplicate::Warn)
        .format_for_files(flexi_logger::detailed_format)
        .start()
        .map_err(|e| eprintln!("sanirc: cannot write the app log in {}: {e}", dir.display()))
        .ok()?;
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let backtrace = std::backtrace::Backtrace::force_capture();
        log::error!("panic: {info}\n{backtrace}");
        default_hook(info);
    }));
    Some(handle)
}
