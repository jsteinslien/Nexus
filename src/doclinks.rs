//! Markdown helpers for the Docs view and Copy context: GitHub-style heading
//! slugs, heading sections, heading lists and relative-link resolution.

/// GitHub-style heading slug: lowercase, punctuation dropped, each space becomes one `-`.
pub fn heading_slug(text: &str) -> String {
    text.trim()
        .to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric() || c.is_whitespace() || *c == '_' || *c == '-')
        .map(|c| if c.is_whitespace() { '-' } else { c })
        .collect()
}

/// Hands out GitHub-style unique slugs: the first "Setup" heading is `setup`,
/// the next ones `setup-1`, `setup-2`, ... (same algorithm as github-slugger).
#[derive(Debug, Default)]
pub struct Slugger {
    seen: std::collections::HashMap<String, usize>,
}

impl Slugger {
    pub fn slug(&mut self, heading_text: &str) -> String {
        let base = heading_slug(heading_text);
        let mut slug = base.clone();
        while self.seen.contains_key(&slug) {
            let count = self.seen.get_mut(&base).map(|c| {
                *c += 1;
                *c
            });
            slug = format!("{}-{}", base, count.unwrap_or(1));
        }
        self.seen.insert(slug.clone(), 0);
        slug
    }
}

/// Turns a link fragment into the form slugs are compared in: percent-decoded
/// (`caf%C3%A9` -> `café`) and lowercased.
pub fn normalize_fragment(fragment: &str) -> String {
    percent_decode(fragment).to_lowercase()
}

/// Decodes `%XX` escapes (as produced by Markdown links to non-ASCII headings
/// or paths with spaces). Invalid escapes and invalid UTF-8 are kept as-is.
pub fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok();
            if let Some(b) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(b);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| text.to_string())
}

#[derive(Debug, Clone, PartialEq)]
pub struct Heading {
    pub level: usize,
    pub text: String,
    /// Unique within the document (`-1`, `-2` suffixes for repeats, like GitHub).
    pub slug: String,
    /// 0-based line index in the source where the heading starts.
    pub line: usize,
}

/// Up to three leading spaces are allowed before block syntax (CommonMark).
fn strip_indent(line: &str) -> Option<&str> {
    let spaces = line.len() - line.trim_start_matches(' ').len();
    (spaces <= 3).then(|| &line[spaces..])
}

/// `## Title ##` -> (2, "Title"). `None` if the line is not an ATX heading.
fn atx_heading(line: &str) -> Option<(usize, String)> {
    let rest = strip_indent(line)?;
    let level = rest.bytes().take_while(|b| *b == b'#').count();
    if !(1..=6).contains(&level) {
        return None;
    }
    let after = &rest[level..];
    // "#" alone is an empty heading; otherwise a space or tab must follow.
    if !(after.is_empty() || after.starts_with(' ') || after.starts_with('\t')) {
        return None;
    }
    let mut text = after.trim();
    // An optional closing run of '#' counts only when preceded by a space
    // (or when it is all there is): "## C#" keeps its '#'.
    let without_closing = text.trim_end_matches('#');
    if without_closing.is_empty() {
        text = "";
    } else if without_closing.ends_with(' ') || without_closing.ends_with('\t') {
        text = without_closing.trim_end();
    }
    Some((level, text.to_string()))
}

/// Setext underline: `===` (level 1) or `---` (level 2).
fn setext_level(line: &str) -> Option<usize> {
    let t = strip_indent(line)?.trim_end();
    if !t.is_empty() && t.bytes().all(|b| b == b'=') {
        Some(1)
    } else if !t.is_empty() && t.bytes().all(|b| b == b'-') {
        Some(2)
    } else {
        None
    }
}

