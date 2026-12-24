# todo-txt-rs

A fast, native desktop GUI for your [`todo.txt`](https://github.com/todotxt/todo.txt) file, written in Rust with `gpui-kit`.

## Why `todo-txt-rs`?

Your tasks stay in a single, human-readable plain-text file you own forever—no proprietary database, no account, and no lock-in. `todo-txt-rs` gives you a responsive desktop interface on top of that file without getting in the way of your existing editors, scripts, or sync tools:

- **Live file watching & atomic saves**: Edits in the app save immediately via temp-file-and-rename, while external changes to your `todo.txt` reload automatically.
- **Quick-add & structured editing**: Capture tasks inline or open the task modal for priority controls, in-progress status, and date pickers (creation, due, and completion dates).
- **Smart inline autocomplete**: Type `+` for projects, `@` for contexts/mentions, or `key:` for tags and tag values, populated from your existing tasks.
- **In-progress tracking**: Right-click any task (or use the modal / `status:in-progress` tag) to display a play-icon checkbox; left-click remains strictly check ↔ uncheck, and completing a task automatically clears `status:in-progress`.
- **Focused organization**: Filter by status (`All`, `Active`, `Completed`, `Due Today`, `Due Soon`), sort by priority, due date, creation date, or file order, drag-and-drop to reorder tasks in File Order, switch files from the **Open** recent-files menu, and toggle between light and dark themes.
- **Deterministic visual badges**: `+project` and `@context` tokens are rendered with consistent, color-coded badges alongside semantic priority indicators.

## How `todo.txt` Works Here

A `todo.txt` file is a plain-text list with one task per line. `todo-txt-rs` follows the standard `todo.txt` format while preserving any untouched or blank lines in your file on round-trip.

### Incomplete tasks

```text
(A) 2026-12-20 Write release notes +todo-txt-rs @work due:2026-12-24
```

- **`(A)`** *(optional)* — Priority (`A`–`Z`).
- **`2026-12-20`** *(optional)* — Creation date (`YYYY-MM-DD`).
- **`+project`** — Project tags, highlighted as badges and indexed for autocomplete.
- **`@context`** — Context or mention tags, highlighted as badges and indexed for autocomplete.
- **`key:value`** — Arbitrary metadata tags. Two tags have built-in handling (and are hidden from inline tag pills):
  - `due:YYYY-MM-DD` — Parsed as the task's due date and displayed on incomplete tasks.
  - `status:in-progress` — Renders a play icon inside the task checkbox, can be toggled via right-click or the task modal, and is removed automatically when the task is completed.

### Completed tasks

```text
x 2026-12-23 2026-12-20 Write release notes +todo-txt-rs @work due:2026-12-24 pri:A
```

- **`x`** — Marks the task complete.
- **`2026-12-23`** — Completion date (`YYYY-MM-DD`), placed before the creation date when both are present.
- **`pri:A`** — When completing a prioritized task, `todo-txt-rs` moves its `(A)` priority into a `pri:A` tag so the original priority is automatically restored if you uncheck the task later.

## Building & Contributing

### Prerequisites & Commands

`todo-txt-rs` uses Rust (`edition = "2024"`).

```sh
# Run the test suite
cargo test

# Build the binary
cargo build

# Launch the app (resolves path from 1st CLI arg, TODO_FILE env var, or ~/todo.txt)
cargo run
cargo run -- /path/to/todo.txt
```

User preferences (light/dark theme, sort order, and recent files) are stored in `todo-txt-rs/config.json` inside your OS config directory.

### Project Layout

- [`src/main.rs`](src/main.rs) — Entry point: resolves the target `todo.txt` path, loads `AppConfig`, and opens the `gpui-kit` window.
- [`src/app.rs`](src/app.rs) — `TodoApp` root view: task list, 3-state checkbox, right-click context menu, drag-and-drop reordering, quick-add input, filters, sorting, **Open** recent-files menu, theme switching, and live reload wiring.
- [`src/todo.rs`](src/todo.rs) — Pure `todo.txt` parser, serializer, `TaskDraft`, `TaskStatus`, filtering/sorting, and `AutocompleteCatalog`.
- [`src/store.rs`](src/store.rs) — `TodoStore` and `FileWatcher`: atomic writes, self-write echo suppression, and parent-directory `notify` watching.
- [`src/config.rs`](src/config.rs) — `AppConfig` JSON persistence in the OS config directory.
- [`src/modal.rs`](src/modal.rs) — `TaskModal` for creating and editing tasks with status controls, date pickers, and inline autocomplete.
- [`src/autocomplete.rs`](src/autocomplete.rs) — Inline token completion for `+project`, `@context`, `key:`, and `key:value`.
- [`src/colors.rs`](src/colors.rs) — Deterministic FNV-1a badge colors and semantic priority colors.
- [`src/branding.rs`](src/branding.rs) — Embedded app icon assets and platform window/dock icon setup.

### Conventions

- Keep pure domain, parsing, persistence, and color logic decoupled from `gpui-kit` views so it remains unit-testable with `cargo test`.
- Use [Conventional Commits](https://www.conventionalcommits.org/) for commit messages (for example, `feat: ...`, `fix: ...`, `docs: ...`).
