//! "Copy context": builds a Markdown brief for one item — its fields, its place
//! in the plan, related items, linked docs (or just the linked section) and code
//! snippets — meant to be pasted into a coding agent.

use crate::doclinks::{markdown_section, percent_decode};
use crate::items::{Link, LinkType};
use crate::plan::{status_label, Item};
use crate::project;
use crate::store::ProjectData;
use crate::task::TaskAnchor;
use crate::tree_sitter::AnchorResolution;

const MAX_DOC_CHARS: usize = 12_000;
const MAX_SNIPPET_LINES: usize = 120;

fn fence_lang(path: &str) -> &'static str {
    match path.rsplit('.').next().unwrap_or("").to_lowercase().as_str() {
        "ts" | "mts" | "cts" => "ts",
        "tsx" => "tsx",
        "js" | "mjs" | "cjs" => "js",
        "jsx" => "jsx",
        "py" | "pyw" | "pyi" => "python",
        "rs" => "rust",
        "c" => "c",
        "h" | "cc" | "cpp" | "cxx" | "c++" | "hh" | "hpp" | "hxx" | "h++" | "ipp" | "tpp" | "inl" => "cpp",
        "json" => "json",
        "css" => "css",
        "html" => "html",
        "md" => "markdown",
        "sql" => "sql",
        "sh" => "bash",
        "yaml" | "yml" => "yaml",
        _ => "",
    }
}

fn fenced(path: &str, text: &str) -> String {
    // The fence must be longer than any backtick run inside the snippet,
    // otherwise the snippet would end the code block early.
    let longest_run = text.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat(longest_run.max(2) + 1);
    format!("{fence}{}\n{}\n{fence}", fence_lang(path), text.trim_end_matches('\n'))
}

fn cap_lines(text: &str, max: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() <= max {
        return text.to_string();
    }
    format!("{}\n… ({} more lines)", lines[..max].join("\n"), lines.len() - max)
}

fn truncate_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let cut: String = text.chars().take(max).collect();
    format!("{cut}\n… (truncated)")
}

fn describe_link(root: &str, link: &Link) -> Option<(bool, String)> {
    // returns (is_doc, text)
    match link.link_type {
        LinkType::Doc => {
            let path = link.path.as_deref()?;
            let (file, fragment) = match path.split_once('#') {
                Some((f, frag)) => (f, Some(frag)),
                None => (path, None),
            };
            let file = percent_decode(file);
            let file = file.as_str();
            let note = link.note.as_deref().map(|n| format!(" — {n}")).unwrap_or_default();
            let Ok(content) = project::read_file_at(root, file) else {
                return Some((true, format!("- {path} (file not found)")));
            };
            let (body, extra) = match fragment {
                Some(frag) => match markdown_section(&content, frag) {
                    Some(section) => (section, String::new()),
                    None => (content, format!(" (heading \"{frag}\" not found; whole file)")),
                },
                None => (content, String::new()),
            };
            Some((true, format!("### {path}{extra}{note}\n\n{}", truncate_chars(&body, MAX_DOC_CHARS))))
        }
        LinkType::File => {
            let path = link.path.as_deref()?;
            let note = link.note.as_deref().map(|n| format!(" — {n}")).unwrap_or_default();
            let Ok(content) = project::read_file_at(root, path) else {
                return Some((false, format!("- {path} (file not found)")));
            };
            match link.start_line {
                Some(start) if start >= 1 => {
                    let lines: Vec<&str> = content.lines().collect();
                    let from = (start as usize - 1).min(lines.len());
                    let to = link
                        .end_line
                        .map(|e| e as usize)
                        .unwrap_or(from + MAX_SNIPPET_LINES)
                        .clamp(from, lines.len());
                    let range = link.end_line.map(|e| format!("-{e}")).unwrap_or_default();
                    Some((
                        false,
                        format!(
                            "### {path}:{start}{range}{note}\n\n{}",
                            fenced(path, &cap_lines(&lines[from..to].join("\n"), MAX_SNIPPET_LINES))
                        ),
                    ))
                }
                _ => Some((false, format!("- `{path}`{note}"))),
            }
        }
        LinkType::Url => link
            .url
            .as_deref()
            .map(|u| (false, format!("- {u}{}", link.note.as_deref().map(|n| format!(" — {n}")).unwrap_or_default()))),
        _ => None,
    }
}

