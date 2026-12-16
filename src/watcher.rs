//! Watches the open project so edits made outside the app (a coding agent
//! rewriting `.nexus/` JSON, a `git checkout` switching branches, a Markdown
//! doc saved in an editor) show up without a manual reload.
//!
//! Only `.nexus/` and the project's docs are watched, never the whole tree:
//! a recursive watch on a repo with `node_modules/` can exhaust inotify.

use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use notify::RecursiveMode;
use notify_debouncer_mini::{new_debouncer, DebounceEventResult, Debouncer};

/// Directory names that are never walked or reported.
pub const IGNORED_DIRS: &[&str] = &[
    "node_modules",
    ".git",
    "target",
    "dist",
    "build",
    ".next",
    ".turbo",
    ".venv",
    "venv",
    "__pycache__",
    "vendor",
    "coverage",
    ".cache",
];

/// Skips what a repository scan should never walk: [`IGNORED_DIRS`], hidden
/// folders, and anything the project's Git ignore rules exclude (`out/`,
/// generated code, ...). Without Git it falls back to the fixed list.
pub struct ScanFilter {
    root: PathBuf,
    repo: Option<git2::Repository>,
}

impl ScanFilter {
    pub fn new(project_root: &Path) -> Self {
        // Only a repository whose work tree *is* this folder: a project inside
        // a bigger repository still uses that repository's ignore rules.
        let repo = git2::Repository::discover(project_root).ok().filter(|r| r.workdir().is_some());
        ScanFilter { root: project_root.to_path_buf(), repo }
    }

