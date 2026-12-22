//! Project-level operations used by the GUI: create/open/clone projects, project-boundary
//! checked file access, anchor resolution and anchored-task creation.

use std::fs;

use crate::{items, nexus_folder, plan, store, task, tree_sitter};

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct ProjectInfo {
    pub path: String,
    pub name: String,
    pub initialized: bool,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct GitProjectInfo {
    pub project: ProjectInfo,
    pub branch: Option<String>,
    pub remote_url: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct DirEntry {
    pub name: String,
    pub is_dir: bool,
}

/// Resolve a possibly-relative path against a project root.
/// If `path` is already absolute it is returned as-is.
pub fn resolve_project_path(project_root: &std::path::Path, path: &str) -> std::path::PathBuf {
    let p = std::path::Path::new(path);
    if p.is_relative() {
        project_root.join(p)
    } else {
        p.to_path_buf()
    }
}

pub fn project_file_path(project_path: &str, path: &str) -> Result<std::path::PathBuf, String> {
    let project_canonical = std::path::Path::new(project_path)
        .canonicalize()
        .map_err(|e| format!("Invalid project path: {}", e))?;
    let full_path = resolve_project_path(&project_canonical, path);
    let file_canonical = full_path
        .canonicalize()
        .map_err(|e| format!("Invalid file path: {}", e))?;

    if !file_canonical.starts_with(&project_canonical) {
        return Err("Access denied: file is outside project directory".to_string());
    }
    if !file_canonical.is_file() {
        return Err("Path is not a file".to_string());
    }

    Ok(file_canonical)
}

/// Files larger than this are not opened in the app (the viewer would freeze).
pub const MAX_VIEW_BYTES: u64 = 10 * 1024 * 1024;

/// Reads a text file inside the project (boundary-checked). Refuses very large
/// and non-UTF-8 (binary) files with a message meant for the user.
pub fn read_file_at(project_path: &str, path: &str) -> Result<String, String> {
    let file_path = project_file_path(project_path, path)?;
    let size = fs::metadata(&file_path).map(|m| m.len()).unwrap_or(0);
    if size > MAX_VIEW_BYTES {
        return Err(format!(
            "{} is too large to open in Nexus ({:.1} MB; the limit is {} MB).",
            path,
            size as f64 / 1_048_576.0,
            MAX_VIEW_BYTES / 1_048_576
        ));
    }
    let bytes = fs::read(&file_path).map_err(|e| format!("Failed to read {}: {}", path, e))?;
    String::from_utf8(bytes).map_err(|_| format!("{} is not a text file (it is not valid UTF-8).", path))
}

pub fn find_project_root(path_str: &str) -> String {
    let path = std::path::Path::new(path_str);
    if has_nexus_folder(path) {
        return path_str.to_string();
    }
    let mut ancestor = path.parent();
    while let Some(dir) = ancestor {
        if has_nexus_folder(dir) {
            return dir.to_string_lossy().to_string();
        }
        ancestor = dir.parent();
    }
    path_str.to_string()
}

/// The project folder `path` belongs to: itself when it has a `.nexus/`, else
/// the nearest parent folder with one inside the same Git work tree. Keeps
/// `nexus src/` from offering to set up a second project in a subfolder, while
/// a `.nexus/` outside the repository (in $HOME, say) is never picked up.
pub fn enclosing_project(path: &std::path::Path) -> std::path::PathBuf {
    let Ok(start) = path.canonicalize() else { return path.to_path_buf() };
    for dir in start.ancestors() {
        if dir.join(nexus_folder::NEXUS_DIR_NAME).is_dir() {
            return dir.to_path_buf();
        }
        if dir.join(".git").exists() {
            break;
        }
    }
    start
}

/// Whether the folder can be opened without a schema upgrade.
pub fn is_initialized_project(path: &std::path::Path) -> bool {
    matches!(nexus_folder::open(path), Ok(nexus_folder::NexusFolder::Valid { .. }))
}

/// A `.nexus/` folder with a readable manifest, current or older.
fn has_nexus_folder(path: &std::path::Path) -> bool {
    matches!(
        nexus_folder::open(path),
        Ok(nexus_folder::NexusFolder::Valid { .. }) | Ok(nexus_folder::NexusFolder::NeedsMigration { .. })
    )
}

/// The schema version of a `.nexus/` folder that needs upgrading, if any.
pub fn upgrade_from_version(path: &std::path::Path) -> Option<u32> {
    match nexus_folder::open(path) {
        Ok(nexus_folder::NexusFolder::NeedsMigration { from_version, .. }) => Some(from_version),
        _ => None,
    }
}

pub fn repair_legacy_nexus_folder(project_path: &std::path::Path) -> Result<(), String> {
    let nexus_path = project_path.join(nexus_folder::NEXUS_DIR_NAME);
    if !nexus_path.exists() {
        return Err(".nexus folder does not exist".to_string());
    }
    nexus_folder::ensure_no_symlinks(&nexus_path)?;
    if nexus_path.join("manifest.yaml").exists() {
        return Err("manifest.yaml is invalid".to_string());
    }

    for dir in ["tasks", "features", "roadmap", "schema", "anchors", "docs", "planning"] {
        fs::create_dir_all(nexus_path.join(dir))
            .map_err(|e| format!("Failed to create .nexus/{}: {}", dir, e))?;
    }
    items::write_schemas(&nexus_path)?;

    for (rel_path, content) in [
        ("anchors/index.yaml", "{}\n"),
        ("planning/milestones.yaml", "{}\n"),
        ("planning/dependencies.yaml", "{}\n"),
        ("categories.yaml", "{}\n"),
    ] {
        let path = nexus_path.join(rel_path);
        // `symlink_metadata`: a dangling link is "there" too and must not be written through.
        if fs::symlink_metadata(&path).is_err() {
            items::write_atomic(&path, content)
                .map_err(|e| format!("Failed to write .nexus/{}: {}", rel_path, e))?;
        }
    }

    let now = chrono::Utc::now().to_rfc3339();
    let manifest = nexus_folder::Manifest {
        schema_version: nexus_folder::CURRENT_SCHEMA_VERSION,
        generator: nexus_folder::GeneratorInfo {
            name: "Nexus".to_string(),
            version: env!("CARGO_PKG_VERSION").to_string(),
        },
        created_at: now.clone(),
        last_written_at: now,
        folder_name_locked: true,
    };
    nexus_folder::write_manifest(&nexus_path, &manifest)?;

    let readme = nexus_folder::generate_readme(nexus_folder::CURRENT_SCHEMA_VERSION);
    items::write_atomic(&nexus_path.join("README.md"), &readme)
        .map_err(|e| format!("Failed to write README.md: {}", e))?;

    Ok(())
}

pub fn path_to_project_info(path_str: &str) -> Option<ProjectInfo> {
    let path = std::path::Path::new(path_str);
    if !path.exists() {
        return None;
    }
    let name = path.file_name()?.to_string_lossy().to_string();
    let initialized = is_initialized_project(path);
    Some(ProjectInfo {
        path: path_str.to_string(),
        name,
        initialized,
    })
}

pub fn project_info(path: &std::path::Path) -> Result<ProjectInfo, String> {
    let canonical = path.canonicalize().map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => format!("{} does not exist. It may have been moved, renamed or deleted.", path.display()),
        _ => format!("Could not open {}: {e}", path.display()),
    })?;
    if !canonical.is_dir() {
        return Err(format!("{} is a file. Open the project folder it is in.", path.display()));
    }
    let name = canonical
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "Unnamed Project".to_string());
    Ok(ProjectInfo {
        path: canonical.to_string_lossy().to_string(),
        name,
        initialized: is_initialized_project(&canonical),
    })
}

