use std::collections::{BTreeMap, BTreeSet, HashSet};

use chrono::{Duration, NaiveDate};
use serde::{Deserialize, Serialize};

pub const DUE_SOON_DAYS: i64 = 7;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskStatus {
    InProgress,
}

impl TaskStatus {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "in-progress" => Some(Self::InProgress),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::InProgress => "in-progress",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TodoItem {
    pub id: usize,
    pub completed: bool,
    pub priority: Option<char>,
    pub completion_date: Option<NaiveDate>,
    pub creation_date: Option<NaiveDate>,
    pub description: String,
    pub projects: Vec<String>,
    pub contexts: Vec<String>,
    pub tags: Vec<(String, String)>,
    pub due_date: Option<NaiveDate>,
    pub status: Option<TaskStatus>,
    pub raw_line: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TodoLine {
    Task(TodoItem),
    Blank(String),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TodoList {
    pub lines: Vec<TodoLine>,
    pub next_id: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DescriptionSegment {
    Text(String),
    Project(String),
    Context(String),
    Tag(String, String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DatePart {
    Due(String, NaiveDate),
    Created(String),
    Completed(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StatusFilter {
    #[default]
    All,
    Active,
    Completed,
    DueToday,
    DueSoon,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SortOrder {
    #[default]
    Priority,
    DueDate,
    CreatedDate,
    FileOrder,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReorderTarget {
    Before(usize),
    After(usize),
}

impl SortOrder {
    pub fn label(self) -> &'static str {
        match self {
            Self::Priority => "Priority",
            Self::DueDate => "Due Date",
            Self::CreatedDate => "Created",
            Self::FileOrder => "File Order",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Priority => Self::DueDate,
            Self::DueDate => Self::CreatedDate,
            Self::CreatedDate => Self::FileOrder,
            Self::FileOrder => Self::Priority,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TodoCounts {
    pub total: usize,
    pub active: usize,
    pub completed: usize,
    pub due_today: usize,
    pub due_soon: usize,
}

fn parse_date_token(token: &str) -> Option<NaiveDate> {
    if token.len() != 10 {
        return None;
    }
    NaiveDate::parse_from_str(token, "%Y-%m-%d").ok()
}

fn parse_priority_prefix(s: &str) -> Option<(char, &str)> {
    let bytes = s.as_bytes();
    if bytes.len() >= 4
        && bytes[0] == b'('
        && bytes[1].is_ascii_uppercase()
        && bytes[2] == b')'
        && bytes[3] == b' '
    {
        Some((bytes[1] as char, &s[4..]))
    } else {
        None
    }
}

fn split_leading_token(s: &str) -> Option<(&str, &str)> {
    let mut parts = s.splitn(2, ' ');
    let first = parts.next()?;
    if first.is_empty() {
        return None;
    }
    let rest = parts.next().unwrap_or("");
    Some((first, rest))
}

pub(crate) fn is_valid_tag_key(key: &str) -> bool {
    let Some(first) = key.chars().next() else {
        return false;
    };
    first.is_ascii_alphanumeric()
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

pub(crate) fn is_valid_tag_value(value: &str) -> bool {
    !value.is_empty()
        && !value.chars().any(char::is_whitespace)
        && !value.contains(':')
        && !value.starts_with("//")
}

pub(crate) fn parse_kv_tag(token: &str) -> Option<(&str, &str)> {
    let (key, value) = token.split_once(':')?;
    if !is_valid_tag_key(key) || !is_valid_tag_value(value) {
        return None;
    }
    Some((key, value))
}

pub(crate) struct ParsedMetadata {
    pub projects: Vec<String>,
    pub contexts: Vec<String>,
    pub tags: Vec<(String, String)>,
    pub due_date: Option<NaiveDate>,
    pub status: Option<TaskStatus>,
}

pub(crate) fn extract_metadata(description: &str) -> ParsedMetadata {
    let mut projects = Vec::new();
    let mut seen_projects = HashSet::new();
    let mut contexts = Vec::new();
    let mut seen_contexts = HashSet::new();
    let mut tags = Vec::new();
    let mut due_date = None;
    let mut status = None;

    for token in description.split_whitespace() {
        if let Some(project) = token.strip_prefix('+') {
            if !project.is_empty() && seen_projects.insert(project.to_string()) {
                projects.push(project.to_string());
            }
        } else if let Some(context) = token.strip_prefix('@') {
            if !context.is_empty() && seen_contexts.insert(context.to_string()) {
                contexts.push(context.to_string());
            }
        } else if let Some((key, value)) = parse_kv_tag(token) {
            tags.push((key.to_string(), value.to_string()));
            if key == "due"
                && let Some(date) = parse_date_token(value)
            {
                due_date = Some(date);
            } else if key == "status"
                && let Some(parsed_status) = TaskStatus::parse(value)
            {
                status = Some(parsed_status);
            }
        }
    }

    ParsedMetadata {
        projects,
        contexts,
        tags,
        due_date,
        status,
    }
}

fn strip_known_status_tokens(description: &str) -> String {
    description
        .split_whitespace()
        .filter(|token| {
            !matches!(
                parse_kv_tag(token),
                Some((key, value)) if key == "status" && TaskStatus::parse(value).is_some()
            )
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn restore_priority_from_description(description: &str) -> (Option<char>, String) {
    let mut restored_prio: Option<char> = None;
    let mut kept_tokens: Vec<&str> = Vec::new();
    for token in description.split_whitespace() {
        if restored_prio.is_none()
            && let Some(val) = token.strip_prefix("pri:")
            && val.len() == 1
            && let Some(ch) = val.chars().next()
            && ch.is_ascii_uppercase()
        {
            restored_prio = Some(ch);
            continue;
        }
        kept_tokens.push(token);
    }
    (restored_prio, kept_tokens.join(" "))
}

impl TodoItem {
    /// Parses a single `todo.txt` line into a `TodoItem`, preserving `raw_line`.
    pub fn parse(id: usize, line: &str) -> Self {
        let raw_line = line.trim_end_matches(['\r', '\n']).to_string();
        let mut rest = raw_line.as_str();

        let completed = if let Some(after_x) = rest.strip_prefix("x ") {
            rest = after_x;
            true
        } else {
            false
        };

        let priority = if let Some((prio, after_prio)) = parse_priority_prefix(rest) {
            rest = after_prio;
            Some(prio)
        } else {
            None
        };

        let mut completion_date = None;
        let mut creation_date = None;

        if completed {
            if let Some((tok1, after1)) = split_leading_token(rest)
                && let Some(date1) = parse_date_token(tok1)
            {
                completion_date = Some(date1);
                rest = after1;

                if let Some((tok2, after2)) = split_leading_token(rest)
                    && let Some(date2) = parse_date_token(tok2)
                {
                    creation_date = Some(date2);
                    rest = after2;
                }
            }
        } else if let Some((tok1, after1)) = split_leading_token(rest)
            && let Some(date1) = parse_date_token(tok1)
        {
            creation_date = Some(date1);
            rest = after1;
        }

        let description = rest.to_string();
        let meta = extract_metadata(&description);

        Self {
            id,
            completed,
            priority,
            completion_date,
            creation_date,
            description,
            projects: meta.projects,
            contexts: meta.contexts,
            tags: meta.tags,
            due_date: meta.due_date,
            status: meta.status,
            raw_line,
        }
    }

    /// Formats the item according to the standard `todo.txt` specification.
    pub fn format_line(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if self.completed {
            parts.push("x".to_string());
            if let Some(comp) = self.completion_date {
                parts.push(comp.format("%Y-%m-%d").to_string());
                if let Some(created) = self.creation_date {
                    parts.push(created.format("%Y-%m-%d").to_string());
                }
            } else if let Some(created) = self.creation_date {
                // Per todo.txt spec, if creation_date is present on a completed task,
                // completion_date must precede it; fall back to today/creation if missing.
                parts.push(created.format("%Y-%m-%d").to_string());
            }
        } else {
            if let Some(prio) = self.priority {
                parts.push(format!("({prio})"));
            }
            if let Some(created) = self.creation_date {
                parts.push(created.format("%Y-%m-%d").to_string());
            }
        }

        if !self.description.is_empty() {
            parts.push(self.description.clone());
        }

        parts.join(" ")
    }

    fn refresh_metadata_and_raw(&mut self) {
        let meta = extract_metadata(&self.description);
        self.projects = meta.projects;
        self.contexts = meta.contexts;
        self.tags = meta.tags;
        self.due_date = meta.due_date;
        self.status = meta.status;
        self.raw_line = self.format_line();
    }

    /// Returns `true` if this incomplete task has `status:in-progress`.
    pub fn is_in_progress(&self) -> bool {
        !self.completed && self.status == Some(TaskStatus::InProgress)
    }

    /// Splits `description` into plain text and inline `+project`, `@context`, `key:value` segments.
    pub fn description_segments(&self) -> Vec<DescriptionSegment> {
        let mut segments: Vec<DescriptionSegment> = Vec::new();
        let mut text_buf = String::new();

        for (idx, token) in self.description.split(' ').enumerate() {
            if idx > 0 {
                text_buf.push(' ');
            }

            if let Some(project) = token.strip_prefix('+')
                && !project.is_empty()
            {
                if !text_buf.is_empty() {
                    segments.push(DescriptionSegment::Text(std::mem::take(&mut text_buf)));
                }
                segments.push(DescriptionSegment::Project(project.to_string()));
                continue;
            }

            if let Some(context) = token.strip_prefix('@')
                && !context.is_empty()
            {
                if !text_buf.is_empty() {
                    segments.push(DescriptionSegment::Text(std::mem::take(&mut text_buf)));
                }
                segments.push(DescriptionSegment::Context(context.to_string()));
                continue;
            }

            if let Some((key, value)) = parse_kv_tag(token) {
                if !text_buf.is_empty() {
                    segments.push(DescriptionSegment::Text(std::mem::take(&mut text_buf)));
                }
                segments.push(DescriptionSegment::Tag(key.to_string(), value.to_string()));
                continue;
            }

            text_buf.push_str(token);
        }

        if !text_buf.is_empty() {
            segments.push(DescriptionSegment::Text(text_buf));
        }

        segments
    }

    /// Formats the task's due, creation, and completion dates for display.
    pub fn date_parts(&self) -> Vec<DatePart> {
        let mut parts = Vec::new();
        if !self.completed
            && let Some(due) = self.due_date
        {
            parts.push(DatePart::Due(format!("Due: {}", due.format("%Y-%m-%d")), due));
        }
        if let Some(created) = self.creation_date {
            parts.push(DatePart::Created(format!(
                "Created: {}",
                created.format("%Y-%m-%d")
            )));
        }
        if self.completed
            && let Some(comp) = self.completion_date
        {
            parts.push(DatePart::Completed(format!(
                "Completed: {}",
                comp.format("%Y-%m-%d")
            )));
        }
        parts
    }

    /// Returns `true` if this incomplete task is due today or overdue (`due <= today`).
    pub fn is_due_today(&self, today: NaiveDate) -> bool {
        !self.completed && self.due_date.is_some_and(|due| due <= today)
    }

    /// Returns `true` if this incomplete task is due from today through the next `DUE_SOON_DAYS` days.
    pub fn is_due_soon(&self, today: NaiveDate) -> bool {
        if self.completed {
            return false;
        }
        let horizon = today
            .checked_add_signed(Duration::days(DUE_SOON_DAYS))
            .unwrap_or(NaiveDate::MAX);
        self.due_date
            .is_some_and(|due| due >= today && due <= horizon)
    }
}

/// Structured, editable representation of a `todo.txt` task for modal editing.
/// Projects (`+project`), mentions/contexts (`@mention`), and custom `key:value` tags
/// live directly inside `description`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskDraft {
    pub completed: bool,
    pub priority: Option<char>,
    pub completion_date: Option<NaiveDate>,
    pub creation_date: Option<NaiveDate>,
    pub due_date: Option<NaiveDate>,
    pub status: Option<TaskStatus>,
    pub description: String,
}

impl TaskDraft {
    /// Creates an empty, incomplete task draft with optional default priority and creation date.
    pub fn new_default(default_priority: Option<char>, today: NaiveDate) -> Self {
        Self {
            completed: false,
            priority: default_priority,
            completion_date: None,
            creation_date: Some(today),
            due_date: None,
            status: None,
            description: String::new(),
        }
    }

    /// Parses an existing `TodoItem` into a structured `TaskDraft`.
    pub fn from_item(item: &TodoItem) -> Self {
        let mut priority = item.priority;
        let mut extracted_pri = false;
        let mut kept_tokens = Vec::new();

        for token in item.description.split_whitespace() {
            if let Some((key, value)) = parse_kv_tag(token) {
                if key == "due" && parse_date_token(value).is_some() {
                    continue;
                }
                if key == "status" && TaskStatus::parse(value).is_some() {
                    continue;
                }
                if item.completed
                    && priority.is_none()
                    && !extracted_pri
                    && key == "pri"
                    && value.len() == 1
                    && let Some(ch) = value.chars().next()
                    && ch.is_ascii_uppercase()
                {
                    priority = Some(ch);
                    extracted_pri = true;
                    continue;
                }
            }
            kept_tokens.push(token);
        }

        Self {
            completed: item.completed,
            priority,
            completion_date: item.completion_date,
            creation_date: item.creation_date,
            due_date: item.due_date,
            status: if item.completed { None } else { item.status },
            description: kept_tokens.join(" "),
        }
    }

    /// Parses raw quick-add text into a `TaskDraft`, applying default priority and today's
    /// creation date for incomplete tasks when not already specified.
    pub fn from_raw_input(raw: &str, default_priority: Option<char>, today: NaiveDate) -> Self {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Self::new_default(default_priority, today);
        }
        let mut item = TodoItem::parse(0, trimmed);
        if !item.completed {
            if item.priority.is_none() {
                item.priority = default_priority;
            }
            if item.creation_date.is_none() {
                item.creation_date = Some(today);
            }
        }
        Self::from_item(&item)
    }

    /// Updates completion status and maintains `completion_date` and `status`.
    pub fn set_completed(&mut self, completed: bool, today: NaiveDate) {
        self.completed = completed;
        if completed {
            self.status = None;
            if self.completion_date.is_none() {
                self.completion_date = Some(today);
            }
        } else {
            self.completion_date = None;
        }
    }

    /// Updates task status, reopening a completed task when setting a status.
    pub fn set_status(&mut self, status: Option<TaskStatus>) {
        self.status = status;
        if status.is_some() && self.completed {
            self.completed = false;
            self.completion_date = None;
        }
    }

    /// Formats the description body including `due:YYYY-MM-DD`, `status:...`, and `pri:X` when applicable.
    pub fn format_body(&self) -> String {
        let mut parts: Vec<String> = Vec::new();

        for token in self.description.split_whitespace() {
            if let Some((key, value)) = parse_kv_tag(token) {
                if self.due_date.is_some() && key == "due" && parse_date_token(value).is_some() {
                    continue;
                }
                if (self.completed || self.status.is_some())
                    && key == "status"
                    && TaskStatus::parse(value).is_some()
                {
                    continue;
                }
                if self.completed
                    && self.priority.is_some()
                    && key == "pri"
                    && value.len() == 1
                    && value.chars().next().is_some_and(|c| c.is_ascii_uppercase())
                {
                    continue;
                }
            }
            parts.push(token.to_string());
        }

        if let Some(due) = self.due_date {
            parts.push(format!("due:{}", due.format("%Y-%m-%d")));
        }
        if !self.completed
            && let Some(status) = self.status
        {
            parts.push(format!("status:{}", status.as_str()));
        }
        if self.completed
            && let Some(prio) = self.priority
        {
            parts.push(format!("pri:{prio}"));
        }

        parts.join(" ")
    }

    pub fn is_valid(&self) -> bool {
        !self.format_body().is_empty()
    }

    /// Formats the complete `todo.txt` line for this draft.
    pub fn format_line(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if self.completed {
            parts.push("x".to_string());
            if let Some(comp) = self.completion_date {
                parts.push(comp.format("%Y-%m-%d").to_string());
                if let Some(created) = self.creation_date {
                    parts.push(created.format("%Y-%m-%d").to_string());
                }
            } else if let Some(created) = self.creation_date {
                parts.push(created.format("%Y-%m-%d").to_string());
            }
        } else {
            if let Some(prio) = self.priority {
                parts.push(format!("({prio})"));
            }
            if let Some(created) = self.creation_date {
                parts.push(created.format("%Y-%m-%d").to_string());
            }
        }

        let body = self.format_body();
        if !body.is_empty() {
            parts.push(body);
        }

        parts.join(" ")
    }

    pub fn to_todo_item(&self, id: usize) -> TodoItem {
        TodoItem::parse(id, &self.format_line())
    }
}

/// Collected projects, mentions/contexts, and tags across a `TodoList` for autocomplete.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AutocompleteCatalog {
    pub projects: Vec<String>,
    pub contexts: Vec<String>,
    pub tag_keys: Vec<String>,
    pub tag_values: BTreeMap<String, Vec<String>>,
}

impl TodoList {
    pub fn parse(content: &str) -> Self {
        let mut list = Self::default();
        for raw_line in content.lines() {
            if raw_line.trim().is_empty() {
                list.lines
                    .push(TodoLine::Blank(raw_line.trim_end_matches('\r').to_string()));
            } else {
                let id = list.next_id;
                list.next_id += 1;
                list.lines.push(TodoLine::Task(TodoItem::parse(id, raw_line)));
            }
        }
        list
    }

    pub fn to_file_string(&self) -> String {
        if self.lines.is_empty() {
            return String::new();
        }
        let mut out = String::new();
        for line in &self.lines {
            match line {
                TodoLine::Task(item) => out.push_str(&item.raw_line),
                TodoLine::Blank(blank) => out.push_str(blank),
            }
            out.push('\n');
        }
        out
    }

    pub fn tasks(&self) -> impl Iterator<Item = &TodoItem> {
        self.lines.iter().filter_map(|line| match line {
            TodoLine::Task(item) => Some(item),
            TodoLine::Blank(_) => None,
        })
    }

    pub fn task_by_id(&self, id: usize) -> Option<&TodoItem> {
        self.tasks().find(|item| item.id == id)
    }

    fn task_by_id_mut(&mut self, id: usize) -> Option<&mut TodoItem> {
        self.lines.iter_mut().find_map(|line| match line {
            TodoLine::Task(item) if item.id == id => Some(item),
            _ => None,
        })
    }

    /// Adds a new task from user input. Applies `default_priority` and `today`
    /// as creation date when not already specified on an incomplete task.
    pub fn add_task(
        &mut self,
        raw_input: &str,
        default_priority: Option<char>,
        today: NaiveDate,
    ) -> Option<usize> {
        let trimmed = raw_input.trim();
        if trimmed.is_empty() {
            return None;
        }
        let id = self.next_id;
        self.next_id += 1;

        let mut item = TodoItem::parse(id, trimmed);
        if !item.completed {
            if item.priority.is_none() {
                item.priority = default_priority;
            }
            if item.creation_date.is_none() {
                item.creation_date = Some(today);
            }
        }
        item.raw_line = item.format_line();
        self.lines.push(TodoLine::Task(item));
        Some(id)
    }

    /// Adds a new task from a structured `TaskDraft`.
    pub fn add_task_from_draft(&mut self, draft: &TaskDraft) -> Option<usize> {
        if !draft.is_valid() {
            return None;
        }
        let id = self.next_id;
        self.next_id += 1;
        self.lines.push(TodoLine::Task(draft.to_todo_item(id)));
        Some(id)
    }

    /// Replaces an existing task with the contents of a `TaskDraft`.
    pub fn update_task_from_draft(&mut self, id: usize, draft: &TaskDraft) -> bool {
        if !draft.is_valid() {
            return false;
        }
        let Some(item) = self.task_by_id_mut(id) else {
            return false;
        };
        *item = draft.to_todo_item(id);
        true
    }

    /// Toggles completion status, preserving/restoring priority via `pri:X` tag
    /// and removing any known `status:` tag when completed.
    pub fn toggle_complete(&mut self, id: usize, today: NaiveDate) -> bool {
        let Some(item) = self.task_by_id_mut(id) else {
            return false;
        };

        if !item.completed {
            item.completed = true;
            item.completion_date = Some(today);
            item.description = strip_known_status_tokens(&item.description);
            if let Some(prio) = item.priority.take() {
                let has_pri_tag = item.tags.iter().any(|(k, _)| k == "pri");
                if !has_pri_tag {
                    if !item.description.is_empty() {
                        item.description.push(' ');
                    }
                    item.description.push_str(&format!("pri:{prio}"));
                }
            }
        } else {
            item.completed = false;
            item.completion_date = None;

            let (restored_prio, kept_desc) = restore_priority_from_description(&item.description);
            if let Some(prio) = restored_prio {
                item.priority = Some(prio);
                item.description = kept_desc;
            }
        }

        item.refresh_metadata_and_raw();
        true
    }

    /// Sets or clears a known `status:` tag on a task. Setting a status on a completed
    /// task reopens it and restores any `pri:X` tag.
    pub fn set_status(&mut self, id: usize, status: Option<TaskStatus>) -> bool {
        let Some(item) = self.task_by_id_mut(id) else {
            return false;
        };

        match status {
            Some(new_status) => {
                if !item.completed && item.status == Some(new_status) {
                    return false;
                }
                if item.completed {
                    item.completed = false;
                    item.completion_date = None;
                    let (restored_prio, kept_desc) =
                        restore_priority_from_description(&item.description);
                    if let Some(prio) = restored_prio {
                        item.priority = Some(prio);
                        item.description = kept_desc;
                    }
                }
                let mut desc = strip_known_status_tokens(&item.description);
                if !desc.is_empty() {
                    desc.push(' ');
                }
                desc.push_str(&format!("status:{}", new_status.as_str()));
                item.description = desc;
            }
            None => {
                if item.status.is_none() {
                    return false;
                }
                item.description = strip_known_status_tokens(&item.description);
            }
        }

        item.refresh_metadata_and_raw();
        true
    }

    /// Cycles priority on an incomplete task: `None -> A -> B -> C -> D -> None`.
    pub fn cycle_priority(&mut self, id: usize) -> bool {
        let Some(item) = self.task_by_id_mut(id) else {
            return false;
        };
        if item.completed {
            return false;
        }
        item.priority = match item.priority {
            None => Some('A'),
            Some('A') => Some('B'),
            Some('B') => Some('C'),
            Some('C') => Some('D'),
            Some(_) => None,
        };
        item.raw_line = item.format_line();
        true
    }

    pub fn delete_task(&mut self, id: usize) -> bool {
        let before = self.lines.len();
        self.lines
            .retain(|line| !matches!(line, TodoLine::Task(item) if item.id == id));
        self.lines.len() != before
    }

    pub fn clear_completed(&mut self) -> usize {
        let before = self.lines.len();
        self.lines
            .retain(|line| !matches!(line, TodoLine::Task(item) if item.completed));
        before - self.lines.len()
    }

    /// Moves the task `id` before or after `target` in `self.lines`, preserving
    /// task IDs, `raw_line`s, and `TodoLine::Blank` lines. Returns `true` if the
    /// order changed.
    pub fn move_task(&mut self, id: usize, target: ReorderTarget) -> bool {
        let Some(src_idx) = self
            .lines
            .iter()
            .position(|line| matches!(line, TodoLine::Task(item) if item.id == id))
        else {
            return false;
        };

        let target_id = match target {
            ReorderTarget::Before(tid) | ReorderTarget::After(tid) => tid,
        };
        if target_id == id {
            return false;
        }

        let Some(dst_idx) = self
            .lines
            .iter()
            .position(|line| matches!(line, TodoLine::Task(item) if item.id == target_id))
        else {
            return false;
        };

        let adjusted_dst = if src_idx < dst_idx { dst_idx - 1 } else { dst_idx };
        let insert_idx = match target {
            ReorderTarget::Before(_) => adjusted_dst,
            ReorderTarget::After(_) => adjusted_dst + 1,
        };

        if insert_idx == src_idx {
            return false;
        }

        let line = self.lines.remove(src_idx);
        self.lines.insert(insert_idx, line);
        true
    }

    pub fn counts(&self, today: NaiveDate) -> TodoCounts {
        let mut counts = TodoCounts::default();
        for item in self.tasks() {
            counts.total += 1;
            if item.completed {
                counts.completed += 1;
            } else {
                counts.active += 1;
                if item.is_due_today(today) {
                    counts.due_today += 1;
                }
                if item.is_due_soon(today) {
                    counts.due_soon += 1;
                }
            }
        }
        counts
    }

    pub fn project_counts(&self) -> BTreeMap<String, usize> {
        let mut map = BTreeMap::new();
        for item in self.tasks().filter(|t| !t.completed) {
            for project in &item.projects {
                *map.entry(project.clone()).or_insert(0) += 1;
            }
        }
        map
    }

    pub fn context_counts(&self) -> BTreeMap<String, usize> {
        let mut map = BTreeMap::new();
        for item in self.tasks().filter(|t| !t.completed) {
            for context in &item.contexts {
                *map.entry(context.clone()).or_insert(0) += 1;
            }
        }
        map
    }

    pub fn priority_counts(&self) -> BTreeMap<char, usize> {
        let mut map = BTreeMap::new();
        for item in self.tasks().filter(|t| !t.completed) {
            if let Some(prio) = item.priority {
                *map.entry(prio).or_insert(0) += 1;
            }
        }
        map
    }

    /// Collects sorted, deduplicated projects, contexts, tag keys, and tag values
    /// across all tasks in the list for inline description autocomplete.
    pub fn autocomplete_catalog(&self) -> AutocompleteCatalog {
        let mut projects = BTreeSet::new();
        let mut contexts = BTreeSet::new();
        let mut tag_keys = BTreeSet::new();
        let mut tag_values: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();

        for item in self.tasks() {
            for project in &item.projects {
                projects.insert(project.clone());
            }
            for context in &item.contexts {
                contexts.insert(context.clone());
            }
            for (key, value) in &item.tags {
                if key == "pri" {
                    continue;
                }
                if key != "due" && key != "status" {
                    tag_keys.insert(key.clone());
                }
                tag_values
                    .entry(key.clone())
                    .or_default()
                    .insert(value.clone());
            }
        }

        AutocompleteCatalog {
            projects: projects.into_iter().collect(),
            contexts: contexts.into_iter().collect(),
            tag_keys: tag_keys.into_iter().collect(),
            tag_values: tag_values
                .into_iter()
                .map(|(k, vs)| (k, vs.into_iter().collect()))
                .collect(),
        }
    }

    pub fn filtered_sorted(
        &self,
        status: StatusFilter,
        project: Option<&str>,
        context: Option<&str>,
        priority: Option<char>,
        query: &str,
        sort_order: SortOrder,
        today: NaiveDate,
    ) -> Vec<&TodoItem> {
        let query_lower = query.trim().to_ascii_lowercase();
        let mut items: Vec<&TodoItem> = self
            .tasks()
            .filter(|item| match status {
                StatusFilter::All => true,
                StatusFilter::Active => !item.completed,
                StatusFilter::Completed => item.completed,
                StatusFilter::DueToday => item.is_due_today(today),
                StatusFilter::DueSoon => item.is_due_soon(today),
            })
            .filter(|item| {
                project
                    .map(|p| item.projects.iter().any(|ip| ip == p))
                    .unwrap_or(true)
            })
            .filter(|item| {
                context
                    .map(|c| item.contexts.iter().any(|ic| ic == c))
                    .unwrap_or(true)
            })
            .filter(|item| {
                priority
                    .map(|pr| !item.completed && item.priority == Some(pr))
                    .unwrap_or(true)
            })
            .filter(|item| {
                query_lower.is_empty()
                    || item.raw_line.to_ascii_lowercase().contains(&query_lower)
            })
            .collect();

        if sort_order != SortOrder::FileOrder {
            items.sort_by(|a, b| match sort_order {
                SortOrder::Priority => a
                    .completed
                    .cmp(&b.completed)
                    .then_with(|| priority_rank(a.priority).cmp(&priority_rank(b.priority)))
                    .then_with(|| opt_date_asc(a.due_date).cmp(&opt_date_asc(b.due_date))),
                SortOrder::DueDate => a
                    .completed
                    .cmp(&b.completed)
                    .then_with(|| opt_date_asc(a.due_date).cmp(&opt_date_asc(b.due_date)))
                    .then_with(|| priority_rank(a.priority).cmp(&priority_rank(b.priority))),
                SortOrder::CreatedDate => a
                    .completed
                    .cmp(&b.completed)
                    .then_with(|| b.creation_date.cmp(&a.creation_date))
                    .then_with(|| priority_rank(a.priority).cmp(&priority_rank(b.priority))),
                SortOrder::FileOrder => unreachable!(),
            });
        }

        items
    }
}

fn priority_rank(priority: Option<char>) -> u8 {
    match priority {
        Some(c) if c.is_ascii_uppercase() => (c as u8) - b'A',
        _ => u8::MAX,
    }
}

fn opt_date_asc(date: Option<NaiveDate>) -> (u8, NaiveDate) {
    match date {
        Some(d) => (0, d),
        None => (1, NaiveDate::MAX),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).unwrap()
    }

    #[test]
    fn parses_standard_todo_variants() {
        let content = "\
(A) Call Mom +Family @phone due:2026-12-30
2026-12-20 Review PR https://example.com/pr/1 +work @dev
x 2026-12-22 2026-12-20 Ship release +app @work pri:B
x 2026-12-21 Quick fix
Plain task without metadata
";
        let list = TodoList::parse(content);
        let tasks: Vec<&TodoItem> = list.tasks().collect();
        assert_eq!(tasks.len(), 5);

        assert!(!tasks[0].completed);
        assert_eq!(tasks[0].priority, Some('A'));
        assert_eq!(tasks[0].projects, vec!["Family"]);
        assert_eq!(tasks[0].contexts, vec!["phone"]);
        assert_eq!(tasks[0].due_date, Some(d(2026, 12, 30)));

        // URL https://example.com/pr/1 must not be treated as key:value tag
        assert_eq!(tasks[1].creation_date, Some(d(2026, 12, 20)));
        assert!(tasks[1].tags.is_empty());
        assert_eq!(tasks[1].projects, vec!["work"]);
        assert_eq!(tasks[1].contexts, vec!["dev"]);

        assert!(tasks[2].completed);
        assert_eq!(tasks[2].completion_date, Some(d(2026, 12, 22)));
        assert_eq!(tasks[2].creation_date, Some(d(2026, 12, 20)));
        assert_eq!(tasks[2].tags, vec![("pri".into(), "B".into())]);

        assert!(tasks[3].completed);
        assert_eq!(tasks[3].completion_date, Some(d(2026, 12, 21)));
        assert_eq!(tasks[3].creation_date, None);

        assert!(!tasks[4].completed);
        assert_eq!(tasks[4].description, "Plain task without metadata");
    }

    #[test]
    fn preserves_untouched_lines_and_blank_lines_on_round_trip() {
        let content = "(B) First task +proj\n\nx 2026-12-01 Done task\n";
        let list = TodoList::parse(content);
        assert_eq!(list.to_file_string(), content);
    }

    #[test]
    fn toggle_complete_preserves_and_restores_priority_tag() {
        let mut list = TodoList::parse("(A) 2026-12-10 Write tests +core\n");
        let id = list.tasks().next().unwrap().id;

        assert!(list.toggle_complete(id, d(2026, 12, 23)));
        let done = list.task_by_id(id).unwrap();
        assert!(done.completed);
        assert_eq!(done.priority, None);
        assert_eq!(done.completion_date, Some(d(2026, 12, 23)));
        assert_eq!(done.creation_date, Some(d(2026, 12, 10)));
        assert_eq!(
            done.raw_line,
            "x 2026-12-23 2026-12-10 Write tests +core pri:A"
        );

        assert!(list.toggle_complete(id, d(2026, 12, 23)));
        let reopened = list.task_by_id(id).unwrap();
        assert!(!reopened.completed);
        assert_eq!(reopened.priority, Some('A'));
        assert_eq!(reopened.completion_date, None);
        assert_eq!(reopened.raw_line, "(A) 2026-12-10 Write tests +core");
    }

    #[test]
    fn mutations_add_cycle_delete_clear() {
        let mut list = TodoList::default();
        assert_eq!(list.add_task("   ", None, d(2026, 12, 23)), None);

        let id1 = list
            .add_task("Buy milk @errands", Some('B'), d(2026, 12, 23))
            .unwrap();
        assert_eq!(
            list.task_by_id(id1).unwrap().raw_line,
            "(B) 2026-12-23 Buy milk @errands"
        );

        assert!(list.cycle_priority(id1));
        assert_eq!(list.task_by_id(id1).unwrap().priority, Some('C'));
        assert!(list.cycle_priority(id1));
        assert_eq!(list.task_by_id(id1).unwrap().priority, Some('D'));
        assert!(list.cycle_priority(id1));
        assert_eq!(list.task_by_id(id1).unwrap().priority, None);

        let id2 = list
            .add_task("x 2026-12-22 Already done", Some('A'), d(2026, 12, 23))
            .unwrap();
        assert_eq!(list.clear_completed(), 1);
        assert!(list.task_by_id(id2).is_none());

        assert!(list.delete_task(id1));
        assert!(list.lines.is_empty());
    }

    #[test]
    fn filtering_and_sorting_work() {
        let content = "\
(C) Low prio 2026-12-10
(A) High prio +app due:2026-12-25
2026-12-22 No prio due:2026-12-24
x 2026-12-21 Completed +app
";
        let list = TodoList::parse(content);
        let today = d(2026, 12, 23);

        let by_prio = list.filtered_sorted(
            StatusFilter::Active,
            None,
            None,
            None,
            "",
            SortOrder::Priority,
            today,
        );
        assert_eq!(by_prio.len(), 3);
        assert_eq!(by_prio[0].priority, Some('A'));
        assert_eq!(by_prio[1].priority, Some('C'));
        assert_eq!(by_prio[2].priority, None);

        let by_due = list.filtered_sorted(
            StatusFilter::DueSoon,
            None,
            None,
            None,
            "",
            SortOrder::DueDate,
            today,
        );
        assert_eq!(by_due.len(), 2);
        assert_eq!(by_due[0].due_date, Some(d(2026, 12, 24)));
        assert_eq!(by_due[1].due_date, Some(d(2026, 12, 25)));

        let by_project = list.filtered_sorted(
            StatusFilter::All,
            Some("app"),
            None,
            None,
            "",
            SortOrder::FileOrder,
            today,
        );
        assert_eq!(by_project.len(), 2);
        assert_eq!(by_project[0].priority, Some('A'));
        assert!(by_project[1].completed);
    }

    #[test]
    fn due_today_and_due_soon_filters_and_counts() {
        let today = d(2026, 12, 23);
        let content = "\
Overdue task due:2026-12-22
Due today task due:2026-12-23
Due tomorrow task due:2026-12-24
Due in 7 days task due:2026-12-30
Due in 8 days task due:2026-12-31
No due date task
x 2026-12-23 Completed overdue due:2026-12-22
x 2026-12-23 Completed today due:2026-12-23
x 2026-12-23 Completed soon due:2026-12-26
";
        let list = TodoList::parse(content);

        let counts = list.counts(today);
        assert_eq!(counts.total, 9);
        assert_eq!(counts.active, 6);
        assert_eq!(counts.completed, 3);
        assert_eq!(counts.due_today, 2);
        assert_eq!(counts.due_soon, 3);

        let due_today = list.filtered_sorted(
            StatusFilter::DueToday,
            None,
            None,
            None,
            "",
            SortOrder::FileOrder,
            today,
        );
        let due_today_descs: Vec<&str> = due_today.iter().map(|t| t.description.as_str()).collect();
        assert_eq!(
            due_today_descs,
            vec!["Overdue task due:2026-12-22", "Due today task due:2026-12-23"]
        );

        let due_soon = list.filtered_sorted(
            StatusFilter::DueSoon,
            None,
            None,
            None,
            "",
            SortOrder::FileOrder,
            today,
        );
        let due_soon_descs: Vec<&str> = due_soon.iter().map(|t| t.description.as_str()).collect();
        assert_eq!(
            due_soon_descs,
            vec![
                "Due today task due:2026-12-23",
                "Due tomorrow task due:2026-12-24",
                "Due in 7 days task due:2026-12-30",
            ]
        );
    }

    #[test]
    fn description_segments_split_tokens() {
        let item = TodoItem::parse(0, "Ship +todo-gui @mac due:2026-12-31 now");
        let segs = item.description_segments();
        assert_eq!(
            segs,
            vec![
                DescriptionSegment::Text("Ship ".into()),
                DescriptionSegment::Project("todo-gui".into()),
                DescriptionSegment::Text(" ".into()),
                DescriptionSegment::Context("mac".into()),
                DescriptionSegment::Text(" ".into()),
                DescriptionSegment::Tag("due".into(), "2026-12-31".into()),
                DescriptionSegment::Text(" now".into()),
            ]
        );
    }

    #[test]
    fn task_draft_round_trip_preserves_fields_urls_and_malformed_due() {
        let incomplete = TodoItem::parse(
            0,
            "(A) 2026-12-20 Review https://example.com/pr/1 + and @ +app @alice due:2026-12-31 rec:+1w",
        );
        let mut draft = TaskDraft::from_item(&incomplete);
        assert!(!draft.completed);
        assert_eq!(draft.priority, Some('A'));
        assert_eq!(draft.creation_date, Some(d(2026, 12, 20)));
        assert_eq!(draft.due_date, Some(d(2026, 12, 31)));
        assert_eq!(
            draft.description,
            "Review https://example.com/pr/1 + and @ +app @alice rec:+1w"
        );
        assert_eq!(
            draft.format_line(),
            "(A) 2026-12-20 Review https://example.com/pr/1 + and @ +app @alice rec:+1w due:2026-12-31"
        );

        // Changing due_date replaces any inline due:YYYY-MM-DD in description
        draft.description.push_str(" due:2026-12-28");
        draft.due_date = Some(d(2027, 1, 5));
        assert_eq!(
            draft.format_line(),
            "(A) 2026-12-20 Review https://example.com/pr/1 + and @ +app @alice rec:+1w due:2027-01-05"
        );

        let completed = TodoItem::parse(
            1,
            "x 2026-12-22 2026-12-20 Ship release +app @work due:soon pri:B",
        );
        let mut comp_draft = TaskDraft::from_item(&completed);
        assert!(comp_draft.completed);
        assert_eq!(comp_draft.priority, Some('B'));
        assert_eq!(comp_draft.completion_date, Some(d(2026, 12, 22)));
        assert_eq!(comp_draft.creation_date, Some(d(2026, 12, 20)));
        assert_eq!(comp_draft.due_date, None);
        assert_eq!(
            comp_draft.description,
            "Ship release +app @work due:soon"
        );
        assert_eq!(
            comp_draft.format_line(),
            "x 2026-12-22 2026-12-20 Ship release +app @work due:soon pri:B"
        );

        comp_draft.set_completed(false, d(2026, 12, 23));
        assert_eq!(
            comp_draft.format_line(),
            "(B) 2026-12-20 Ship release +app @work due:soon"
        );
    }

    #[test]
    fn task_draft_from_raw_input_and_autocomplete_catalog() {
        let empty = TaskDraft::from_raw_input("   ", Some('C'), d(2026, 12, 23));
        assert_eq!(empty.priority, Some('C'));
        assert_eq!(empty.creation_date, Some(d(2026, 12, 23)));
        assert!(!empty.is_valid());

        let mut draft =
            TaskDraft::from_raw_input("Call Alice @phone +personal rec:+1w", Some('B'), d(2026, 12, 23));
        assert_eq!(draft.priority, Some('B'));
        assert_eq!(draft.creation_date, Some(d(2026, 12, 23)));
        assert_eq!(draft.description, "Call Alice @phone +personal rec:+1w");

        let mut list = TodoList::default();
        let id = list.add_task_from_draft(&draft).unwrap();
        let _ = list
            .add_task("Deploy +infra @ops rec:+1m t:2026-12-24 due:2026-12-30", None, d(2026, 12, 23))
            .unwrap();

        let catalog = list.autocomplete_catalog();
        assert_eq!(catalog.projects, vec!["infra", "personal"]);
        assert_eq!(catalog.contexts, vec!["ops", "phone"]);
        assert_eq!(catalog.tag_keys, vec!["rec", "t"]);
        assert_eq!(
            catalog.tag_values.get("rec").unwrap(),
            &vec!["+1m".to_string(), "+1w".to_string()]
        );
        assert_eq!(
            catalog.tag_values.get("due").unwrap(),
            &vec!["2026-12-30".to_string()]
        );
        assert!(!catalog.tag_values.contains_key("pri"));

        draft.priority = Some('A');
        draft.description = "Call Alice @phone +work".into();
        assert!(list.update_task_from_draft(id, &draft));
        assert_eq!(list.task_by_id(id).unwrap().priority, Some('A'));
        assert_eq!(list.task_by_id(id).unwrap().projects, vec!["work"]);
    }

    #[test]
    fn date_parts_shows_due_only_on_incomplete_items() {
        let incomplete_both = TodoItem::parse(1, "2026-12-20 Buy milk due:2026-12-31");
        assert_eq!(
            incomplete_both.date_parts(),
            vec![
                DatePart::Due("Due: 2026-12-31".to_string(), d(2026, 12, 31)),
                DatePart::Created("Created: 2026-12-20".to_string()),
            ]
        );

        let incomplete_due_only = TodoItem::parse(2, "Buy milk due:2026-12-31");
        assert_eq!(
            incomplete_due_only.date_parts(),
            vec![DatePart::Due(
                "Due: 2026-12-31".to_string(),
                d(2026, 12, 31)
            )]
        );

        let incomplete_created_only = TodoItem::parse(3, "2026-12-20 Buy milk");
        assert_eq!(
            incomplete_created_only.date_parts(),
            vec![DatePart::Created("Created: 2026-12-20".to_string())]
        );

        let incomplete_none = TodoItem::parse(4, "Buy milk");
        assert!(incomplete_none.date_parts().is_empty());

        let completed_with_due =
            TodoItem::parse(5, "x 2026-12-23 2026-12-20 Buy milk due:2026-12-31");
        assert_eq!(
            completed_with_due.date_parts(),
            vec![
                DatePart::Created("Created: 2026-12-20".to_string()),
                DatePart::Completed("Completed: 2026-12-23".to_string()),
            ]
        );

        let completed_only = TodoItem::parse(6, "x 2026-12-23 Buy milk");
        assert_eq!(
            completed_only.date_parts(),
            vec![DatePart::Completed("Completed: 2026-12-23".to_string())]
        );

        let completed_none = TodoItem::parse(7, "x Buy milk");
        assert!(completed_none.date_parts().is_empty());
    }

    #[test]
    fn move_task_reorders_file_order_and_preserves_blank_lines() {
        let content = "First\n\nSecond\nThird\nFourth\n";
        let mut list = TodoList::parse(content);
        let ids: Vec<usize> = list.tasks().map(|t| t.id).collect();
        assert_eq!(ids.len(), 4);
        let (id0, id1, id2, id3) = (ids[0], ids[1], ids[2], ids[3]);

        // No-op cases (self, adjacent tasks with no blank line between them, nonexistent IDs)
        assert!(!list.move_task(id0, ReorderTarget::Before(id0)));
        assert!(!list.move_task(id1, ReorderTarget::Before(id2)));
        assert!(!list.move_task(id2, ReorderTarget::After(id1)));
        assert!(!list.move_task(999, ReorderTarget::Before(id0)));
        assert!(!list.move_task(id0, ReorderTarget::Before(999)));

        // Move Fourth to top (Before First)
        assert!(list.move_task(id3, ReorderTarget::Before(id0)));
        assert_eq!(
            list.to_file_string(),
            "Fourth\nFirst\n\nSecond\nThird\n"
        );

        // Move First to bottom (After Third)
        assert!(list.move_task(id0, ReorderTarget::After(id2)));
        assert_eq!(
            list.to_file_string(),
            "Fourth\n\nSecond\nThird\nFirst\n"
        );

        // Move Second after Third
        assert!(list.move_task(id1, ReorderTarget::After(id2)));
        assert_eq!(
            list.to_file_string(),
            "Fourth\n\nThird\nSecond\nFirst\n"
        );

        // Move First before Third
        assert!(list.move_task(id0, ReorderTarget::Before(id2)));
        assert_eq!(
            list.to_file_string(),
            "Fourth\n\nFirst\nThird\nSecond\n"
        );

        // FileOrder sorting reflects the updated line order, not original IDs
        let today = d(2026, 12, 23);
        let file_ordered: Vec<&str> = list
            .filtered_sorted(
                StatusFilter::All,
                None,
                None,
                None,
                "",
                SortOrder::FileOrder,
                today,
            )
            .into_iter()
            .map(|t| t.description.as_str())
            .collect();
        assert_eq!(file_ordered, vec!["Fourth", "First", "Third", "Second"]);

        // Priority sorting tie-breaker also follows the updated file order
        let prio_ordered: Vec<&str> = list
            .filtered_sorted(
                StatusFilter::All,
                None,
                None,
                None,
                "",
                SortOrder::Priority,
                today,
            )
            .into_iter()
            .map(|t| t.description.as_str())
            .collect();
        assert_eq!(prio_ordered, vec!["Fourth", "First", "Third", "Second"]);
    }

    #[test]
    fn move_task_while_filtered_reorders_without_disturbing_hidden_tasks() {
        let content = "\
Task A +app
Hidden 1 +other
Task B +app
Hidden 2 +other
Task C +app
";
        let mut list = TodoList::parse(content);
        let today = d(2026, 12, 23);
        let app_ids: Vec<usize> = list
            .filtered_sorted(
                StatusFilter::All,
                Some("app"),
                None,
                None,
                "",
                SortOrder::FileOrder,
                today,
            )
            .into_iter()
            .map(|t| t.id)
            .collect();
        assert_eq!(app_ids.len(), 3);

        // Move Task C before Task A
        assert!(list.move_task(app_ids[2], ReorderTarget::Before(app_ids[0])));
        assert_eq!(
            list.to_file_string(),
            "\
Task C +app
Task A +app
Hidden 1 +other
Task B +app
Hidden 2 +other
"
        );
    }

    #[test]
    fn parses_status_in_progress_and_preserves_unknown_status_values() {
        let in_prog = TodoItem::parse(0, "(A) Build feature +app status:in-progress");
        assert_eq!(in_prog.status, Some(TaskStatus::InProgress));
        assert!(in_prog.is_in_progress());
        assert_eq!(
            in_prog.tags,
            vec![("status".to_string(), "in-progress".to_string())]
        );

        let unknown = TodoItem::parse(1, "Wait for review status:waiting");
        assert_eq!(unknown.status, None);
        assert!(!unknown.is_in_progress());
        assert_eq!(
            unknown.tags,
            vec![("status".to_string(), "waiting".to_string())]
        );
        assert_eq!(unknown.raw_line, "Wait for review status:waiting");
    }

    #[test]
    fn toggle_complete_strips_status_in_progress_and_does_not_restore_it() {
        let mut list =
            TodoList::parse("(A) 2026-12-10 Ship feature status:in-progress +app\n");
        let id = list.tasks().next().unwrap().id;

        assert!(list.toggle_complete(id, d(2026, 12, 23)));
        let done = list.task_by_id(id).unwrap();
        assert!(done.completed);
        assert_eq!(done.status, None);
        assert!(!done.is_in_progress());
        assert_eq!(
            done.raw_line,
            "x 2026-12-23 2026-12-10 Ship feature +app pri:A"
        );

        // Unchecking restores priority but does not restore status:in-progress
        assert!(list.toggle_complete(id, d(2026, 12, 23)));
        let reopened = list.task_by_id(id).unwrap();
        assert!(!reopened.completed);
        assert_eq!(reopened.status, None);
        assert_eq!(reopened.raw_line, "(A) 2026-12-10 Ship feature +app");

        // Unknown status values are preserved when completing
        let mut unknown_list = TodoList::parse("Wait status:waiting\n");
        let uid = unknown_list.tasks().next().unwrap().id;
        assert!(unknown_list.toggle_complete(uid, d(2026, 12, 23)));
        assert_eq!(
            unknown_list.task_by_id(uid).unwrap().raw_line,
            "x 2026-12-23 Wait status:waiting"
        );
    }

    #[test]
    fn set_status_updates_clears_and_reopens_completed_tasks() {
        let mut list = TodoList::parse("(B) 2026-12-10 Write docs +docs\n");
        let id = list.tasks().next().unwrap().id;

        assert!(list.set_status(id, Some(TaskStatus::InProgress)));
        let in_prog = list.task_by_id(id).unwrap();
        assert!(in_prog.is_in_progress());
        assert_eq!(
            in_prog.raw_line,
            "(B) 2026-12-10 Write docs +docs status:in-progress"
        );

        // Setting the same status is a no-op
        assert!(!list.set_status(id, Some(TaskStatus::InProgress)));

        // Clearing status
        assert!(list.set_status(id, None));
        let cleared = list.task_by_id(id).unwrap();
        assert_eq!(cleared.status, None);
        assert_eq!(cleared.raw_line, "(B) 2026-12-10 Write docs +docs");
        assert!(!list.set_status(id, None));

        // Completing then setting in-progress reopens and restores priority
        assert!(list.toggle_complete(id, d(2026, 12, 23)));
        assert!(list.set_status(id, Some(TaskStatus::InProgress)));
        let reopened = list.task_by_id(id).unwrap();
        assert!(!reopened.completed);
        assert_eq!(reopened.priority, Some('B'));
        assert_eq!(reopened.completion_date, None);
        assert!(reopened.is_in_progress());
        assert_eq!(
            reopened.raw_line,
            "(B) 2026-12-10 Write docs +docs status:in-progress"
        );
    }

    #[test]
    fn task_draft_round_trip_and_catalog_handle_status() {
        let item = TodoItem::parse(
            0,
            "(A) 2026-12-20 Implement feature +app status:in-progress due:2026-12-31",
        );
        let mut draft = TaskDraft::from_item(&item);
        assert_eq!(draft.status, Some(TaskStatus::InProgress));
        assert_eq!(draft.description, "Implement feature +app");
        assert_eq!(
            draft.format_line(),
            "(A) 2026-12-20 Implement feature +app due:2026-12-31 status:in-progress"
        );

        // Completing a draft clears status
        draft.set_completed(true, d(2026, 12, 23));
        assert_eq!(draft.status, None);
        assert!(draft.completed);
        assert_eq!(
            draft.format_line(),
            "x 2026-12-23 2026-12-20 Implement feature +app due:2026-12-31 pri:A"
        );

        // Setting status on a completed draft reopens it
        draft.set_status(Some(TaskStatus::InProgress));
        assert!(!draft.completed);
        assert_eq!(draft.completion_date, None);
        assert_eq!(draft.status, Some(TaskStatus::InProgress));

        let mut list = TodoList::default();
        list.add_task_from_draft(&draft);
        let catalog = list.autocomplete_catalog();
        assert!(!catalog.tag_keys.contains(&"status".to_string()));
        assert_eq!(
            catalog.tag_values.get("status").unwrap(),
            &vec!["in-progress".to_string()]
        );
    }
}
