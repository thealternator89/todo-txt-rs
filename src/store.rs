use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};

use crate::todo::TodoList;

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Resolves the initial `todo.txt` path from:
/// 1. First CLI argument
/// 2. `TODO_FILE` environment variable (if non-empty)
/// 3. `~/todo.txt` (`%USERPROFILE%\todo.txt` on Windows), falling back to
///    `./todo.txt` in the current working directory if the home directory is unavailable.
pub fn resolve_initial_path() -> PathBuf {
    let explicit = first_cli_path_arg(std::env::args_os(), cfg!(target_os = "macos"))
        .or_else(|| std::env::var_os("TODO_FILE").filter(|v| !v.is_empty()))
        .map(PathBuf::from);

    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    resolve_path(explicit, std::env::home_dir(), cwd)
}

fn first_cli_path_arg<I>(args: I, ignore_macos_psn: bool) -> Option<OsString>
where
    I: IntoIterator<Item = OsString>,
{
    args.into_iter().skip(1).find(|arg| {
        if arg.is_empty() {
            return false;
        }
        if ignore_macos_psn && arg.to_string_lossy().starts_with("-psn_") {
            return false;
        }
        true
    })
}

fn resolve_path(explicit: Option<PathBuf>, home: Option<PathBuf>, cwd: PathBuf) -> PathBuf {
    match explicit {
        Some(path) if path.is_absolute() => path,
        Some(path) => cwd.join(path),
        None => home.unwrap_or(cwd).join("todo.txt"),
    }
}

/// Returns the default starting directory for a "New" file picker:
/// `current_file`'s parent directory if it exists, else the user's home directory
/// if it exists, else the current working directory.
pub fn default_new_file_dir(current_file: &Path) -> PathBuf {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    default_new_file_dir_from(current_file, std::env::home_dir(), cwd)
}

fn default_new_file_dir_from(
    current_file: &Path,
    home: Option<PathBuf>,
    cwd: PathBuf,
) -> PathBuf {
    if let Some(parent) = current_file.parent()
        && !parent.as_os_str().is_empty()
        && parent.is_dir()
    {
        return parent.to_path_buf();
    }
    if let Some(home) = home
        && home.is_dir()
    {
        return home;
    }
    cwd
}

pub struct TodoStore {
    path: PathBuf,
    last_synced_content: String,
}

impl TodoStore {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            last_synced_content: String::new(),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Loads `todo.txt` from disk. A missing file is treated as an empty list.
    pub fn load(&mut self) -> io::Result<TodoList> {
        let content = match fs::read_to_string(&self.path) {
            Ok(text) => text,
            Err(err) if err.kind() == io::ErrorKind::NotFound => String::new(),
            Err(err) => return Err(err),
        };
        self.last_synced_content = content;
        Ok(TodoList::parse(&self.last_synced_content))
    }

    /// Atomically writes the current `TodoList` to disk and updates `last_synced_content`.
    pub fn save(&mut self, list: &TodoList) -> io::Result<()> {
        let content = list.to_file_string();
        if let Some(parent) = self.path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }

        let parent = self
            .path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp_path = parent.join(format!(".todo-txt-rs.{}.{}.tmp", std::process::id(), seq));

        let write_result = (|| -> io::Result<()> {
            let mut file = File::create(&tmp_path)?;
            file.write_all(content.as_bytes())?;
            let _ = file.sync_all();
            Ok(())
        })();

        if let Err(err) = write_result {
            let _ = fs::remove_file(&tmp_path);
            return Err(err);
        }

        if let Err(_rename_err) = fs::rename(&tmp_path, &self.path) {
            let _ = fs::remove_file(&tmp_path);
            fs::write(&self.path, content.as_bytes())?;
        }

        self.last_synced_content = content;
        Ok(())
    }

    /// Re-reads the file and returns `Some(TodoList)` only when on-disk content
    /// differs from `last_synced_content`, preventing self-write reload echoes.
    pub fn reload_if_changed(&mut self) -> io::Result<Option<TodoList>> {
        let disk_content = match fs::read_to_string(&self.path) {
            Ok(text) => text,
            Err(err) if err.kind() == io::ErrorKind::NotFound => String::new(),
            Err(err) => return Err(err),
        };

        if disk_content == self.last_synced_content {
            return Ok(None);
        }

        self.last_synced_content = disk_content;
        Ok(Some(TodoList::parse(&self.last_synced_content)))
    }
}

