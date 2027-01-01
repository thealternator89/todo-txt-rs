use chrono::{Duration, NaiveDate};
use gpui_kit::assets::IconName;
use gpui_kit::base::{ElementExt as _, StyledExt as _};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::calendar::Date;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::date_picker::{
    DatePicker, DatePickerEvent, DatePickerState, DateRangePreset,
};
use gpui_kit::component::input::{Escape, IndentInline, Input, InputEvent, InputState};
use gpui_kit::component::tag::Tag;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::autocomplete::InlineAutocomplete;
use crate::colors::{context_color, priority_color, project_color};
use crate::todo::{AutocompleteCatalog, TaskDraft, TaskStatus, extract_metadata};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskModalMode {
    Create { clear_quick_add: bool },
    Edit(usize),
}

/// Emitted when the user presses Cmd+Enter / Ctrl+Enter inside the modal.
pub struct TaskModalSubmit;

pub struct TaskModal {
    mode: TaskModalMode,
    draft: TaskDraft,
    today: NaiveDate,
    catalog: AutocompleteCatalog,
    description_input: Entity<InputState>,
    autocomplete: InlineAutocomplete,
    due_picker: Entity<DatePickerState>,
    created_picker: Entity<DatePickerState>,
    completed_picker: Entity<DatePickerState>,
    validation_error: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<TaskModalSubmit> for TaskModal {}

impl TaskModal {
    pub fn new(
        mode: TaskModalMode,
        draft: TaskDraft,
        today: NaiveDate,
        catalog: AutocompleteCatalog,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let initial_desc = draft.description.clone();
        let initial_due = draft.due_date;
        let initial_created = draft.creation_date;
        let initial_completed = draft.completion_date;

        let description_input = cx.new(|cx| {
            let mut input = InputState::new(window, cx)
                .placeholder("What needs to be done? Type +, @, or : for suggestions");
            if !initial_desc.is_empty() {
                input.set_value(initial_desc, window, cx);
            }
            input
        });

        let due_picker = cx.new(|cx| {
            let mut picker = DatePickerState::new(window, cx).date_format("%Y-%m-%d");
            picker.set_date(Date::Single(initial_due), window, cx);
            picker
        });
        let created_picker = cx.new(|cx| {
            let mut picker = DatePickerState::new(window, cx).date_format("%Y-%m-%d");
            picker.set_date(Date::Single(initial_created), window, cx);
            picker
        });
        let completed_picker = cx.new(|cx| {
            let mut picker = DatePickerState::new(window, cx).date_format("%Y-%m-%d");
            picker.set_date(Date::Single(initial_completed), window, cx);
            picker
        });

        let sub_desc = cx.subscribe_in(
            &description_input,
            window,
            |this, _, event: &InputEvent, _, cx| match event {
                InputEvent::Change => {
                    this.draft.description = this.description_input.read(cx).value().to_string();
                    this.validation_error = None;
                    this.autocomplete.refresh(
                        this.description_input.read(cx),
                        &this.catalog,
                        this.today,
                        false,
                    );
                    cx.notify();
                }
                InputEvent::PressEnter {
                    secondary: true, ..
                } => {
                    cx.emit(TaskModalSubmit);
                }
                _ => {}
            },
        );

        let sub_due = cx.subscribe_in(
            &due_picker,
            window,
            |this, _, event: &DatePickerEvent, _, cx| {
                let DatePickerEvent::Change(dt) = event;
                this.draft.due_date = dt.date().start();
                cx.notify();
            },
        );

        let sub_created = cx.subscribe_in(
            &created_picker,
            window,
            |this, _, event: &DatePickerEvent, _, cx| {
                let DatePickerEvent::Change(dt) = event;
                this.draft.creation_date = dt.date().start();
                cx.notify();
            },
        );

        let sub_completed = cx.subscribe_in(
            &completed_picker,
            window,
            |this, _, event: &DatePickerEvent, _, cx| {
                let DatePickerEvent::Change(dt) = event;
                this.draft.completion_date = dt.date().start();
                cx.notify();
            },
        );

        Self {
            mode,
            draft,
            today,
            catalog,
            description_input,
            autocomplete: InlineAutocomplete::default(),
            due_picker,
            created_picker,
            completed_picker,
            validation_error: None,
            _subscriptions: vec![sub_desc, sub_due, sub_created, sub_completed],
        }
    }

    pub fn description_focus_handle(&self, cx: &App) -> FocusHandle {
        self.description_input.read(cx).focus_handle(cx)
    }

    fn set_due_date(
        &mut self,
        date: Option<NaiveDate>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.draft.due_date = date;
        self.due_picker.update(cx, |picker, cx| {
            picker.set_date(Date::Single(date), window, cx);
        });
        cx.notify();
    }

    fn set_completed(&mut self, completed: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.draft.set_completed(completed, self.today);
        let comp_date = self.draft.completion_date;
        self.completed_picker.update(cx, |picker, cx| {
            picker.set_date(Date::Single(comp_date), window, cx);
        });
        cx.notify();
    }

