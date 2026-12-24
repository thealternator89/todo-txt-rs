use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, Size, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::app::TodoApp;
use crate::config::UpdateConfig;
use crate::updater::{
    APP_VERSION, UpdateManager, UpdateReleaseInfo, UpdateSnapshot, UpdateStatus, tokio_runtime,
};

pub struct UpdateUiState {
    pub snapshot: UpdateSnapshot,
}

pub struct UpdateController {
    pub manager: Arc<UpdateManager>,
    pub state: Entity<UpdateUiState>,
}

impl Global for UpdateController {}

impl UpdateController {
    pub fn init(initial_update_config: UpdateConfig, cx: &mut App) {
        let (manager, rx) = UpdateManager::new(initial_update_config);
        let initial_snapshot = manager.initial_snapshot();
        let state = cx.new(|_| UpdateUiState {
            snapshot: initial_snapshot,
        });

        manager.start_background_loop();
        cx.set_global(Self {
            manager,
            state: state.clone(),
        });

        cx.spawn(async move |cx| {
            while let Ok(snapshot) = rx.recv().await {
                let _ = cx.update(|cx| {
                    state.update(cx, |ui, cx| {
                        ui.snapshot = snapshot;
                        cx.notify();
                    });
                    cx.refresh_windows();
                });
            }
        })
        .detach();
    }

    pub fn manager(cx: &App) -> Option<Arc<UpdateManager>> {
        cx.try_global::<Self>().map(|c| Arc::clone(&c.manager))
    }

    pub fn state(cx: &App) -> Option<Entity<UpdateUiState>> {
        cx.try_global::<Self>().map(|c| c.state.clone())
    }

    pub fn snapshot(cx: &App) -> UpdateSnapshot {
        Self::state(cx)
            .map(|state| state.read(cx).snapshot.clone())
            .unwrap_or_default()
    }

    pub fn sync_config(config: UpdateConfig, cx: &App) {
        let Some(manager) = Self::manager(cx) else {
            return;
        };
        tokio_runtime().spawn(async move {
            manager.update_config(config).await;
        });
    }

    pub fn trigger_check(is_manual: bool, cx: &App) {
        let Some(manager) = Self::manager(cx) else {
            return;
        };
        tokio_runtime().spawn(async move {
            if let Err(err) = manager.check_for_updates(is_manual).await {
                eprintln!("[updater] Update check failed: {err}");
            }
        });
    }

    pub fn trigger_download(info: UpdateReleaseInfo, cx: &App) {
        let Some(manager) = Self::manager(cx) else {
            return;
        };
        tokio_runtime().spawn(async move {
            if let Err(err) = manager.download_update(info).await {
                eprintln!("[updater] Update download failed: {err}");
            }
        });
    }

    pub fn skip_version(version: String, cx: &App) {
        let Some(manager) = Self::manager(cx) else {
            return;
        };
        tokio_runtime().spawn(async move {
            manager.skip_version(version).await;
        });
    }

    pub fn clear_skipped_version(cx: &App) {
        let Some(manager) = Self::manager(cx) else {
            return;
        };
        tokio_runtime().spawn(async move {
            manager.clear_skipped_version().await;
        });
    }
}

fn format_bytes_mb(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
}

fn release_info_from_status(status: &UpdateStatus) -> Option<&UpdateReleaseInfo> {
    match status {
        UpdateStatus::Available { info, .. }
        | UpdateStatus::Downloading { info, .. }
        | UpdateStatus::ReadyToInstall { info, .. }
        | UpdateStatus::Installing { info } => Some(info),
        UpdateStatus::Error { info, .. } => info.as_ref(),
        _ => None,
    }
}

/// Triggers silent NSIS installation on Tokio and quits the application on success.
pub fn trigger_install_ready_update(window: &mut Window, cx: &mut App) {
    let Some(manager) = UpdateController::manager(cx) else {
        return;
    };
    let (done_tx, done_rx) = async_channel::bounded(1);
    tokio_runtime().spawn(async move {
        let res = manager.install_ready_update().await;
        let _ = done_tx.send(res.is_ok()).await;
    });

    window
        .spawn(cx, async move |cx| {
            if matches!(done_rx.recv().await, Ok(true)) {
                let _ = cx.update(|_, cx| {
                    cx.quit();
                });
            }
        })
        .detach();
}