fn describe_anchor(root: &str, anchor: &TaskAnchor) -> String {
    let name = match anchor.extra.get("node_name").and_then(|v| v.as_str()) {
        Some(n) => {
            let ty = anchor.extra.get("node_type").and_then(|v| v.as_str()).unwrap_or("");
            format!("{ty} {n}").trim().to_string()
        }
        None => anchor.file_path.clone(),
    };
    let head = format!("### {} — {}", anchor.file_path, name);
    match project::resolve_anchor(root, anchor.clone()) {
        Ok(AnchorResolution::Resolved { start_byte, end_byte }) => {
            match project::read_file_at(root, &anchor.file_path) {
                Ok(content) if content.is_char_boundary(start_byte) && content.is_char_boundary(end_byte.min(content.len())) => {
                    let end = end_byte.min(content.len());
                    let line = content[..start_byte].matches('\n').count() + 1;
                    format!(
                        "### {}:{} — {}\n\n{}",
                        anchor.file_path,
                        line,
                        name,
                        fenced(&anchor.file_path, &cap_lines(&content[start_byte..end], MAX_SNIPPET_LINES))
                    )
                }
                Ok(_) => format!("{head}\n\n(could not read code)"),
                Err(_) => format!("{head}\n\n(file not found)"),
            }
        }
        Ok(AnchorResolution::Orphaned) => {
            format!("{head}\n\n(anchor could not be resolved; the code was moved or removed)")
        }
        Err(_) => format!("{head}\n\n(could not read code)"),
    }
}

fn item_line(kind: &str, id: &str, title: &str, status: &str, summary: &str) -> String {
    let tail = if summary.is_empty() { String::new() } else { format!(": {summary}") };
    format!("- [{kind}] {title} ({}) — `{id}`{tail}", status_label(status))
}

fn line_for(item: &Item) -> String {
    let kind = match item {
        Item::Task(t) => t.kind.as_str(),
        Item::Feature(_) => "feature",
        Item::Roadmap(_) => "roadmap",
    };
    item_line(kind, item.id(), item.title(), item.status(), item.summary())
}