pub fn validate_new_folder_name(name: &str) -> Result<&str, String> {
    let name = name.trim();
    if name.is_empty() || name == "." || name == ".." {
        return Err("Enter a project folder name".to_string());
    }
    if name.contains('/') || name.contains('\\') || name.contains('\0') {
        return Err("Project folder name cannot contain path separators".to_string());
    }
    Ok(name)
}

pub fn initialize_project_path(project_path: &std::path::Path) -> Result<ProjectInfo, String> {
    if !project_path.exists() {
        return Err("Path does not exist".to_string());
    }
    if !project_path.is_dir() {
        return Err("Path is not a directory".to_string());
    }

    match nexus_folder::open(project_path) {
        Ok(nexus_folder::NexusFolder::Valid { .. }) => {}
        Ok(nexus_folder::NexusFolder::NeedsMigration { manifest, .. }) => {
            nexus_folder::migrations::run_migrations(project_path, &manifest)
                .map_err(|e| format!("Failed to migrate .nexus folder: {}", e))?;
        }
        Ok(nexus_folder::NexusFolder::FutureVersion {
            manifest_version,
            current_version,
            ..
        }) => {
            return Err(format!(
                ".nexus schema version {} is newer than this app supports ({})",
                manifest_version, current_version
            ));
        }
        Err(nexus_folder::OpenError::NotFound) => {
            nexus_folder::create(project_path).map_err(|e| match e {
                nexus_folder::CreateError::AlreadyExists => {
                    ".nexus already exists but could not be opened".to_string()
                }
                nexus_folder::CreateError::IoError(err) => err,
            })?;
        }
        Err(nexus_folder::OpenError::InvalidManifest(err)) => {
            if err == "manifest.yaml not found" {
                repair_legacy_nexus_folder(project_path)
                    .map_err(|e| format!("Failed to repair legacy .nexus folder: {}", e))?;
            } else {
                return Err(format!("Invalid .nexus folder: {}", err));
            }
        }
        Err(nexus_folder::OpenError::IoError(err)) => {
            return Err(format!("Failed to open .nexus folder: {}", err));
        }
        Err(nexus_folder::OpenError::FutureVersion {
            manifest_version,
            current_version,
        }) => {
            return Err(format!(
                ".nexus schema version {} is newer than this app supports ({})",
                manifest_version, current_version
            ));
        }
    }

    let mut info = project_info(project_path)?;
    info.initialized = true;
    Ok(info)
}

pub fn initialize_project_folder(path: &str) -> Result<ProjectInfo, String> {
    initialize_project_path(std::path::Path::new(path))
}

pub fn create_project_folder(parent_path: &str, name: &str) -> Result<ProjectInfo, String> {
    let parent = std::path::Path::new(parent_path)
        .canonicalize()
        .map_err(|e| format!("Invalid project location: {}", e))?;
    if !parent.is_dir() {
        return Err("Project location is not a directory".to_string());
    }
    let project_path = parent.join(validate_new_folder_name(name)?);
    if project_path.exists() {
        return Err("A folder with that project name already exists".to_string());
    }
    fs::create_dir(&project_path).map_err(|e| format!("Failed to create project folder: {}", e))?;
    initialize_project_path(&project_path)
}