/// Lines that begin a list item, quote, table row or HTML block: such a line
/// is not paragraph text, so an underline below it does not make a heading.
fn starts_other_block(line: &str) -> bool {
    let t = line.trim_start();
    let bullet = ["- ", "* ", "+ "].iter().any(|b| t.starts_with(b)) || matches!(t, "-" | "*" | "+");
    let digits = t.bytes().take_while(|b| b.is_ascii_digit()).count();
    let ordered = digits > 0 && (t[digits..].starts_with(". ") || t[digits..].starts_with(") "));
    bullet || ordered || t.starts_with('>') || t.starts_with('|') || t.starts_with('<')
}

/// Fence opener/closer: (fence char, run length).
fn fence(line: &str) -> Option<(u8, usize)> {
    let t = strip_indent(line)?;
    let c = *t.as_bytes().first()?;
    if c != b'`' && c != b'~' {
        return None;
    }
    let run = t.bytes().take_while(|b| *b == c).count();
    (run >= 3).then_some((c, run))
}

/// ATX (`## Title`) and setext (`Title` + `---`) headings outside fenced code
/// blocks, in document order, with GitHub-style unique slugs. Works with LF
/// and CRLF line endings. (Headings inside block quotes or lists are not
/// included; they are not link targets in practice.)
pub fn headings(markdown: &str) -> Vec<Heading> {
    let lines: Vec<&str> = markdown.lines().collect();
    let mut out = Vec::new();
    let mut slugger = Slugger::default();
    // Open fence: its character and length. A fence closes only with the same
    // character and at least as many of them (CommonMark).
    let mut open_fence: Option<(u8, usize)> = None;
    // Start line of the paragraph a setext underline would turn into a heading.
    let mut paragraph_start: Option<usize> = None;

    // YAML front matter ("---" on the first line up to the next "---" or
    // "...") is metadata, not a paragraph plus a setext underline.
    let mut skip_until = 0;
    if lines.first().is_some_and(|l| l.trim_end() == "---") {
        if let Some(end) = lines.iter().skip(1).position(|l| matches!(l.trim_end(), "---" | "...")) {
            skip_until = end + 2;
        }
    }

    for (i, line) in lines.iter().enumerate().skip(skip_until) {
        if let Some((c, n)) = open_fence {
            if let Some((c2, n2)) = fence(line) {
                if c2 == c && n2 >= n && strip_indent(line).is_some_and(|t| t.trim_end().bytes().all(|b| b == c)) {
                    open_fence = None;
                }
            }
            continue;
        }
        if let Some(f) = fence(line) {
            open_fence = Some(f);
            paragraph_start = None;
            continue;
        }
        if let Some((level, text)) = atx_heading(line) {
            out.push(Heading { level, slug: slugger.slug(&text), text, line: i });
            paragraph_start = None;
            continue;
        }
        if let (Some(start), Some(level)) = (paragraph_start, setext_level(line)) {
            let text = lines[start..i].iter().map(|l| l.trim()).collect::<Vec<_>>().join(" ");
            out.push(Heading { level, slug: slugger.slug(&text), text, line: start });
            paragraph_start = None;
            continue;
        }
        if line.trim().is_empty() || starts_other_block(line) {
            // A "---" under a list item, quote or table row is a rule, not a heading.
            paragraph_start = None;
        } else if paragraph_start.is_none() && strip_indent(line).is_some() {
            paragraph_start = Some(i);
        }
    }
    out
}

/// The section under `fragment`: from that heading to the next heading of the
/// same or higher level. `fragment` may be percent-encoded and may use the
/// `-1`/`-2` suffixes GitHub gives repeated headings.
pub fn markdown_section(markdown: &str, fragment: &str) -> Option<String> {
    let all = headings(markdown);
    let wanted = normalize_fragment(fragment);
    let idx = all.iter().position(|h| h.slug == wanted)?;
    let start = all[idx].line;
    let level = all[idx].level;
    let end = all[idx + 1..]
        .iter()
        .find(|h| h.level <= level)
        .map(|h| h.line)
        .unwrap_or(usize::MAX);
    let lines: Vec<&str> = markdown.lines().collect();
    let end = end.min(lines.len());
    Some(lines[start..end].join("\n"))
}

