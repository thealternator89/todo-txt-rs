use std::path::PathBuf;
use std::time::Duration;

use chrono::{Local, NaiveDate};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::tag::Tag;
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _, ColorName, Icon, Sizable as _, Theme, ThemeMode, TitleBar, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::store::{FileWatcher, TodoStore};
use crate::todo::{DescriptionSegment, SortOrder, StatusFilter, TodoItem, TodoList};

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

fn priority_color(priority: char) -> ColorName {
    match priority {
        'A' => ColorName::Red,
        'B' => ColorName::Orange,
        'C' => ColorName::Yellow,
        _ => ColorName::Blue,
    }
}

pub struct TodoApp {
    store: TodoStore,
    todos: TodoList,
    add_input: Entity<InputState>,
    search_input: Entity<InputState>,
    edit_input: Entity<InputState>,
    editing_id: Option<usize>,
    new_task_priority: Option<char>,
    status_filter: StatusFilter,
    selected_project: Option<String>,
    selected_context: Option<String>,
    selected_priority: Option<char>,
    sort_order: SortOrder,
    sync_status: SyncStatus,
    _watcher: Option<FileWatcher>,
    _watch_task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl TodoApp {
    pub fn new(initial_path: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut store = TodoStore::new(initial_path);
        let (todos, sync_status) = match store.load() {
            Ok(list) => (list, SyncStatus::Watching),
            Err(err) => (TodoList::default(), SyncStatus::Error(err.to_string())),
        };

        let add_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Add a task... e.g. (A) Ship release +app @work due:2026-12-31")
        });
        let search_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Filter tasks..."));
        let edit_input = cx.new(|cx| InputState::new(window, cx).placeholder("Edit raw todo.txt line"));

