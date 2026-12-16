use std::fs;
use std::path::Path;

use crate::tree_sitter;
use crate::watcher::ScanFilter;

/// Top-level structural summary of an entire project.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ProjectStructure {
    pub root_path: String,
    pub directories: Vec<DirectorySummary>,
}

/// One directory within the project.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct DirectorySummary {
    pub path: String,
    pub name: String,
    pub files: Vec<FileSummary>,
    pub subdirectories: Vec<DirectorySummary>,
}

/// One source file with its top-level declarations.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct FileSummary {
    pub path: String,
    pub name: String,
    pub language: String,
    pub declarations: Vec<DeclarationInfo>,
}

/// A single top-level declaration (function, class, struct, etc.).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct DeclarationInfo {
    pub name: Option<String>,
    pub node_type: String,
    pub start_line: usize,
    pub end_line: usize,
}

/// Files larger than this are listed but not parsed for declarations.
const MAX_PARSE_BYTES: u64 = 1024 * 1024;
/// Stop listing after this many files, so a huge monorepo can't stall the scan.
pub const MAX_FILES: usize = 20_000;

/// Minified bundles and lock files are generated output, not something to read.
fn is_generated_file(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".min.js") || lower.ends_with(".min.css") || lower.ends_with(".map") || lower.ends_with(".lock")
        || lower == "package-lock.json"
}

/// Short label for a file's type: the language for parsed source, else the extension.
fn file_label(path: &Path, lang: tree_sitter::SupportedLanguage) -> String {
    if lang != tree_sitter::SupportedLanguage::Unknown {
        return lang.to_string();
    }
    path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_else(|| "file".to_string())
}

/// The `#define FOO_H` of an `#ifndef FOO_H` include guard: boilerplate, not a
/// declaration worth listing (it can still be anchored by selecting it).
fn is_include_guard(node: &::tree_sitter::Node, content: &str) -> bool {
    let text = |n: ::tree_sitter::Node| content.get(n.byte_range());
    node.kind() == "preproc_def"
        && node.child_by_field_name("value").is_none()
        && node.parent().is_some_and(|p| {
            p.kind() == "preproc_ifdef"
                && p.child_by_field_name("name").and_then(text).is_some()
                && p.child_by_field_name("name").and_then(text) == node.child_by_field_name("name").and_then(text)
        })
}

fn extract_declarations(
    content: &str,
    lang: tree_sitter::SupportedLanguage,
    file_path: &std::path::Path,
) -> Vec<DeclarationInfo> {
    let lang_enum = match lang.language(Some(file_path)) {
        Some(l) => l,
        None => return Vec::new(),
    };

    let mut parser = ::tree_sitter::Parser::new();
    if parser.set_language(&lang_enum).is_err() {
        return Vec::new();
    }

    let tree = match parser.parse(content, None) {
        Some(t) => t,
        None => return Vec::new(),
    };

    // Top-level declarations, looking through the wrappers JavaScript,
    // TypeScript and Python put around them: `export ...`, `const a = ...,
    // b = ...`, decorators. `anchor_target` decides what counts, so the list
    // shows exactly what a task can be anchored to.
    let root = tree.root_node();
    let mut declarations = Vec::new();
    let mut stack: Vec<::tree_sitter::Node> = Vec::new();
    let mut cursor = root.walk();
    for child in root.children(&mut cursor) {
        stack.push(child);
    }
    stack.reverse();
    while let Some(node) = stack.pop() {
        // Python definitions under `if TYPE_CHECKING:`, `try: ... except ImportError:`,
        // `if __name__ == "__main__":` at module level.
        if lang == tree_sitter::SupportedLanguage::Python
            && matches!(
                node.kind(),
                "if_statement" | "elif_clause" | "else_clause" | "try_statement" | "except_clause" | "except_group_clause"
                    | "finally_clause" | "with_statement" | "block"
            )
        {
            let mut c = node.walk();
            let mut children: Vec<_> = node.named_children(&mut c).collect();
            children.reverse();
            stack.extend(children);
            continue;
        }
        match node.kind() {
            "export_statement" | "lexical_declaration" | "variable_declaration" | "expression_statement" | "decorated_definition" | "ambient_declaration" => {
                let mut c = node.walk();
                let mut children: Vec<_> = node.named_children(&mut c).collect();
                children.reverse();
                stack.extend(children);
                continue;
            }
            // C/C++ wrappers: include guards and conditionals, `extern "C" { ... }`.
            "preproc_ifdef" | "preproc_if" | "preproc_else" | "preproc_elif" | "preproc_elifdef" | "linkage_specification" | "declaration_list" => {
                let mut c = node.walk();
                let mut children: Vec<_> = node.named_children(&mut c).collect();
                children.reverse();
                stack.extend(children);
                continue;
            }
            _ => {}
        }
        // Most C++ code lives in namespaces: list a namespace's members after it
        // (anonymous namespaces are not listed themselves, only their members).
        if node.kind() == "namespace_definition" {
            if let Some(body) = node.child_by_field_name("body") {
                let mut c = body.walk();
                let mut children: Vec<_> = body.named_children(&mut c).collect();
                children.reverse();
                stack.extend(children);
            }
        }
        if is_include_guard(&node, content) {
            continue;
        }
        let Some(target) = tree_sitter::anchor_target(&tree, node.start_byte()..node.end_byte(), content) else { continue };
        if target.id() != node.id() && target.parent().map(|p| p.id()) != Some(node.id()) {
            continue;
        }
        let shown = if target.id() == node.id() { node } else { target };
        declarations.push(DeclarationInfo {
            name: tree_sitter::declaration_name(&shown, content),
            node_type: shown.kind().to_string(),
            start_line: shown.start_position().row + 1,
            end_line: shown.end_position().row + 1,
        });
    }

    declarations
}

