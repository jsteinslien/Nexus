//! Nexus core: the `.nexus/` data model, validation, code anchoring, project
//! operations and the file watcher. The GUI (`main.rs` and `gui/`) and the
//! `nexus-validate` / `nexus-init` command-line tools are built on top of it.

extern crate gpui_kit as gpui;

pub mod context;
pub mod doclinks;
pub mod gui;
pub mod items;
pub mod nexus_folder;
pub mod plan;
pub mod project;
pub mod store;
pub mod structure;
pub mod task;
pub mod tree_sitter;
pub mod watcher;