pub fn build_context(project_path: &str, item: &Item, data: &ProjectData) -> String {
    let mut out: Vec<String> = Vec::new();
    let heading_kind = match item {
        Item::Task(t) => t.kind.clone(),
        Item::Feature(_) => "feature".to_string(),
        Item::Roadmap(r) => r.kind.clone(),
    };
    out.push(format!("# {}: {}", heading_kind, item.title()));

    let mut meta = vec![format!("- **ID:** `{}`", item.id()), format!("- **Status:** {}", status_label(item.status()))];
    if !item.priority().is_empty() {
        meta.push(format!("- **Priority:** {}", item.priority()));
    }
    if !item.labels().is_empty() {
        meta.push(format!("- **Labels:** {}", item.labels().join(", ")));
    }
    for (k, v) in item.fields() {
        if !v.is_empty() {
            meta.push(format!("- **{k}:** {v}"));
        }
    }
    out.push(meta.join("\n"));

    if !item.summary().is_empty() {
        out.push(format!("## Summary\n\n{}", item.summary()));
    }
    if !item.body().trim().is_empty() {
        out.push(format!("## Details\n\n{}", item.body().trim()));
    }

    // Place in the plan.
    let mut plan: Vec<String> = Vec::new();
    match item {
        Item::Task(t) => {
            if let Some(f) = t.feature_id.as_deref().and_then(|id| data.features.iter().find(|f| f.id == id)) {
                plan.push(line_for(&Item::Feature(f.clone())));
                if let Some(r) = f.roadmap_id.as_deref().and_then(|id| data.roadmap.iter().find(|r| r.id == id)) {
                    plan.push(line_for(&Item::Roadmap(r.clone())));
                }
            }
            if let Some(p) = t.parent_id.as_deref().and_then(|id| data.tasks.iter().find(|x| x.id == id)) {
                plan.push(format!("Parent: {}", &line_for(&Item::Task(p.clone()))[2..]));
            }
            for id in &t.blocks {
                if let Some(b) = data.tasks.iter().find(|x| &x.id == id) {
                    plan.push(format!("Blocks: {}", &line_for(&Item::Task(b.clone()))[2..]));
                }
            }
            for b in data.blocked_by(&t.id) {
                plan.push(format!("Blocked by: {}", &line_for(&Item::Task(b.clone()))[2..]));
            }
        }
        Item::Feature(f) => {
            if let Some(r) = f.roadmap_id.as_deref().and_then(|id| data.roadmap.iter().find(|r| r.id == id)) {
                plan.push(line_for(&Item::Roadmap(r.clone())));
            }
            for id in &f.depends_on {
                if let Some(d) = data.features.iter().find(|x| &x.id == id) {
                    plan.push(format!("Depends on: {}", &line_for(&Item::Feature(d.clone()))[2..]));
                }
            }
        }
        Item::Roadmap(_) => {}
    }
    if !plan.is_empty() {
        out.push(format!("## Where this fits\n\n{}", plan.join("\n")));
    }

    match item {
        Item::Feature(f) => {
            let tasks = data.feature_tasks(&f.id);
            if !tasks.is_empty() {
                let lines: Vec<String> = tasks.iter().map(|t| line_for(&Item::Task((*t).clone()))).collect();
                out.push(format!("## Tasks\n\n{}", lines.join("\n")));
            }
        }
        Item::Roadmap(r) => {
            let members = data.roadmap_features(&r.id);
            if !members.is_empty() {
                let lines: Vec<String> = members.iter().map(|f| line_for(&Item::Feature((*f).clone()))).collect();
                out.push(format!("## Features\n\n{}", lines.join("\n")));
            }
        }
        Item::Task(_) => {}
    }

    // Linked items.
    let related: Vec<String> = item
        .links()
        .iter()
        .filter(|l| l.link_type == LinkType::Item)
        .filter_map(|l| l.item_id.as_deref())
        .filter_map(|id| data.find(id))
        .map(|i| line_for(&i))
        .collect();
    if !related.is_empty() {
        out.push(format!("## Related items\n\n{}", related.join("\n")));
    }

    // Docs and code.
    let described: Vec<(bool, String)> = item.links().iter().filter_map(|l| describe_link(project_path, l)).collect();
    let docs: Vec<&str> = described.iter().filter(|(d, _)| *d).map(|(_, t)| t.as_str()).collect();
    let files: Vec<&str> = described.iter().filter(|(d, _)| !*d).map(|(_, t)| t.as_str()).collect();
    if !docs.is_empty() {
        out.push(format!("## Documentation\n\n{}", docs.join("\n\n")));
    }
    let mut code: Vec<String> = Vec::new();
    if let Item::Task(t) = item {
        if let Some(a) = &t.anchor {
            code.push(describe_anchor(project_path, a));
        }
    }
    for l in item.links() {
        if l.link_type == LinkType::Code {
            if let Some(a) = &l.anchor {
                code.push(describe_anchor(project_path, a));
            }
        }
    }
    code.extend(files.iter().map(|s| s.to_string()));
    if !code.is_empty() {
        out.push(format!("## Code\n\n{}", code.join("\n\n")));
    }

    format!("{}\n", out.join("\n\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::{new_feature, new_roadmap_item, new_task};

    fn temp_project(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("nexus_ctx_{}_{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("docs")).unwrap();
        std::fs::create_dir_all(dir.join("src")).unwrap();
        dir
    }

    #[test]
    fn context_includes_plan_doc_section_and_code_range() {
        let root = temp_project("full");
        std::fs::write(root.join("docs/spec.md"), "# Spec\n\n## Auth\n\nLogin flow.\n\n## Billing\n\nLater.\n").unwrap();
        std::fs::write(root.join("src/a.ts"), "line1\nline2\nline3\nline4\n").unwrap();

        let r = new_roadmap_item("phase-1", "Phase 1", 10);
        let mut f = new_feature("accounts", "User accounts");
        f.roadmap_id = Some("phase-1".into());
        let mut t = new_task("iss-01", "Validate login");
        t.feature_id = Some("accounts".into());
        t.summary = "Run checks".into();
        t.body = "Details **here**".into();
        t.links = serde_json::from_str(
            r#"[{"type":"doc","path":"docs/spec.md#auth"},
                {"type":"file","path":"src/a.ts","start_line":2,"end_line":3},
                {"type":"item","item_id":"accounts"},
                {"type":"doc","path":"docs/missing.md"}]"#,
        )
        .unwrap();
        let data = ProjectData { tasks: vec![t.clone()], features: vec![f], roadmap: vec![r], load_errors: vec![], issues: vec![] };

        let text = build_context(root.to_str().unwrap(), &Item::Task(t), &data);
        assert!(text.starts_with("# task: Validate login"));
        assert!(text.contains("## Where this fits") && text.contains("Phase 1"));
        assert!(text.contains("Login flow.") && !text.contains("Later."), "only the linked section");
        assert!(text.contains("```ts\nline2\nline3\n```"));
        assert!(text.contains("docs/missing.md (file not found)"));
        assert!(text.contains("## Related items"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn snippets_containing_fences_stay_inside_their_block() {
        let text = fenced("a.md", "before\n````\ninside\n````\nafter");
        assert!(text.starts_with("`````markdown\n") && text.ends_with("\n`````"), "{text}");
        assert!(fenced("a.rs", "let x = 1;").starts_with("```rust\n"));
    }

    #[test]
    fn every_anchoring_extension_is_highlighted_and_fenced() {
        use crate::tree_sitter::SupportedLanguage;
        let extensions = [
            "js", "jsx", "mjs", "cjs", "ts", "tsx", "mts", "cts", "py", "pyw", "pyi", "rs", "c", "h", "cc", "cpp", "cxx",
            "c++", "hh", "hpp", "hxx", "h++", "ipp", "tpp", "inl",
        ];
        for ext in extensions {
            let file = format!("src/a.{ext}");
            assert_ne!(SupportedLanguage::from_path(std::path::Path::new(&file)), SupportedLanguage::Unknown, "{file}");
            assert!(!crate::gui::state::highlight_token(&file).is_empty(), "no highlighting for {file}");
            assert!(!fence_lang(&file).is_empty(), "no fence language for {file}");
        }
    }

    #[test]
    fn feature_context_lists_its_tasks() {
        let root = temp_project("feature");
        let f = new_feature("f", "Feature");
        let mut t = new_task("t", "Child");
        t.feature_id = Some("f".into());
        let data = ProjectData { tasks: vec![t], features: vec![f.clone()], roadmap: vec![], load_errors: vec![], issues: vec![] };
        let text = build_context(root.to_str().unwrap(), &Item::Feature(f), &data);
        assert!(text.contains("## Tasks") && text.contains("Child"));
        let _ = std::fs::remove_dir_all(&root);
    }
}