    /// Whether a directory entry should be skipped. `path` is absolute.
    pub fn skip(&self, path: &Path, is_dir: bool) -> bool {
        let name = path.file_name().map(|n| n.to_string_lossy()).unwrap_or_default();
        if is_dir && (IGNORED_DIRS.contains(&name.as_ref()) || name.starts_with('.')) {
            return true;
        }
        let Some(repo) = &self.repo else { return false };
        let Some(workdir) = repo.workdir() else { return false };
        // libgit2 wants a path relative to the work tree, with a trailing
        // slash for directories so `out/` style rules match.
        let Ok(rel) = path.strip_prefix(workdir).or_else(|_| path.strip_prefix(&self.root)) else { return false };
        let mut rel = rel.to_string_lossy().replace('\\', "/");
        if rel.is_empty() {
            return false;
        }
        if is_dir {
            rel.push('/');
        }
        repo.is_path_ignored(&rel).unwrap_or(false)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChangeEvent {
    /// `.nexus/` content changed: reload tasks, features and roadmap.
    pub nexus: bool,
    /// A Markdown or other doc file changed: refresh the Docs view.
    pub docs: bool,
}

type SharedDebouncer = Arc<Mutex<Option<Debouncer<notify::RecommendedWatcher>>>>;

/// Keeps the watcher alive; dropping it stops watching.
pub struct ProjectWatcher {
    _debouncer: SharedDebouncer,
}

/// Docs folders watched recursively besides `.nexus/`.
const DOCS_DIRS: &[&str] = &["docs", "doc", "documentation"];

/// (Re)adds the recursive watches on `.nexus/` and the docs folders that exist
/// now. Watching a folder twice is harmless; a folder that was deleted and
/// recreated (a `git checkout` of a branch without it, then back) needs this,
/// because the old watch died with the old folder.
fn add_recursive_watches(watcher: &mut dyn notify::Watcher, root: &Path) -> Result<(), String> {
    let nexus_dir = root.join(".nexus");
    if nexus_dir.is_dir() && !crate::items::is_symlink(&nexus_dir) {
        watcher
            .watch(&nexus_dir, RecursiveMode::Recursive)
            .map_err(|e| format!("Failed to watch .nexus: {}", e))?;
    }
    for docs in DOCS_DIRS {
        let dir = root.join(docs);
        if dir.is_dir() {
            let _ = watcher.watch(&dir, RecursiveMode::Recursive);
        }
    }
    Ok(())
}

/// True for the folders whose (re)creation needs [`add_recursive_watches`].
fn is_watch_root(project_root: &Path, path: &Path) -> bool {
    path.parent() == Some(project_root)
        && path
            .file_name()
            .is_some_and(|n| n == ".nexus" || DOCS_DIRS.iter().any(|d| n == *d))
}

fn is_ignored(path: &Path) -> bool {
    path.components().any(|c| match c {
        Component::Normal(name) => {
            let name = name.to_string_lossy();
            IGNORED_DIRS.contains(&name.as_ref())
                // Atomic-write temp files and editor swap files.
                || (name.starts_with('.') && (name.ends_with(".tmp") || name.ends_with(".swp")))
                || name.ends_with('~')
        }
        _ => false,
    })
}

/// Classifies a changed path relative to the project root. `None` = ignore.
pub fn classify(project_root: &Path, path: &Path) -> Option<ChangeEvent> {
    let rel = path.strip_prefix(project_root).ok()?;
    // `.git` is ignored, but `.nexus.bak-*` backups must be too.
    let first = rel.components().next()?.as_os_str().to_string_lossy().to_string();
    if first.starts_with(".nexus.bak") {
        return None;
    }
    if is_ignored(rel) {
        return None;
    }
    if first == ".nexus" {
        return Some(ChangeEvent { nexus: true, docs: false });
    }
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    if ext.eq_ignore_ascii_case("md") || ext.eq_ignore_ascii_case("markdown") {
        return Some(ChangeEvent { nexus: false, docs: true });
    }
    None
}

/// Starts watching `.nexus/` and the project's docs. `on_change` runs on the
/// watcher thread after a short debounce; keep it cheap (e.g. send on a channel).
pub fn start(
    project_path: &str,
    on_change: impl Fn(ChangeEvent) + Send + 'static,
) -> Result<ProjectWatcher, String> {
    let root: PathBuf = Path::new(project_path)
        .canonicalize()
        .map_err(|e| format!("Invalid project path: {}", e))?;

    let shared: SharedDebouncer = Arc::new(Mutex::new(None));
    // Weak: the handler lives inside the debouncer, so a strong reference
    // would keep the watcher alive forever after the project is closed.
    let handle: Weak<Mutex<Option<Debouncer<notify::RecommendedWatcher>>>> = Arc::downgrade(&shared);
    let handler_root = root.clone();
    let mut debouncer = new_debouncer(
        Duration::from_millis(300),
        move |result: DebounceEventResult| {
            let events = match result {
                Ok(events) => events,
                // Events were lost (for example an inotify queue overflow during a
                // big checkout): we no longer know what changed, so reload everything.
                Err(_) => {
                    on_change(ChangeEvent { nexus: true, docs: true });
                    return;
                }
            };
            let mut combined = ChangeEvent { nexus: false, docs: false };
            let mut rewatch = false;
            for event in events {
                rewatch |= is_watch_root(&handler_root, &event.path);
                if let Some(c) = classify(&handler_root, &event.path) {
                    combined.nexus |= c.nexus;
                    combined.docs |= c.docs;
                }
            }
            if rewatch {
                combined = ChangeEvent { nexus: true, docs: true };
                if let Some(shared) = handle.upgrade() {
                    if let Ok(mut guard) = shared.lock() {
                        if let Some(d) = guard.as_mut() {
                            let _ = add_recursive_watches(d.watcher(), &handler_root);
                        }
                    }
                }
            }
            if combined.nexus || combined.docs {
                on_change(combined);
            }
        },
    )
    .map_err(|e| format!("Failed to start file watcher: {}", e))?;

    {
        let watcher = debouncer.watcher();
        // Markdown at the top level, and the creation of `.nexus/` or a docs folder.
        watcher
            .watch(&root, RecursiveMode::NonRecursive)
            .map_err(|e| format!("Failed to watch project folder: {}", e))?;
        add_recursive_watches(watcher, &root)?;
    }
    if let Ok(mut guard) = shared.lock() {
        *guard = Some(debouncer);
    }

    Ok(ProjectWatcher { _debouncer: shared })
}

/// Repo-relative Markdown files (forward slashes), sorted, skipping
/// dependency/build folders and `.nexus` internals other than `.nexus/docs`.
pub fn list_markdown_files(project_root: &Path, limit: usize) -> Vec<String> {
    let filter = ScanFilter::new(project_root);
    let mut out = Vec::new();
    let mut stack = vec![project_root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let entries = match std::fs::read_dir(&dir) {
            Ok(e) => e,
            Err(_) => continue,
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            let file_type = match entry.file_type() {
                Ok(t) => t,
                Err(_) => continue,
            };
            if file_type.is_dir() {
                if name == ".nexus" {
                    // Only user docs live here; the rest is machine state.
                    let docs = path.join("docs");
                    if docs.is_dir() {
                        stack.push(docs);
                    }
                    continue;
                }
                if filter.skip(&path, true) {
                    continue;
                }
                stack.push(path);
            } else if file_type.is_file() {
                let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
                if (ext.eq_ignore_ascii_case("md") || ext.eq_ignore_ascii_case("markdown")) && !filter.skip(&path, false) {
                    if let Ok(rel) = path.strip_prefix(project_root) {
                        out.push(rel.to_string_lossy().replace('\\', "/"));
                    }
                }
            }
            if out.len() >= limit {
                out.sort();
                return out;
            }
        }
    }
    out.sort();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_paths() {
        let root = Path::new("/p");
        assert_eq!(
            classify(root, Path::new("/p/.nexus/features/x.json")),
            Some(ChangeEvent { nexus: true, docs: false })
        );
        assert_eq!(
            classify(root, Path::new("/p/docs/a.md")),
            Some(ChangeEvent { nexus: false, docs: true })
        );
        assert_eq!(classify(root, Path::new("/p/.nexus/tasks/.x.json.1.tmp")), None);
        assert_eq!(classify(root, Path::new("/p/node_modules/x/README.md")), None);
        assert_eq!(classify(root, Path::new("/p/.git/HEAD")), None);
        assert_eq!(classify(root, Path::new("/p/.nexus.bak-v1/tasks/a.json")), None);
        assert_eq!(classify(root, Path::new("/p/src/main.ts")), None);
        assert_eq!(classify(root, Path::new("/elsewhere/a.md")), None);
    }

    #[test]
    fn lists_markdown_skipping_dependency_dirs() {
        let root = std::env::temp_dir().join(format!("nexus_md_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for dir in ["docs/sub", "node_modules/pkg", ".nexus/docs", ".nexus/tasks", ".cache/worktrees/x/docs"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        for file in [
            "README.md",
            "docs/a.md",
            "docs/sub/b.md",
            "node_modules/pkg/README.md",
            ".nexus/README.md",
            ".nexus/docs/guide.md",
            "docs/notes.txt",
            ".cache/worktrees/x/docs/copy.md",
        ] {
            std::fs::write(root.join(file), "x").unwrap();
        }
        let files = list_markdown_files(&root, 100);
        assert_eq!(
            files,
            vec![".nexus/docs/guide.md", "README.md", "docs/a.md", "docs/sub/b.md"]
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