/// Walks `dir_path`. Unreadable entries are skipped at every level (a
/// permission problem in one folder never hides the rest of the project).
fn scan_directory(dir_path: &Path, root_path: &Path, filter: &ScanFilter, budget: &mut usize) -> DirectorySummary {
    let name = dir_path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    // Repo-relative with forward slashes: the form every other path in Nexus uses.
    let relative = dir_path
        .strip_prefix(root_path)
        .unwrap_or(dir_path)
        .to_string_lossy()
        .replace('\\', "/");

    let mut files = Vec::new();
    let mut subdirectories = Vec::new();

    let mut entries: Vec<fs::DirEntry> = match fs::read_dir(dir_path) {
        Ok(rd) => rd.flatten().collect(),
        Err(_) => Vec::new(),
    };
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        if *budget == 0 {
            break;
        }
        let entry_path = entry.path();
        let Ok(file_type) = entry.file_type() else { continue };
        let entry_name = entry.file_name().to_string_lossy().to_string();

        if file_type.is_dir() {
            if entry_name == ".nexus" || filter.skip(&entry_path, true) {
                continue;
            }
            let sub = scan_directory(&entry_path, root_path, filter, budget);
            if !sub.files.is_empty() || !sub.subdirectories.is_empty() {
                subdirectories.push(sub);
            }
        } else if file_type.is_file() {
            if entry_name.starts_with('.') || is_generated_file(&entry_name) || filter.skip(&entry_path, false) {
                continue;
            }
            *budget -= 1;
            let lang = tree_sitter::SupportedLanguage::from_path(&entry_path);
            let small = entry.metadata().map(|m| m.len() <= MAX_PARSE_BYTES).unwrap_or(false);
            let declarations = if lang != tree_sitter::SupportedLanguage::Unknown && small {
                match fs::read_to_string(&entry_path) {
                    Ok(content) => extract_declarations(&content, lang, &entry_path),
                    Err(_) => Vec::new(),
                }
            } else {
                Vec::new()
            };
            let path = entry_path
                .strip_prefix(root_path)
                .unwrap_or(&entry_path)
                .to_string_lossy()
                .replace('\\', "/");
            files.push(FileSummary {
                path,
                name: entry_name,
                language: file_label(&entry_path, lang),
                declarations,
            });
        }
    }

    DirectorySummary {
        path: relative,
        name,
        files,
        subdirectories,
    }
}

pub fn build_project_structure(project_path: &str) -> Result<ProjectStructure, String> {
    let root = Path::new(project_path);
    if !root.exists() {
        return Err("Project path does not exist".to_string());
    }

    let root_canonical = root.canonicalize().map_err(|e| e.to_string())?;
    if !root_canonical.is_dir() {
        return Err("Project path is not a folder".to_string());
    }
    let filter = ScanFilter::new(&root_canonical);
    let mut budget = MAX_FILES;
    let directories = vec![scan_directory(&root_canonical, &root_canonical, &filter, &mut budget)];

    Ok(ProjectStructure {
        root_path: root_canonical.to_string_lossy().to_string(),
        directories,
    })
}
