use std::collections::BTreeSet;
use std::ops::Range;

use chrono::{Duration, NaiveDate};
use gpui_kit::component::input::InputState;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Bounds, Entity, InteractiveElement as _, IntoElement, KeyDownEvent, Keystroke,
    MouseButton, ParentElement as _, Pixels, Styled as _, Window, anchored, deferred, div, point,
    px,
};

use crate::colors::{context_color, project_color};
use crate::todo::{AutocompleteCatalog, is_valid_tag_key};

const MAX_SUGGESTIONS: usize = 8;
const AUTOCOMPLETE_HINT: &str = "↑↓ navigate · Tab insert · Esc close";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AutocompleteKeyAction {
    MoveNext,
    MovePrev,
    Accept,
    Dismiss,
    Clear,
    Ignore,
}

fn classify_keystroke(keystroke: &Keystroke) -> AutocompleteKeyAction {
    if keystroke.modifiers.modified() {
        return AutocompleteKeyAction::Ignore;
    }

    match keystroke.key.as_str() {
        "down" => AutocompleteKeyAction::MoveNext,
        "up" => AutocompleteKeyAction::MovePrev,
        "tab" => AutocompleteKeyAction::Accept,
        "escape" => AutocompleteKeyAction::Dismiss,
        "left" | "right" | "home" | "end" => AutocompleteKeyAction::Clear,
        _ => AutocompleteKeyAction::Ignore,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutocompleteKind {
    Project,
    Context,
    TagKey,
    TagValue,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutocompleteItem {
    pub kind: AutocompleteKind,
    pub label: String,
    pub insert_text: String,
    pub detail: Option<String>,
    pub keep_open: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveCompletion {
    pub replace_range: Range<usize>,
    pub token_prefix: String,
    pub items: Vec<AutocompleteItem>,
}

fn clamp_char_boundary(text: &str, mut offset: usize) -> usize {
    offset = offset.min(text.len());
    while offset > 0 && !text.is_char_boundary(offset) {
        offset -= 1;
    }
    offset
}

fn token_bounds_at(text: &str, cursor: usize) -> (usize, usize) {
    let start = text[..cursor]
        .char_indices()
        .rev()
        .find(|(_, c)| c.is_whitespace())
        .map(|(idx, c)| idx + c.len_utf8())
        .unwrap_or(0);

    let end = text[cursor..]
        .char_indices()
        .find(|(_, c)| c.is_whitespace())
        .map(|(idx, _)| cursor + idx)
        .unwrap_or(text.len());

    (start, end)
}

/// Ranks candidates by case-insensitive prefix match first, then substring match.
/// Suppresses the list when the user has already typed the sole exact match.
fn filter_rank<'a, T>(
    candidates: impl IntoIterator<Item = (&'a str, T)>,
    query: &str,
) -> Vec<(&'a str, T)> {
    let query_lower = query.to_ascii_lowercase();
    let mut prefix_matches = Vec::new();
    let mut substring_matches = Vec::new();

    for (value, meta) in candidates {
        if query_lower.is_empty() {
            prefix_matches.push((value, meta));
            continue;
        }
        let val_lower = value.to_ascii_lowercase();
        if val_lower.starts_with(&query_lower) {
            prefix_matches.push((value, meta));
        } else if val_lower.contains(&query_lower) {
            substring_matches.push((value, meta));
        }
    }

    prefix_matches.extend(substring_matches);
    if prefix_matches.len() == 1 && prefix_matches[0].0.eq_ignore_ascii_case(query) {
        return Vec::new();
    }
    prefix_matches.truncate(MAX_SUGGESTIONS);
    prefix_matches
}

fn tag_key_detail(key: &str) -> &'static str {
    match key {
        "due" => "Due date",
        "status" => "Task status",
        "t" => "Threshold date",
        "rec" => "Recurrence",
        _ => "Tag",
    }
}

/// Computes inline autocomplete candidates for the token at `cursor` in `text`.
pub fn compute_completion(
    text: &str,
    cursor: usize,
    catalog: &AutocompleteCatalog,
    today: NaiveDate,
    include_structured_tags: bool,
) -> Option<ActiveCompletion> {
    let cursor = clamp_char_boundary(text, cursor);
    let (token_start, token_end) = token_bounds_at(text, cursor);
    let prefix = &text[token_start..cursor];
    if prefix.is_empty() {
        return None;
    }

    let mut items = Vec::new();

    if let Some(query) = prefix.strip_prefix('+') {
        for (project, _) in filter_rank(
            catalog.projects.iter().map(|p| (p.as_str(), ())),
            query,
        ) {
            items.push(AutocompleteItem {
                kind: AutocompleteKind::Project,
                label: format!("+{project}"),
                insert_text: format!("+{project} "),
                detail: Some("Project".to_string()),
                keep_open: false,
            });
        }
    } else if let Some(query) = prefix.strip_prefix('@') {
        for (context, _) in filter_rank(
            catalog.contexts.iter().map(|c| (c.as_str(), ())),
            query,
        ) {
            items.push(AutocompleteItem {
                kind: AutocompleteKind::Context,
                label: format!("@{context}"),
                insert_text: format!("@{context} "),
                detail: Some("Mention".to_string()),
                keep_open: false,
            });
        }
    } else if let Some(query) = prefix.strip_prefix(':') {
        let mut keys = BTreeSet::new();
        for key in &catalog.tag_keys {
            keys.insert(key.as_str());
        }
        keys.insert("t");
        keys.insert("rec");
        if include_structured_tags {
            keys.insert("due");
            keys.insert("status");
        }

        for (key, _) in filter_rank(keys.into_iter().map(|k| (k, ())), query) {
            items.push(AutocompleteItem {
                kind: AutocompleteKind::TagKey,
                label: format!("{key}:"),
                insert_text: format!("{key}:"),
                detail: Some(tag_key_detail(key).to_string()),
                keep_open: true,
            });
        }
    } else if let Some((key, val_query)) = prefix.split_once(':')
        && !key.is_empty()
        && is_valid_tag_key(key)
        && !val_query.contains(':')
        && !val_query.starts_with("//")
    {
        let mut candidates: Vec<(String, Option<&'static str>)> = Vec::new();
        let mut push_unique = |val: String, detail: Option<&'static str>| {
            if !candidates.iter().any(|(existing, _)| existing == &val) {
                candidates.push((val, detail));
            }
        };

        if key == "t" || key == "due" {
            push_unique(today.format("%Y-%m-%d").to_string(), Some("Today"));
            push_unique(
                (today + Duration::days(1)).format("%Y-%m-%d").to_string(),
                Some("Tomorrow"),
            );
            push_unique(
                (today + Duration::days(7)).format("%Y-%m-%d").to_string(),
                Some("+7 days"),
            );
        }

        if let Some(existing) = catalog.tag_values.get(key) {
            for val in existing {
                push_unique(val.clone(), None);
            }
        }

        if key == "rec" {
            push_unique("+1d".to_string(), Some("Daily"));
            push_unique("+1w".to_string(), Some("Weekly"));
            push_unique("+1m".to_string(), Some("Monthly"));
        }

        if key == "status" {
            push_unique("in-progress".to_string(), Some("In progress"));
        }

        for (val, detail) in filter_rank(
            candidates
                .iter()
                .map(|(val, detail)| (val.as_str(), *detail)),
            val_query,
        ) {
            items.push(AutocompleteItem {
                kind: AutocompleteKind::TagValue,
                label: format!("{key}:{val}"),
                insert_text: format!("{key}:{val} "),
                detail: detail.map(str::to_string),
                keep_open: false,
            });
        }
    }

    if items.is_empty() {
        return None;
    }

    Some(ActiveCompletion {
        replace_range: token_start..token_end,
        token_prefix: prefix.to_string(),
        items,
    })
}

/// Manages inline autocomplete state, keyboard navigation, and popup rendering for an `InputState`.
#[derive(Default)]
pub struct InlineAutocomplete {
    active: Option<ActiveCompletion>,
    selected_index: usize,
    dismissed_token: Option<(usize, String)>,
    pub input_bounds: Bounds<Pixels>,
}

impl InlineAutocomplete {
    pub fn is_open(&self) -> bool {
        self.active.is_some()
    }

    pub fn clear(&mut self) {
        self.active = None;
        self.selected_index = 0;
        self.dismissed_token = None;
    }

    pub fn dismiss(&mut self) {
        if let Some(active) = self.active.take() {
            self.dismissed_token = Some((active.replace_range.start, active.token_prefix));
        }
        self.selected_index = 0;
    }

    pub fn refresh(
        &mut self,
        input: &InputState,
        catalog: &AutocompleteCatalog,
        today: NaiveDate,
        include_due_tag: bool,
    ) {
        let text = input.value();
        let cursor = input.cursor();
        let next = compute_completion(text.as_ref(), cursor, catalog, today, include_due_tag);

        if let Some(completion) = next {
            if let Some((dismissed_start, dismissed_prefix)) = &self.dismissed_token {
                if *dismissed_start == completion.replace_range.start
                    && *dismissed_prefix == completion.token_prefix
                {
                    self.active = None;
                    return;
                }
                self.dismissed_token = None;
            }
            if self.selected_index >= completion.items.len() {
                self.selected_index = 0;
            }
            self.active = Some(completion);
        } else {
            self.active = None;
            self.selected_index = 0;
            self.dismissed_token = None;
        }
    }

    pub fn move_next(&mut self) {
        if let Some(active) = &self.active
            && !active.items.is_empty()
        {
            self.selected_index = (self.selected_index + 1) % active.items.len();
        }
    }

    pub fn move_prev(&mut self) {
        if let Some(active) = &self.active
            && !active.items.is_empty()
        {
            self.selected_index = if self.selected_index == 0 {
                active.items.len() - 1
            } else {
                self.selected_index - 1
            };
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn accept(
        &mut self,
        index: Option<usize>,
        input: &Entity<InputState>,
        catalog: &AutocompleteCatalog,
        today: NaiveDate,
        include_due_tag: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> bool {
        let Some(active) = self.active.clone() else {
            return false;
        };
        let idx = index.unwrap_or(self.selected_index);
        let Some(item) = active.items.get(idx) else {
            return false;
        };

        let text = input.read(cx).value();
        let after = &text.as_ref()[active.replace_range.end..];
        let mut replacement = item.insert_text.clone();
        if replacement.ends_with(' ') && after.starts_with(' ') {
            replacement.pop();
        }

        let replace_range = active.replace_range.clone();
        let keep_open = item.keep_open;

        input.update(cx, |state, cx| {
            state.set_selected_range(replace_range, cx);
            state.replace(replacement, window, cx);
            state.focus(window, cx);
        });

        self.dismissed_token = None;
        self.selected_index = 0;
        if keep_open {
            self.refresh(input.read(cx), catalog, today, include_due_tag);
        } else {
            self.active = None;
        }
        true
    }

    #[allow(clippy::too_many_arguments)]
    pub fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        input: &Entity<InputState>,
        catalog: &AutocompleteCatalog,
        today: NaiveDate,
        include_due_tag: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> bool {
        if !self.is_open() {
            return false;
        }

        match classify_keystroke(&event.keystroke) {
            AutocompleteKeyAction::MoveNext => {
                self.move_next();
                window.prevent_default();
                true
            }
            AutocompleteKeyAction::MovePrev => {
                self.move_prev();
                window.prevent_default();
                true
            }
            AutocompleteKeyAction::Accept => {
                let accepted = self.accept(
                    None,
                    input,
                    catalog,
                    today,
                    include_due_tag,
                    window,
                    cx,
                );
                if accepted {
                    window.prevent_default();
                }
                accepted
            }
            AutocompleteKeyAction::Dismiss => {
                self.dismiss();
                window.prevent_default();
                true
            }
            AutocompleteKeyAction::Clear => {
                self.clear();
                false
            }
            AutocompleteKeyAction::Ignore => false,
        }
    }

    pub fn render_popup(
        &self,
        id_prefix: &'static str,
        on_select: impl Fn(usize, &mut Window, &mut App) + Clone + 'static,
        on_dismiss: impl Fn(&mut Window, &mut App) + 'static,
        cx: &App,
    ) -> Option<AnyElement> {
        let active = self.active.as_ref()?;
        if self.input_bounds.size.width <= px(0.) {
            return None;
        }

        let theme = cx.theme();
        let bounds = self.input_bounds;
        let width = bounds.size.width.clamp(px(240.), px(420.));
        let selected_index = self.selected_index;

        let popup = v_flex()
            .occlude()
            .w(width)
            .bg(theme.popover)
            .text_color(theme.popover_foreground)
            .border_1()
            .border_color(theme.border)
            .rounded_md()
            .shadow_md()
            .p_1()
            .gap_0p5()
            .on_mouse_down_out(move |_, window, cx| on_dismiss(window, cx))
            .children(active.items.iter().enumerate().map(|(idx, item)| {
                let is_selected = idx == selected_index;
                let on_select = on_select.clone();
                let badge = match item.kind {
                    AutocompleteKind::Project => {
                        Tag::color(project_color(item.label.trim_start_matches('+')))
                    }
                    AutocompleteKind::Context => {
                        Tag::color(context_color(item.label.trim_start_matches('@')))
                    }
                    AutocompleteKind::TagKey | AutocompleteKind::TagValue => Tag::secondary(),
                }
                .rounded_full()
                .child(item.label.clone());

                h_flex()
                    .id((id_prefix, idx))
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .cursor_pointer()
                    .when(is_selected, |row| row.bg(theme.sidebar_accent))
                    .when(!is_selected, |row| row.hover(|s| s.bg(theme.list_hover)))
                    .child(badge)
                    .when_some(item.detail.clone(), |row, detail| {
                        row.child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(detail),
                        )
                    })
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        cx.stop_propagation();
                        on_select(idx, window, cx);
                    })
            }))
            .child(
                div()
                    .px_2()
                    .pt_1()
                    .border_t_1()
                    .border_color(theme.border.opacity(0.5))
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(AUTOCOMPLETE_HINT),
            );

        Some(
            deferred(
                anchored()
                    .position(point(bounds.left(), bounds.bottom() + px(4.)))
                    .snap_to_window()
                    .child(popup),
            )
            .with_priority(gpui_kit::base::POPUP_PRIORITY)
            .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::todo::TodoList;

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).unwrap()
    }

    fn sample_catalog() -> AutocompleteCatalog {
        let list = TodoList::parse(
            "\
(A) Call +Family @phone rec:+1w t:2026-12-24
Deploy +app-api +work @ops @alice due:2026-12-30 rec:+2w
",
        );
        list.autocomplete_catalog()
    }

    #[test]
    fn completes_projects_with_prefix_ranking_and_exact_suppression() {
        let catalog = sample_catalog();
        let today = d(2026, 12, 23);

        let all = compute_completion("Task +", 6, &catalog, today, true).unwrap();
        assert_eq!(all.replace_range, 5..6);
        let labels: Vec<_> = all.items.iter().map(|i| i.label.as_str()).collect();
        assert_eq!(labels, vec!["+Family", "+app-api", "+work"]);
        assert_eq!(all.items[0].insert_text, "+Family ");

        // Prefix match ranked ahead of substring match
        let ranked = compute_completion("Task +ap", 8, &catalog, today, true).unwrap();
        assert_eq!(ranked.items[0].label, "+app-api");

        // Exact unique match is suppressed so Enter submits smoothly
        assert!(compute_completion("Task +Family", 12, &catalog, today, true).is_none());
    }

    #[test]
    fn completes_contexts_and_tag_keys() {
        let catalog = sample_catalog();
        let today = d(2026, 12, 23);

        let ctx = compute_completion("Ping @al", 8, &catalog, today, false).unwrap();
        assert_eq!(ctx.items.len(), 1);
        assert_eq!(ctx.items[0].label, "@alice");
        assert_eq!(ctx.items[0].kind, AutocompleteKind::Context);

        // Modal excludes `due:` and `status:` tag keys when `include_structured_tags == false`
        let modal_keys = compute_completion("Task :", 6, &catalog, today, false).unwrap();
        let modal_labels: Vec<_> = modal_keys.items.iter().map(|i| i.label.as_str()).collect();
        assert_eq!(modal_labels, vec!["rec:", "t:"]);
        assert!(modal_keys.items.iter().all(|i| i.keep_open));

        // Quick-add includes `due:` and `status:` when `include_structured_tags == true`
        let quick_keys = compute_completion("Task :", 6, &catalog, today, true).unwrap();
        let quick_labels: Vec<_> = quick_keys.items.iter().map(|i| i.label.as_str()).collect();
        assert_eq!(quick_labels, vec!["due:", "rec:", "status:", "t:"]);

        // `status:` suggests `status:in-progress`
        let status_vals = compute_completion("Task status:", 12, &catalog, today, true).unwrap();
        assert_eq!(status_vals.items.len(), 1);
        assert_eq!(status_vals.items[0].label, "status:in-progress");
        assert_eq!(status_vals.items[0].detail.as_deref(), Some("In progress"));
    }

    #[test]
    fn completes_tag_values_and_ignores_urls() {
        let catalog = sample_catalog();
        let today = d(2026, 12, 23);

        let t_vals = compute_completion("Task t:", 7, &catalog, today, false).unwrap();
        let t_labels: Vec<_> = t_vals.items.iter().map(|i| i.label.as_str()).collect();
        assert_eq!(
            t_labels,
            vec!["t:2026-12-23", "t:2026-12-24", "t:2026-12-30"]
        );

        let rec_vals = compute_completion("Task rec:+1", 11, &catalog, today, false).unwrap();
        let rec_labels: Vec<_> = rec_vals.items.iter().map(|i| i.label.as_str()).collect();
        assert_eq!(rec_labels, vec!["rec:+1w", "rec:+1d", "rec:+1m"]);

        // URLs must never trigger tag autocomplete
        assert!(
            compute_completion("Check https://example.com", 25, &catalog, today, true).is_none()
        );
    }

    #[test]
    fn mid_sentence_token_replaces_full_token_range() {
        let catalog = sample_catalog();
        let today = d(2026, 12, 23);

        let text = "Call +fa tomorrow";
        let comp = compute_completion(text, 8, &catalog, today, true).unwrap();
        assert_eq!(comp.replace_range, 5..8);
        assert_eq!(comp.token_prefix, "+fa");
        assert_eq!(comp.items[0].label, "+Family");
    }

    #[test]
    fn classify_keystroke_accepts_only_plain_tab_and_ignores_enter() {
        assert_eq!(
            classify_keystroke(&Keystroke::parse("tab").unwrap()),
            AutocompleteKeyAction::Accept
        );
        assert_eq!(
            classify_keystroke(&Keystroke::parse("enter").unwrap()),
            AutocompleteKeyAction::Ignore
        );
        assert_eq!(
            classify_keystroke(&Keystroke::parse("shift-tab").unwrap()),
            AutocompleteKeyAction::Ignore
        );
        assert_eq!(
            classify_keystroke(&Keystroke::parse("cmd-tab").unwrap()),
            AutocompleteKeyAction::Ignore
        );
        assert_eq!(
            classify_keystroke(&Keystroke::parse("up").unwrap()),
            AutocompleteKeyAction::MovePrev
        );
        assert_eq!(
            classify_keystroke(&Keystroke::parse("down").unwrap()),
            AutocompleteKeyAction::MoveNext
        );
        assert_eq!(
            classify_keystroke(&Keystroke::parse("escape").unwrap()),
            AutocompleteKeyAction::Dismiss
        );
        for key in ["left", "right", "home", "end"] {
            assert_eq!(
                classify_keystroke(&Keystroke::parse(key).unwrap()),
                AutocompleteKeyAction::Clear
            );
        }
        assert_eq!(AUTOCOMPLETE_HINT, "↑↓ navigate · Tab insert · Esc close");
    }
}
