//! `nexus-validate [--json] [project-root]`
//!
//! Loads `<project-root>/.nexus/` and reports an unusable manifest, invalid
//! files, id clashes, dangling references and malformed links. Exit code 1 if
//! anything is an error (warnings alone exit 0), 2 for usage errors. Intended
//! for coding agents and CI.

use nexus_core::items::LoadError;
use nexus_core::nexus_folder::{self, NexusFolder, OpenError};
use nexus_core::store::{load_project_data, Severity};
use std::path::PathBuf;

const USAGE: &str = "Usage: nexus-validate [--json] [project-root]\n\nChecks .nexus/ (default: in the current folder). Exit 1 on errors.";

fn main() {
    let mut json = false;
    let mut root: Option<PathBuf> = None;
    for arg in std::env::args_os().skip(1) {
        match arg.to_str() {
            Some("--json") => json = true,
            Some("-h" | "--help") => {
                println!("{USAGE}");
                return;
            }
            Some("-V" | "--version") => {
                println!("nexus-validate {}", env!("CARGO_PKG_VERSION"));
                return;
            }
            Some(flag) if flag.starts_with('-') => {
                eprintln!("Unknown option {flag}\n\n{USAGE}");
                std::process::exit(2);
            }
            _ if root.is_some() => {
                eprintln!("Expected at most one project folder\n\n{USAGE}");
                std::process::exit(2);
            }
            _ => root = Some(PathBuf::from(arg)),
        }
    }
    let root = root.unwrap_or_else(|| PathBuf::from("."));

    if !root.join(".nexus").is_dir() {
        eprintln!("No .nexus/ folder found in {}", root.display());
        std::process::exit(2);
    }

    let mut data = load_project_data(&root);

    // The app refuses to open a folder without a usable manifest, so that is an error here too.
    let manifest_problem = match nexus_folder::open(&root) {
        Ok(NexusFolder::Valid { .. }) => None,
        Ok(NexusFolder::NeedsMigration { from_version, to_version, .. }) => Some(format!(
            "format v{from_version} is older than v{to_version}; open the project in Nexus to upgrade it"
        )),
        Ok(NexusFolder::FutureVersion { manifest_version, current_version, .. })
        | Err(OpenError::FutureVersion { manifest_version, current_version }) => Some(format!(
            "format v{manifest_version} is newer than this nexus-validate supports (v{current_version})"
        )),
        Err(OpenError::NotFound) => Some("missing".to_string()),
        Err(OpenError::InvalidManifest(e)) | Err(OpenError::IoError(e)) => Some(e),
    };
    if let Some(message) = manifest_problem {
        data.load_errors.insert(0, LoadError { file: ".nexus/manifest.yaml".to_string(), message });
    }

    if json {
        println!("{}", serde_json::to_string_pretty(&data).unwrap_or_default());
    } else {
        for e in &data.load_errors {
            println!("error   {}: {}", e.file, e.message);
        }
        for i in &data.issues {
            let level = match i.severity {
                Severity::Error => "error  ",
                Severity::Warning => "warning",
            };
            println!("{} {} {}: {}", level, i.entity, i.id, i.message);
        }
        let warnings = data
            .issues
            .iter()
            .filter(|i| i.severity == Severity::Warning)
            .count();
        println!(
            "{} tasks, {} features, {} roadmap items; {} errors, {} warnings",
            data.tasks.len(),
            data.features.len(),
            data.roadmap.len(),
            data.error_count(),
            warnings
        );
    }

    if data.error_count() > 0 {
        std::process::exit(1);
    }
}
