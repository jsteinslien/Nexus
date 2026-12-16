//! Nexus: a local, Git-native command center for a repository.
//!
//! `nexus [--no-restore] [project-folder]`

const USAGE: &str = "Usage: nexus [--no-restore] [project-folder]

Opens the folder (or, without one, the last project you had open).
  --no-restore   start on the project screen instead of reopening the last project
  -V, --version  print the version";

fn main() {
    let mut options = nexus_core::gui::StartOptions::default();
    for arg in std::env::args_os().skip(1) {
        match arg.to_str() {
            Some("-h" | "--help") => {
                println!("{USAGE}");
                return;
            }
            Some("-V" | "--version") => {
                println!("nexus {}", env!("CARGO_PKG_VERSION"));
                return;
            }
            Some("--no-restore") => options.no_restore = true,
            Some(flag) if flag.starts_with('-') => {
                eprintln!("Unknown option {flag}\n\n{USAGE}");
                std::process::exit(2);
            }
            _ => options.open = Some(std::path::PathBuf::from(arg).to_string_lossy().to_string()),
        }
    }
    nexus_core::gui::run(options)
}