pub fn git_project_info(repo: &git2::Repository) -> Result<GitProjectInfo, String> {
    let workdir = repo
        .workdir()
        .ok_or_else(|| "Bare repositories cannot be connected as local projects".to_string())?;
    let branch = repo
        .head()
        .ok()
        .and_then(|head| head.shorthand().map(String::from));
    let remote_url = repo
        .find_remote("origin")
        .ok()
        .and_then(|remote| remote.url().map(String::from));
    Ok(GitProjectInfo {
        project: project_info(workdir)?,
        branch,
        remote_url,
    })
}

pub fn connect_existing_git_repository(path: &str) -> Result<GitProjectInfo, String> {
    let repo = git2::Repository::discover(path)
        .map_err(|_| "No Git repository was found in that folder".to_string())?;
    let workdir = repo
        .workdir()
        .ok_or_else(|| "Bare repositories cannot be connected as local projects".to_string())?
        .to_path_buf();
    // `discover` walks up to parent folders. Never add `.nexus/` to a folder
    // the user did not pick (for example a dotfiles repository in $HOME).
    let picked = std::path::Path::new(path).canonicalize().map_err(|e| e.to_string())?;
    let workdir_canonical = workdir.canonicalize().map_err(|e| e.to_string())?;
    if picked != workdir_canonical {
        return Err(format!(
            "That folder is inside the Git repository at {}. Pick the repository's top folder instead.",
            workdir_canonical.display()
        ));
    }
    initialize_project_path(&workdir)?;
    git_project_info(&repo)
}

pub fn clone_git_repository(
    remote_url: &str,
    parent_path: &str,
    folder_name: &str,
) -> Result<GitProjectInfo, String> {
    if remote_url.trim().is_empty() {
        return Err("Enter a Git repository URL".to_string());
    }
    let parent = std::path::Path::new(parent_path)
        .canonicalize()
        .map_err(|e| format!("Invalid clone location: {}", e))?;
    if !parent.is_dir() {
        return Err("Clone location is not a directory".to_string());
    }
    let destination = parent.join(validate_new_folder_name(folder_name)?);
    if destination.exists() {
        return Err("A folder with that name already exists".to_string());
    }

    let mut fetch_options = git2::FetchOptions::new();
    fetch_options.remote_callbacks({
        let mut callbacks = git2::RemoteCallbacks::new();
        // libgit2 calls this again every time the server rejects the returned
        // credentials. Answering with the same SSH-agent key forever would
        // hang the clone, so the agent is tried exactly once.
        let mut tried_agent = false;
        callbacks.credentials(move |_url, username_from_url, allowed| {
            let username = username_from_url.unwrap_or("git");
            // For `ssh://host/repo` (no user in the URL) libgit2 first asks only
            // for a user name; the key is requested in a second call.
            if allowed.contains(git2::CredentialType::USERNAME) {
                return git2::Cred::username(username);
            }
            if tried_agent || !allowed.contains(git2::CredentialType::SSH_KEY) {
                return Err(git2::Error::from_str(
                    "authentication failed (Nexus uses your SSH agent; HTTPS repositories that need a password are not supported)",
                ));
            }
            tried_agent = true;
            git2::Cred::ssh_key_from_agent(username)
        });
        callbacks
    });
    let mut builder = git2::build::RepoBuilder::new();
    builder.fetch_options(fetch_options);
    let repo = match builder.clone(remote_url.trim(), &destination) {
        Ok(repo) => repo,
        Err(e) => {
            // The folder did not exist before (checked above): remove any partial clone.
            let _ = fs::remove_dir_all(&destination);
            return Err(format!("Could not clone repository: {}", e.message()));
        }
    };
    initialize_project_path(&destination)?;
    git_project_info(&repo)
}

pub fn get_directory_listing(project_path: &str, path: &str) -> Result<Vec<DirEntry>, String> {
    let project_canonical = std::path::Path::new(project_path)
        .canonicalize()
        .map_err(|e| format!("Invalid project path: {}", e))?;
    // Relative paths are relative to the project root (not the process's
    // working directory); the result must still stay inside the project.
    let dir_canonical = resolve_project_path(&project_canonical, path)
        .canonicalize()
        .map_err(|e| format!("Invalid directory path: {}", e))?;

    if !dir_canonical.starts_with(&project_canonical) {
        return Err("Access denied: path is outside project directory".to_string());
    }

    let mut entries = Vec::new();
    let read_dir = fs::read_dir(&dir_canonical).map_err(|e| e.to_string())?;
    for entry in read_dir {
        let entry = entry.map_err(|e| e.to_string())?;
        let file_name = entry.file_name().to_string_lossy().to_string();
        let file_type = entry.file_type().map_err(|e| e.to_string())?;
        entries.push(DirEntry {
            name: file_name,
            is_dir: file_type.is_dir(),
        });
    }

    entries.sort_by(|a, b| {
        if a.is_dir != b.is_dir {
            b.is_dir.cmp(&a.is_dir)
        } else {
            a.name.cmp(&b.name)
        }
    });

    Ok(entries)
}

