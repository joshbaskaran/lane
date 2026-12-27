mod demo;
mod filter;
mod graph;
mod storage;
mod ui;
use gpui::{prelude::*, *};
use std::{process::ExitCode, time::Duration};

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if !args.is_empty() && args != ["--demo"] {
        eprintln!("Usage: lane [--demo]");
        return if args == ["--help"] {
            ExitCode::SUCCESS
        } else {
            ExitCode::from(2)
        };
    }
    let store = storage::Store::open();
    gpui_platform::application().run(move |cx| {
        gpui_component::init(cx);
        gpui_component::Theme::change(gpui_component::ThemeMode::Dark, None, cx);
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit()
            }
        })
        .detach();
        let bounds = Bounds::centered(None, size(px(1200.), px(800.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(800.), px(550.))),
                titlebar: Some(TitlebarOptions {
                    title: Some("Lane · Demo".into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            move |window, cx| {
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
            },
        )
        .detach_and_log_err(cx);
        cx.activate(true);
    });
    ExitCode::SUCCESS
}
