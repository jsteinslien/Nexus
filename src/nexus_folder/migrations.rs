use std::fs;
use std::path::{Path, PathBuf};

use super::{generate_readme, write_manifest, Manifest, CURRENT_SCHEMA_VERSION, NEXUS_DIR_NAME};

/// A single migration step transforming folder state from version N to N+1.
pub trait Migration {
    fn start_version(&self) -> u32;
    fn end_version(&self) -> u32 {
        self.start_version() + 1
    }
    fn run(&self, nexus_path: &Path) -> Result<(), String>;
}

/// The v0 to v1 step requires no file changes.
struct V0ToV1Migration;

impl Migration for V0ToV1Migration {
    fn start_version(&self) -> u32 {
        0
    }

    fn run(&self, _nexus_path: &Path) -> Result<(), String> {
        Ok(())
    }
}

/// Add the v2 directories and schemas without rewriting task files.
struct V1ToV2Migration;

impl Migration for V1ToV2Migration {
    fn start_version(&self) -> u32 {
        1
    }

    fn run(&self, nexus_path: &Path) -> Result<(), String> {
        for dir in ["tasks", "features", "roadmap", "schema"] {
            fs::create_dir_all(nexus_path.join(dir))
                .map_err(|e| format!("Failed to create {}: {}", dir, e))?;
        }
        crate::items::write_schemas(nexus_path)
    }
}

/// Returns the ordered list of all registered migration steps.
fn registered_migrations() -> Vec<Box<dyn Migration>> {
    vec![Box::new(V0ToV1Migration), Box::new(V1ToV2Migration)]
}

/// Log a migration entry to the migrations.log file.
fn log_migration(nexus_path: &Path, from: u32, to: u32) -> Result<(), String> {
    let log_path = nexus_path.join("migrations.log");
    let timestamp = super::rfc3339_now();
    let entry = format!("{} migrated from version {} to {}\n", timestamp, from, to);
    fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)
        .map_err(|e| format!("Failed to open migrations.log: {}", e))
        .and_then(|mut file| {
            use std::io::Write;
            file.write_all(entry.as_bytes())
                .map_err(|e| format!("Failed to write to migrations.log: {}", e))
        })
}

/// Back up the entire .nexus folder to .nexus.bak-v<N>/ in the project root.
///
/// An existing backup is never replaced: after a failed migration it may be
/// the only copy of the original data. A retry writes `.nexus.bak-v<N>-<n>/`.
fn create_backup(project_root: &Path, from_version: u32) -> Result<PathBuf, String> {
    let nexus_path = project_root.join(NEXUS_DIR_NAME);
    let mut backup_path = project_root.join(format!(".nexus.bak-v{}", from_version));
    let mut n = 1;
    while backup_path.exists() {
        backup_path = project_root.join(format!(".nexus.bak-v{}-{}", from_version, n));
        n += 1;
    }

    copy_dir_recursive(&nexus_path, &backup_path)?;

    Ok(backup_path)
}

/// Recursively copy a directory.
fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<(), String> {
    fs::create_dir_all(dst).map_err(|e| format!("Failed to create backup dir: {}", e))?;

    for entry in fs::read_dir(src).map_err(|e| format!("Failed to read dir: {}", e))? {
        let entry = entry.map_err(|e| format!("Failed to read entry: {}", e))?;
        let file_type = entry
            .file_type()
            .map_err(|e| format!("Failed to read file type: {}", e))?;
        let src_path = entry.path();
        let file_name = entry.file_name();
        let dst_path = dst.join(&file_name);

        if file_type.is_symlink() {
            // Never copy what a link points at: it could be any file on disk.
            continue;
        } else if file_type.is_dir() {
            copy_dir_recursive(&src_path, &dst_path)?;
        } else {
            fs::copy(&src_path, &dst_path)
                .map_err(|e| format!("Failed to copy {}: {}", file_name.to_string_lossy(), e))?;
        }
    }

    Ok(())
}