        let sub_add = cx.subscribe_in(
            &add_input,
            window,
            |this, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.add_todo(window, cx);
                }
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
        let sub_edit = cx.subscribe_in(
            &edit_input,
            window,
            |this, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.commit_edit(window, cx);
                }
            },
        );

        let mut app = Self {
            store,
            todos,
            add_input,
            search_input,
            edit_input,
            editing_id: None,
            new_task_priority: None,
            status_filter: StatusFilter::All,
            selected_project: None,
            selected_context: None,
            selected_priority: None,
            sort_order: SortOrder::Priority,
            sync_status,
            _watcher: None,
            _watch_task: None,
            _subscriptions: vec![sub_add, sub_search, sub_edit],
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

    fn handle_external_change(&mut self, cx: &mut Context<Self>) {
        match self.store.reload_if_changed() {
            Ok(Some(new_list)) => {
                self.todos = new_list;
                self.editing_id = None;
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
            self.new_task_priority = None;
            self.persist(cx);
        }
    }

    fn toggle_todo(&mut self, id: usize, cx: &mut Context<Self>) {
        if self.todos.toggle_complete(id, today_local()) {
            if self.editing_id == Some(id) {
                self.editing_id = None;
            }
            self.persist(cx);
        }
    }

    fn start_edit(&mut self, id: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(raw) = self.todos.task_by_id(id).map(|t| t.raw_line.clone()) else {
            return;
        };
        self.editing_id = Some(id);
        self.edit_input.update(cx, |input, cx| {
            input.set_value(raw, window, cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    fn commit_edit(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.editing_id else {
            return;
        };
        let raw = self.edit_input.read(cx).value().to_string();
        if raw.trim().is_empty() {
            return;
        }
        if self.todos.update_task_raw(id, &raw) {
            self.editing_id = None;
            self.persist(cx);
        }
    }

    fn cancel_edit(&mut self, cx: &mut Context<Self>) {
        self.editing_id = None;
        cx.notify();
    }

    fn cycle_priority(&mut self, id: usize, cx: &mut Context<Self>) {
        if self.todos.cycle_priority(id) {
            self.persist(cx);
        }
    }

    fn delete_todo(&mut self, id: usize, cx: &mut Context<Self>) {
        if self.todos.delete_task(id) {
            if self.editing_id == Some(id) {
                self.editing_id = None;
            }
            self.persist(cx);
        }
    }

    fn clear_completed(&mut self, cx: &mut Context<Self>) {
        if self.todos.clear_completed() > 0 {
            self.editing_id = None;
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

    fn switch_file(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.store = TodoStore::new(path);
        self.editing_id = None;
        self.status_filter = StatusFilter::All;
        self.selected_project = None;
        self.selected_context = None;
        self.selected_priority = None;

        match self.store.load() {
            Ok(list) => {
                self.todos = list;
                self.sync_status = SyncStatus::Watching;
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
        let file_name = self
            .store
            .path()
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("todo.txt")
            .to_string();
        let sync_label = self.sync_status.label();
        let sync_is_error = matches!(self.sync_status, SyncStatus::Error(_));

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
                            .child(Icon::new(IconName::ListTodo).small())
                            .child(
                                div()
                                    .text_sm()
                                    .font_semibold()
                                    .child("todo.txt"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(format!("· {file_name}")),
                            ),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(
                                Tag::with_variant(
                                    Tag::secondary(),
                                    if sync_is_error {
                                        gpui_kit::component::tag::TagVariant::Danger
                                    } else {
                                        gpui_kit::component::tag::TagVariant::Secondary
                                    },
                                )
                                .rounded_full()
                                .child(sync_label),
                            )
                            .child(
                                Button::new("open-file-btn")
                                    .ghost()
                                    .xsmall()
                                    .icon(IconName::FolderOpen)
                                    .label("Open")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.open_file_dialog(cx);
                                    })),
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
                                    .on_click(move |_, window, cx| {
                                        let next = if is_dark {
                                            ThemeMode::Light
                                        } else {
                                            ThemeMode::Dark
                                        };
                                        Theme::change(next, Some(window), cx);
                                    }),
                            ),
                    ),
            )
    }

    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let counts = self.todos.counts();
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
                                            "Due".to_string(),
                                            counts.due,
                                            self.status_filter == StatusFilter::Due,
                                        )
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.status_filter = StatusFilter::Due;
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
                                                        .rounded_full();
                                                    let tag = if selected { tag } else { tag.outline() };
                                                    div()
                                                        .id(("prio-chip", prio as usize))
                                                        .cursor_pointer()
                                                        .child(
                                                            tag.child(format!("({prio}) {count}")),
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
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let task_id = task.id;
        let is_editing = self.editing_id == Some(task_id);

        let row_bg = if task.completed {
            theme.background
        } else {
            theme.colors.list
        };

        h_flex()
            .id(("todo-row", task_id))
            .w_full()
            .items_center()
            .gap_2p5()
            .px_3()
            .py_2()
            .rounded_md()
            .border_1()
            .border_color(theme.border.opacity(0.6))
            .bg(row_bg)
            .hover(|s| s.bg(theme.list_hover))
            .child(
                Checkbox::new(("todo-check", task_id))
                    .checked(task.completed)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.toggle_todo(task_id, cx);
                    })),
            )
            .when_some(task.priority, |row, prio| {
                row.child(
                    div()
                        .id(("todo-prio", task_id))
                        .cursor_pointer()
                        .child(
                            Tag::color(priority_color(prio))
                                .outline()
                                .rounded_full()
                                .child(prio.to_string()),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.cycle_priority(task_id, cx);
                        })),
                )
            })
            .child(if is_editing {
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().min_w_0().child(Input::new(&self.edit_input).small()))
                    .child(
                        Button::new(("save-edit", task_id))
                            .primary()
                            .xsmall()
                            .icon(IconName::Check)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.commit_edit(window, cx);
                            })),
                    )
                    .child(
                        Button::new(("cancel-edit", task_id))
                            .ghost()
                            .xsmall()
                            .icon(IconName::X)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.cancel_edit(cx);
                            })),
                    )
                    .into_any_element()
            } else {
                let segments = task.description_segments();
                let date_label = match (task.completion_date, task.creation_date) {
                    (Some(comp), Some(created)) => Some(format!(
                        "{} (created {})",
                        comp.format("%Y-%m-%d"),
                        created.format("%Y-%m-%d")
                    )),
                    (Some(comp), None) => Some(comp.format("%Y-%m-%d").to_string()),
                    (None, Some(created)) => Some(created.format("%Y-%m-%d").to_string()),
                    (None, None) => None,
                };

                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .child(
                        h_flex()
                            .flex_wrap()
                            .items_center()
                            .gap_1()
                            .children(segments.into_iter().enumerate().map(|(seg_idx, seg)| {
                                match seg {
                                    DescriptionSegment::Text(text) => div()
                                        .text_sm()
                                        .when(task.completed, |el| {
                                            el.line_through()
                                                .text_color(theme.muted_foreground)
                                        })
                                        .child(text)
                                        .into_any_element(),
                                    DescriptionSegment::Project(project) => {
                                        let p_clone = project.clone();
                                        div()
                                            .id(("seg-proj", task_id * 1000 + seg_idx))
                                            .cursor_pointer()
                                            .child(
                                                Tag::color(ColorName::Blue)
                                                    .outline()
                                                    .rounded_full()
                                                    .child(format!("+{project}")),
                                            )
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                if this.selected_project.as_deref()
                                                    == Some(p_clone.as_str())
                                                {
                                                    this.selected_project = None;
                                                } else {
                                                    this.selected_project = Some(p_clone.clone());
                                                }
                                                cx.notify();
                                            }))
                                            .into_any_element()
                                    }
                                    DescriptionSegment::Context(context) => {
                                        let c_clone = context.clone();
                                        div()
                                            .id(("seg-ctx", task_id * 1000 + seg_idx))
                                            .cursor_pointer()
                                            .child(
                                                Tag::color(ColorName::Emerald)
                                                    .outline()
                                                    .rounded_full()
                                                    .child(format!("@{context}")),
                                            )
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                if this.selected_context.as_deref()
                                                    == Some(c_clone.as_str())
                                                {
                                                    this.selected_context = None;
                                                } else {
                                                    this.selected_context = Some(c_clone.clone());
                                                }
                                                cx.notify();
                                            }))
                                            .into_any_element()
                                    }
                                    DescriptionSegment::Tag(key, value) => {
                                        let tag = if key == "due" {
                                            if let Ok(due) =
                                                NaiveDate::parse_from_str(&value, "%Y-%m-%d")
                                            {
                                                if !task.completed && due < today {
                                                    Tag::color(ColorName::Red).outline()
                                                } else if !task.completed && due == today {
                                                    Tag::color(ColorName::Amber).outline()
                                                } else {
                                                    Tag::secondary()
                                                }
                                            } else {
                                                Tag::secondary()
                                            }
                                        } else {
                                            Tag::secondary()
                                        };
                                        tag.rounded_full()
                                            .child(format!("{key}:{value}"))
                                            .into_any_element()
                                    }
                                }
                            })),
                    )
                    .when_some(date_label, |col, date_str| {
                        col.child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(date_str),
                        )
                    })
                    .into_any_element()
            })
            .when(!is_editing, |row| {
                row.child(
                    h_flex()
                        .items_center()
                        .gap_1()
                        .when(!task.completed, |actions| {
                            actions.child(
                                Button::new(("cycle-prio", task_id))
                                    .ghost()
                                    .xsmall()
                                    .icon(IconName::Flag)
                                    .tooltip("Cycle priority")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.cycle_priority(task_id, cx);
                                    })),
                            )
                        })
                        .child(
                            Button::new(("edit-btn", task_id))
                                .ghost()
                                .xsmall()
                                .icon(IconName::Pencil)
                                .tooltip("Edit raw line")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.start_edit(task_id, window, cx);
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
            })
    }
}