pub fn resolve_anchor(
    project_path: &str,
    anchor: task::TaskAnchor,
) -> Result<tree_sitter::AnchorResolution, String> {
    let code_anchor = tree_sitter::CodeAnchor::from_task_anchor(&anchor)
        .ok_or_else(|| "Invalid or malformed anchor metadata".to_string())?;

    let path = std::path::Path::new(&code_anchor.file_path);
    let full_path = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::path::Path::new(project_path).join(path)
    };

    // Resolve symlinks before checking the project boundary.
    let project_canonical = std::path::Path::new(project_path)
        .canonicalize()
        .map_err(|e| format!("Invalid project path: {}", e))?;

    let file_canonical = match full_path.canonicalize() {
        Ok(p) => p,
        Err(_) => return Ok(tree_sitter::AnchorResolution::Orphaned),
    };

    if !file_canonical.starts_with(&project_canonical) {
        return Err("Access denied: anchor file is outside project directory".to_string());
    }

    let content =
        fs::read_to_string(&file_canonical).map_err(|e| format!("Failed to read file: {}", e))?;

    Ok(resolve_code_anchor(&code_anchor, &content))
}

/// Resolves `anchor` against `content`, the text of its file the caller has
/// already read (so the result refers to exactly that text).
pub fn resolve_anchor_in(content: &str, anchor: task::TaskAnchor) -> Result<tree_sitter::AnchorResolution, String> {
    let code_anchor = tree_sitter::CodeAnchor::from_task_anchor(&anchor)
        .ok_or_else(|| "Invalid or malformed anchor metadata".to_string())?;
    Ok(resolve_code_anchor(&code_anchor, content))
}

fn resolve_code_anchor(anchor: &tree_sitter::CodeAnchor, content: &str) -> tree_sitter::AnchorResolution {
    match anchor.resolve(content) {
        Some(range) => tree_sitter::AnchorResolution::Resolved { start_byte: range.start, end_byte: range.end },
        None => tree_sitter::AnchorResolution::Orphaned,
    }
}

/// Deletes the task `.nexus/tasks/<id>.json` and, recursively, every task whose
/// `parent_id` points at a deleted task (its subtasks).
///
/// Deletion leaves source files untouched, including any task markers.
///
/// Children are found among the task files that load cleanly, where the id is
/// guaranteed to be valid and equal to the file name, so a hand-edited file
/// cannot make this delete anything outside `.nexus/tasks/`. A `parent_id`
/// cycle (a -> b -> a) is handled: every task is visited once.
pub fn delete_task(project_path: &str, id: &str) -> Result<(), String> {
    items::validate_id(id)?;
    let project_canonical = project_root(project_path)?;
    let root_path = items::entity_path::<task::Task>(&project_canonical, id)?;
    // Never delete through a linked folder: it could be anywhere on disk.
    items::check_entity_dir::<task::Task>(&project_canonical)?;
    if !root_path.is_file() {
        return Err(format!("Task file not found: {}", id));
    }

    // Collect the task and all of its descendants (breadth-first, each once).
    let tasks = items::list_entities::<task::Task>(&project_canonical).items;
    let mut order: Vec<String> = vec![id.to_string()];
    let mut seen: std::collections::HashSet<String> = order.iter().cloned().collect();
    let mut next = 0;
    while next < order.len() {
        let parent = order[next].clone();
        next += 1;
        for t in &tasks {
            if t.parent_id.as_deref() == Some(parent.as_str()) && seen.insert(t.id.clone()) {
                order.push(t.id.clone());
            }
        }
    }

    // Delete subtasks first so a failure never leaves orphaned children
    // pointing at a parent that is already gone.
    for task_id in order.iter().rev() {
        let path = items::entity_path::<task::Task>(&project_canonical, task_id)?;
        match fs::remove_file(&path) {
            Ok(()) => {}
            // Already removed by someone else (an agent, a git checkout): fine.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && task_id != id => {}
            Err(e) => return Err(format!("Failed to delete task {}: {}", task_id, e)),
        }
    }
    Ok(())
}

/// Reads one item of the given kind from disk.
pub fn read_item(root: &std::path::Path, kind: plan::ItemKind, id: &str) -> Result<plan::Item, String> {
    Ok(match kind {
        plan::ItemKind::Task => plan::Item::Task(items::read_entity(root, id)?),
        plan::ItemKind::Feature => plan::Item::Feature(items::read_entity(root, id)?),
        plan::ItemKind::Roadmap => plan::Item::Roadmap(items::read_entity(root, id)?),
    })
}

/// Saves `item` (stamping `updated_at`). With `base`, refuses to overwrite a
/// file that changed on disk since `base` was read (see `save_entity_checked`).
pub fn save_item(root: &std::path::Path, item: &mut plan::Item, base: Option<&plan::Item>) -> Result<(), String> {
    use plan::Item;
    match (item, base) {
        (Item::Task(t), None) => items::save_entity_checked(root, t, None),
        (Item::Feature(f), None) => items::save_entity_checked(root, f, None),
        (Item::Roadmap(r), None) => items::save_entity_checked(root, r, None),
        (Item::Task(t), Some(Item::Task(b))) => items::save_entity_checked(root, t, Some(b)),
        (Item::Feature(f), Some(Item::Feature(b))) => items::save_entity_checked(root, f, Some(b)),
        (Item::Roadmap(r), Some(Item::Roadmap(b))) => items::save_entity_checked(root, r, Some(b)),
        _ => Err("Internal error: the item changed kind while editing".to_string()),
    }
}

/// What [`delete_item`] did.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DeleteReport {
    /// Ids whose files were deleted (the item and, for a task, its subtasks).
    pub deleted: Vec<String>,
    /// Items whose references to the deleted ids were removed.
    pub updated: Vec<String>,
    /// Items that still reference a deleted id: (id, reason). Includes the
    /// `keep` items the caller handles itself (e.g. an open, edited draft).
    pub skipped: Vec<(String, String)>,
}

