use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use chrono::{Local, NaiveDate};
use gpui_kit::assets::IconName;
use gpui_kit::base::{
    Checkbox as BaseCheckbox, CheckboxIndicator, CheckboxState, ElementExt as _, StyledExt as _,
};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::input::{Escape, IndentInline, Input, InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{
    ActiveTheme as _, Icon, Sizable as _, Theme, ThemeMode, TitleBar, WindowExt as _, h_flex,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::autocomplete::InlineAutocomplete;
use crate::branding;
use crate::colors::{context_color, priority_color, project_color};
use crate::config::{AppConfig, ColorScheme, UpdateConfig, format_recent_files_display};
use crate::modal::{TaskModal, TaskModalMode, TaskModalSubmit};
use crate::store::{FileWatcher, TodoStore, default_new_file_dir};
use crate::todo::{
    DatePart, DescriptionSegment, ReorderTarget, SortOrder, StatusFilter, TaskDraft, TaskStatus,
    TodoCounts, TodoItem, TodoList,
};
use crate::update_modal::{UpdateController, open_update_modal};
use crate::updater::{APP_VERSION, UpdateStatus};

#[derive(Debug, Clone)]
enum SyncStatus {
    Watching,
    Saved(String),
    Reloaded(String),
    Error(String),
}

impl SyncStatus {
    fn label(&self) -> String {
        match self {
            Self::Watching => "Watching".to_string(),
            Self::Saved(ts) => format!("Saved {ts}"),
            Self::Reloaded(ts) => format!("Reloaded {ts}"),
            Self::Error(msg) => format!("Error: {msg}"),
        }
    }
}

fn now_hms() -> String {
    Local::now().format("%H:%M:%S").to_string()
}

fn today_local() -> NaiveDate {
    Local::now().date_naive()
}

#[derive(Clone)]
struct DragTask {
    task_id: usize,
    label: String,
    priority: Option<char>,
    completed: bool,
}

impl Render for DragTask {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        h_flex()
            .items_center()
            .gap_2()
            .px_3()
            .py_2()
            .rounded_md()
            .border_1()
            .border_color(theme.drag_border)
            .bg(theme.colors.list)
            .opacity(0.92)
            .shadow_md()
            .max_w(px(420.))
            .child(
                Icon::new(IconName::GripVertical)
                    .small()
                    .text_color(theme.muted_foreground),
            )
            .when(!self.completed, |row| {
                row.when_some(self.priority, |row, prio| {
                    row.child(
                        Tag::color(priority_color(prio))
                            .rounded_full()
                            .font_semibold()
                            .child(prio.to_string()),
                    )
                })
            })
            .child(
                div()
                    .text_sm()
                    .truncate()
                    .when(self.completed, |el| {
                        el.line_through().text_color(theme.muted_foreground)
                    })
                    .child(self.label.clone()),
            )
    }
}

#[derive(Clone, Copy)]
struct RowDragContext {
    vis_idx: usize,
    visible_len: usize,
    is_file_order: bool,
    active_drag_id: Option<usize>,
    active_drop_gap: Option<usize>,
}

fn compute_drop_gap(
    rows: &[(usize, Bounds<Pixels>)],
    pointer_y: Pixels,
    dragged_id: usize,
) -> Option<usize> {
    let drag_idx = rows.iter().position(|(id, _)| *id == dragged_id)?;
    let mut gap = 0;
    for (_, bounds) in rows {
        if pointer_y < bounds.center().y {
            break;
        }
        gap += 1;
    }
    if gap == drag_idx || gap == drag_idx + 1 {
        None
    } else {
        Some(gap)
    }
}

fn drop_gap_target(rows: &[(usize, Bounds<Pixels>)], gap: usize) -> Option<ReorderTarget> {
    if rows.is_empty() {
        return None;
    }
    if gap < rows.len() {
        Some(ReorderTarget::Before(rows[gap].0))
    } else if gap == rows.len() {
        Some(ReorderTarget::After(rows[rows.len() - 1].0))
    } else {
        None
    }
}

pub struct TodoApp {
    config: AppConfig,
    store: TodoStore,
    todos: TodoList,
    add_input: Entity<InputState>,
    add_autocomplete: InlineAutocomplete,
    search_input: Entity<InputState>,
    new_task_priority: Option<char>,
    status_filter: StatusFilter,
    selected_project: Option<String>,
    selected_context: Option<String>,
    selected_priority: Option<char>,
    sort_order: SortOrder,
    row_bounds: Rc<RefCell<Vec<(usize, Bounds<Pixels>)>>>,
    dragging_task_id: Option<usize>,
    drag_drop_gap: Option<usize>,
    sync_status: SyncStatus,
    _watcher: Option<FileWatcher>,
    _watch_task: Option<Task<()>>,
    _modal_subscription: Option<Subscription>,
    _subscriptions: Vec<Subscription>,
}

impl TodoApp {
    pub fn new(
        initial_path: PathBuf,
        config: AppConfig,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut config = config;
        let mut store = TodoStore::new(initial_path);
        let (todos, sync_status) = match store.load() {
            Ok(list) => {
                if config.record_recent_file(store.path().to_path_buf())
                    && let Err(err) = config.save()
                {
                    eprintln!("failed to save config: {err}");
                }
                (list, SyncStatus::Watching)
            }
            Err(err) => (TodoList::default(), SyncStatus::Error(err.to_string())),
        };

        let add_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Add a task... e.g. (A) Ship release +app @work due:2026-12-31")
        });
        let search_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Filter tasks..."));

        let sub_add = cx.subscribe_in(
            &add_input,
            window,
            |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    let catalog = this.todos.autocomplete_catalog();
                    this.add_autocomplete.refresh(
                        this.add_input.read(cx),
                        &catalog,
                        today_local(),
                        true,
                    );
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => {
                    this.add_todo(window, cx);
                }
                _ => {}
            },
        );
        let sub_search = cx.subscribe_in(
            &search_input,
            window,
            |_, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            },
        );

        let mut subscriptions = vec![sub_add, sub_search];
        if let Some(update_state) = UpdateController::state(cx) {
            subscriptions.push(cx.observe(&update_state, |_, _, cx| cx.notify()));
        }

        let sort_order = config.sort_order;
        let mut app = Self {
            config,
            store,
            todos,
            add_input,
            add_autocomplete: InlineAutocomplete::default(),
            search_input,
            new_task_priority: None,
            status_filter: StatusFilter::All,
            selected_project: None,
            selected_context: None,
            selected_priority: None,
            sort_order,
            row_bounds: Rc::new(RefCell::new(Vec::new())),
            dragging_task_id: None,
            drag_drop_gap: None,
            sync_status,
            _watcher: None,
            _watch_task: None,
            _modal_subscription: None,
            _subscriptions: subscriptions,
        };

        app.start_watching(cx);
        app
    }

    fn start_watching(&mut self, cx: &mut Context<Self>) {
        self._watcher = None;
        self._watch_task = None;

        match FileWatcher::start(self.store.path()) {
            Ok((watcher, rx)) => {
                self._watcher = Some(watcher);
                let task = cx.spawn(async move |this, cx| {
                    while rx.recv().await.is_ok() {
                        // Debounce bursty filesystem events from editors/OS.
                        cx.background_executor()
                            .timer(Duration::from_millis(60))
                            .await;
                        while rx.try_recv().is_ok() {}
                        if this
                            .update(cx, |app, cx| app.handle_external_change(cx))
                            .is_err()
                        {
                            break;
                        }
                    }
                });
                self._watch_task = Some(task);
            }
            Err(err) => {
                self.sync_status = SyncStatus::Error(format!("Watch failed: {err}"));
            }
        }
    }

    fn clear_drag_state(&mut self) {
        self.dragging_task_id = None;
        self.drag_drop_gap = None;
    }

    fn handle_external_change(&mut self, cx: &mut Context<Self>) {
        match self.store.reload_if_changed() {
            Ok(Some(new_list)) => {
                self.todos = new_list;
                self.add_autocomplete.clear();
                self.clear_drag_state();
                self.sync_status = SyncStatus::Reloaded(now_hms());
                cx.notify();
            }
            Ok(None) => {}
            Err(err) => {
                self.sync_status = SyncStatus::Error(err.to_string());
                cx.notify();
            }
        }
    }

    fn persist(&mut self, cx: &mut Context<Self>) {
        match self.store.save(&self.todos) {
            Ok(()) => {
                self.sync_status = SyncStatus::Saved(now_hms());
            }
            Err(err) => {
                self.sync_status = SyncStatus::Error(err.to_string());
            }
        }
        cx.notify();
    }

    fn add_todo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let raw = self.add_input.read(cx).value().to_string();
        if self
            .todos
            .add_task(&raw, self.new_task_priority, today_local())
            .is_some()
        {
            self.add_input.update(cx, |input, cx| {
                input.set_value("", window, cx);
            });
            self.add_autocomplete.clear();
            self.new_task_priority = None;
            self.persist(cx);
        }
    }

    fn toggle_todo(&mut self, id: usize, cx: &mut Context<Self>) {
        if self.todos.toggle_complete(id, today_local()) {
            self.persist(cx);
        }
    }

    fn set_task_status(&mut self, id: usize, status: Option<TaskStatus>, cx: &mut Context<Self>) {
        if self.todos.set_status(id, status) {
            self.persist(cx);
        }
    }

    fn cycle_priority(&mut self, id: usize, cx: &mut Context<Self>) {
        if self.todos.cycle_priority(id) {
            self.persist(cx);
        }
    }

    fn delete_todo(&mut self, id: usize, cx: &mut Context<Self>) {
        if self.todos.delete_task(id) {
            self.persist(cx);
        }
    }

    fn clear_completed(&mut self, cx: &mut Context<Self>) {
        if self.todos.clear_completed() > 0 {
            self.persist(cx);
        }
    }

    fn cycle_new_task_priority(&mut self, cx: &mut Context<Self>) {
        self.new_task_priority = match self.new_task_priority {
            None => Some('A'),
            Some('A') => Some('B'),
            Some('B') => Some('C'),
            _ => None,
        };
        cx.notify();
    }

    fn open_new_task_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.add_autocomplete.clear();
        let raw = self.add_input.read(cx).value().to_string();
        let draft = TaskDraft::from_raw_input(&raw, self.new_task_priority, today_local());
        self.open_task_modal(
            TaskModalMode::Create {
                clear_quick_add: true,
            },
            draft,
            window,
            cx,
        );
    }

    fn open_edit_task_modal(&mut self, id: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(task) = self.todos.task_by_id(id) else {
            return;
        };
        let draft = TaskDraft::from_item(task);
        self.open_task_modal(TaskModalMode::Edit(id), draft, window, cx);
    }

    fn open_task_modal(
        &mut self,
        mode: TaskModalMode,
        draft: TaskDraft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let catalog = self.todos.autocomplete_catalog();
        let is_edit = matches!(mode, TaskModalMode::Edit(_));

        let modal = cx.new(|cx| {
            TaskModal::new(mode, draft, today_local(), catalog, window, cx)
        });

        let modal_for_sub = modal.clone();
        self._modal_subscription = Some(cx.subscribe_in(
            &modal,
            window,
            move |this, _, _: &TaskModalSubmit, window, cx| {
                let Some((mode, draft)) =
                    modal_for_sub.update(cx, |m, cx| m.prepare_submit(window, cx))
                else {
                    return;
                };
                this.apply_modal_save(mode, draft, window, cx);
                window.close_dialog(cx);
            },
        ));

        type CommitFn = Rc<dyn Fn(&mut Window, &mut App) -> bool>;

        let initial_focus = Cell::new(true);
        let app_weak = cx.entity().downgrade();
        let modal_for_commit = modal.clone();
        let commit: CommitFn = Rc::new(move |window, cx| {
            let Some((mode, draft)) =
                modal_for_commit.update(cx, |m, cx| m.prepare_submit(window, cx))
            else {
                return false;
            };
            let _ = app_weak.update(cx, |app, cx| {
                app.apply_modal_save(mode, draft, window, cx);
            });
            true
        });

        let title = if is_edit {
            "Edit Task"
        } else {
            "New Task"
        };
        let save_label = if is_edit { "Save" } else { "Add Task" };

        window.open_dialog(cx, move |dialog, window, cx| {
            if initial_focus.replace(false) {
                modal
                    .read(cx)
                    .description_focus_handle(cx)
                    .focus(window, cx);
            }

            let commit_ok = commit.clone();
            let commit_btn = commit.clone();

            dialog
                .title(title)
                .width(px(560.))
                .centered()
                .child(modal.clone())
                .on_ok(move |_, window, cx| commit_ok(window, cx))
                .footer(
                    DialogFooter::new()
                        .child(
                            Button::new("modal-cancel")
                                .outline()
                                .label("Cancel")
                                .on_click(|_, window, cx| {
                                    window.close_dialog(cx);
                                }),
                        )
                        .child(
                            Button::new("modal-save")
                                .primary()
                                .label(save_label)
                                .on_click(move |_, window, cx| {
                                    if commit_btn(window, cx) {
                                        window.close_dialog(cx);
                                    }
                                }),
                        ),
                )
        });
    }

    fn apply_modal_save(
        &mut self,
        mode: TaskModalMode,
        draft: TaskDraft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match mode {
            TaskModalMode::Create { clear_quick_add } => {
                if self.todos.add_task_from_draft(&draft).is_some() {
                    if clear_quick_add {
                        self.add_input.update(cx, |input, cx| {
                            input.set_value("", window, cx);
                        });
                        self.new_task_priority = None;
                    }
                    self.persist(cx);
                }
            }
            TaskModalMode::Edit(id) => {
                if self.todos.update_task_from_draft(id, &draft)
                    || self.todos.add_task_from_draft(&draft).is_some()
                {
                    self.persist(cx);
                }
            }
        }
    }

    fn has_active_filters(&self, cx: &App) -> bool {
        self.status_filter != StatusFilter::All
            || self.selected_project.is_some()
            || self.selected_context.is_some()
            || self.selected_priority.is_some()
            || !self.search_input.read(cx).value().trim().is_empty()
    }

    fn clear_all_filters(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.status_filter = StatusFilter::All;
        self.selected_project = None;
        self.selected_context = None;
        self.selected_priority = None;
        self.search_input.update(cx, |input, cx| {
            input.set_value("", window, cx);
        });
        cx.notify();
    }

    fn save_config(&self) {
        if let Err(err) = self.config.save() {
            eprintln!("failed to save config: {err}");
        }
    }

    pub(crate) fn update_config(&self) -> UpdateConfig {
        self.config.updates.clone()
    }

    pub(crate) fn set_auto_check_updates(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.config.updates.auto_check = enabled;
        self.save_config();
        UpdateController::sync_config(self.config.updates.clone(), cx);
        cx.notify();
    }

    pub(crate) fn set_auto_download_updates(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.config.updates.auto_download = enabled;
        self.save_config();
        UpdateController::sync_config(self.config.updates.clone(), cx);
        cx.notify();
    }

    pub(crate) fn skip_update_version(&mut self, version: String, cx: &mut Context<Self>) {
        self.config.set_skipped_update_version(Some(version));
        self.save_config();
        if let Some(normalized) = self.config.updates.skipped_version.clone() {
            UpdateController::skip_version(normalized, cx);
        } else {
            UpdateController::clear_skipped_version(cx);
        }
        cx.notify();
    }

    pub(crate) fn clear_skipped_update_version(&mut self, cx: &mut Context<Self>) {
        self.config.set_skipped_update_version(None);
        self.save_config();
        UpdateController::clear_skipped_version(cx);
        cx.notify();
    }

    fn record_recent_file(&mut self, path: PathBuf) {
        if self.config.record_recent_file(path) {
            self.save_config();
        }
    }

    fn reset_file_view_state(&mut self) {
        self.add_autocomplete.clear();
        self.clear_drag_state();
        self.status_filter = StatusFilter::All;
        self.selected_project = None;
        self.selected_context = None;
        self.selected_priority = None;
    }

    fn open_file_dialog(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Select a todo.txt file".into()),
        });

        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await
                && let Some(path) = paths.into_iter().next()
            {
                let _ = this.update(cx, |app, cx| {
                    app.switch_file(path, cx);
                });
            }
        })
        .detach();
    }

    fn new_file_dialog(&mut self, cx: &mut Context<Self>) {
        let directory = default_new_file_dir(self.store.path());
        let rx = cx.prompt_for_new_path(&directory, Some("todo.txt"));

        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(path))) = rx.await {
                let _ = this.update(cx, |app, cx| {
                    app.create_new_file(path, cx);
                });
            }
        })
        .detach();
    }

    fn create_new_file(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let mut new_store = TodoStore::new(path.clone());
        match new_store.save(&TodoList::default()) {
            Ok(()) => {
                self.store = new_store;
                self.todos = TodoList::default();
                self.reset_file_view_state();
                self.sync_status = SyncStatus::Saved(now_hms());
                self.record_recent_file(path);
                self.start_watching(cx);
            }
            Err(err) => {
                self.sync_status = SyncStatus::Error(err.to_string());
            }
        }
        cx.notify();
    }

    fn switch_file(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.store = TodoStore::new(path.clone());
        self.reset_file_view_state();

        match self.store.load() {
            Ok(list) => {
                self.todos = list;
                self.sync_status = SyncStatus::Watching;
                self.record_recent_file(path);
            }
            Err(err) => {
                self.todos = TodoList::default();
                self.sync_status = SyncStatus::Error(err.to_string());
            }
        }
        self.start_watching(cx);
        cx.notify();
    }

    fn render_title_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let is_dark = theme.is_dark();
        let app_entity = cx.entity();
        let update_status = UpdateController::snapshot(cx).status;
        let update_icon = match update_status {
            UpdateStatus::Available { .. }
            | UpdateStatus::ReadyToInstall { .. }
            | UpdateStatus::Downloading { .. } => IconName::Download,
            _ => IconName::RefreshCw,
        };
        let update_highlight = matches!(
            update_status,
            UpdateStatus::Available { .. } | UpdateStatus::ReadyToInstall { .. }
        );
        let update_tooltip = match &update_status {
            UpdateStatus::ReadyToInstall { info, .. } => {
                format!("Update v{} ready to install", info.version)
            }
            UpdateStatus::Available { info, .. } => format!("Update v{} available", info.version),
            UpdateStatus::Downloading { .. } => "Downloading update...".to_string(),
            UpdateStatus::Checking => "Checking for updates...".to_string(),
            _ => format!("Updates (v{APP_VERSION})"),
        };
        let update_should_check = matches!(
            update_status,
            UpdateStatus::Idle | UpdateStatus::UpToDate { .. }
        );
        let app_for_updates = app_entity.clone();
        let primary_color = theme.primary;

        TitleBar::new()
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .pr_3()
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(
                                img(branding::APP_ICON_ASSET_PATH)
                                    .size(px(18.))
                                    .flex_shrink_0(),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .font_semibold()
                                    .child("todo.txt"),
                            ),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(
                                Button::new("open-file-btn")
                                    .ghost()
                                    .xsmall()
                                    .icon(IconName::FolderOpen)
                                    .label("Open")
                                    .dropdown_caret(true)
                                    .dropdown_menu_with_anchor(
                                        Anchor::TopRight,
                                        move |mut menu, _, cx| {
                                            let (recent_files, current_path) = {
                                                let app = app_entity.read(cx);
                                                let current = std::path::absolute(
                                                    app.store.path(),
                                                )
                                                .unwrap_or_else(|_| {
                                                    app.store.path().to_path_buf()
                                                });
                                                (app.config.recent_files.clone(), current)
                                            };

                                            menu = menu.min_w(px(220.)).max_w(px(360.));

                                            if !recent_files.is_empty() {
                                                menu = menu.label("Recent Files");
                                                let home = std::env::home_dir();
                                                let display_entries = format_recent_files_display(
                                                    &recent_files,
                                                    home.as_deref(),
                                                );
                                                for (path, (file_name, parent_dir)) in
                                                    recent_files.into_iter().zip(display_entries)
                                                {
                                                    let is_current = path == current_path;
                                                    let file_name: SharedString = file_name.into();
                                                    let parent_dir: Option<SharedString> =
                                                        parent_dir.map(Into::into);
                                                    let target = path.clone();
                                                    let app_for_click = app_entity.clone();

                                                    menu = menu.item(
                                                        PopupMenuItem::element(move |_, _| {
                                                            v_flex()
                                                                .min_w_0()
                                                                .flex_1()
                                                                .overflow_hidden()
                                                                .max_w(px(300.))
                                                                .when(parent_dir.is_some(), |el| {
                                                                    el.py_0p5()
                                                                })
                                                                .child(
                                                                    div()
                                                                        .text_sm()
                                                                        .truncate()
                                                                        .child(file_name.clone()),
                                                                )
                                                                .when_some(
                                                                    parent_dir.clone(),
                                                                    |col, dir| {
                                                                        col.child(
                                                                            div()
                                                                                .text_xs()
                                                                                .opacity(0.65)
                                                                                .truncate()
                                                                                .child(dir),
                                                                        )
                                                                    },
                                                                )
                                                        })
                                                        .checked(is_current)
                                                        .on_click(move |_, _, cx| {
                                                            app_for_click.update(cx, |this, cx| {
                                                                let current = std::path::absolute(
                                                                    this.store.path(),
                                                                )
                                                                .unwrap_or_else(|_| {
                                                                    this.store.path().to_path_buf()
                                                                });
                                                                if current != target {
                                                                    this.switch_file(
                                                                        target.clone(),
                                                                        cx,
                                                                    );
                                                                }
                                                            });
                                                        }),
                                                    );
                                                }
                                                menu = menu.separator();
                                            }

                                            let app_for_new = app_entity.clone();
                                            let app_for_other = app_entity.clone();
                                            menu.item(
                                                PopupMenuItem::new("New")
                                                    .icon(IconName::FilePlus)
                                                    .on_click(move |_, _, cx| {
                                                        app_for_new.update(cx, |this, cx| {
                                                            this.new_file_dialog(cx);
                                                        });
                                                    }),
                                            )
                                            .item(
                                                PopupMenuItem::new("Other")
                                                    .icon(IconName::FolderOpen)
                                                    .on_click(move |_, _, cx| {
                                                        app_for_other.update(cx, |this, cx| {
                                                            this.open_file_dialog(cx);
                                                        });
                                                    }),
                                            )
                                        },
                                    ),
                            )
                            .child(
                                Button::new("updates-btn")
                                    .ghost()
                                    .xsmall()
                                    .icon(update_icon)
                                    .when(update_highlight, |btn| btn.text_color(primary_color))
                                    .tooltip(update_tooltip)
                                    .on_click(move |_, window, cx| {
                                        if update_should_check {
                                            UpdateController::trigger_check(true, cx);
                                        }
                                        open_update_modal(app_for_updates.clone(), window, cx);
                                    }),
                            )
                            .child(
                                Button::new("theme-toggle-btn")
                                    .ghost()
                                    .xsmall()
                                    .icon(if is_dark {
                                        IconName::Sun
                                    } else {
                                        IconName::Moon
                                    })
                                    .tooltip(if is_dark {
                                        "Switch to light mode"
                                    } else {
                                        "Switch to dark mode"
                                    })
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        let next = if is_dark {
                                            ThemeMode::Light
                                        } else {
                                            ThemeMode::Dark
                                        };
                                        Theme::change(next, Some(window), cx);
                                        this.config.color_scheme =
                                            ColorScheme::from_theme_mode(next);
                                        this.save_config();
                                    })),
                            ),
                    ),
            )
    }

    fn render_sidebar(&self, counts: TodoCounts, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let priorities = self.todos.priority_counts();
        let projects = self.todos.project_counts();
        let contexts = self.todos.context_counts();
        let has_filters = self.has_active_filters(cx);

        let nav_row = |id: (&'static str, usize),
                       label: String,
                       count: usize,
                       selected: bool| {
            div()
                .id(id)
                .flex()
                .items_center()
                .justify_between()
                .px_2p5()
                .py_1()
                .rounded_md()
                .cursor_pointer()
                .text_sm()
                .when(selected, |el| {
                    el.bg(theme.sidebar_accent)
                        .text_color(theme.sidebar_accent_foreground)
                        .font_medium()
                })
                .when(!selected, |el| {
                    el.text_color(theme.sidebar_foreground)
                        .hover(|s| s.bg(theme.sidebar_accent.opacity(0.5)))
                })
                .child(div().truncate().child(label))
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(count.to_string()),
                )
        };

        v_flex()
            .w(px(220.))
            .flex_shrink_0()
            .h_full()
            .min_h_0()
            .bg(theme.sidebar)
            .border_r_1()
            .border_color(theme.sidebar_border)
            .child(
                div()
                    .id("sidebar-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .p_3()
                    .child(
                        v_flex()
                            .gap_4()
                            // Views
                            .child(
                                v_flex()
                                    .gap_0p5()
                                    .child(
                                        div()
                                            .px_2()
                                            .pb_1()
                                            .text_xs()
                                            .font_semibold()
                                            .text_color(theme.muted_foreground)
                                            .child("VIEWS"),
                                    )
                                    .child(
                                        nav_row(
                                            ("view", 0),
                                            "All".to_string(),
                                            counts.total,
                                            self.status_filter == StatusFilter::All,
                                        )
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.status_filter = StatusFilter::All;
                                            cx.notify();
                                        })),
                                    )
                                    .child(
                                        nav_row(
                                            ("view", 1),
                                            "Active".to_string(),
                                            counts.active,
                                            self.status_filter == StatusFilter::Active,
                                        )
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.status_filter = StatusFilter::Active;
                                            cx.notify();
                                        })),
                                    )
                                    .child(
                                        nav_row(
                                            ("view", 2),
                                            "Completed".to_string(),
                                            counts.completed,
                                            self.status_filter == StatusFilter::Completed,
                                        )
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.status_filter = StatusFilter::Completed;
                                            cx.notify();
                                        })),
                                    )
                                    .child(
                                        nav_row(
                                            ("view", 3),
                                            "Due Today".to_string(),
                                            counts.due_today,
                                            self.status_filter == StatusFilter::DueToday,
                                        )
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.status_filter = StatusFilter::DueToday;
                                            cx.notify();
                                        })),
                                    )
                                    .child(
                                        nav_row(
                                            ("view", 4),
                                            "Due Soon".to_string(),
                                            counts.due_soon,
                                            self.status_filter == StatusFilter::DueSoon,
                                        )
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.status_filter = StatusFilter::DueSoon;
                                            cx.notify();
                                        })),
                                    ),
                            )
                            // Priorities
                            .when(!priorities.is_empty(), |col| {
                                col.child(
                                    v_flex()
                                        .gap_1()
                                        .child(
                                            div()
                                                .px_2()
                                                .pb_0p5()
                                                .text_xs()
                                                .font_semibold()
                                                .text_color(theme.muted_foreground)
                                                .child("PRIORITIES"),
                                        )
                                        .child(
                                            h_flex().flex_wrap().gap_1p5().px_2().children(
                                                priorities.into_iter().map(|(prio, count)| {
                                                    let selected =
                                                        self.selected_priority == Some(prio);
                                                    let tag = Tag::color(priority_color(prio))
                                                        .rounded_full()
                                                        .when(selected, |t| {
                                                            t.border_color(theme.foreground)
                                                        })
                                                        .when(!selected, |t| t.opacity(0.65));
                                                    div()
                                                        .id(("prio-chip", prio as usize))
                                                        .cursor_pointer()
                                                        .child(
                                                            tag.child(format!("{prio} · {count}")),
                                                        )
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.selected_priority =
                                                                    if selected {
                                                                        None
                                                                    } else {
                                                                        Some(prio)
                                                                    };
                                                                cx.notify();
                                                            },
                                                        ))
                                                }),
                                            ),
                                        ),
                                )
                            })
                            // Projects
                            .when(!projects.is_empty(), |col| {
                                col.child(
                                    v_flex()
                                        .gap_0p5()
                                        .child(
                                            div()
                                                .px_2()
                                                .pb_1()
                                                .text_xs()
                                                .font_semibold()
                                                .text_color(theme.muted_foreground)
                                                .child("PROJECTS"),
                                        )
                                        .children(projects.into_iter().enumerate().map(
                                            |(idx, (project, count))| {
                                                let selected = self
                                                    .selected_project
                                                    .as_deref()
                                                    == Some(project.as_str());
                                                let proj_clone = project.clone();
                                                nav_row(
                                                    ("project-nav", idx),
                                                    format!("+{project}"),
                                                    count,
                                                    selected,
                                                )
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    if this.selected_project.as_deref()
                                                        == Some(proj_clone.as_str())
                                                    {
                                                        this.selected_project = None;
                                                    } else {
                                                        this.selected_project =
                                                            Some(proj_clone.clone());
                                                    }
                                                    cx.notify();
                                                }))
                                            },
                                        )),
                                )
                            })
                            // Contexts
                            .when(!contexts.is_empty(), |col| {
                                col.child(
                                    v_flex()
                                        .gap_0p5()
                                        .child(
                                            div()
                                                .px_2()
                                                .pb_1()
                                                .text_xs()
                                                .font_semibold()
                                                .text_color(theme.muted_foreground)
                                                .child("CONTEXTS"),
                                        )
                                        .children(contexts.into_iter().enumerate().map(
                                            |(idx, (context, count))| {
                                                let selected = self
                                                    .selected_context
                                                    .as_deref()
                                                    == Some(context.as_str());
                                                let ctx_clone = context.clone();
                                                nav_row(
                                                    ("context-nav", idx),
                                                    format!("@{context}"),
                                                    count,
                                                    selected,
                                                )
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    if this.selected_context.as_deref()
                                                        == Some(ctx_clone.as_str())
                                                    {
                                                        this.selected_context = None;
                                                    } else {
                                                        this.selected_context =
                                                            Some(ctx_clone.clone());
                                                    }
                                                    cx.notify();
                                                }))
                                            },
                                        )),
                                )
                            })
                            // Clear filters
                            .when(has_filters, |col| {
                                col.child(
                                    Button::new("sidebar-clear-filters")
                                        .ghost()
                                        .small()
                                        .icon(IconName::X)
                                        .label("Clear filters")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.clear_all_filters(window, cx);
                                        })),
                                )
                            }),
                    ),
            )
    }

    fn render_task_row(
        &self,
        task: &TodoItem,
        today: NaiveDate,
        drag_ctx: RowDragContext,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let task_id = task.id;
        let segments = task.description_segments();
        let date_parts = task.date_parts();
        let is_dragging_self =
            drag_ctx.is_file_order && drag_ctx.active_drag_id == Some(task_id);
        let show_top_indicator =
            drag_ctx.is_file_order && drag_ctx.active_drop_gap == Some(drag_ctx.vis_idx);
        let show_bottom_indicator = drag_ctx.is_file_order
            && drag_ctx.vis_idx + 1 == drag_ctx.visible_len
            && drag_ctx.active_drop_gap == Some(drag_ctx.visible_len);
        let row_bounds = self.row_bounds.clone();
        let app_entity = cx.entity();

        let row_bg = if task.completed {
            theme.background
        } else {
            theme.colors.list
        };

        let is_in_progress = task.is_in_progress();
        let is_completed = task.completed;
        let check_state = if is_completed {
            CheckboxState::Checked
        } else if is_in_progress {
            CheckboxState::Indeterminate
        } else {
            CheckboxState::Unchecked
        };
        let check_tooltip = if is_completed {
            "Completed · Click to reopen"
        } else if is_in_progress {
            "In progress · Click to complete, right-click to change"
        } else {
            "Click to complete · Right-click to set in progress"
        };
        let check_a11y_label = if is_completed {
            "Mark task incomplete"
        } else if is_in_progress {
            "Complete in-progress task"
        } else {
            "Mark task complete"
        };
        let app_for_check = app_entity.clone();
        let app_for_ctx = app_entity.clone();

        h_flex()
            .id(("todo-row", task_id))
            .relative()
            .w_full()
            .items_center()
            .gap_2p5()
            .px_3()
            .py_2()
            .rounded_md()
            .border_1()
            .border_color(theme.border.opacity(0.6))
            .bg(row_bg)
            .when(is_dragging_self, |el| el.opacity(0.45))
            .hover(|s| s.bg(theme.list_hover))
            .when(drag_ctx.is_file_order, |el| {
                el.on_prepaint(move |bounds, _, _| {
                    let mut slots = row_bounds.borrow_mut();
                    if let Some(slot) = slots.get_mut(drag_ctx.vis_idx)
                        && slot.0 == task_id
                    {
                        slot.1 = bounds;
                    }
                })
            })
            .child(
                BaseCheckbox::new(("todo-check", task_id))
                    .state(check_state)
                    .cursor_pointer()
                    .rounded(theme.radius * 0.5)
                    .accessibility_label(check_a11y_label)
                    .on_mouse_down(MouseButton::Left, |_, window, _| {
                        window.prevent_default();
                    })
                    .on_change(move |_next, _, _, cx| {
                        app_for_check.update(cx, |this, cx| {
                            this.toggle_todo(task_id, cx);
                        });
                    })
                    .tooltip(move |window, cx| Tooltip::new(check_tooltip).build(window, cx))
                    .child(
                        CheckboxIndicator::new()
                            .state(check_state)
                            .relative()
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(rems(1.))
                            .flex_shrink_0()
                            .border_1()
                            .rounded(theme.radius.min(px(4.)))
                            .map(|el| match check_state {
                                CheckboxState::Unchecked => el
                                    .bg(theme.input_background())
                                    .border_color(theme.input),
                                CheckboxState::Indeterminate => el
                                    .bg(theme.input_background())
                                    .border_color(theme.input)
                                    .child(
                                        Icon::new(IconName::Play)
                                            .size_2p5()
                                            .ml(px(1.))
                                            .text_color(theme.primary),
                                    ),
                                CheckboxState::Checked => el
                                    .bg(theme.primary)
                                    .border_color(theme.primary)
                                    .child(
                                        Icon::new(IconName::Check)
                                            .size_3()
                                            .text_color(theme.primary_foreground),
                                    ),
                            }),
                    ),
            )
            .child(
                div()
                    .w(px(26.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .flex_shrink_0()
                    .child(if let Some(prio) = task.priority {
                        div()
                            .id(("todo-prio", task_id))
                            .when(!task.completed, |el| {
                                el.cursor_pointer().on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.cycle_priority(task_id, cx);
                                    },
                                ))
                            })
                            .child(
                                Tag::color(priority_color(prio))
                                    .rounded_full()
                                    .font_semibold()
                                    .child(prio.to_string()),
                            )
                            .into_any_element()
                    } else if !task.completed {
                        Button::new(("todo-prio", task_id))
                            .ghost()
                            .xsmall()
                            .icon(IconName::Flag)
                            .text_color(theme.muted_foreground)
                            .tooltip("Set priority")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.cycle_priority(task_id, cx);
                            }))
                            .into_any_element()
                    } else {
                        div().into_any_element()
                    }),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .child(
                        h_flex()
                            .flex_wrap()
                            .items_center()
                            .gap_1()
                            .children(segments.into_iter().enumerate().filter_map(|(seg_idx, seg)| {
                                match seg {
                                    DescriptionSegment::Text(text) => Some(
                                        div()
                                            .text_sm()
                                            .when(task.completed, |el| {
                                                el.line_through()
                                                    .text_color(theme.muted_foreground)
                                            })
                                            .child(text)
                                            .into_any_element(),
                                    ),
                                    DescriptionSegment::Project(project) => {
                                        let p_clone = project.clone();
                                        let color = project_color(&project);
                                        Some(
                                            div()
                                                .id(("seg-proj", task_id * 1000 + seg_idx))
                                                .cursor_pointer()
                                                .child(
                                                    Tag::color(color)
                                                        .rounded_full()
                                                        .child(format!("+{project}")),
                                                )
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    if this.selected_project.as_deref()
                                                        == Some(p_clone.as_str())
                                                    {
                                                        this.selected_project = None;
                                                    } else {
                                                        this.selected_project =
                                                            Some(p_clone.clone());
                                                    }
                                                    cx.notify();
                                                }))
                                                .into_any_element(),
                                        )
                                    }
                                    DescriptionSegment::Context(context) => {
                                        let c_clone = context.clone();
                                        let color = context_color(&context);
                                        Some(
                                            div()
                                                .id(("seg-ctx", task_id * 1000 + seg_idx))
                                                .cursor_pointer()
                                                .child(
                                                    Tag::color(color)
                                                        .rounded_full()
                                                        .child(format!("@{context}")),
                                                )
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    if this.selected_context.as_deref()
                                                        == Some(c_clone.as_str())
                                                    {
                                                        this.selected_context = None;
                                                    } else {
                                                        this.selected_context =
                                                            Some(c_clone.clone());
                                                    }
                                                    cx.notify();
                                                }))
                                                .into_any_element(),
                                        )
                                    }
                                    DescriptionSegment::Tag(key, value) => {
                                        if (key == "due"
                                            && NaiveDate::parse_from_str(&value, "%Y-%m-%d").is_ok())
                                            || (key == "status"
                                                && TaskStatus::parse(&value).is_some())
                                        {
                                            None
                                        } else {
                                            Some(
                                                Tag::secondary()
                                                    .rounded_full()
                                                    .child(format!("{key}:{value}"))
                                                    .into_any_element(),
                                            )
                                        }
                                    }
                                }
                            })),
                    )
                    .when(!date_parts.is_empty(), |col| {
                        let mut row = h_flex().flex_wrap().items_center().gap_1().text_xs();
                        for (idx, part) in date_parts.into_iter().enumerate() {
                            if idx > 0 {
                                row = row.child(
                                    div().text_color(theme.muted_foreground).child("·"),
                                );
                            }
                            row = row.child(match part {
                                DatePart::Due(text, due) => {
                                    let due_color = if due < today {
                                        theme.danger
                                    } else if due == today {
                                        theme.warning
                                    } else {
                                        theme.muted_foreground
                                    };
                                    div().text_color(due_color).child(text)
                                }
                                DatePart::Created(text) | DatePart::Completed(text) => {
                                    div().text_color(theme.muted_foreground).child(text)
                                }
                            });
                        }
                        col.child(row)
                    }),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap_1()
                    .child(
                        Button::new(("edit-btn", task_id))
                            .ghost()
                            .xsmall()
                            .icon(IconName::Pencil)
                            .tooltip("Edit task")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_edit_task_modal(task_id, window, cx);
                            })),
                    )
                    .child(
                        Button::new(("delete-btn", task_id))
                            .ghost()
                            .xsmall()
                            .icon(IconName::Trash)
                            .tooltip("Delete task")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.delete_todo(task_id, cx);
                            })),
                    ),
            )
            .when(drag_ctx.is_file_order, |el| {
                el.child(
                    div()
                        .id(("todo-grip", task_id))
                        .flex()
                        .items_center()
                        .justify_center()
                        .flex_shrink_0()
                        .px_0p5()
                        .py_1()
                        .rounded_sm()
                        .cursor_grab()
                        .text_color(theme.muted_foreground.opacity(0.6))
                        .hover(|s| s.text_color(theme.foreground))
                        .tooltip(|window, cx| Tooltip::new("Drag to reorder").build(window, cx))
                        .child(Icon::new(IconName::GripVertical).small())
                        .on_drag(
                            DragTask {
                                task_id,
                                label: task.description.clone(),
                                priority: task.priority,
                                completed: task.completed,
                            },
                            move |drag, _offset, _window, cx| {
                                cx.stop_propagation();
                                app_entity.update(cx, |this, cx| {
                                    this.dragging_task_id = Some(drag.task_id);
                                    this.drag_drop_gap = None;
                                    cx.notify();
                                });
                                cx.new(|_| drag.clone())
                            },
                        ),
                )
            })
            .when(show_top_indicator, |el| {
                el.child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .top(px(-4.))
                        .h(px(2.))
                        .rounded_full()
                        .bg(theme.drag_border),
                )
            })
            .when(show_bottom_indicator, |el| {
                el.child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .bottom(px(-4.))
                        .h(px(2.))
                        .rounded_full()
                        .bg(theme.drag_border),
                )
            })
            .context_menu({
                let app_entity = app_for_ctx;
                move |menu, _, _| {
                    let app_for_status = app_entity.clone();
                    let app_for_toggle = app_entity.clone();
                    let menu = if is_in_progress {
                        menu.item(
                            PopupMenuItem::new("Clear In Progress")
                                .icon(IconName::X)
                                .on_click(move |_, _, cx| {
                                    app_for_status.update(cx, |this, cx| {
                                        this.set_task_status(task_id, None, cx);
                                    });
                                }),
                        )
                    } else {
                        menu.item(
                            PopupMenuItem::new("Set In Progress")
                                .icon(IconName::Play)
                                .on_click(move |_, _, cx| {
                                    app_for_status.update(cx, |this, cx| {
                                        this.set_task_status(
                                            task_id,
                                            Some(TaskStatus::InProgress),
                                            cx,
                                        );
                                    });
                                }),
                        )
                    };
                    if is_completed {
                        menu.item(
                            PopupMenuItem::new("Mark Incomplete")
                                .icon(IconName::RotateCcw)
                                .on_click(move |_, _, cx| {
                                    app_for_toggle.update(cx, |this, cx| {
                                        this.toggle_todo(task_id, cx);
                                    });
                                }),
                        )
                    } else {
                        menu.item(
                            PopupMenuItem::new("Mark Completed")
                                .icon(IconName::Check)
                                .on_click(move |_, _, cx| {
                                    app_for_toggle.update(cx, |this, cx| {
                                        this.toggle_todo(task_id, cx);
                                    });
                                }),
                        )
                    }
                }
            })
    }

    fn render_update_strip(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let theme = cx.theme();
        let border = theme.border;
        let secondary = theme.secondary;
        let secondary_hover = theme.secondary_hover;
        let muted_foreground = theme.muted_foreground;
        let primary = theme.primary;
        let status = UpdateController::snapshot(cx).status;
        let app_entity = cx.entity();

        match status {
            UpdateStatus::Downloading {
                downloaded_bytes,
                total_bytes,
                ..
            } => {
                let label = match total_bytes {
                    Some(total) if total > 0 => {
                        let pct = ((downloaded_bytes as f64 / total as f64) * 100.0)
                            .round()
                            .clamp(0.0, 100.0) as u64;
                        format!("Downloading update {pct}%...")
                    }
                    _ => "Downloading update...".to_string(),
                };
                Some(
                    h_flex()
                        .id("update-downloading-strip")
                        .w_full()
                        .px_3()
                        .py_1p5()
                        .gap_2()
                        .border_t_1()
                        .border_color(border)
                        .bg(secondary)
                        .items_center()
                        .justify_between()
                        .text_xs()
                        .text_color(muted_foreground)
                        .cursor_pointer()
                        .hover(move |s| s.bg(secondary_hover))
                        .on_click(move |_, window, cx| {
                            open_update_modal(app_entity.clone(), window, cx);
                        })
                        .child(
                            h_flex()
                                .items_center()
                                .gap_1p5()
                                .child(Spinner::new().xsmall())
                                .child(label),
                        )
                        .child(div().text_xs().child("Details"))
                        .into_any_element(),
                )
            }
            UpdateStatus::ReadyToInstall { info, .. } => Some(
                h_flex()
                    .id("update-ready-strip")
                    .w_full()
                    .px_3()
                    .py_1p5()
                    .gap_2()
                    .border_t_1()
                    .border_color(border)
                    .bg(primary.opacity(0.12))
                    .items_center()
                    .justify_between()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(primary)
                    .cursor_pointer()
                    .hover(move |s| s.bg(primary.opacity(0.18)))
                    .on_click(move |_, window, cx| {
                        open_update_modal(app_entity.clone(), window, cx);
                    })
                    .child(
                        h_flex()
                            .items_center()
                            .gap_1p5()
                            .child(
                                Icon::new(IconName::Download)
                                    .xsmall()
                                    .text_color(primary),
                            )
                            .child(format!("Update v{} ready to install", info.version)),
                    )
                    .child(div().text_xs().child("Install"))
                    .into_any_element(),
            ),
            UpdateStatus::Available { info, .. } => Some(
                h_flex()
                    .id("update-available-strip")
                    .w_full()
                    .px_3()
                    .py_1p5()
                    .gap_2()
                    .border_t_1()
                    .border_color(border)
                    .bg(primary.opacity(0.12))
                    .items_center()
                    .justify_between()
                    .text_xs()
                    .text_color(primary)
                    .cursor_pointer()
                    .hover(move |s| s.bg(primary.opacity(0.18)))
                    .on_click(move |_, window, cx| {
                        open_update_modal(app_entity.clone(), window, cx);
                    })
                    .child(
                        h_flex()
                            .items_center()
                            .gap_1p5()
                            .child(
                                Icon::new(IconName::Download)
                                    .xsmall()
                                    .text_color(primary),
                            )
                            .child(format!("Update v{} available", info.version)),
                    )
                    .child(div().text_xs().child("View"))
                    .into_any_element(),
            ),
            _ => None,
        }
    }
}

