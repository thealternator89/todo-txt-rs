#![cfg_attr(all(not(debug_assertions), target_os = "windows"), windows_subsystem = "windows")]

mod app;
mod autocomplete;
mod branding;
mod colors;
mod config;
mod modal;
mod store;
mod todo;

use gpui_kit::component::{Theme, TitleBar};
use gpui_kit::*;

use crate::app::TodoApp;

fn main() {
    let initial_path = store::resolve_initial_path();
    let initial_config = config::AppConfig::load();

    gpui_kit::application()
        .with_assets(branding::AppAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            branding::install_platform_app_icon();
            Theme::change(initial_config.color_scheme.to_theme_mode(), None, cx);

            let mut options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    size(px(960.), px(680.)),
                    cx,
                ))),
                window_min_size: Some(size(px(640.), px(420.))),
                ..TitleBar::window_options()
            };
            options.titlebar = Some(TitlebarOptions {
                title: Some("Todo.txt".into()),
                ..TitleBar::title_bar_options()
            });

            let path = initial_path.clone();
            let config = initial_config.clone();
            gpui_kit::open_window(options, cx, |window, cx| {
                branding::apply_window_icon(window);
                cx.new(|cx| TodoApp::new(path, config, window, cx))
            })
            .expect("failed to open todo.txt window");

            cx.activate(true);
        });
}