/// Deletes item `id` (a task together with its subtasks), then removes the
/// references other items had to it, so the project stays valid.
///
/// Each referencing file is re-read and saved with the stale-write check, so
/// an outside edit is never overwritten; such a file is reported in `skipped`
/// instead. Items in `keep` are not touched (also reported). Source files are
/// never edited.
pub fn delete_item(
    project_path: &str,
    id: &str,
    keep: &std::collections::HashSet<String>,
) -> Result<DeleteReport, String> {
    items::validate_id(id)?;
    let root = project_root(project_path)?;
    let data = store::load_project_data(&root);
    let kind = data.kind_of(id).ok_or_else(|| format!("No item with id \"{}\" exists.", id))?;
    let deleted = data.ids_deleted_with(id);

    // Delete first: if that fails nothing else has changed.
    match kind {
        plan::ItemKind::Task => delete_task(project_path, id)?,
        plan::ItemKind::Feature => items::delete_entity::<items::Feature>(&root, id)?,
        plan::ItemKind::Roadmap => items::delete_entity::<items::RoadmapItem>(&root, id)?,
    }

    let gone: std::collections::HashSet<String> = deleted.iter().cloned().collect();
    let mut report = DeleteReport { deleted, ..Default::default() };
    for r in data.references_to(&gone) {
        if keep.contains(&r.id) {
            report.skipped.push((r.id, "open with unsaved changes".to_string()));
            continue;
        }
        let result = read_item(&root, r.kind, &r.id).and_then(|fresh| {
            let mut edited = fresh.clone();
            if plan::strip_references(&mut edited, &gone).is_empty() {
                return Ok(false); // changed on disk meanwhile; nothing left to fix
            }
            save_item(&root, &mut edited, Some(&fresh)).map(|_| true)
        });
        match result {
            Ok(true) => report.updated.push(r.id),
            Ok(false) => {}
            Err(e) => report.skipped.push((r.id, e)),
        }
    }
    Ok(report)
}

#[allow(clippy::too_many_arguments)]
pub fn create_anchored_task(
    project_path: &str,
    file_path: &str,
    start_byte: usize,
    end_byte: usize,
    title: String,
    id: String,
    created_at: String,
    status: Option<String>,
    parent_id: Option<String>,
) -> Result<task::Task, String> {
    // The id becomes the file name: never let it point outside `.nexus/tasks/`.
    items::validate_id(&id)?;
    let project_dir = std::path::Path::new(project_path);
    let path = std::path::Path::new(file_path);
    let full_path = if path.is_absolute() {
        path.to_path_buf()
    } else {
        project_dir.join(path)
    };

    let project_canonical = project_dir
        .canonicalize()
        .map_err(|e| format!("Invalid project path: {}", e))?;
    let file_canonical = full_path
        .canonicalize()
        .map_err(|e| format!("Invalid file path: {}", e))?;

    if !file_canonical.starts_with(&project_canonical) {
        return Err("Access denied: file is outside project directory".to_string());
    }
    if !file_canonical.is_file() {
        return Err("Path is not a file".to_string());
    }

    let content = fs::read_to_string(&file_canonical).map_err(|e| format!("Failed to read {}: {}", file_path, e))?;
    let mut code_anchor = tree_sitter::CodeAnchor::from_content_range(&file_canonical, &content, start_byte..end_byte)?;

    // Store anchor file path relative to the project root so tasks carry across machines.
    code_anchor.relativize(&project_canonical);

    let task = task::Task {
        id: id.clone(),
        title,
        status: task::TaskStatus::new(status.as_deref().unwrap_or(task::TaskStatus::TODO)),
        anchor: Some(code_anchor.to_task_anchor()),
        created_at: created_at.clone(),
        updated_at: created_at,
        body: String::new(),
        // Anchors must not alter the source they describe. Inserting a marker
        // changes node hashes and immediately weakens duplicate-name matching.
        marked: false,
        parent_id,
        blocks: Vec::new(),
        ..Default::default()
    };

    let task_path = items::entity_path::<task::Task>(&project_canonical, &id)?;
    if fs::symlink_metadata(&task_path).is_ok() {
        return Err(format!("A task with id \"{}\" already exists.", id));
    }
    items::write_entity(&project_canonical, &task)?;

    Ok(task)
}

pub fn project_root(project_path: &str) -> Result<std::path::PathBuf, String> {
    std::path::Path::new(project_path)
        .canonicalize()
        .map_err(|e| format!("Invalid project path: {}", e))
}

/// True if `program` is an executable found on `PATH`.
fn on_path(program: &str) -> bool {
    std::env::var_os("PATH")
        .map(|paths| std::env::split_paths(&paths).any(|dir| dir.join(program).is_file()))
        .unwrap_or(false)
}

/// The command "Open in editor" uses when the user has not set one.
pub fn default_editor_command() -> Option<&'static str> {
    on_path("code").then_some("code --goto {file}:{line}")
}

