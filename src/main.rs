#![cfg_attr(all(not(debug_assertions), target_os = "windows"), windows_subsystem = "windows")]

mod app;
mod autocomplete;
mod branding;
mod colors;
mod config;
mod modal;
mod store;
mod todo;
mod update_modal;
mod updater;

use std::path::PathBuf;

use gpui_kit::component::{Theme, TitleBar};
use gpui_kit::*;

use crate::app::TodoApp;

#[cfg(target_os = "macos")]
gpui_kit::actions!(todo_txt, [Quit]);

#[cfg(target_os = "macos")]
fn macos_app_menus() -> Vec<Menu> {
    vec![Menu::new("Todo.txt").items([MenuItem::action("Quit Todo.txt", Quit)])]
}

#[cfg(target_os = "macos")]
fn configure_macos_menu(cx: &mut App) {
    cx.on_action(|_: &Quit, cx| cx.quit());
    cx.bind_keys([KeyBinding::new("cmd-q", Quit, None)]);
    cx.set_menus(macos_app_menus());
}

fn open_default_window(path: PathBuf, cx: &mut App) -> Result<()> {
    let config = config::AppConfig::load();
    Theme::change(config.color_scheme.to_theme_mode(), None, cx);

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

    gpui_kit::open_window(options, cx, |window, cx| {
        branding::apply_window_icon(window);
        cx.new(|cx| TodoApp::new(path, config, window, cx))
    })?;

    cx.activate(true);
    Ok(())
}

fn main() {
    let initial_path = store::resolve_initial_path();
    let app = gpui_kit::application().with_assets(branding::AppAssets);

    #[cfg(target_os = "macos")]
    {
        let reopen_path = initial_path.clone();
        app.on_reopen(move |cx| {
            if cx.windows().is_empty()
                && let Err(err) = open_default_window(reopen_path.clone(), cx)
            {
                eprintln!("failed to reopen todo.txt window: {err}");
            }
        });
    }

    app.run(move |cx| {
        gpui_kit::init(cx);
        branding::install_platform_app_icon();
        #[cfg(target_os = "macos")]
        configure_macos_menu(cx);

        let initial_config = config::AppConfig::load();
        update_modal::UpdateController::init(initial_config.updates.clone(), cx);

        open_default_window(initial_path, cx).expect("failed to open todo.txt window");
    });
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::{KeyBinding, Keystroke, MenuItem, Quit, macos_app_menus};

    #[test]
    fn macos_app_menus_contains_quit_todo_txt() {
        let menus = macos_app_menus();
        assert_eq!(menus.len(), 1);
        assert_eq!(menus[0].name.as_ref(), "Todo.txt");
        assert_eq!(menus[0].items.len(), 1);

        match &menus[0].items[0] {
            MenuItem::Action {
                name,
                action,
                checked,
                disabled,
                ..
            } => {
                assert_eq!(name.as_ref(), "Quit Todo.txt");
                assert!(action.as_any().is::<Quit>());
                assert!(!checked);
                assert!(!disabled);
            }
            _ => panic!("expected Quit Todo.txt action menu item"),
        }
    }

    #[test]
    fn macos_quit_key_binding_uses_cmd_q() {
        let keystroke = Keystroke::parse("cmd-q").expect("cmd-q should parse");
        assert!(keystroke.modifiers.platform);
        assert!(!keystroke.modifiers.control);
        assert!(!keystroke.modifiers.alt);
        assert!(!keystroke.modifiers.shift);
        assert_eq!(keystroke.key, "q");

        let binding = KeyBinding::new("cmd-q", Quit, None);
        assert_eq!(binding.keystrokes().len(), 1);
        assert_eq!(binding.keystrokes()[0].inner(), &keystroke);
    }
}