    fn set_in_progress(&mut self, in_progress: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.draft
            .set_status(in_progress.then_some(TaskStatus::InProgress));
        let comp_date = self.draft.completion_date;
        self.completed_picker.update(cx, |picker, cx| {
            picker.set_date(Date::Single(comp_date), window, cx);
        });
        cx.notify();
    }

    fn accept_completion(
        &mut self,
        index: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let accepted = self.autocomplete.accept(
            index,
            &self.description_input,
            &self.catalog,
            self.today,
            false,
            window,
            cx,
        );
        if accepted {
            self.draft.description = self.description_input.read(cx).value().to_string();
            self.validation_error = None;
            cx.notify();
        }
        accepted
    }

    /// Validates the draft and returns the payload to save.
    pub fn prepare_submit(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<(TaskModalMode, TaskDraft)> {
        self.draft.description = self.description_input.read(cx).value().to_string();

        if !self.draft.is_valid() {
            self.validation_error = Some("Enter a task description before saving.".to_string());
            self.description_input
                .read(cx)
                .focus_handle(cx)
                .focus(window, cx);
            cx.notify();
            return None;
        }

        Some((self.mode.clone(), self.draft.clone()))
    }
}

fn field_label(text: &str, cx: &App) -> Div {
    div()
        .text_xs()
        .font_semibold()
        .text_color(cx.theme().muted_foreground)
        .child(text.to_string())
}

impl Render for TaskModal {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let tomorrow = self.today + Duration::days(1);
        let next_week = self.today + Duration::days(7);

        let due_presets = vec![
            DateRangePreset::single("Today", self.today),
            DateRangePreset::single("Tomorrow", tomorrow),
            DateRangePreset::single("Next week", next_week),
        ];

        let mut priority_options: Vec<Option<char>> = vec![
            None,
            Some('A'),
            Some('B'),
            Some('C'),
            Some('D'),
            Some('E'),
        ];
        if let Some(p) = self.draft.priority
            && !priority_options.contains(&Some(p))
        {
            priority_options.push(Some(p));
        }

        let parsed = extract_metadata(&self.draft.description);
        let has_inline_meta =
            !parsed.projects.is_empty() || !parsed.contexts.is_empty() || !parsed.tags.is_empty();

        let modal_entity = cx.entity();
        let on_select = {
            let modal_entity = modal_entity.clone();
            move |idx: usize, window: &mut Window, cx: &mut App| {
                modal_entity.update(cx, |this, cx| {
                    this.accept_completion(Some(idx), window, cx);
                });
            }
        };
        let on_dismiss = {
            let modal_entity = modal_entity.clone();
            move |_window: &mut Window, cx: &mut App| {
                modal_entity.update(cx, |this, cx| {
                    this.autocomplete.dismiss();
                    cx.notify();
                });
            }
        };

        let preview = self.draft.format_line();