/// Back up the metadata before migrating to [`CURRENT_SCHEMA_VERSION`].
/// The backup remains available even if a migration fails.
pub fn run_migrations(
    project_root: &Path,
    manifest: &Manifest,
) -> Result<super::NexusFolder, String> {
    let from_version = manifest.schema_version;
    let nexus_path = project_root.join(NEXUS_DIR_NAME);
    super::ensure_no_symlinks(&nexus_path)?;

    create_backup(project_root, from_version)?;

    let migrations = registered_migrations();
    let applicable: Vec<_> = migrations
        .iter()
        .filter(|m| m.start_version() >= from_version && m.end_version() <= CURRENT_SCHEMA_VERSION)
        .collect();

    for migration in &applicable {
        migration.run(&nexus_path)?;
    }

    let mut new_manifest = manifest.clone();
    new_manifest.schema_version = CURRENT_SCHEMA_VERSION;
    new_manifest.last_written_at = super::rfc3339_now();
    write_manifest(&nexus_path, &new_manifest)?;

    let readme = generate_readme(CURRENT_SCHEMA_VERSION);
    crate::items::write_atomic(&nexus_path.join("README.md"), &readme)
        .map_err(|e| format!("Failed to write README: {}", e))?;

    for migration in &applicable {
        log_migration(
            &nexus_path,
            migration.start_version(),
            migration.end_version(),
        )?;
    }

    Ok(super::NexusFolder::Valid {
        path: nexus_path,
        manifest: new_manifest,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn temp_project_root(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("nexus_mig_{}_{}", name, std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn test_backup_created_on_migration() {
        let root = temp_project_root("backup_created");

        let _folder = super::super::create(&root).unwrap();
        let nexus_path = root.join(NEXUS_DIR_NAME);
        let manifest_path = nexus_path.join("manifest.yaml");
        let mut manifest: super::super::Manifest =
            serde_yaml::from_str(&fs::read_to_string(&manifest_path).unwrap()).unwrap();
        manifest.schema_version = 0;
        fs::write(&manifest_path, serde_yaml::to_string(&manifest).unwrap()).unwrap();

        let folder = super::super::open(&root).unwrap();
        let (manifest, path) = match &folder {
            super::super::NexusFolder::NeedsMigration { manifest, path, .. } => {
                (manifest.clone(), path.clone())
            }
            other => panic!("Expected NeedsMigration, got {:?}", other),
        };

        let result = run_migrations(&root, &manifest).unwrap();
        assert!(matches!(result, super::super::NexusFolder::Valid { .. }));

        let backup_path = root.join(".nexus.bak-v0");
        assert!(backup_path.exists(), "Backup should exist at .nexus.bak-v0");

        let log_path = path.join("migrations.log");
        assert!(log_path.exists(), "migrations.log should exist");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_migration_preserves_content() {
        let root = temp_project_root("preserves_content");

        let _folder = super::super::create(&root).unwrap();
        let nexus_path = root.join(NEXUS_DIR_NAME);

        let test_file_path = nexus_path.join("tasks").join("test.txt");
        fs::write(&test_file_path, "hello").unwrap();

        let manifest_path = nexus_path.join("manifest.yaml");
        let mut manifest: super::super::Manifest =
            serde_yaml::from_str(&fs::read_to_string(&manifest_path).unwrap()).unwrap();
        manifest.schema_version = 0;
        fs::write(&manifest_path, serde_yaml::to_string(&manifest).unwrap()).unwrap();

        let folder = super::super::open(&root).unwrap();
        let (manifest, _) = match &folder {
            super::super::NexusFolder::NeedsMigration { manifest, .. } => (manifest.clone(), ()),
            other => panic!("Expected NeedsMigration, got {:?}", other),
        };

        let result = run_migrations(&root, &manifest).unwrap();
        assert!(matches!(result, super::super::NexusFolder::Valid { .. }));

        assert!(test_file_path.exists(), "Original file should exist");

        let backup_test = root.join(".nexus.bak-v0").join("tasks").join("test.txt");
        assert!(backup_test.exists(), "Backup should contain test file");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_v1_to_v2_adds_dirs_and_keeps_tasks() {
        let root = temp_project_root("v1_to_v2");
        let nexus_path = root.join(NEXUS_DIR_NAME);

        let _ = super::super::create(&root).unwrap();
        for dir in ["features", "roadmap", "schema"] {
            fs::remove_dir_all(nexus_path.join(dir)).unwrap();
        }
        let task_json = r#"{"id":"abc","title":"Old task","status":"todo","created_at":"x","updated_at":"x","body":"","marked":false}"#;
        fs::write(nexus_path.join("tasks").join("abc.json"), task_json).unwrap();
        let manifest_path = nexus_path.join("manifest.yaml");
        let mut manifest: super::super::Manifest =
            serde_yaml::from_str(&fs::read_to_string(&manifest_path).unwrap()).unwrap();
        manifest.schema_version = 1;
        fs::write(&manifest_path, serde_yaml::to_string(&manifest).unwrap()).unwrap();

        let (manifest, from) = match super::super::open(&root).unwrap() {
            super::super::NexusFolder::NeedsMigration { manifest, from_version, .. } => (manifest, from_version),
            other => panic!("Expected NeedsMigration, got {:?}", other),
        };
        assert_eq!(from, 1);
        run_migrations(&root, &manifest).unwrap();

        for dir in ["features", "roadmap", "schema"] {
            assert!(nexus_path.join(dir).is_dir(), "{} should exist", dir);
        }
        assert!(nexus_path.join("schema/feature.schema.json").exists());
        assert_eq!(fs::read_to_string(nexus_path.join("tasks/abc.json")).unwrap(), task_json);
        assert!(root.join(".nexus.bak-v1/tasks/abc.json").exists());
        let readme = fs::read_to_string(nexus_path.join("README.md")).unwrap();
        assert!(readme.contains("features/<id>.json"));
        assert!(matches!(
            super::super::open(&root).unwrap(),
            super::super::NexusFolder::Valid { .. }
        ));

        let data = crate::store::load_project_data(&root);
        assert_eq!(data.tasks.len(), 1);
        assert!(data.load_errors.is_empty());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_existing_backup_is_never_overwritten() {
        let root = temp_project_root("keep_backup");
        let _ = super::super::create(&root).unwrap();
        // A backup left by an earlier (failed) migration attempt.
        let old_backup = root.join(".nexus.bak-v0");
        fs::create_dir_all(&old_backup).unwrap();
        fs::write(old_backup.join("original.txt"), "keep me").unwrap();

        let manifest_path = root.join(NEXUS_DIR_NAME).join("manifest.yaml");
        let mut manifest: super::super::Manifest =
            serde_yaml::from_str(&fs::read_to_string(&manifest_path).unwrap()).unwrap();
        manifest.schema_version = 0;
        fs::write(&manifest_path, serde_yaml::to_string(&manifest).unwrap()).unwrap();
        run_migrations(&root, &manifest).unwrap();

        assert_eq!(fs::read_to_string(old_backup.join("original.txt")).unwrap(), "keep me");
        assert!(root.join(".nexus.bak-v0-1/manifest.yaml").exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_future_version_refused() {
        let root = temp_project_root("future_version");

        let _folder = super::super::create(&root).unwrap();
        let manifest_path = root.join(NEXUS_DIR_NAME).join("manifest.yaml");
        let mut manifest: super::super::Manifest =
            serde_yaml::from_str(&fs::read_to_string(&manifest_path).unwrap()).unwrap();
        manifest.schema_version = 3;
        fs::write(&manifest_path, serde_yaml::to_string(&manifest).unwrap()).unwrap();

        let err = super::super::open(&root).unwrap_err();
        assert!(matches!(err, super::super::OpenError::FutureVersion { .. }));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_reject_newer_version_does_not_modify_files() {
        let root = temp_project_root("no_modify_future");

        let _folder = super::super::create(&root).unwrap();
        let nexus_path = root.join(NEXUS_DIR_NAME);

        let marker = nexus_path.join("marker.txt");
        fs::write(&marker, "original").unwrap();

        let manifest_path = nexus_path.join("manifest.yaml");
        let mut manifest: super::super::Manifest =
            serde_yaml::from_str(&fs::read_to_string(&manifest_path).unwrap()).unwrap();
        manifest.schema_version = 999;
        fs::write(&manifest_path, serde_yaml::to_string(&manifest).unwrap()).unwrap();

        assert!(matches!(
            super::super::open(&root).unwrap_err(),
            super::super::OpenError::FutureVersion { .. }
        ));

        assert_eq!(fs::read_to_string(&marker).unwrap(), "original");

        let _ = fs::remove_dir_all(&root);
    }
}