impl Render for TodoApp {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !cx.has_active_drag() && (self.dragging_task_id.is_some() || self.drag_drop_gap.is_some())
        {
            self.clear_drag_state();
        }

        let theme = cx.theme().clone();
        let today = today_local();
        let counts = self.todos.counts(today);
        let query = self.search_input.read(cx).value().to_string();
        let has_filters = self.has_active_filters(cx);
        let is_file_order = self.sort_order == SortOrder::FileOrder;

        let visible_tasks: Vec<TodoItem> = self
            .todos
            .filtered_sorted(
                self.status_filter,
                self.selected_project.as_deref(),
                self.selected_context.as_deref(),
                self.selected_priority,
                &query,
                self.sort_order,
                today,
            )
            .into_iter()
            .cloned()
            .collect();

        let visible_count = visible_tasks.len();

        v_flex()
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .child(self.render_title_bar(cx))
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .child(self.render_sidebar(counts, cx))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .min_h_0()
                            .p_4()
                            .gap_3()
                            // Quick-Add Row
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap_2()
                                    .child(if let Some(prio) = self.new_task_priority {
                                        div()
                                            .id("new-prio-btn")
                                            .cursor_pointer()
                                            .px_1()
                                            .py_1()
                                            .child(
                                                Tag::color(priority_color(prio))
                                                    .rounded_full()
                                                    .font_semibold()
                                                    .child(prio.to_string()),
                                            )
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.cycle_new_task_priority(cx);
                                            }))
                                            .into_any_element()
                                    } else {
                                        Button::new("new-prio-btn")
                                            .ghost()
                                            .small()
                                            .icon(IconName::Flag)
                                            .tooltip("Set priority for new task")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.cycle_new_task_priority(cx);
                                            }))
                                            .into_any_element()
                                    })
                                    .child({
                                        let app_entity = cx.entity();
                                        let on_select = {
                                            let app_entity = app_entity.clone();
                                            move |idx: usize, window: &mut Window, cx: &mut App| {
                                                app_entity.update(cx, |this, cx| {
                                                    let catalog = this.todos.autocomplete_catalog();
                                                    if this.add_autocomplete.accept(
                                                        Some(idx),
                                                        &this.add_input,
                                                        &catalog,
                                                        today_local(),
                                                        true,
                                                        window,
                                                        cx,
                                                    ) {
                                                        cx.notify();
                                                    }
                                                });
                                            }
                                        };
                                        let on_dismiss = {
                                            let app_entity = app_entity.clone();
                                            move |_window: &mut Window, cx: &mut App| {
                                                app_entity.update(cx, |this, cx| {
                                                    this.add_autocomplete.dismiss();
                                                    cx.notify();
                                                });
                                            }
                                        };

                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .relative()
                                            .on_prepaint({
                                                let app_entity = app_entity.clone();
                                                move |bounds, _, cx| {
                                                    app_entity.update(cx, |this, _| {
                                                        this.add_autocomplete.input_bounds = bounds;
                                                    });
                                                }
                                            })
                                            .capture_action(cx.listener(
                                                |this, _: &IndentInline, window, cx| {
                                                    if !this.add_autocomplete.is_open() {
                                                        return;
                                                    }
                                                    let catalog =
                                                        this.todos.autocomplete_catalog();
                                                    if this.add_autocomplete.accept(
                                                        None,
                                                        &this.add_input,
                                                        &catalog,
                                                        today_local(),
                                                        true,
                                                        window,
                                                        cx,
                                                    ) {
                                                        window.prevent_default();
                                                        cx.stop_propagation();
                                                        cx.notify();
                                                    }
                                                },
                                            ))
                                            .capture_action(cx.listener(
                                                |this, _: &Escape, window, cx| {
                                                    if this.add_autocomplete.is_open() {
                                                        this.add_autocomplete.dismiss();
                                                        window.prevent_default();
                                                        cx.stop_propagation();
                                                        cx.notify();
                                                    }
                                                },
                                            ))
                                            .capture_key_down(cx.listener(
                                                |this, event: &KeyDownEvent, window, cx| {
                                                    let catalog =
                                                        this.todos.autocomplete_catalog();
                                                    if this.add_autocomplete.handle_key_down(
                                                        event,
                                                        &this.add_input,
                                                        &catalog,
                                                        today_local(),
                                                        true,
                                                        window,
                                                        cx,
                                                    ) {
                                                        cx.stop_propagation();
                                                        cx.notify();
                                                    }
                                                },
                                            ))
                                            .child(Input::new(&self.add_input).small())
                                            .children(self.add_autocomplete.render_popup(
                                                "quick-ac",
                                                on_select,
                                                on_dismiss,
                                                cx,
                                            ))
                                    })
                                    .child(
                                        Button::new("add-task-btn")
                                            .primary()
                                            .small()
                                            .icon(IconName::Plus)
                                            .label("Add")
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.add_todo(window, cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("configure-new-task-btn")
                                            .outline()
                                            .small()
                                            .icon(IconName::SlidersHorizontal)
                                            .label("Configure")
                                            .tooltip("Configure due date, projects, mentions, and tags in a modal")
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.open_new_task_modal(window, cx);
                                            })),
                                    ),
                            )
                            // Search & Sort Toolbar
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div().flex_1().min_w_0().child(
                                            Input::new(&self.search_input)
                                                .small()
                                                .prefix(Icon::new(IconName::Search).small())
                                                .cleanable(true),
                                        ),
                                    )
                                    .child(
                                        Button::new("sort-btn")
                                            .outline()
                                            .small()
                                            .icon(IconName::ArrowUpDown)
                                            .label(format!("Sort: {}", self.sort_order.label()))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.sort_order = this.sort_order.next();
                                                this.config.sort_order = this.sort_order;
                                                this.save_config();
                                                this.clear_drag_state();
                                                cx.notify();
                                            })),
                                    )
                                    .when(counts.completed > 0, |bar| {
                                        bar.child(
                                            Button::new("clear-done-btn")
                                                .ghost()
                                                .small()
                                                .icon(IconName::Archive)
                                                .label("Clear done")
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.clear_completed(cx);
                                                })),
                                        )
                                    }),
                            )
                            // Scrollable Task List
                            .child(
                                div()
                                    .id("todo-list-drop-zone")
                                    .flex_1()
                                    .min_h_0()
                                    .when(is_file_order && visible_count > 0, |zone| {
                                        zone.on_drag_move::<DragTask>(cx.listener(
                                            |this, e: &DragMoveEvent<DragTask>, _, cx| {
                                                if this.sort_order != SortOrder::FileOrder {
                                                    return;
                                                }
                                                let drag_id = e.drag(cx).task_id;
                                                let gap = if e.bounds.contains(&e.event.position) {
                                                    compute_drop_gap(
                                                        &this.row_bounds.borrow(),
                                                        e.event.position.y,
                                                        drag_id,
                                                    )
                                                } else {
                                                    None
                                                };
                                                if this.drag_drop_gap != gap
                                                    || this.dragging_task_id != Some(drag_id)
                                                {
                                                    this.dragging_task_id = Some(drag_id);
                                                    this.drag_drop_gap = gap;
                                                    cx.notify();
                                                }
                                            },
                                        ))
                                        .on_drop::<DragTask>(cx.listener(
                                            |this, drag: &DragTask, _, cx| {
                                                let gap = this.drag_drop_gap.take();
                                                this.dragging_task_id = None;
                                                if this.sort_order != SortOrder::FileOrder {
                                                    cx.notify();
                                                    return;
                                                }
                                                let moved = gap
                                                    .and_then(|g| {
                                                        drop_gap_target(
                                                            &this.row_bounds.borrow(),
                                                            g,
                                                        )
                                                    })
                                                    .is_some_and(|target| {
                                                        this.todos.move_task(drag.task_id, target)
                                                    });
                                                if moved {
                                                    this.persist(cx);
                                                } else {
                                                    cx.notify();
                                                }
                                            },
                                        ))
                                    })
                                    .child(
                                        div()
                                            .id("todo-list")
                                            .size_full()
                                            .overflow_y_scrollbar()
                                            .child(if visible_tasks.is_empty() {
                                                self.row_bounds.borrow_mut().clear();
                                                v_flex()
                                                    .size_full()
                                                    .items_center()
                                                    .justify_center()
                                                    .gap_2()
                                                    .py_12()
                                                    .child(
                                                        div()
                                                            .text_sm()
                                                            .text_color(theme.muted_foreground)
                                                            .child(if counts.total == 0 {
                                                                "No tasks in this todo.txt yet. Add one above or edit the file externally."
                                                            } else {
                                                                "No tasks match the current filters."
                                                            }),
                                                    )
                                                    .when(has_filters, |el| {
                                                        el.child(
                                                            Button::new("empty-clear-filters")
                                                                .outline()
                                                                .small()
                                                                .label("Clear filters")
                                                                .on_click(cx.listener(
                                                                    |this, _, window, cx| {
                                                                        this.clear_all_filters(
                                                                            window, cx,
                                                                        );
                                                                    },
                                                                )),
                                                        )
                                                    })
                                                    .into_any_element()
                                            } else {
                                                if is_file_order {
                                                    let mut slots = self.row_bounds.borrow_mut();
                                                    slots.clear();
                                                    slots.extend(
                                                        visible_tasks
                                                            .iter()
                                                            .map(|t| (t.id, Bounds::default())),
                                                    );
                                                } else {
                                                    self.row_bounds.borrow_mut().clear();
                                                }

                                                let active_drag_id = self.dragging_task_id;
                                                let active_drop_gap = self.drag_drop_gap;
                                                let mut rows =
                                                    Vec::with_capacity(visible_tasks.len());
                                                for (vis_idx, task) in
                                                    visible_tasks.iter().enumerate()
                                                {
                                                    rows.push(self.render_task_row(
                                                        task,
                                                        today,
                                                        RowDragContext {
                                                            vis_idx,
                                                            visible_len: visible_count,
                                                            is_file_order,
                                                            active_drag_id,
                                                            active_drop_gap,
                                                        },
                                                        cx,
                                                    ));
                                                }
                                                v_flex()
                                                    .gap_1p5()
                                                    .py_1()
                                                    .pr_2()
                                                    .children(rows)
                                                    .into_any_element()
                                            }),
                                    ),
                            ),
                    ),
            )
            // Update Status Strip
            .when_some(self.render_update_strip(cx), |el, strip| el.child(strip))
            // Footer Status Bar
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .px_3()
                    .py_1p5()
                    .border_t_1()
                    .border_color(theme.border)
                    .bg(theme.status_bar)
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(format!(
                        "Showing {visible_count} of {} · {} open · {} completed",
                        counts.total, counts.active, counts.completed
                    ))
                    .child(format!(
                        "{} · {}",
                        self.store.path().display(),
                        self.sync_status.label()
                    )),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row_bounds(id: usize, top: f32, height: f32) -> (usize, Bounds<Pixels>) {
        (
            id,
            Bounds::new(point(px(0.), px(top)), size(px(400.), px(height))),
        )
    }

    #[::core::prelude::v1::test]
    fn compute_drop_gap_resolves_top_middle_bottom_and_noops() {
        // 3 rows: [0..40], [46..86], [92..132] (centers at 20, 66, 112)
        let rows = vec![
            row_bounds(10, 0., 40.),
            row_bounds(20, 46., 40.),
            row_bounds(30, 92., 40.),
        ];

        // Dragging first item (id=10, idx=0): gaps 0 and 1 are no-ops
        assert_eq!(compute_drop_gap(&rows, px(5.), 10), None);
        assert_eq!(compute_drop_gap(&rows, px(50.), 10), None);
        assert_eq!(compute_drop_gap(&rows, px(70.), 10), Some(2));
        assert_eq!(compute_drop_gap(&rows, px(120.), 10), Some(3));

        // Dragging last item (id=30, idx=2): gaps 2 and 3 are no-ops
        assert_eq!(compute_drop_gap(&rows, px(10.), 30), Some(0));
        assert_eq!(compute_drop_gap(&rows, px(50.), 30), Some(1));
        assert_eq!(compute_drop_gap(&rows, px(70.), 30), None);
        assert_eq!(compute_drop_gap(&rows, px(120.), 30), None);

        // Single-item list has no valid move
        let single = vec![row_bounds(10, 0., 40.)];
        assert_eq!(compute_drop_gap(&single, px(5.), 10), None);
        assert_eq!(compute_drop_gap(&single, px(35.), 10), None);

        // Unknown dragged id
        assert_eq!(compute_drop_gap(&rows, px(10.), 999), None);
    }

    #[::core::prelude::v1::test]
    fn drop_gap_target_maps_gaps_to_reorder_targets() {
        let rows = vec![
            row_bounds(10, 0., 40.),
            row_bounds(20, 46., 40.),
            row_bounds(30, 92., 40.),
        ];

        assert_eq!(drop_gap_target(&rows, 0), Some(ReorderTarget::Before(10)));
        assert_eq!(drop_gap_target(&rows, 1), Some(ReorderTarget::Before(20)));
        assert_eq!(drop_gap_target(&rows, 2), Some(ReorderTarget::Before(30)));
        assert_eq!(drop_gap_target(&rows, 3), Some(ReorderTarget::After(30)));
        assert_eq!(drop_gap_target(&rows, 4), None);
        assert_eq!(drop_gap_target(&[], 0), None);
    }
}