        v_flex()
            .gap_3p5()
            .py_1()
            // Description with inline autocomplete
            .child(
                v_flex()
                    .gap_1()
                    .child(field_label("Description", cx))
                    .child(
                        div()
                            .relative()
                            .on_prepaint({
                                let modal_entity = modal_entity.clone();
                                move |bounds, _, cx| {
                                    modal_entity.update(cx, |this, _| {
                                        this.autocomplete.input_bounds = bounds;
                                    });
                                }
                            })
                            .capture_action(cx.listener(
                                |this, _: &IndentInline, window, cx| {
                                    if this.autocomplete.is_open()
                                        && this.accept_completion(None, window, cx)
                                    {
                                        window.prevent_default();
                                        cx.stop_propagation();
                                    }
                                },
                            ))
                            .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                                if this.autocomplete.is_open() {
                                    this.autocomplete.dismiss();
                                    window.prevent_default();
                                    cx.stop_propagation();
                                    cx.notify();
                                }
                            }))
                            .capture_key_down(cx.listener(
                                |this, event: &KeyDownEvent, window, cx| {
                                    let handled = this.autocomplete.handle_key_down(
                                        event,
                                        &this.description_input,
                                        &this.catalog,
                                        this.today,
                                        false,
                                        window,
                                        cx,
                                    );
                                    if handled {
                                        this.draft.description =
                                            this.description_input.read(cx).value().to_string();
                                        this.validation_error = None;
                                        cx.stop_propagation();
                                        cx.notify();
                                    }
                                },
                            ))
                            .child(Input::new(&self.description_input).small())
                            .children(self.autocomplete.render_popup(
                                "modal-ac",
                                on_select,
                                on_dismiss,
                                cx,
                            )),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child("Type + for projects, @ for mentions, or : for tags"),
                    )
                    .when(has_inline_meta, |col| {
                        col.child(
                            h_flex()
                                .flex_wrap()
                                .gap_1()
                                .children(parsed.projects.into_iter().map(|p| {
                                    Tag::color(project_color(&p))
                                        .rounded_full()
                                        .child(format!("+{p}"))
                                }))
                                .children(parsed.contexts.into_iter().map(|c| {
                                    Tag::color(context_color(&c))
                                        .rounded_full()
                                        .child(format!("@{c}"))
                                }))
                                .children(
                                    parsed
                                        .tags
                                        .into_iter()
                                        .map(|(k, v)| Tag::secondary().rounded_full().child(format!("{k}:{v}"))),
                                ),
                        )
                    })
                    .when_some(self.validation_error.clone(), |col, err| {
                        col.child(div().text_xs().text_color(theme.danger).child(err))
                    }),
            )
            // Priority
            .child(
                v_flex()
                    .gap_1()
                    .child(field_label("Priority", cx))
                    .child(
                        h_flex()
                            .flex_wrap()
                            .items_center()
                            .gap_1p5()
                            .children(priority_options.into_iter().enumerate().map(|(idx, opt)| {
                                let selected = self.draft.priority == opt;
                                match opt {
                                    None => {
                                        let btn = Button::new(("modal-prio", idx))
                                            .xsmall()
                                            .icon(IconName::Flag)
                                            .label("None");
                                        let btn = if selected {
                                            btn.primary()
                                        } else {
                                            btn.outline()
                                        };
                                        btn.on_click(cx.listener(move |this, _, _, cx| {
                                            this.draft.priority = None;
                                            cx.notify();
                                        }))
                                        .into_any_element()
                                    }
                                    Some(ch) => {
                                        let tag = Tag::color(priority_color(ch))
                                            .rounded_full()
                                            .font_semibold()
                                            .px_2p5()
                                            .py_0p5()
                                            .when(selected, |t| t.border_color(theme.foreground))
                                            .when(!selected, |t| t.opacity(0.55))
                                            .child(ch.to_string());
                                        div()
                                            .id(("modal-prio", idx))
                                            .cursor_pointer()
                                            .child(tag)
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.draft.priority = Some(ch);
                                                cx.notify();
                                            }))
                                            .into_any_element()
                                    }
                                }
                            })),
                    ),
            )
            // Due Date
            .child(
                v_flex()
                    .gap_1()
                    .child(field_label("Due Date", cx))
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div().flex_1().min_w_0().child(
                                    DatePicker::new(&self.due_picker)
                                        .small()
                                        .cleanable(true)
                                        .placeholder("No due date")
                                        .presets(due_presets),
                                ),
                            )
                            .child(
                                Button::new("due-today-btn")
                                    .outline()
                                    .xsmall()
                                    .label("Today")
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.set_due_date(Some(this.today), window, cx);
                                    })),
                            )
                            .child(
                                Button::new("due-tomorrow-btn")
                                    .outline()
                                    .xsmall()
                                    .label("Tomorrow")
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.set_due_date(Some(tomorrow), window, cx);
                                    })),
                            )
                            .child(
                                Button::new("due-week-btn")
                                    .outline()
                                    .xsmall()
                                    .label("+7d")
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.set_due_date(Some(next_week), window, cx);
                                    })),
                            ),
                    ),
            )
            // Status & Dates
            .child(
                v_flex()
                    .gap_2()
                    .p_2p5()
                    .rounded_md()
                    .border_1()
                    .border_color(theme.border.opacity(0.6))
                    .child(
                        h_flex()
                            .items_center()
                            .gap_4()
                            .child(
                                Checkbox::new("modal-in-progress")
                                    .checked(self.draft.status == Some(TaskStatus::InProgress))
                                    .label("In progress")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        let next =
                                            this.draft.status != Some(TaskStatus::InProgress);
                                        this.set_in_progress(next, window, cx);
                                    })),
                            )
                            .child(
                                Checkbox::new("modal-completed")
                                    .checked(self.draft.completed)
                                    .label("Mark as completed")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.set_completed(!this.draft.completed, window, cx);
                                    })),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap_3()
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap_1()
                                    .child(field_label("Created Date", cx))
                                    .child(
                                        DatePicker::new(&self.created_picker)
                                            .small()
                                            .cleanable(true)
                                            .placeholder("None"),
                                    ),
                            )
                            .when(self.draft.completed, |row| {
                                row.child(
                                    v_flex()
                                        .flex_1()
                                        .min_w_0()
                                        .gap_1()
                                        .child(field_label("Completed Date", cx))
                                        .child(
                                            DatePicker::new(&self.completed_picker)
                                                .small()
                                                .cleanable(true)
                                                .placeholder("YYYY-MM-DD"),
                                        ),
                                )
                            }),
                    ),
            )
            // Live todo.txt Preview
            .child(
                v_flex()
                    .gap_1()
                    .px_2p5()
                    .py_2()
                    .rounded_md()
                    .border_1()
                    .border_color(theme.border.opacity(0.6))
                    .bg(theme.secondary.opacity(0.4))
                    .child(field_label("todo.txt preview", cx))
                    .child(
                        div()
                            .font_family(theme.mono_font_family.clone())
                            .text_xs()
                            .text_color(if preview.is_empty() {
                                theme.muted_foreground
                            } else {
                                theme.foreground
                            })
                            .child(if preview.is_empty() {
                                "(empty task)".to_string()
                            } else {
                                preview
                            }),
                    ),
            )
    }
}