impl Render for TodoApp {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let today = today_local();
        let counts = self.todos.counts();
        let query = self.search_input.read(cx).value().to_string();
        let has_filters = self.has_active_filters(cx);

        let visible_tasks: Vec<TodoItem> = self
            .todos
            .filtered_sorted(
                self.status_filter,
                self.selected_project.as_deref(),
                self.selected_context.as_deref(),
                self.selected_priority,
                &query,
                self.sort_order,
            )
            .into_iter()
            .cloned()
            .collect();

        let visible_count = visible_tasks.len();
        let prio_label = match self.new_task_priority {
            Some(p) => format!("({p})"),
            None => "Pri".to_string(),
        };

        v_flex()
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .child(self.render_title_bar(cx))
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .child(self.render_sidebar(cx))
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
                                    .child(
                                        Button::new("new-prio-btn")
                                            .outline()
                                            .small()
                                            .label(prio_label)
                                            .tooltip("Set default priority for new task")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.cycle_new_task_priority(cx);
                                            })),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .child(Input::new(&self.add_input).small()),
                                    )
                                    .child(
                                        Button::new("add-task-btn")
                                            .primary()
                                            .small()
                                            .icon(IconName::Plus)
                                            .label("Add")
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.add_todo(window, cx);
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
                                    .id("todo-list")
                                    .flex_1()
                                    .min_h_0()
                                    .overflow_y_scrollbar()
                                    .child(if visible_tasks.is_empty() {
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
                                                                this.clear_all_filters(window, cx);
                                                            },
                                                        )),
                                                )
                                            })
                                            .into_any_element()
                                    } else {
                                        let mut rows = Vec::with_capacity(visible_tasks.len());
                                        for task in &visible_tasks {
                                            rows.push(self.render_task_row(task, today, cx));
                                        }
                                        v_flex()
                                            .gap_1p5()
                                            .pr_2()
                                            .children(rows)
                                            .into_any_element()
                                    }),
                            ),
                    ),
            )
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
