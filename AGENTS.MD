# AGENTS.MD

Guidance for AI coding agents working in `todo-txt-rs`.

## Project Overview

`todo-txt-rs` is a desktop `todo.txt` GUI application written in Rust (`edition = "2024"`) using `gpui-kit`, with live file watching and immediate atomic saves.

## Build, Run, and Test

```sh
# Run unit tests
cargo test

# Build
cargo build

# Run the GUI (resolves path from 1st CLI arg, TODO_FILE env var, or ~/todo.txt)
cargo run
cargo run -- /path/to/todo.txt
```

## Architecture & Module Map

- `src/main.rs` — Application entry point: resolves the initial `todo.txt` path, loads `AppConfig`, initializes `gpui-kit` and `Theme`, and opens the main window with `TodoApp`.
- `src/app.rs` — `TodoApp` root view: task list rendering, quick-add input, status filtering, sorting, theme toggling, modal lifecycle, immediate saves, and live reload handling.
- `src/todo.rs` — Core `todo.txt` domain model and parser (`TodoList`, `TodoItem`, `TodoLine`, `TaskDraft`, `AutocompleteCatalog`, `StatusFilter`, `SortOrder`, `DescriptionSegment`): parses and serializes `todo.txt`, preserves untouched and blank lines on round-trip, extracts `+project` / `@context` / `key:value` / `due:` metadata, and handles filtering/sorting.
- `src/store.rs` — `TodoStore`, `FileWatcher`, and `resolve_initial_path()`: atomic temp-file-and-rename writes, `last_synced_content` tracking to suppress self-write reload echoes, and non-recursive parent-directory `notify` watching.
- `src/config.rs` — `AppConfig`, `ColorScheme`, and `config_path()`: reads/writes `config.json` in the OS config directory (`todo-txt-rs/config.json`) atomically, falling back to `Default` on missing or invalid JSON.
- `src/modal.rs` — `TaskModal`, `TaskModalMode`, `TaskModalSubmit`: task creation/editing modal with description input, inline autocomplete, priority controls, and date pickers.
- `src/autocomplete.rs` — `InlineAutocomplete`, `compute_completion()`: inline completion for `+project`, `@context`, `key:`, and `key:value` tokens.
- `src/colors.rs` — `project_color()`, `context_color()`, `priority_color()`: deterministic case-insensitive FNV-1a badge colors for projects/contexts and semantic priority colors.

## Coding & Testing Guidelines

- **Separation of concerns**: Keep pure domain logic, parsing, persistence, and color mapping in `todo.rs`, `store.rs`, `config.rs`, and `colors.rs` so they remain unit-testable without a GUI window.
- **File safety**: Preserve untouched and blank lines when round-tripping `TodoList`. Perform writes to `todo.txt` and `config.json` atomically via a temporary file + rename.
- **Tests**: Add unit tests in `#[cfg(test)] mod tests` within the relevant module (using `tempfile::TempDir` for filesystem/watcher/config tests). Run `cargo test` after changes and verify all tests pass.

## Git & Commit Conventions

- **Conventional Commits** is the expected commit message format for this repository:
  - `<type>: <short imperative summary>` (or `<type>(<scope>): <summary>` when a scope is helpful)
  - Common types: `feat`, `fix`, `docs`, `refactor`, `test`, `chore`, `style`, `perf`, `build`, `ci`
  - Example: `feat: display due date beside creation date on incomplete tasks`
