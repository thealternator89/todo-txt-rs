mod app;
mod store;
mod todo;

use gpui_kit::component::TitleBar;
use gpui_kit::*;

use crate::app::TodoApp;

fn main() {
    let initial_path = store::resolve_initial_path();

    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(move |cx| {
            gpui_kit::init(cx);

            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    size(px(960.), px(680.)),
                    cx,
                ))),
                window_min_size: Some(size(px(640.), px(420.))),
                ..TitleBar::window_options()
            };

            let path = initial_path.clone();
            gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| TodoApp::new(path, window, cx))
            })
            .expect("failed to open todo.txt window");

            cx.activate(true);
        });
}