/// Opens a project file in the user's editor at `line` (1-based).
///
/// `command` is a template such as `code --goto {file}:{line}` or
/// `zed {file}:{line}`; words are split on whitespace and `{file}` /
/// `{line}` are replaced (the file is appended when `{file}` is missing).
/// Without a command, VS Code is used when installed, otherwise the
/// system's default application for the file. The file is boundary-checked.
pub fn open_in_editor(project_path: &str, path: &str, line: usize, command: Option<&str>) -> Result<(), String> {
    let abs = project_file_path(project_path, path)?;
    let file = abs.to_string_lossy().to_string();
    let chosen: Option<String> = command
        .map(str::trim)
        .filter(|c| !c.is_empty())
        .map(str::to_string)
        .or_else(|| default_editor_command().map(str::to_string));
    let template = match chosen {
        Some(t) => t,
        None => {
            return open::that_detached(&abs).map_err(|e| format!("Could not open {}: {}", path, e));
        }
    };
    let mut words: Vec<String> = template
        .split_whitespace()
        .map(|w| w.replace("{file}", &file).replace("{line}", &line.max(1).to_string()))
        .collect();
    if !template.contains("{file}") {
        words.push(file);
    }
    let (program, args) = words.split_first().ok_or_else(|| "The editor command is empty".to_string())?;
    let mut child = std::process::Command::new(program)
        .args(args)
        .stdin(std::process::Stdio::null())
        .spawn()
        .map_err(|e| format!("Could not start the editor ({}): {}. Set another editor command in the palette (\"Set editor command\").", program, e))?;
    // Reap the process when it exits so it never lingers as a zombie.
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

// ---- recent projects ---------------------------------------------------------

fn recent_file() -> Option<std::path::PathBuf> {
    // Tests must never touch the user's real recent-projects list.
    if cfg!(test) {
        return Some(std::env::temp_dir().join(format!("nexus_test_recent_{}.json", std::process::id())));
    }
    dirs::data_dir().map(|d| d.join("nexus").join("last_project.json"))
}

/// Fallback path when the recent-projects list is missing.
fn legacy_recent_file() -> Option<std::path::PathBuf> {
    dirs::data_dir().map(|d| d.join("com.nexus.nexus").join("last_project.json"))
}

pub fn read_recent_paths() -> Vec<String> {
    let content = recent_file()
        .and_then(|p| fs::read_to_string(p).ok())
        .or_else(|| legacy_recent_file().and_then(|p| fs::read_to_string(p).ok()));
    let Some(content) = content else {
        return Vec::new();
    };
    let json: serde_json::Value = match serde_json::from_str(&content) {
        Ok(j) => j,
        Err(_) => return Vec::new(),
    };
    json.get("recent")
        .and_then(|r| r.as_array())
        .map(|arr| arr.iter().filter_map(|v| v.as_str().map(String::from)).collect())
        .unwrap_or_default()
}

fn write_recent_paths(recent: &[String]) -> Result<(), String> {
    let path = recent_file().ok_or_else(|| "No data directory available".to_string())?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let content = serde_json::json!({ "recent": recent });
    let text = serde_json::to_string_pretty(&content).map_err(|e| e.to_string())?;
    items::write_atomic(&path, &text)
}

/// How many projects the start screen remembers.
pub const RECENT_LIMIT: usize = 8;

/// Moves `path`'s project root to the front of the recent list.
pub fn save_last_project(path: &str) -> Result<(), String> {
    let root = find_project_root(path);
    let mut recent = read_recent_paths();
    recent.retain(|p| *p != root);
    recent.insert(0, root);
    recent.truncate(RECENT_LIMIT);
    write_recent_paths(&recent)
}

/// Forgets a project on the start screen (nothing on disk is touched).
pub fn remove_recent_project(path: &str) -> Result<(), String> {
    let mut recent = read_recent_paths();
    recent.retain(|p| p != path);
    write_recent_paths(&recent)
}

/// An entry of the recent-projects list. `missing`: the folder no longer
/// exists (moved, deleted, an unmounted drive); it stays listed so the user
/// can see it and remove it.
#[derive(Debug, Clone, PartialEq)]
pub struct RecentProject {
    pub info: ProjectInfo,
    pub missing: bool,
}

pub fn get_recent_projects() -> Vec<RecentProject> {
    read_recent_paths()
        .iter()
        .map(|p| match path_to_project_info(p) {
            Some(info) => RecentProject { info, missing: false },
            None => RecentProject {
                info: ProjectInfo {
                    path: p.clone(),
                    name: std::path::Path::new(p)
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_else(|| p.clone()),
                    initialized: false,
                },
                missing: true,
            },
        })
        .collect()
}

/// Everything the GUI renders for a project: items plus load errors and issues.
pub fn load_project_data(project_path: &str) -> Result<store::ProjectData, String> {
    Ok(store::load_project_data(&project_root(project_path)?))
}

#[cfg(test)]
mod init_tests {
    use super::*;

    #[test]
    fn subfolders_open_the_project_around_them() {
        let root = temp_project_root("enclosing").canonicalize().unwrap();
        let repo = root.join("repo");
        fs::create_dir_all(repo.join("src/deep")).unwrap();
        fs::create_dir_all(repo.join(".git")).unwrap();
        // A `.nexus/` outside the repository is not this project's.
        fs::create_dir_all(root.join(".nexus")).unwrap();
        assert_eq!(enclosing_project(&repo.join("src")), repo.join("src"));
        fs::create_dir_all(repo.join(".nexus")).unwrap();
        assert_eq!(enclosing_project(&repo.join("src/deep")), repo);
        assert_eq!(enclosing_project(&repo), repo);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn opening_a_missing_folder_or_a_file_says_so() {
        let root = temp_project_root("notfolder");
        let missing = project_info(&root.join("gone")).unwrap_err();
        assert!(missing.contains("does not exist") && missing.contains("gone"), "{missing}");
        fs::write(root.join("a.txt"), "x").unwrap();
        assert!(project_info(&root.join("a.txt")).unwrap_err().contains("is a file"));
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn tasks_are_never_deleted_through_a_linked_folder() {
        let root = temp_project_root("linkdelete");
        let outside = temp_project_root("linkdelete_outside");
        fs::write(outside.join("t1.json"), r#"{"id":"t1","title":"T"}"#).unwrap();
        fs::create_dir_all(root.join(".nexus")).unwrap();
        std::os::unix::fs::symlink(&outside, root.join(".nexus/tasks")).unwrap();
        assert!(delete_task(root.to_str().unwrap(), "t1").unwrap_err().contains("symbolic link"));
        assert!(outside.join("t1.json").exists());
        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&outside);
    }

    fn temp_project_root(name: &str) -> std::path::PathBuf {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("nexus_init_{}_{}", name, now));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn initialize_project_folder_creates_current_layout() {
        let root = temp_project_root("fresh");

        let info = initialize_project_folder(root.to_str().unwrap()).unwrap();
        let nexus_path = root.join(nexus_folder::NEXUS_DIR_NAME);

        assert!(info.initialized);
        assert!(nexus_path.join("manifest.yaml").exists());
        assert!(nexus_path.join("README.md").exists());
        assert!(nexus_path.join("tasks").is_dir());
        assert!(nexus_path.join("anchors/index.yaml").exists());
        assert!(nexus_path.join("planning/milestones.yaml").exists());
        assert!(is_initialized_project(&root));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn initialize_project_folder_repairs_legacy_layout_without_manifest() {
        let root = temp_project_root("legacy");
        let nexus_path = root.join(nexus_folder::NEXUS_DIR_NAME);
        fs::create_dir_all(&nexus_path).unwrap();
        fs::write(nexus_path.join("meta.json"), "{}\n").unwrap();

        let info = initialize_project_folder(root.to_str().unwrap()).unwrap();

        assert!(info.initialized);
        assert!(nexus_path.join("meta.json").exists());
        assert!(nexus_path.join("manifest.yaml").exists());
        assert!(nexus_path.join("tasks").is_dir());
        assert!(nexus_folder::open(&root).is_ok());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn create_project_folder_creates_named_initialized_directory() {
        let parent = temp_project_root("create_parent");
        let info = create_project_folder(parent.to_str().unwrap(), "fresh-project").unwrap();
        let project = parent.join("fresh-project");

        assert_eq!(info.name, "fresh-project");
        assert!(info.initialized);
        assert!(project.join(".nexus/manifest.yaml").exists());

        let _ = fs::remove_dir_all(&parent);
    }

    #[test]
    fn connect_existing_git_repository_initializes_checkout() {
        let root = temp_project_root("git_connect");
        git2::Repository::init(&root).unwrap();

        let info = connect_existing_git_repository(root.to_str().unwrap()).unwrap();

        assert!(info.project.initialized);
        assert!(root.join(".nexus/manifest.yaml").exists());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn read_file_at_enforces_project_boundary() {
        let root = temp_project_root("read_boundary");
        let project_file = root.join("inside.txt");
        fs::write(&project_file, "inside").unwrap();

        assert_eq!(
            read_file_at(root.to_str().unwrap(), project_file.to_str().unwrap()).unwrap(),
            "inside"
        );

        let outside = std::env::temp_dir().join(format!(
            "nexus_outside_{}_{}.txt",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        fs::write(&outside, "outside").unwrap();
        let result = read_file_at(root.to_str().unwrap(), outside.to_str().unwrap());

        assert!(matches!(result, Err(message) if message.contains("outside project")));

        let _ = fs::remove_file(outside);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn creating_an_anchored_task_does_not_edit_source_code() {
        let root = temp_project_root("anchor_source");
        let source_path = root.join("example.js");
        let source = "function hello() { return 'hello'; }\n";
        fs::write(&source_path, source).unwrap();
        initialize_project_path(&root).unwrap();

        let task = create_anchored_task(
            root.to_str().unwrap(),
            source_path.to_str().unwrap(),
            0,
            source.len() - 1,
            "Keep this anchor stable".to_string(),
            "anchor-source-test".to_string(),
            chrono::Utc::now().to_rfc3339(),
            None,
            None,
        )
        .unwrap();

        assert_eq!(fs::read_to_string(&source_path).unwrap(), source);
        assert!(task.anchor.is_some());
        assert!(!task.marked);

        // An id that is not a plain file name is refused before anything is written.
        let bad = create_anchored_task(
            root.to_str().unwrap(),
            source_path.to_str().unwrap(),
            0,
            source.len() - 1,
            "Escape".to_string(),
            "../../escape".to_string(),
            chrono::Utc::now().to_rfc3339(),
            None,
            None,
        );
        assert!(bad.is_err());
        assert!(!root.join("escape.json").exists());

        let _ = fs::remove_dir_all(&root);
    }

    fn write_task(root: &std::path::Path, file_stem: &str, json: &str) {
        let dir = root.join(".nexus/tasks");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(format!("{}.json", file_stem)), json).unwrap();
    }

    #[test]
    fn delete_task_removes_subtasks_and_survives_parent_cycles() {
        let root = temp_project_root("delete_cycle");
        initialize_project_path(&root).unwrap();
        // a -> b -> a is a cycle; c is a child of b; d is unrelated.
        write_task(&root, "a", r#"{"id":"a","title":"A","parent_id":"b"}"#);
        write_task(&root, "b", r#"{"id":"b","title":"B","parent_id":"a"}"#);
        write_task(&root, "c", r#"{"id":"c","title":"C","parent_id":"b"}"#);
        write_task(&root, "d", r#"{"id":"d","title":"D"}"#);

        delete_task(root.to_str().unwrap(), "a").unwrap();
        let tasks = root.join(".nexus/tasks");
        assert!(!tasks.join("a.json").exists());
        assert!(!tasks.join("b.json").exists());
        assert!(!tasks.join("c.json").exists());
        assert!(tasks.join("d.json").exists());
        let _ = fs::remove_dir_all(&root);
    }

    fn write_item(root: &std::path::Path, dir: &str, id: &str, json: &str) {
        let d = root.join(".nexus").join(dir);
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join(format!("{}.json", id)), json).unwrap();
    }

    #[test]
    fn delete_item_removes_every_kind_of_reference_and_keeps_the_project_valid() {
        let root = temp_project_root("delete_refs");
        initialize_project_path(&root).unwrap();
        write_item(&root, "roadmap", "r1", r#"{"id":"r1","title":"Phase 1","links":[{"type":"item","item_id":"f1"}]}"#);
        write_item(&root, "features", "f1", r#"{"id":"f1","title":"Login","roadmap_id":"r1"}"#);
        write_item(&root, "features", "f2", r#"{"id":"f2","title":"SSO","depends_on":["f1"],"x-agent":7}"#);
        write_task(&root, "t1", r#"{"id":"t1","title":"Form","feature_id":"f1","blocks":["t2"]}"#);
        write_task(&root, "t2", r#"{"id":"t2","title":"Submit","links":[{"type":"item","item_id":"f1","note":"spec"},{"type":"url","url":"https://x"}]}"#);
        let path = root.to_str().unwrap();

        let none = std::collections::HashSet::new();
        let report = delete_item(path, "f1", &none).unwrap();
        assert_eq!(report.deleted, vec!["f1".to_string()]);
        let mut updated = report.updated.clone();
        updated.sort();
        assert_eq!(updated, vec!["f2", "r1", "t1", "t2"]);
        let data = store::load_project_data(&root);
        assert_eq!(data.error_count(), 0, "{:?}", data.issues);
        let t2 = data.tasks.iter().find(|t| t.id == "t2").unwrap();
        assert_eq!(t2.links.len(), 1, "only the link to the deleted item goes");
        let f2 = data.features.iter().find(|f| f.id == "f2").unwrap();
        assert!(f2.depends_on.is_empty());
        assert_eq!(f2.extra.get("x-agent"), Some(&serde_json::json!(7)), "unknown keys survive the cleanup");

        // Deleting a task removes its subtasks and every `blocks` entry pointing at any of them.
        write_task(&root, "t3", r#"{"id":"t3","title":"Child","parent_id":"t2"}"#);
        write_task(&root, "t4", r#"{"id":"t4","title":"Other","blocks":["t3","t1"]}"#);
        let keep: std::collections::HashSet<String> = ["t1".to_string()].into_iter().collect();
        let report = delete_item(path, "t2", &keep).unwrap();
        assert_eq!(report.deleted, vec!["t2".to_string(), "t3".to_string()]);
        assert_eq!(report.updated, vec!["t4".to_string()]);
        assert_eq!(report.skipped.len(), 1, "t1 is open with unsaved changes and left alone");
        let t4: task::Task = items::read_entity(&root, "t4").unwrap();
        assert_eq!(t4.blocks, vec!["t1".to_string()]);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn delete_task_never_leaves_the_tasks_folder_or_edits_source() {
        let root = temp_project_root("delete_boundary");
        initialize_project_path(&root).unwrap();
        fs::write(root.join("package.json"), "{}").unwrap();
        let source = "// NEXUS: Legacy\nfunction f() {}\n";
        fs::write(root.join("app.js"), source).unwrap();
        write_task(
            &root,
            "legacy",
            r#"{"id":"legacy","title":"Legacy","marked":true,"anchor":{"file_path":"app.js"}}"#,
        );
        // A hand-edited child whose id tries to point outside `.nexus/tasks/`.
        write_task(&root, "evil", r#"{"id":"../../package","title":"x","parent_id":"legacy"}"#);

        delete_task(root.to_str().unwrap(), "legacy").unwrap();
        assert!(!root.join(".nexus/tasks/legacy.json").exists());
        assert!(root.join("package.json").exists(), "files outside .nexus/tasks are never deleted");
        assert_eq!(fs::read_to_string(root.join("app.js")).unwrap(), source, "source is never edited");
        assert!(delete_task(root.to_str().unwrap(), "../package").is_err());
        assert!(root.join("package.json").exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn directory_listing_is_relative_to_the_project_and_bounded() {
        let root = temp_project_root("listing");
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join("src/a.rs"), "").unwrap();
        let entries = get_directory_listing(root.to_str().unwrap(), "src").unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, "a.rs");
        assert!(get_directory_listing(root.to_str().unwrap(), "..").is_err());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn connecting_a_subfolder_of_a_repository_is_refused() {
        let root = temp_project_root("git_sub");
        git2::Repository::init(&root).unwrap();
        fs::create_dir_all(root.join("sub")).unwrap();
        let err = connect_existing_git_repository(root.join("sub").to_str().unwrap()).unwrap_err();
        assert!(err.contains("inside the Git repository"), "{}", err);
        assert!(!root.join(".nexus").exists());
        let _ = fs::remove_dir_all(&root);
    }
}
