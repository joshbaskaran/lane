mod cli;
mod demo;
mod diagnostics;
mod discovery;
mod filter;
mod graph;
mod history;
mod ipc;
mod launch;
mod routing;
mod routing_session;
mod setup;
mod storage;
mod tray;
mod ui;
mod validation;
use gpui::{prelude::*, *};
use std::{process::ExitCode, time::Duration};

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if let [command, tail @ ..] = args.as_slice()
        && command == "routing-session"
    {
        return routing_session::run(tail);
    }
    if let [command, rest @ ..] = args.as_slice()
        && (command == "launch" || command == "__lane_child" || command == "__lane_watch")
    {
        return launch::execute(command, rest);
    }
    if let [cmd, tail @ ..] = args.as_slice()
        && cmd == "diagnostics"
        && (tail.is_empty()
            || (tail.len() == 1
                && matches!(tail[0].to_str(), Some("on" | "off" | "clear" | "--json"))))
    {
        return match diagnostics::cli(tail.first().and_then(|a| a.to_str())) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("Lane diagnostics: {e}");
                ExitCode::FAILURE
            }
        };
    }
    let tray_mode = args == ["--tray"];
    let live = args == ["--live"] || tray_mode;
    if let [command, tail @ ..] = args.as_slice()
        && let Some(command) = command.to_str()
        && let Some(json) = cli::options(command, tail)
    {
        return cli::run(command, json);
    }
    if args == ["--version"] {
        println!("Lane {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }
    if args == ["--help"] {
        println!("{}", cli::HELP);
        return ExitCode::SUCCESS;
    }
    if !args.is_empty() && args != ["--demo"] && !live {
        eprintln!("{}", cli::HELP);
        return ExitCode::from(2);
    }
    let tray = tray_mode.then(tray::connect).flatten();
    let store = (!live).then(storage::Store::open);
    gpui_platform::application().run(move |cx| {
        gpui_component::init(cx);
        gpui_component::Theme::change(gpui_component::ThemeMode::Dark, None, cx);
        if let Some(tray) = tray {
            tray.run(cx);
            return;
        }
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit()
            }
        })
        .detach();
        cx.open_window(window_options(live, cx), move |window, cx| {
            let Some(store) = store else {
                let view = cx.new(|cx| ui::device::Device::new(window, cx, tray_mode));
                return cx.new(|cx| gpui_component::Root::new(view, window, cx));
            };
            let view = cx.new(|cx: &mut Context<ui::Dashboard>| {
                cx.spawn(async move |weak, cx| {
                    loop {
                        cx.background_executor().timer(Duration::from_secs(1)).await;
                        if weak
                            .update(cx, |view, cx| {
                                view.advance();
                                cx.notify();
                            })
                            .is_err()
                        {
                            break;
                        }
                    }
                })
                .detach();
                ui::Dashboard::new(window, cx, store)
            });
            cx.new(|cx| gpui_component::Root::new(view, window, cx))
        })
        .detach_and_log_err(cx);
        cx.activate(true);
    });
    ExitCode::SUCCESS
}

fn window_options(live: bool, cx: &App) -> WindowOptions {
    let bounds = Bounds::centered(None, size(px(1200.), px(800.)), cx);
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_min_size: Some(size(px(800.), px(550.))),
        titlebar: Some(TitlebarOptions {
            title: Some(
                if live {
                    "Lane · This device"
                } else {
                    "Lane · Demo"
                }
                .into(),
            ),
            ..Default::default()
        }),
        ..Default::default()
    }
}