pub struct FileWatcher {
    _watcher: RecommendedWatcher,
}

impl FileWatcher {
    /// Watches the parent directory of `path` (non-recursive) so both in-place
    /// edits and atomic temp-file-rename saves are detected.
    pub fn start(path: &Path) -> notify::Result<(Self, async_channel::Receiver<()>)> {
        let (tx, rx) = async_channel::bounded::<()>(16);
        let target_name: Option<OsString> = path.file_name().map(|n| n.to_os_string());
        let watch_dir = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf();

        let mut watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
            let Ok(event) = res else {
                return;
            };
            if matches!(event.kind, EventKind::Access(_)) {
                return;
            }
            let matches_target = event.need_rescan()
                || event.paths.is_empty()
                || target_name.as_deref().is_some_and(|target| {
                    event
                        .paths
                        .iter()
                        .any(|p| p.file_name() == Some(target))
                });
            if matches_target {
                let _ = tx.try_send(());
            }
        })?;

        watcher.watch(&watch_dir, RecursiveMode::NonRecursive)?;
        Ok((Self { _watcher: watcher }, rx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::todo::ReorderTarget;
    use chrono::NaiveDate;
    use std::time::Duration;
    use tempfile::TempDir;

    fn today() -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 12, 23).unwrap()
    }

    #[test]
    fn missing_file_loads_empty_and_save_suppresses_echo() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("todo.txt");
        let mut store = TodoStore::new(path.clone());

        let mut list = store.load().unwrap();
        assert!(list.lines.is_empty());

        list.add_task("First task +test", Some('A'), today());
        store.save(&list).unwrap();
        assert!(path.exists());

        // Immediately after save, reload_if_changed must return None (no echo).
        assert_eq!(store.reload_if_changed().unwrap(), None);
    }

    #[test]
    fn watcher_detects_in_place_and_atomic_external_writes() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("todo.txt");
        fs::write(&path, "Initial task\n").unwrap();

        let mut store = TodoStore::new(path.clone());
        let initial = store.load().unwrap();
        assert_eq!(initial.tasks().count(), 1);

        let (_watcher, rx) = FileWatcher::start(&path).unwrap();

        // 1. In-place external write
        fs::write(&path, "Initial task\nSecond task\n").unwrap();
        let got_in_place = rx.recv_blocking_timeout(Duration::from_secs(3));
        assert!(got_in_place.is_ok(), "expected watcher event on in-place write");
        while rx.try_recv().is_ok() {}

        let reloaded = store.reload_if_changed().unwrap().expect("expected reload");
        assert_eq!(reloaded.tasks().count(), 2);

        // 2. Atomic temp-file + rename replacement (how editors like vim/VS Code save)
        let tmp = dir.path().join(".todo.txt.swp");
        fs::write(&tmp, "(A) Replaced atomically\n").unwrap();
        fs::rename(&tmp, &path).unwrap();

        let got_atomic = rx.recv_blocking_timeout(Duration::from_secs(3));
        assert!(got_atomic.is_ok(), "expected watcher event on atomic rename");
        while rx.try_recv().is_ok() {}

        let reloaded2 = store.reload_if_changed().unwrap().expect("expected reload");
        let tasks: Vec<_> = reloaded2.tasks().collect();
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].priority, Some('A'));
        assert_eq!(tasks[0].description, "Replaced atomically");
    }

    #[test]
    fn resolve_path_defaults_to_home_and_respects_overrides() {
        #[cfg(windows)]
        let (home, cwd, abs_override) = (
            PathBuf::from(r"C:\Users\alice"),
            PathBuf::from(r"C:\temp\work"),
            PathBuf::from(r"C:\opt\todos\work.txt"),
        );
        #[cfg(not(windows))]
        let (home, cwd, abs_override) = (
            PathBuf::from("/Users/alice"),
            PathBuf::from("/tmp/work"),
            PathBuf::from("/opt/todos/work.txt"),
        );

        // Default uses home directory
        assert_eq!(
            resolve_path(None, Some(home.clone()), cwd.clone()),
            home.join("todo.txt")
        );

        // Falls back to cwd if home directory is unavailable
        assert_eq!(
            resolve_path(None, None, cwd.clone()),
            cwd.join("todo.txt")
        );

        // Relative explicit override resolves against cwd
        assert_eq!(
            resolve_path(Some(PathBuf::from("notes/my.txt")), Some(home.clone()), cwd.clone()),
            cwd.join("notes/my.txt")
        );

        // Absolute explicit override is preserved as-is
        assert_eq!(
            resolve_path(Some(abs_override.clone()), Some(home), cwd),
            abs_override
        );
    }

    #[test]
    fn first_cli_path_arg_skips_macos_launchservices_psn() {
        let args = vec![
            OsString::from("todo-txt-rs"),
            OsString::from("-psn_0_123456"),
        ];
        assert_eq!(first_cli_path_arg(args.clone(), true), None);
        assert_eq!(
            first_cli_path_arg(args, false),
            Some(OsString::from("-psn_0_123456"))
        );

        let args_with_file = vec![
            OsString::from("todo-txt-rs"),
            OsString::from("-psn_0_123456"),
            OsString::from("/tmp/work.txt"),
        ];
        assert_eq!(
            first_cli_path_arg(args_with_file, true),
            Some(OsString::from("/tmp/work.txt"))
        );
    }

    #[test]
    fn default_new_file_dir_prefers_existing_parent_then_home_then_cwd() {
        let dir = TempDir::new().unwrap();
        let parent = dir.path().join("lists");
        let home = dir.path().join("home");
        let cwd = dir.path().join("cwd");
        fs::create_dir_all(&parent).unwrap();
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&cwd).unwrap();

        let current = parent.join("todo.txt");
        assert_eq!(
            default_new_file_dir_from(&current, Some(home.clone()), cwd.clone()),
            parent
        );

        let missing_parent = dir.path().join("missing").join("todo.txt");
        assert_eq!(
            default_new_file_dir_from(&missing_parent, Some(home), cwd.clone()),
            dir.path().join("home")
        );

        let missing_home = dir.path().join("missing_home");
        assert_eq!(
            default_new_file_dir_from(&missing_parent, Some(missing_home), cwd.clone()),
            cwd
        );
    }

    #[test]
    fn move_task_persists_to_disk_and_reloads_in_new_order() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("todo.txt");
        fs::write(&path, "Alpha\n\nBeta\nGamma\n").unwrap();

        let mut store = TodoStore::new(path.clone());
        let mut list = store.load().unwrap();
        let ids: Vec<usize> = list.tasks().map(|t| t.id).collect();
        assert_eq!(ids.len(), 3);

        assert!(list.move_task(ids[2], ReorderTarget::Before(ids[0])));
        store.save(&list).unwrap();

        // Self-write echo must be suppressed
        assert_eq!(store.reload_if_changed().unwrap(), None);

        // Fresh store loads the reordered file
        let mut fresh = TodoStore::new(path);
        let reloaded = fresh.load().unwrap();
        let descs: Vec<&str> = reloaded.tasks().map(|t| t.description.as_str()).collect();
        assert_eq!(descs, vec!["Gamma", "Alpha", "Beta"]);
        assert_eq!(reloaded.to_file_string(), "Gamma\nAlpha\n\nBeta\n");
    }

    trait RecvTimeoutExt<T> {
        fn recv_blocking_timeout(&self, timeout: Duration) -> Result<T, ()>;
    }

    impl<T> RecvTimeoutExt<T> for async_channel::Receiver<T> {
        fn recv_blocking_timeout(&self, timeout: Duration) -> Result<T, ()> {
            let start = std::time::Instant::now();
            loop {
                if let Ok(v) = self.try_recv() {
                    return Ok(v);
                }
                if start.elapsed() >= timeout {
                    return Err(());
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }
}