/// The files a repo-relative link path may mean, most literal first: the path
/// as written (a folder can be called `C#`), without its `#fragment`, and that
/// percent-decoded (`my%20notes.md`).
pub fn link_path_candidates(path: &str) -> Vec<String> {
    let file = path.split('#').next().unwrap_or(path);
    let mut out = vec![path.to_string()];
    for candidate in [file.to_string(), percent_decode(file)] {
        if !candidate.is_empty() && !out.contains(&candidate) {
            out.push(candidate);
        }
    }
    out
}

/// The 1-based line of a GitHub-style source fragment: `L10`, `L10-L20`, `L10C3`.
pub fn line_fragment(fragment: &str) -> Option<usize> {
    let rest = fragment.strip_prefix(['L', 'l'])?;
    let digits = rest.bytes().take_while(|b| b.is_ascii_digit()).count();
    if !matches!(rest.as_bytes().get(digits), None | Some(b'-' | b'C')) {
        return None;
    }
    rest[..digits].parse().ok().filter(|n| *n > 0)
}

/// Resolves `href` (relative to the doc at `from`) to a repo-relative path,
/// dropping any `#fragment` and decoding `%20`-style escapes. A bare
/// `#fragment` resolves to `from` itself. `..` never climbs above the root.
pub fn resolve_doc_path(from: &str, href: &str) -> String {
    let path_part = percent_decode(href.split('#').next().unwrap_or(""));
    if path_part.is_empty() {
        return from.to_string();
    }
    let mut base: Vec<&str> = if path_part.starts_with('/') {
        Vec::new()
    } else {
        let mut parts: Vec<&str> = from.split('/').collect();
        parts.pop();
        parts
    };
    for seg in path_part.trim_start_matches('/').split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                base.pop();
            }
            other => base.push(other),
        }
    }
    base.join("/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs_match_github_style() {
        assert_eq!(heading_slug("Version 1.2 — Release Notes"), "version-12--release-notes");
        assert_eq!(heading_slug("  Auth  "), "auth");
        assert_eq!(heading_slug("UX-01 — One clear action"), "ux-01--one-clear-action");
        assert_eq!(heading_slug("E08 — Cases, mapping"), "e08--cases-mapping");
    }

    #[test]
    fn headings_skip_fenced_code() {
        let md = "# Top\n\n```\n# not a heading\n```\n\n## Sub\n";
        let h = headings(md);
        assert_eq!(h.iter().map(|x| x.slug.as_str()).collect::<Vec<_>>(), ["top", "sub"]);
        assert_eq!(h[1].line, 6);
    }

    #[test]
    fn section_extraction() {
        let md = "# Spec\n\nIntro\n\n## Auth\n\nLogin\n\n### Detail\n\nmore\n\n## Billing\n\nlater\n";
        let auth = markdown_section(md, "auth").unwrap();
        assert!(auth.starts_with("## Auth") && auth.contains("### Detail") && !auth.contains("Billing"));
        let last = markdown_section(md, "billing").unwrap();
        assert!(last.ends_with("later"));
        assert!(markdown_section(md, "missing").is_none());
        assert!(markdown_section("# A\n```\n## Auth\n```\n", "auth").is_none());
    }

    #[test]
    fn link_paths_and_line_fragments() {
        assert_eq!(link_path_candidates("docs/a.md"), ["docs/a.md"]);
        assert_eq!(link_path_candidates("docs/my%20a.md#x"), ["docs/my%20a.md#x", "docs/my%20a.md", "docs/my a.md"]);
        assert_eq!(line_fragment("L10"), Some(10));
        assert_eq!(line_fragment("L10-L20"), Some(10));
        assert_eq!(line_fragment("L7C3"), Some(7));
        for no in ["login", "L", "L0", "Level-1", "10", "L2x"] {
            assert_eq!(line_fragment(no), None, "{no}");
        }
    }

    #[test]
    fn relative_paths_resolve() {
        assert_eq!(resolve_doc_path("docs/a.md", "b.md#x"), "docs/b.md");
        assert_eq!(resolve_doc_path("docs/sub/a.md", "../c.md"), "docs/c.md");
        assert_eq!(resolve_doc_path("README.md", "docs/spec.md"), "docs/spec.md");
        assert_eq!(resolve_doc_path("docs/a.md", "/top.md"), "top.md");
        assert_eq!(resolve_doc_path("docs/a.md", "#frag"), "docs/a.md", "a bare fragment stays in the same doc");
        assert_eq!(resolve_doc_path("docs/a.md", "my%20notes.md"), "docs/my notes.md");
        assert_eq!(resolve_doc_path("a.md", "../../x.md"), "x.md");
    }

    #[test]
    fn atx_edge_cases() {
        let md = "## C#\n### Closing ###\n   # Indented\n    # code, not a heading\n#NoSpace\n#\tTab\n";
        let h = headings(md);
        let texts: Vec<&str> = h.iter().map(|x| x.text.as_str()).collect();
        assert_eq!(texts, ["C#", "Closing", "Indented", "Tab"]);
    }

    #[test]
    fn setext_crlf_and_non_ascii_headings() {
        let md = "Title\r\n=====\r\n\r\nCafé crème\r\n---\r\n\r\ntext\r\n";
        let h = headings(md);
        assert_eq!(h.len(), 2);
        assert_eq!((h[0].level, h[0].slug.as_str(), h[0].line), (1, "title", 0));
        assert_eq!((h[1].level, h[1].slug.as_str()), (2, "café-crème"));
        // A link to a non-ASCII heading is usually percent-encoded.
        assert!(markdown_section(md, "caf%C3%A9-cr%C3%A8me").unwrap().contains("text"));
    }

    #[test]
    fn duplicate_headings_get_github_suffixes() {
        let md = "# Setup\none\n# Setup\ntwo\n# Setup\nthree\n";
        let slugs: Vec<String> = headings(md).into_iter().map(|h| h.slug).collect();
        assert_eq!(slugs, ["setup", "setup-1", "setup-2"]);
        let second = markdown_section(md, "setup-1").unwrap();
        assert!(second.contains("two") && !second.contains("one") && !second.contains("three"));
    }

    #[test]
    fn fences_close_only_with_the_same_marker() {
        // "```" inside a "~~~" fence does not end it.
        let md = "~~~\n```\n# inside\n~~~\n# outside\n````\n```\n# still code\n````\n";
        let slugs: Vec<String> = headings(md).into_iter().map(|h| h.slug).collect();
        assert_eq!(slugs, ["outside"]);
    }

    #[test]
    fn rules_under_lists_are_not_headings() {
        let md = "## Auth\n- a\n- b\n---\nmore\n\n1. one\n---\n> quote\n---\n## Next\n";
        let slugs: Vec<String> = headings(md).into_iter().map(|h| h.slug).collect();
        assert_eq!(slugs, ["auth", "next"]);
        assert!(markdown_section(md, "auth").unwrap().contains("more"));
    }

    #[test]
    fn front_matter_is_not_a_heading() {
        let md = "---\ntitle: Spec\n---\n\n# Real\n";
        let slugs: Vec<String> = headings(md).into_iter().map(|h| h.slug).collect();
        assert_eq!(slugs, ["real"]);
    }

    #[test]
    fn percent_decoding() {
        assert_eq!(percent_decode("a%20b"), "a b");
        assert_eq!(percent_decode("caf%C3%A9"), "café");
        assert_eq!(percent_decode("100%"), "100%");
        assert_eq!(percent_decode("%zz"), "%zz");
    }
}