/// Opens the Update Details & Preferences dialog showing version comparison,
/// GitHub release notes link, download progress, update preferences, and actions.
pub fn open_update_modal(app_entity: Entity<TodoApp>, window: &mut Window, cx: &mut App) {
    let dialog_width = (window.viewport_size().width - px(32.))
        .min(px(520.))
        .max(px(340.));

    window.open_dialog(cx, move |dialog, _window, cx| {
        let snapshot = UpdateController::snapshot(cx);
        let status = snapshot.status.clone();
        let last_check = snapshot.last_check;
        let can_auto_install_mode = snapshot.can_auto_install;
        let update_cfg = app_entity.read(cx).update_config();
        let theme = cx.theme().clone();
        let mono_font = theme.mono_font_family.clone();

        let is_disabled = matches!(status, UpdateStatus::Disabled { .. });
        let is_checking = matches!(status, UpdateStatus::Checking);
        let is_installing = matches!(status, UpdateStatus::Installing { .. });
        let info_opt = release_info_from_status(&status).cloned();

        let mut body = v_flex().gap_3().text_sm().text_color(theme.foreground);

        if let Some(info) = info_opt.as_ref() {
            let release_url = info.release_url.clone();
            body = body.child(
                v_flex()
                    .p_3()
                    .gap_2()
                    .rounded(theme.radius)
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.sidebar)
                    .child(
                        h_flex()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap_2()
                                    .font_family(mono_font.clone())
                                    .text_xs()
                                    .child(
                                        div()
                                            .text_color(theme.muted_foreground)
                                            .child(format!("Current: v{APP_VERSION}")),
                                    )
                                    .child(div().text_color(theme.muted_foreground).child("→"))
                                    .child(
                                        div()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.foreground)
                                            .child(format!("Latest: v{}", info.version)),
                                    ),
                            )
                            .child(
                                Button::new("update-modal-release-notes")
                                    .ghost()
                                    .xsmall()
                                    .icon(Icon::new(IconName::ExternalLink).xsmall())
                                    .label("View Release Notes on GitHub")
                                    .on_click(move |_, _, cx| {
                                        cx.open_url(&release_url);
                                    }),
                            ),
                    ),
            );
        }

        match &status {
            UpdateStatus::Disabled { reason } => {
                body = body.child(
                    div()
                        .p_2p5()
                        .rounded(theme.radius)
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.secondary.opacity(0.4))
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(reason.clone()),
                );
            }
            UpdateStatus::Idle => {
                let text = match last_check {
                    Some(ts) => format!("Last checked at {}.", ts.format("%H:%M UTC")),
                    None => "Check GitHub Releases for new versions of Todo.txt.".to_string(),
                };
                body = body.child(div().text_xs().text_color(theme.muted_foreground).child(text));
            }
            UpdateStatus::Checking => {
                body = body.child(
                    h_flex()
                        .items_center()
                        .gap_2()
                        .child(Spinner::new().small())
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child("Checking for updates..."),
                        ),
                );
            }
            UpdateStatus::UpToDate { checked_at } => {
                body = body.child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(format!(
                            "Todo.txt v{APP_VERSION} is up to date (checked at {}).",
                            checked_at.format("%H:%M UTC")
                        )),
                );
            }
            UpdateStatus::Available {
                can_auto_install, ..
            } => {
                let msg = if *can_auto_install {
                    "A new version of Todo.txt is available to download and install."
                } else {
                    "A new version of Todo.txt is available on GitHub Releases."
                };
                body = body.child(div().text_xs().text_color(theme.muted_foreground).child(msg));
            }
            UpdateStatus::Downloading {
                downloaded_bytes,
                total_bytes,
                ..
            } => {
                let fraction = match total_bytes {
                    Some(total) if *total > 0 => {
                        (*downloaded_bytes as f32 / *total as f32).clamp(0.02, 1.0)
                    }
                    _ => 0.35,
                };
                let progress_text = match total_bytes {
                    Some(total) if *total > 0 => format!(
                        "{} / {} ({:.0}%)",
                        format_bytes_mb(*downloaded_bytes),
                        format_bytes_mb(*total),
                        (*downloaded_bytes as f64 / *total as f64) * 100.0
                    ),
                    _ => format!("{} downloaded...", format_bytes_mb(*downloaded_bytes)),
                };
                body = body.child(
                    v_flex()
                        .gap_2()
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child("Downloading update in the background. You can close this dialog and keep working."),
                        )
                        .child(
                            div()
                                .w_full()
                                .h(px(6.))
                                .rounded_full()
                                .bg(theme.secondary)
                                .overflow_hidden()
                                .child(
                                    div()
                                        .w(relative(fraction))
                                        .h_full()
                                        .bg(theme.primary),
                                ),
                        )
                        .child(
                            div()
                                .text_xs()
                                .font_family(mono_font)
                                .text_color(theme.muted_foreground)
                                .child(progress_text),
                        ),
                );
            }
            UpdateStatus::ReadyToInstall { .. } => {
                body = body.child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child("The installer has been downloaded and verified. Restart Todo.txt to apply the update."),
                );
            }
            UpdateStatus::Installing { .. } => {
                body = body.child(
                    h_flex()
                        .items_center()
                        .gap_2()
                        .child(Spinner::new().small())
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child("Preparing update installer..."),
                        ),
                );
            }
            UpdateStatus::Error { message, .. } => {
                body = body.child(
                    div()
                        .p_2p5()
                        .rounded(theme.radius)
                        .border_1()
                        .border_color(theme.danger)
                        .bg(theme.danger.opacity(0.1))
                        .text_xs()
                        .text_color(theme.foreground)
                        .child(message.clone()),
                );
            }
        }

        // Update preferences card
        let app_for_auto_check = app_entity.clone();
        let app_for_auto_download = app_entity.clone();
        let app_for_clear_skip = app_entity.clone();
        let skipped_version = update_cfg.skipped_version.clone();

        body = body.child(
            v_flex()
                .w_full()
                .p_3()
                .gap_3()
                .rounded(theme.radius)
                .border_1()
                .border_color(theme.border)
                .bg(theme.sidebar)
                .child(
                    h_flex()
                        .items_center()
                        .justify_between()
                        .gap_4()
                        .w_full()
                        .child(
                            v_flex()
                                .gap_0p5()
                                .flex_1()
                                .min_w_0()
                                .child(
                                    div()
                                        .text_sm()
                                        .font_weight(FontWeight::MEDIUM)
                                        .child("Automatically check for updates"),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child("Periodically check GitHub Releases in the background."),
                                ),
                        )
                        .child(
                            div().flex_shrink_0().child(
                                Switch::new("updates-auto-check-switch")
                                    .checked(update_cfg.auto_check)
                                    .on_change(move |checked, window, cx| {
                                        app_for_auto_check.update(cx, |app, cx| {
                                            app.set_auto_check_updates(*checked, cx);
                                        });
                                        window.refresh();
                                    }),
                            ),
                        ),
                )
                .child(
                    h_flex()
                        .items_center()
                        .justify_between()
                        .gap_4()
                        .w_full()
                        .child(
                            v_flex()
                                .gap_0p5()
                                .flex_1()
                                .min_w_0()
                                .child(
                                    div()
                                        .text_sm()
                                        .font_weight(FontWeight::MEDIUM)
                                        .child("Automatically download updates in background"),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child(if can_auto_install_mode {
                                            "Download and verify new installers automatically before prompting to restart."
                                        } else {
                                            "Download and verify new installers automatically (auto-install is currently Windows-only)."
                                        }),
                                ),
                        )
                        .child(
                            div().flex_shrink_0().child(
                                Switch::new("updates-auto-download-switch")
                                    .checked(update_cfg.auto_download)
                                    .on_change(move |checked, window, cx| {
                                        app_for_auto_download.update(cx, |app, cx| {
                                            app.set_auto_download_updates(*checked, cx);
                                        });
                                        window.refresh();
                                    }),
                            ),
                        ),
                )
                .when_some(skipped_version, |card, skipped_ver| {
                    card.child(div().h(px(1.)).w_full().bg(theme.border)).child(
                        h_flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(format!("Skipped version v{skipped_ver}")),
                            )
                            .child(
                                Button::new("clear-skipped-update-version")
                                    .ghost()
                                    .xsmall()
                                    .label("Clear")
                                    .on_click(move |_, window, cx| {
                                        app_for_clear_skip.update(cx, |app, cx| {
                                            app.clear_skipped_update_version(cx);
                                        });
                                        window.refresh();
                                    }),
                            ),
                    )
                }),
        );

        let footer_left = if let Some(info) = info_opt.as_ref() {
            if matches!(
                status,
                UpdateStatus::Available { .. } | UpdateStatus::ReadyToInstall { .. }
            ) {
                let ver = info.version.clone();
                let app_for_skip = app_entity.clone();
                Some(
                    Button::new("update-modal-skip")
                        .ghost()
                        .label("Skip this version")
                        .on_click(move |_, window, cx| {
                            app_for_skip.update(cx, |app, cx| {
                                app.skip_update_version(ver.clone(), cx);
                            });
                            window.close_dialog(cx);
                        }),
                )
            } else {
                None
            }
        } else {
            None
        };

        let mut footer_right = h_flex().gap_2();

        match &status {
            UpdateStatus::ReadyToInstall { .. } => {
                footer_right = footer_right
                    .child(
                        Button::new("update-modal-later")
                            .ghost()
                            .label("Later")
                            .on_click(|_, window, cx| {
                                window.close_dialog(cx);
                            }),
                    )
                    .child(
                        Button::new("update-modal-install")
                            .primary()
                            .icon(Icon::new(IconName::RefreshCw).small())
                            .label("Restart & Install")
                            .on_click(|_, window, cx| {
                                trigger_install_ready_update(window, cx);
                            }),
                    );
            }
            UpdateStatus::Available {
                info,
                can_auto_install,
            } => {
                footer_right = footer_right.child(
                    Button::new("update-modal-later")
                        .ghost()
                        .label("Later")
                        .on_click(|_, window, cx| {
                            window.close_dialog(cx);
                        }),
                );
                if *can_auto_install {
                    let info_dl = info.clone();
                    footer_right = footer_right.child(
                        Button::new("update-modal-download")
                            .primary()
                            .icon(Icon::new(IconName::Download).small())
                            .label("Download Update")
                            .on_click(move |_, _, cx| {
                                UpdateController::trigger_download(info_dl.clone(), cx);
                            }),
                    );
                } else {
                    let url = info.release_url.clone();
                    footer_right = footer_right.child(
                        Button::new("update-modal-open-release")
                            .primary()
                            .icon(Icon::new(IconName::ExternalLink).small())
                            .label("Open Release Page")
                            .on_click(move |_, window, cx| {
                                cx.open_url(&url);
                                window.close_dialog(cx);
                            }),
                    );
                }
            }
            UpdateStatus::Error { info, .. } => {
                let info_retry = info.clone();
                let can_retry_download = info_retry
                    .as_ref()
                    .is_some_and(|i| i.asset.is_some() && can_auto_install_mode);
                footer_right = footer_right
                    .child(
                        Button::new("update-modal-close")
                            .ghost()
                            .label("Close")
                            .on_click(|_, window, cx| {
                                window.close_dialog(cx);
                            }),
                    )
                    .when_some(info.as_ref().map(|i| i.release_url.clone()), |row, url| {
                        row.child(
                            Button::new("update-modal-error-release")
                                .ghost()
                                .icon(Icon::new(IconName::ExternalLink).small())
                                .label("Open Release Page")
                                .on_click(move |_, _, cx| {
                                    cx.open_url(&url);
                                }),
                        )
                    })
                    .child(
                        Button::new("update-modal-retry")
                            .primary()
                            .icon(Icon::new(IconName::RefreshCw).small())
                            .label("Retry")
                            .on_click(move |_, _, cx| {
                                if can_retry_download {
                                    if let Some(ref info) = info_retry {
                                        UpdateController::trigger_download(info.clone(), cx);
                                    }
                                } else {
                                    UpdateController::trigger_check(true, cx);
                                }
                            }),
                    );
            }
            UpdateStatus::Installing { .. } => {}
            _ => {
                footer_right = footer_right
                    .child(
                        Button::new("update-modal-close")
                            .outline()
                            .label("Close")
                            .on_click(|_, window, cx| {
                                window.close_dialog(cx);
                            }),
                    )
                    .child(
                        Button::new("update-modal-check")
                            .primary()
                            .disabled(is_disabled || is_checking || is_installing)
                            .loading(is_checking)
                            .icon(Icon::new(IconName::RefreshCw).small())
                            .label(if is_checking {
                                "Checking..."
                            } else {
                                "Check for Updates"
                            })
                            .on_click(|_, _, cx| {
                                UpdateController::trigger_check(true, cx);
                            }),
                    );
            }
        }

        dialog
            .width(dialog_width)
            .centered()
            .overlay_closable(!is_installing)
            .close_button(!is_installing)
            .title(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .pr_6()
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(
                                Icon::new(IconName::Download)
                                    .with_size(Size::Medium)
                                    .text_color(theme.primary),
                            )
                            .child("Update Todo.txt"),
                    )
                    .child(
                        div()
                            .px_2()
                            .py_0p5()
                            .rounded(theme.radius)
                            .bg(theme.sidebar)
                            .border_1()
                            .border_color(theme.border)
                            .text_xs()
                            .font_weight(FontWeight::NORMAL)
                            .text_color(theme.muted_foreground)
                            .child(format!("v{APP_VERSION}")),
                    ),
            )
            .child(body)
            .footer(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .child(div().when_some(footer_left, |slot, btn| slot.child(btn)))
                    .child(footer_right),
            )
    });
}
