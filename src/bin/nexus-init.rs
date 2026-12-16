//! `nexus-init [project-root]` creates an empty, current-version `.nexus/` folder
//! (manifest, agent README, JSON schemas, item directories) in an existing
//! folder. Refuses to touch an existing `.nexus/`.

use nexus_core::nexus_folder::{create, CreateError};
use std::path::PathBuf;

const USAGE: &str = "Usage: nexus-init [project-root]\n\nCreates .nexus/ in an existing folder (default: the current folder).";

fn main() {
    let mut root: Option<PathBuf> = None;
    // `args_os`: a path does not have to be valid UTF-8.
    for arg in std::env::args_os().skip(1) {
        match arg.to_str() {
            Some("-h" | "--help") => {
                println!("{USAGE}");
                return;
            }
            Some("-V" | "--version") => {
                println!("nexus-init {}", env!("CARGO_PKG_VERSION"));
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
    // Never create the project folder itself: a typo would silently make a new one.
    if !root.is_dir() {
        eprintln!("{} is not an existing folder", root.display());
        std::process::exit(2);
    }
    match create(&root) {
        Ok(_) => println!("Created {}", root.join(".nexus").display()),
        Err(CreateError::AlreadyExists) => {
            eprintln!("{} already has a .nexus folder; nothing changed", root.display());
            std::process::exit(1);
        }
        Err(CreateError::IoError(e)) => {
            eprintln!("Failed to create .nexus: {}", e);
            // Don't leave a half-made folder that later runs would mistake for a real one.
            let nexus = root.join(".nexus");
            if !nexus.join("manifest.yaml").exists() {
                let _ = std::fs::remove_dir_all(&nexus);
            }
            std::process::exit(2);
        }
    }
}
