pub mod migrations;

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

pub const NEXUS_DIR_NAME: &str = ".nexus";
pub const CURRENT_SCHEMA_VERSION: u32 = 2;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct GeneratorInfo {
    pub name: String,
    pub version: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Manifest {
    pub schema_version: u32,
    pub generator: GeneratorInfo,
    pub created_at: String,
    pub last_written_at: String,
    pub folder_name_locked: bool,
}

#[derive(Debug)]
pub enum NexusFolder {
    Valid {
        path: PathBuf,
        manifest: Manifest,
    },
    NeedsMigration {
        path: PathBuf,
        manifest: Manifest,
        from_version: u32,
        to_version: u32,
    },
    FutureVersion {
        path: PathBuf,
        manifest_version: u32,
        current_version: u32,
    },
}

#[derive(Debug)]
pub enum OpenError {
    NotFound,
    InvalidManifest(String),
    IoError(String),
    FutureVersion {
        manifest_version: u32,
        current_version: u32,
    },
}

#[derive(Debug)]
pub enum CreateError {
    AlreadyExists,
    IoError(String),
}

fn rfc3339_now() -> String {
    chrono::Utc::now().to_rfc3339()
}

pub(crate) fn write_manifest(nexus_path: &Path, manifest: &Manifest) -> Result<(), String> {
    let manifest_path = nexus_path.join("manifest.yaml");
    let yaml = serde_yaml::to_string(manifest)
        .map_err(|e| format!("Failed to serialize manifest: {}", e))?;
    // Atomic, so a crash mid-write never leaves a truncated manifest (which
    // would make the whole folder unreadable).
    crate::items::write_atomic(&manifest_path, &yaml)
        .map_err(|e| format!("Failed to write manifest.yaml: {}", e))
}

/// Refuses a `.nexus/` folder that is a symbolic link or has one directly
/// inside it. The folder comes from the repository, and creating, repairing or
/// migrating it must never write through a link to somewhere else on disk.
pub fn ensure_no_symlinks(nexus_path: &Path) -> Result<(), String> {
    let refuse = |p: &Path| {
        Err(format!(
            "{} is a symbolic link. Nexus does not follow links inside .nexus/; replace it with a real file or folder.",
            p.display()
        ))
    };
    if crate::items::is_symlink(nexus_path) {
        return refuse(nexus_path);
    }
    let Ok(entries) = fs::read_dir(nexus_path) else { return Ok(()) };
    for entry in entries.flatten() {
        if entry.file_type().map(|t| t.is_symlink()).unwrap_or(false) {
            return refuse(&entry.path());
        }
    }
    Ok(())
}

pub fn generate_readme(schema_version: u32) -> String {
    let template = match schema_version {
        1 => include_str!("readme_templates/v1.md"),
        2 => include_str!("readme_templates/v2.md"),
        _ => panic!("No README template for schema version {}", schema_version),
    };
    let version = env!("CARGO_PKG_VERSION");
    template
        .replace("{SCHEMA_VERSION}", &schema_version.to_string())
        .replace("{GENERATOR_VERSION}", version)
}

pub fn create(project_root: &Path) -> Result<NexusFolder, CreateError> {
    let nexus_path = project_root.join(NEXUS_DIR_NAME);

    // `symlink_metadata`: a dangling symlink named `.nexus` also counts as existing.
    if fs::symlink_metadata(&nexus_path).is_ok() {
        return Err(CreateError::AlreadyExists);
    }

    fs::create_dir_all(&nexus_path).map_err(|e| CreateError::IoError(e.to_string()))?;

    let subdirs = ["tasks", "features", "roadmap", "schema", "anchors", "docs", "planning"];
    for dir in &subdirs {
        fs::create_dir(nexus_path.join(dir)).map_err(|e| CreateError::IoError(e.to_string()))?;
    }

    let empty_yaml: &[(&str, &str)] = &[
        ("anchors/index.yaml", "{}"),
        ("planning/milestones.yaml", "{}"),
        ("planning/dependencies.yaml", "{}"),
        ("categories.yaml", "{}"),
    ];

    for (rel_path, content) in empty_yaml {
        let full_path = nexus_path.join(rel_path);
        if let Some(parent) = full_path.parent() {
            if !parent.exists() {
                fs::create_dir_all(parent).map_err(|e| CreateError::IoError(e.to_string()))?;
            }
        }
        crate::items::write_atomic(&full_path, &format!("{}\n", content)).map_err(CreateError::IoError)?;
    }

    let now = rfc3339_now();
    let manifest = Manifest {
        schema_version: CURRENT_SCHEMA_VERSION,
        generator: GeneratorInfo {
            name: "Nexus".to_string(),
            version: env!("CARGO_PKG_VERSION").to_string(),
        },
        created_at: now.clone(),
        last_written_at: now,
        folder_name_locked: true,
    };

    write_manifest(&nexus_path, &manifest).map_err(CreateError::IoError)?;
    crate::items::write_schemas(&nexus_path).map_err(CreateError::IoError)?;

    let readme = generate_readme(CURRENT_SCHEMA_VERSION);
    crate::items::write_atomic(&nexus_path.join("README.md"), &readme).map_err(CreateError::IoError)?;

    Ok(NexusFolder::Valid {
        path: nexus_path,
        manifest,
    })
}

pub fn open(project_root: &Path) -> Result<NexusFolder, OpenError> {
    let nexus_path = project_root.join(NEXUS_DIR_NAME);

    if !nexus_path.exists() {
        return Err(OpenError::NotFound);
    }

    let manifest_path = nexus_path.join("manifest.yaml");
    if !manifest_path.exists() {
        return Err(OpenError::InvalidManifest(
            "manifest.yaml not found".to_string(),
        ));
    }

    let content =
        fs::read_to_string(&manifest_path).map_err(|e| OpenError::IoError(e.to_string()))?;

    let manifest: Manifest =
        serde_yaml::from_str(&content).map_err(|e| OpenError::InvalidManifest(e.to_string()))?;

    if manifest.schema_version > CURRENT_SCHEMA_VERSION {
        return Err(OpenError::FutureVersion {
            manifest_version: manifest.schema_version,
            current_version: CURRENT_SCHEMA_VERSION,
        });
    }

    if manifest.schema_version < CURRENT_SCHEMA_VERSION {
        let from_ver = manifest.schema_version;
        return Ok(NexusFolder::NeedsMigration {
            path: nexus_path,
            manifest,
            from_version: from_ver,
            to_version: CURRENT_SCHEMA_VERSION,
        });
    }

    Ok(NexusFolder::Valid {
        path: nexus_path,
        manifest,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn temp_root() -> PathBuf {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("nexus_test_{}", now));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn test_create_folder_layout() {
        let root = temp_root();
        let folder = create(&root).unwrap();
        assert!(matches!(folder, NexusFolder::Valid { .. }));

        let nexus = root.join(NEXUS_DIR_NAME);
        assert!(nexus.join("manifest.yaml").exists());
        assert!(nexus.join("README.md").exists());
        assert!(nexus.join("tasks").is_dir());
        assert!(nexus.join("anchors").is_dir());
        assert!(nexus.join("anchors/index.yaml").exists());
        assert!(nexus.join("docs").is_dir());
        assert!(nexus.join("planning").is_dir());
        assert!(nexus.join("planning/milestones.yaml").exists());
        assert!(nexus.join("planning/dependencies.yaml").exists());
        assert!(nexus.join("categories.yaml").exists());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_create_already_exists() {
        let root = temp_root();
        create(&root).unwrap();
        let err = create(&root).unwrap_err();
        assert!(matches!(err, CreateError::AlreadyExists));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_open_roundtrip() {
        let root = temp_root();
        create(&root).unwrap();
        let folder = open(&root).unwrap();
        match folder {
            NexusFolder::Valid { manifest, .. } => {
                assert_eq!(manifest.schema_version, CURRENT_SCHEMA_VERSION);
                assert!(manifest.folder_name_locked);
                assert_eq!(manifest.generator.name, "Nexus");
            }
            _ => panic!("Expected Valid folder"),
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_open_not_found() {
        let root = temp_root();
        let err = open(&root).unwrap_err();
        assert!(matches!(err, OpenError::NotFound));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_open_future_version() {
        let root = temp_root();
        create(&root).unwrap();

        let manifest_path = root.join(NEXUS_DIR_NAME).join("manifest.yaml");
        let mut content: Manifest =
            serde_yaml::from_str(&fs::read_to_string(&manifest_path).unwrap()).unwrap();
        content.schema_version = 999;
        fs::write(&manifest_path, serde_yaml::to_string(&content).unwrap()).unwrap();

        let err = open(&root).unwrap_err();
        match err {
            OpenError::FutureVersion {
                manifest_version,
                current_version,
            } => {
                assert_eq!(manifest_version, 999);
                assert_eq!(current_version, CURRENT_SCHEMA_VERSION);
            }
            _ => panic!("Expected FutureVersion error"),
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_open_needs_migration() {
        let root = temp_root();
        create(&root).unwrap();

        let manifest_path = root.join(NEXUS_DIR_NAME).join("manifest.yaml");
        let mut content: Manifest =
            serde_yaml::from_str(&fs::read_to_string(&manifest_path).unwrap()).unwrap();
        content.schema_version = 0;
        fs::write(&manifest_path, serde_yaml::to_string(&content).unwrap()).unwrap();

        let folder = open(&root).unwrap();
        match folder {
            NexusFolder::NeedsMigration {
                from_version,
                to_version,
                ..
            } => {
                assert_eq!(from_version, 0);
                assert_eq!(to_version, CURRENT_SCHEMA_VERSION);
            }
            other => panic!("Expected NeedsMigration, got {:?}", other),
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_manifest_serde_roundtrip() {
        let manifest = Manifest {
            schema_version: 1,
            generator: GeneratorInfo {
                name: "Nexus".to_string(),
                version: "0.1.0".to_string(),
            },
            created_at: "2026-07-16T12:00:00Z".to_string(),
            last_written_at: "2026-07-16T12:00:00Z".to_string(),
            folder_name_locked: true,
        };

        let yaml = serde_yaml::to_string(&manifest).unwrap();
        let deserialized: Manifest = serde_yaml::from_str(&yaml).unwrap();
        assert_eq!(manifest, deserialized);
    }

    #[test]
    fn test_generate_readme_contains_version() {
        let readme = generate_readme(1);
        assert!(readme.contains("v1"));
        assert!(readme.contains("Nexus"));
        assert!(readme.contains(env!("CARGO_PKG_VERSION")));
    }

    #[test]
    fn test_create_folder_name_locked() {
        let root = temp_root();
        create(&root).unwrap();

        let content = fs::read_to_string(root.join(NEXUS_DIR_NAME).join("manifest.yaml")).unwrap();
        assert!(content.contains("folderNameLocked: true"));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_manifest_camelcase_fields() {
        let yaml = r#"
schemaVersion: 1
generator:
  name: "Nexus"
  version: "0.1.0"
createdAt: "2026-07-16T12:00:00Z"
lastWrittenAt: "2026-07-16T12:00:00Z"
folderNameLocked: true
"#;
        let manifest: Manifest = serde_yaml::from_str(yaml).unwrap();
        assert_eq!(manifest.schema_version, 1);
        assert_eq!(manifest.generator.name, "Nexus");
        assert_eq!(manifest.created_at, "2026-07-16T12:00:00Z");
        assert!(manifest.folder_name_locked);
    }
}
