//! Code anchors identify a declaration by type, name, enclosing declaration,
//! and hashes of its source text and syntax tree.
//!
//! Anchors are versioned (`anchor_version` in the stored JSON):
//! * **v1** uses `CodeAnchor::extract_node_name` for names, and
//!   the anchored node is the nearest function/class or the smallest node
//!   around the selection.
//! * **v2** uses `declaration_name`, which recognizes
//!   `const Login = () => {}` components, `memo(...)`/`forwardRef(...)`
//!   wrappers, class fields, `impl Trait for Type`, TypeScript interfaces,
//!   types and enums, Python decorators and top-level constants.
//!
//! Resolution uses the naming rules stored with each anchor.

use crate::task::TaskAnchor;
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use tree_sitter::{Language, Node, Parser, Tree};

mod c_family;
#[cfg(test)]
mod c_tests;
mod js_family;
#[cfg(test)]
mod js_tests;
#[cfg(test)]
mod py_tests;

/// Parse JavaScript/JSX source code and return the parsed AST.
pub fn parse_javascript(source: &str) -> Result<Tree, String> {
    let mut parser = Parser::new();
    let language: Language = tree_sitter_javascript::LANGUAGE.into();
    parser
        .set_language(&language)
        .map_err(|e| format!("Failed to set language: {}", e))?;
    parser
        .parse(source, None)
        .ok_or_else(|| "Failed to parse source code".to_string())
}

/// Supported programming languages for tree-sitter parsing
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SupportedLanguage {
    JavaScript,
    TypeScript,
    Python,
    Rust,
    C,
    Cpp,
    Unknown,
}

fn extension_lower(path: &Path) -> String {
    path.extension().and_then(|s| s.to_str()).unwrap_or("").to_ascii_lowercase()
}

impl SupportedLanguage {
    /// The tree-sitter grammar. For TypeScript, `.tsx` files (any case) get
    /// the TSX grammar, everything else the plain TypeScript one.
    pub fn language(&self, file_path: Option<&Path>) -> Option<Language> {
        match self {
            Self::JavaScript => Some(tree_sitter_javascript::LANGUAGE.into()),
            Self::TypeScript => {
                if file_path.map(extension_lower).as_deref() == Some("tsx") {
                    Some(tree_sitter_typescript::LANGUAGE_TSX.into())
                } else {
                    Some(tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into())
                }
            }
            Self::Python => Some(tree_sitter_python::LANGUAGE.into()),
            Self::Rust => Some(tree_sitter_rust::LANGUAGE.into()),
            Self::C => Some(tree_sitter_c::LANGUAGE.into()),
            Self::Cpp => Some(tree_sitter_cpp::LANGUAGE.into()),
            Self::Unknown => None,
        }
    }

    /// Language from the file extension (case-insensitive). Contents are never
    /// sniffed: guessing parsed Java, Go or Markdown files with the wrong grammar.
    /// `.h` headers use the C++ grammar, which also parses C, so C++ headers
    /// named `.h` keep their classes, namespaces and templates.
    pub fn from_path(path: &Path) -> Self {
        match extension_lower(path).as_str() {
            "js" | "jsx" | "mjs" | "cjs" => Self::JavaScript,
            "ts" | "tsx" | "mts" | "cts" => Self::TypeScript,
            "py" | "pyw" | "pyi" => Self::Python,
            "rs" => Self::Rust,
            "c" => Self::C,
            "h" | "cc" | "cpp" | "cxx" | "c++" | "hh" | "hpp" | "hxx" | "h++" | "ipp" | "tpp" | "inl" => Self::Cpp,
            _ => Self::Unknown,
        }
    }
}

// ---- declarations ------------------------------------------------------------

/// Declarations an anchor can attach to directly.
const DECLARATION_KINDS: &[&str] = &[
    // JavaScript / TypeScript
    "function_declaration",
    "generator_function_declaration",
    "class_declaration",
    "abstract_class_declaration",
    "method_definition",
    "interface_declaration",
    "type_alias_declaration",
    "enum_declaration",
    // Python
    "function_definition",
    "class_definition",
    "type_alias_statement",
    // Rust
    "function_item",
    "struct_item",
    "enum_item",
    "union_item",
    "impl_item",
    "trait_item",
    "type_item",
    "const_item",
    "static_item",
    "mod_item",
    "macro_definition",
    // C / C++ (named by `c_family::declaration_name`; body-less specifiers and
    // local declarations have no name and are skipped)
    "struct_specifier",
    "union_specifier",
    "enum_specifier",
    "class_specifier",
    "namespace_definition",
    "type_definition",
    "alias_declaration",
    "concept_definition",
    "preproc_def",
    "preproc_function_def",
    "declaration",
];

/// Nodes that give a function value its name (`const Login = () => {}`,
/// `handleClick = () => {}` in a class).
const NAMING_KINDS: &[&str] = &["variable_declarator", "public_field_definition", "field_definition"];

/// Wrappers between a function value and the thing naming it:
/// `memo(() => ...)`, `forwardRef(function (props, ref) {...})`, `(x as T)`.
const VALUE_WRAPPERS: &[&str] = &[
    "call_expression",
    "arguments",
    "parenthesized_expression",
    "as_expression",
    "satisfies_expression",
    "type_assertion",
    "non_null_expression",
];

const FUNCTION_VALUES: &[&str] = &["arrow_function", "function_expression", "function", "generator_function"];

fn text_of<'a>(node: &Node, content: &'a str) -> Option<&'a str> {
    content.get(node.start_byte()..node.end_byte()).filter(|t| !t.is_empty())
}

/// The name a declaration is known by, for the current (v2) anchors.
pub fn declaration_name(node: &Node, content: &str) -> Option<String> {
    if let Some(name) = c_family::declaration_name(node, content) {
        return name;
    }
    match node.kind() {
        // `impl Trait for Type` -> "Trait for Type", `impl Type` -> "Type".
        "impl_item" => {
            let ty = node.child_by_field_name("type").and_then(|t| text_of(&t, content))?;
            Some(match node.child_by_field_name("trait").and_then(|t| text_of(&t, content)) {
                Some(tr) => format!("{tr} for {ty}"),
                None => ty.to_string(),
            })
        }
        // `@app.route(...)\ndef index()` is named after the definition.
        "decorated_definition" => node.child_by_field_name("definition").and_then(|d| declaration_name(&d, content)),
        // Python 3.12 `type Alias = ...` / `type Pair[T] = ...`: the name sits in the `left` type.
        "type_alias_statement" => {
            let left = node.child_by_field_name("left")?;
            let mut name = left.named_child(0)?;
            if name.kind() == "generic_type" {
                name = name.named_child(0)?;
            }
            (name.kind() == "identifier").then(|| text_of(&name, content)).flatten().map(str::to_string)
        }
        // Python module-level `TIMEOUT = 42`.
        "assignment" => node
            .child_by_field_name("left")
            .filter(|l| l.kind() == "identifier")
            .and_then(|l| text_of(&l, content))
            .map(str::to_string),
        // Object properties (`save: async () => {}`), CommonJS exports
        // (`exports.handler = ...`) and anonymous `export default class {}`.
        "pair" | "assignment_expression" | "class" => js_family::declaration_name(node, content),
        // TypeScript overload / `declare` signatures: named with their parameter types.
        "function_signature" | "method_signature" | "abstract_method_signature" => js_family::signature_name(node, content),
        // A function value under `export default`.
        k if FUNCTION_VALUES.contains(&k) => match node.child_by_field_name("name").and_then(|n| text_of(&n, content)) {
            Some(n) => Some(n.to_string()),
            None => node.parent().filter(|p| p.kind() == "export_statement").map(|_| "default".to_string()),
        },
        _ => {
            let name = node.child_by_field_name("name").or_else(|| node.child_by_field_name("property"))?;
            text_of(&name, content).map(str::to_string)
        }
    }
}

/// For a function value (arrow function, function expression), the node that
/// names it: `const Login = memo(() => ...)` gives the `Login` declarator, a
/// default export gives the function itself, a named function expression is
/// its own name. Anonymous callbacks (`useEffect(() => ...)`,
/// `items.map(x => ...)`) have none.
fn naming_node<'t>(func: Node<'t>) -> Option<Node<'t>> {
    let mut current = func;
    while let Some(parent) = current.parent() {
        let kind = parent.kind();
        if kind == "pair" {
            return js_family::pair_names(&parent, &current).then_some(parent);
        }
        if kind == "assignment_expression" {
            return js_family::assignment_names(&parent, &current).then_some(parent);
        }
        if NAMING_KINDS.contains(&kind) {
            // Only when the function is the *value*, not e.g. a default in a pattern.
            return parent.child_by_field_name("value").filter(|v| v.byte_range().contains(&func.start_byte())).map(|_| parent);
        }
        if kind == "export_statement" {
            return Some(func);
        }
        if kind == "call_expression" && parent.child_by_field_name("function").is_some_and(|f| f.id() == current.id()) {
            // The function is being called (an IIFE), not wrapped.
            break;
        }
        if !VALUE_WRAPPERS.contains(&kind) {
            break;
        }
        current = parent;
    }
    func.child_by_field_name("name").map(|_| func)
}

/// A selection covering a whole `export ...`, `const a = ...` or Python
/// statement lands on the wrapper: step into the one declaration it holds.
fn unwrap_declaration(mut node: Node<'_>) -> Node<'_> {
    loop {
        let inner = match node.kind() {
            "export_statement" => node.child_by_field_name("declaration").or_else(|| node.child_by_field_name("value")),
            "lexical_declaration" | "variable_declaration" | "expression_statement" | "decorated_definition" | "ambient_declaration" => {
                let mut cursor = node.walk();
                let named: Vec<Node> = node.named_children(&mut cursor).filter(|c| !c.kind().contains("comment")).collect();
                match node.kind() {
                    "decorated_definition" => node.child_by_field_name("definition"),
                    _ if named.len() == 1 => Some(named[0]),
                    _ => None,
                }
            }
            "template_declaration" | "linkage_specification" | "declaration" => c_family::unwrap(&node),
            _ => None,
        };
        match inner {
            Some(n) => node = n,
            None => return node,
        }
    }
}

/// Whether `node` is directly in a module/program (through `export`/`const`).
fn at_top_level(node: &Node) -> bool {
    let mut current = *node;
    while let Some(parent) = current.parent() {
        match parent.kind() {
            "program" | "module" | "source_file" => return true,
            "lexical_declaration" | "variable_declaration" | "export_statement" | "expression_statement" | "ambient_declaration" => current = parent,
            _ => return false,
        }
    }
    false
}

/// The node a new (v2) anchor attaches to for a selection: the innermost
/// declaration around it. Function values count through what names them, and
/// anonymous callbacks are skipped so a selection inside `useEffect(() => ...)`
/// anchors the component. `None` when the selection is not inside a single
/// declaration (top-level imports, several functions at once).
pub fn anchor_target<'t>(tree: &'t Tree, range: std::ops::Range<usize>, content: &str) -> Option<Node<'t>> {
    let mut current = unwrap_declaration(tree.root_node().descendant_for_byte_range(range.start, range.end)?);
    loop {
        let kind = current.kind();
        if kind == "decorated_definition" {
            // The decorator line itself was selected.
            if let Some(def) = current.child_by_field_name("definition") {
                return Some(def);
            }
        }
        if (DECLARATION_KINDS.contains(&kind) || js_family::DECLARATION_KINDS.contains(&kind)) && declaration_name(&current, content).is_some() {
            return Some(current);
        }
        if kind == "template_declaration" || kind == "linkage_specification" {
            // `template <...>` or `extern "C"` itself was selected: the one declaration inside.
            let inner = unwrap_declaration(current);
            if inner.id() != current.id() && DECLARATION_KINDS.contains(&inner.kind()) && declaration_name(&inner, content).is_some() {
                return Some(inner);
            }
        }
        if FUNCTION_VALUES.contains(&kind) || js_family::is_class_value(&current) {
            if let Some(named) = naming_node(current) {
                return Some(named);
            }
        }
        // Top-level constants: `export const API_URL = ...`, `TIMEOUT = 42`.
        if (kind == "variable_declarator" || kind == "assignment" || kind == "assignment_expression") && at_top_level(&current) && declaration_name(&current, content).is_some() {
            return Some(current);
        }
        current = current.parent()?;
    }
}

/// Represents a code anchor that can survive code modifications
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct CodeAnchor {
    pub file_path: String,
    pub node_type: String, // e.g., "function_definition", "class_definition"
    pub node_name: Option<String>, // e.g., "my_function" for function definitions
    pub content_hash: String, // Hash of the node's raw text content
    pub hash_algorithm: String, // Makes persisted hashes stable across app versions
    pub language: String,  // Language identifier (e.g., "javascript", "python")
    pub parent_node_type: Option<String>, // Parent node's type for structural context
    pub parent_node_name: Option<String>, // Parent node's name for structural context
    pub structural_hash: String, // Hash of structure (identifiers normalized away)
    pub start_byte: Option<usize>, // Raw byte start for unsupported languages
    pub end_byte: Option<usize>, // Raw byte end for unsupported languages
    /// Selects the naming rules used during resolution.
    pub version: u32,
}

/// What a selection would be anchored to, for the Code view's preview.
#[derive(Debug, Clone, PartialEq)]
pub enum AnchorPreview {
    /// A declaration: its kind (e.g. "function_declaration"), name and 0-based line range.
    Node { node_type: String, name: Option<String>, start_line: usize, end_line: usize },
    /// An unsupported language: the exact text range, which breaks when lines above it change.
    PlainText,
}

/// Message for a selection that is not inside one declaration.
pub const NOT_IN_A_DECLARATION: &str =
    "Select code inside one function, class, component or other declaration (not across several, and not top-level imports).";

impl CodeAnchor {
    const HASH_ALGORITHM: &'static str = "sha256";
    pub const CURRENT_VERSION: u32 = 2;

    /// The anchor for `node` (current rules).
    pub fn from_node<P: AsRef<Path>>(file_path: P, node: &Node, content: &str) -> Option<Self> {
        let node_text = node.utf8_text(content.as_bytes()).ok()?;
        if node_text.is_empty() {
            return None;
        }
        let lang = SupportedLanguage::from_path(file_path.as_ref());
        let (parent_node_type, parent_node_name) = Self::nearest_named_context(node, content, Self::CURRENT_VERSION);
        Some(Self {
            file_path: file_path.as_ref().to_string_lossy().into_owned(),
            node_type: node.kind().to_string(),
            node_name: declaration_name(node, content),
            content_hash: Self::hash_content(node_text),
            hash_algorithm: Self::HASH_ALGORITHM.to_string(),
            language: lang.to_string(),
            parent_node_type,
            parent_node_name,
            structural_hash: Self::hash_node_structure(node),
            start_byte: None,
            end_byte: None,
            version: Self::CURRENT_VERSION,
        })
    }

    /// Reads `file_path` and anchors the selection `byte_range` (see [`Self::from_content_range`]).
    pub fn from_range<P: AsRef<Path>>(file_path: P, byte_range: std::ops::Range<usize>) -> Option<Self> {
        let content = fs::read_to_string(file_path.as_ref()).ok()?;
        Self::from_content_range(file_path, &content, byte_range).ok()
    }

    /// Anchors the selection `byte_range` of `content` (the text of `file_path`):
    /// the innermost declaration around it ([`anchor_target`]) for supported
    /// languages, or the exact text range for anything else.
    pub fn from_content_range<P: AsRef<Path>>(
        file_path: P,
        content: &str,
        byte_range: std::ops::Range<usize>,
    ) -> Result<Self, String> {
        let path = file_path.as_ref();
        let range_text = content
            .get(byte_range.clone())
            .filter(|t| !t.trim().is_empty())
            .ok_or_else(|| "The selection is empty or not valid text.".to_string())?;
        let lang = SupportedLanguage::from_path(path);
        let Some(grammar) = lang.language(Some(path)) else {
            return Ok(Self {
                file_path: path.to_string_lossy().into_owned(),
                node_type: "range".to_string(),
                node_name: None,
                content_hash: Self::hash_content(range_text),
                hash_algorithm: Self::HASH_ALGORITHM.to_string(),
                language: "unknown".to_string(),
                parent_node_type: None,
                parent_node_name: None,
                structural_hash: Self::hash_structure(range_text),
                start_byte: Some(byte_range.start),
                end_byte: Some(byte_range.end),
                version: Self::CURRENT_VERSION,
            });
        };
        let tree = parse_with(&grammar, content).ok_or_else(|| "Could not parse this file.".to_string())?;
        let node = anchor_target(&tree, byte_range, content).ok_or_else(|| NOT_IN_A_DECLARATION.to_string())?;
        Self::from_node(path, &node, content).ok_or_else(|| NOT_IN_A_DECLARATION.to_string())
    }

    /// What [`Self::from_content_range`] would anchor, given an already parsed
    /// `tree` of `content` (`None` for unsupported languages). Cheap enough to
    /// run on every selection change.
    pub fn preview(tree: Option<&Tree>, content: &str, byte_range: std::ops::Range<usize>) -> Result<AnchorPreview, String> {
        if content.get(byte_range.clone()).is_none_or(|t| t.trim().is_empty()) {
            return Err("The selection is empty.".to_string());
        }
        let Some(tree) = tree else { return Ok(AnchorPreview::PlainText) };
        let node = anchor_target(tree, byte_range, content).ok_or_else(|| NOT_IN_A_DECLARATION.to_string())?;
        Ok(AnchorPreview::Node {
            node_type: node.kind().to_string(),
            name: declaration_name(&node, content),
            start_line: node.start_position().row,
            end_line: node.end_position().row,
        })
    }

    /// Name of `node` under the naming rules of anchor `version`.
    fn name_for(version: u32, node: &Node, content: &str) -> Option<String> {
        if version >= 2 {
            declaration_name(node, content)
        } else {
            Self::extract_node_name(node, content)
        }
    }

    /// Schema v1 uses the `name` field or the first identifier-like child.
    pub fn extract_node_name(node: &Node, content: &str) -> Option<String> {
        if let Some(name) = node.child_by_field_name("name") {
            return name.utf8_text(content.as_bytes()).ok().map(str::to_string);
        }
        let mut cursor = node.walk();
        if cursor.goto_first_child() {
            loop {
                let child = cursor.node();
                if child.kind() == "identifier"
                    || child.kind() == "property_identifier"
                    || child.kind() == "type_identifier"
                {
                    if let Some(name) = text_of(&child, content) {
                        return Some(name.to_string());
                    }
                }
                if !cursor.goto_next_sibling() {
                    break;
                }
            }
        }
        None
    }

    /// Compute a simple hash of content
    fn hash_content(content: &str) -> String {
        use sha2::{Digest, Sha256};

        format!("{:x}", Sha256::digest(content.as_bytes()))
    }

    fn legacy_hash_content(content: &str) -> String {
        use std::collections::hash_map::DefaultHasher;
        use std::hash::{Hash, Hasher};

        let mut hasher = DefaultHasher::new();
        content.hash(&mut hasher);
        format!("{:x}", hasher.finish())
    }

    fn content_hash_matches(&self, node: &Node, content: &str) -> bool {
        let Ok(node_text) = node.utf8_text(content.as_bytes()) else {
            return false;
        };
        let candidate_hash = if self.hash_algorithm == Self::HASH_ALGORITHM {
            Self::hash_content(node_text)
        } else {
            Self::legacy_hash_content(node_text)
        };
        candidate_hash == self.content_hash
    }

    fn structural_hash_matches(&self, node: &Node, content: &str) -> bool {
        if self.structural_hash.is_empty() {
            return false;
        }
        let candidate_hash = if self.hash_algorithm == Self::HASH_ALGORITHM {
            Self::hash_node_structure(node)
        } else {
            node.utf8_text(content.as_bytes())
                .ok()
                .map(Self::hash_structure)
                .unwrap_or_default()
        };
        candidate_hash == self.structural_hash
    }

    /// Hash the structural shape of content (identifiers normalized away)
    fn hash_structure(content: &str) -> String {
        let normalized: String = content.chars().fold(String::new(), |mut acc, c| {
            if c.is_alphanumeric() || c == '_' {
                if !acc.ends_with('\x00') {
                    acc.push('\x00');
                }
            } else {
                acc.push(c);
            }
            acc
        });
        Self::hash_content(&normalized)
    }

    /// Hash AST kinds rather than source text, so formatting, identifiers,
    /// literals, and comments do not make a structural fallback unreliable.
    fn hash_node_structure(node: &Node) -> String {
        let mut signature = String::new();
        let mut stack = vec![*node];
        while let Some(current) = stack.pop() {
            if current.kind().contains("comment") {
                continue;
            }
            signature.push_str(current.kind());
            signature.push('(');
            let mut cursor = current.walk();
            let mut children = Vec::new();
            if cursor.goto_first_child() {
                loop {
                    children.push(cursor.node());
                    if !cursor.goto_next_sibling() {
                        break;
                    }
                }
            }
            for child in children.into_iter().rev() {
                stack.push(child);
            }
            signature.push(')');
        }
        Self::hash_content(&signature)
    }

    /// The nearest enclosing declaration with a stable name. Immediate parents
    /// are often anonymous blocks (`class_body`, `statement_block`) and cannot
    /// tell duplicate methods/functions apart.
    fn nearest_named_context(node: &Node, content: &str, version: u32) -> (Option<String>, Option<String>) {
        const V1: &[&str] = &[
            "class_declaration",
            "class_definition",
            "function_declaration",
            "function_definition",
            "method_definition",
            "impl_item",
            "trait_item",
            "function_item",
        ];
        const V2_EXTRA: &[&str] = &[
            "abstract_class_declaration",
            "interface_declaration",
            "enum_declaration",
            "variable_declarator",
            "internal_module",
            "module",
            "pair",
            "mod_item",
            "enum_item",
            "struct_item",
            // C / C++ containers
            "class_specifier",
            "struct_specifier",
            "union_specifier",
            "namespace_definition",
        ];
        let mut current = node.parent();
        while let Some(parent) = current {
            let kind = parent.kind();
            if V1.contains(&kind) || (version >= 2 && V2_EXTRA.contains(&kind)) {
                if let Some(name) = Self::name_for(version, &parent, content) {
                    return (Some(kind.to_string()), Some(name));
                }
            }
            current = parent.parent();
        }
        (None, None)
    }

    /// Collect all descendant nodes matching a given type
    fn find_nodes_of_type<'a>(root: &Node<'a>, node_type: &str) -> Vec<Node<'a>> {
        let mut result = Vec::new();
        let mut stack = vec![*root];
        while let Some(node) = stack.pop() {
            if node.kind() == node_type {
                result.push(node);
            }
            let mut cursor = node.walk();
            if cursor.goto_first_child() {
                let mut children = Vec::new();
                loop {
                    children.push(cursor.node());
                    if !cursor.goto_next_sibling() {
                        break;
                    }
                }
                for child in children.into_iter().rev() {
                    stack.push(child);
                }
            }
        }
        result
    }

    fn unique(nodes: Vec<&Node<'_>>) -> Option<std::ops::Range<usize>> {
        (nodes.len() == 1).then(|| nodes[0].byte_range())
    }

    /// Matches this anchor among `nodes` (all of the anchor's node type):
    /// 1. by name — the only node with that name, or among several the one
    ///    with the exact text, or the one with the same AST shape;
    /// 2. by exact text alone (a renamed declaration);
    /// 3. nameless anchors only: by AST shape among nameless nodes.
    ///
    /// A *named* anchor never falls back to "some other declaration with the
    /// same shape": that is how a task would silently move from a deleted
    /// `get_x` to an unrelated `get_y`.
    fn match_in_nodes(&self, nodes: &[Node<'_>], content: &str) -> Option<std::ops::Range<usize>> {
        let name = self.node_name.as_deref().filter(|n| !n.is_empty());
        if let Some(name) = name {
            let named: Vec<&Node> = nodes.iter().filter(|n| Self::name_for(self.version, n, content).as_deref() == Some(name)).collect();
            if named.len() == 1 {
                return Self::unique(named);
            }
            if named.len() > 1 {
                if let Some(r) = Self::unique(named.iter().copied().filter(|n| self.content_hash_matches(n, content)).collect()) {
                    return Some(r);
                }
                if let Some(r) = Self::unique(named.iter().copied().filter(|n| self.structural_hash_matches(n, content)).collect()) {
                    return Some(r);
                }
            }
        }
        if let Some(r) = Self::unique(nodes.iter().filter(|n| self.content_hash_matches(n, content)).collect()) {
            return Some(r);
        }
        if name.is_none() {
            let nameless: Vec<&Node> = nodes.iter().filter(|n| Self::name_for(self.version, n, content).is_none()).collect();
            return Self::unique(nameless.into_iter().filter(|n| self.structural_hash_matches(n, content)).collect());
        }
        None
    }

    /// Re-locates this anchor in `content` (the current text of its file).
    ///
    /// When the anchor has a parent context (e.g. "method `render` of class
    /// `Header`") and that parent still exists, the search is scoped to it.
    /// If the parent is gone, or nothing inside it matches, only a unique
    /// exact-text match anywhere in the file is accepted (the code was moved
    /// unchanged). Anything less certain is `None` (orphaned), never a guess.
    pub fn resolve(&self, content: &str) -> Option<std::ops::Range<usize>> {
        if self.language == "unknown" {
            if let (Some(start), Some(end)) = (self.start_byte, self.end_byte) {
                // The offsets come from JSON (possibly hand-edited) and the file
                // may have changed: `get` rejects reversed, out-of-range and
                // non-character-boundary ranges instead of panicking.
                if let Some(range_text) = content.get(start..end) {
                    if self.hash_algorithm == Self::HASH_ALGORITHM
                        && Self::hash_content(range_text) == self.content_hash
                    {
                        return Some(start..end);
                    }
                }
            }
            return None;
        }

        let grammar = SupportedLanguage::from_str(&self.language)?.language(Some(Path::new(&self.file_path)))?;
        let tree = parse_with(&grammar, content)?;
        let root_node = tree.root_node();
        let all_candidates = Self::find_nodes_of_type(&root_node, &self.node_type);
        if all_candidates.is_empty() {
            return None;
        }

        if let Some(parent_type) = &self.parent_node_type {
            let parents: Vec<Node> = Self::find_nodes_of_type(&root_node, parent_type)
                .into_iter()
                .filter(|p| match &self.parent_node_name {
                    Some(pname) => Self::name_for(self.version, p, content).as_deref() == Some(pname.as_str()),
                    None => true,
                })
                .collect();
            // Several parents can share a name (two `impl Default` blocks under
            // v1 naming): search them together so the text hashes decide,
            // rather than taking whichever comes first.
            let scoped: Vec<Node> = parents.iter().flat_map(|p| Self::find_nodes_of_type(p, &self.node_type)).collect();
            if let Some(range) = self.match_in_nodes(&scoped, content) {
                return Some(range);
            }
            // The parent is gone or no longer contains it: only the exact text, once.
            return Self::unique(all_candidates.iter().filter(|n| self.content_hash_matches(n, content)).collect());
        }

        self.match_in_nodes(&all_candidates, content)
    }

    /// Convert the stored `file_path` to be relative to `project_root`.
    /// This ensures anchored tasks carry across machines/clones.
    pub fn relativize(&mut self, project_root: &Path) {
        if let Ok(relative) = Path::new(&self.file_path).strip_prefix(project_root) {
            self.file_path = relative.to_string_lossy().replace('\\', "/");
        }
    }

    /// Convert to TaskAnchor for storage
    pub fn to_task_anchor(&self) -> TaskAnchor {
        let mut extra = BTreeMap::new();
        let mut put = |k: &str, v: Value| {
            extra.insert(k.to_string(), v);
        };
        put("node_type", Value::String(self.node_type.clone()));
        if let Some(name) = &self.node_name {
            put("node_name", Value::String(name.clone()));
        }
        put("content_hash", Value::String(self.content_hash.clone()));
        put("hash_algorithm", Value::String(self.hash_algorithm.clone()));
        put("language", Value::String(self.language.clone()));
        put("structural_hash", Value::String(self.structural_hash.clone()));
        if let Some(pt) = &self.parent_node_type {
            put("parent_node_type", Value::String(pt.clone()));
        }
        if let Some(pn) = &self.parent_node_name {
            put("parent_node_name", Value::String(pn.clone()));
        }
        if let Some(sb) = self.start_byte {
            put("start_byte", Value::Number(sb.into()));
        }
        if let Some(eb) = self.end_byte {
            put("end_byte", Value::Number(eb.into()));
        }
        if self.version >= 2 {
            put("anchor_version", Value::Number(self.version.into()));
        }
        TaskAnchor { file_path: self.file_path.clone(), extra }
    }

    /// Create a CodeAnchor from a TaskAnchor
    /// Returns None if the anchor is missing required fields or is malformed
    pub fn from_task_anchor(anchor: &TaskAnchor) -> Option<Self> {
        let extra = &anchor.extra;
        let string = |k: &str| extra.get(k).and_then(|v| v.as_str()).map(str::to_string);
        let number = |k: &str| extra.get(k).and_then(|v| v.as_u64()).map(|v| v as usize);
        Some(Self {
            file_path: anchor.file_path.clone(),
            node_type: string("node_type")?,
            node_name: string("node_name"),
            content_hash: string("content_hash")?,
            hash_algorithm: string("hash_algorithm").unwrap_or_else(|| "legacy-default-hasher".to_string()),
            language: string("language")?,
            parent_node_type: string("parent_node_type"),
            parent_node_name: string("parent_node_name"),
            structural_hash: string("structural_hash").unwrap_or_default(),
            start_byte: number("start_byte"),
            end_byte: number("end_byte"),
            // A missing version selects v1 naming rules.
            version: number("anchor_version").map(|v| v as u32).unwrap_or(1),
        })
    }
}

fn parse_with(grammar: &Language, content: &str) -> Option<Tree> {
    let mut parser = Parser::new();
    parser.set_language(grammar).ok()?;
    parser.parse(content, None)
}

/// Parses `content` as the language of `path`; `None` for unsupported languages.
pub fn parse_file(path: &Path, content: &str) -> Option<Tree> {
    let grammar = SupportedLanguage::from_path(path).language(Some(path))?;
    parse_with(&grammar, content)
}

impl std::fmt::Display for SupportedLanguage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::JavaScript => write!(f, "javascript"),
            Self::TypeScript => write!(f, "typescript"),
            Self::Python => write!(f, "python"),
            Self::Rust => write!(f, "rust"),
            Self::C => write!(f, "c"),
            Self::Cpp => write!(f, "cpp"),
            Self::Unknown => write!(f, "unknown"),
        }
    }
}

impl SupportedLanguage {
    /// Create from string representation
    fn from_str(s: &str) -> Option<Self> {
        match s {
            "javascript" => Some(Self::JavaScript),
            "typescript" => Some(Self::TypeScript),
            "python" => Some(Self::Python),
            "rust" => Some(Self::Rust),
            "c" => Some(Self::C),
            "cpp" => Some(Self::Cpp),
            _ => None,
        }
    }
}

/// The result of resolving a code anchor
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum AnchorResolution {
    Resolved {
        #[serde(rename = "start_byte")]
        start_byte: usize,
        #[serde(rename = "end_byte")]
        end_byte: usize,
    },
    Orphaned,
}

/// Detailed information about an enclosing function or class node
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq)]
pub struct EnclosingNodeInfo {
    pub name: Option<String>,
    pub node_type: String,
    pub start_byte: usize,
    pub end_byte: usize,
}

/// The declaration a selection would be anchored to (see [`anchor_target`]).
pub fn find_enclosing_function_or_class(
    tree: &Tree,
    byte_range: std::ops::Range<usize>,
    source_code: &str,
) -> Option<EnclosingNodeInfo> {
    let node = anchor_target(tree, byte_range, source_code)?;
    Some(EnclosingNodeInfo {
        name: declaration_name(&node, source_code),
        node_type: node.kind().to_string(),
        start_byte: node.start_byte(),
        end_byte: node.end_byte(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::io::Write;
    use crate::task::TaskAnchor;

    fn range_anchor(text: &str, start: usize, end: usize) -> CodeAnchor {
        CodeAnchor {
            file_path: "notes.yaml".into(),
            node_type: "range".into(),
            node_name: None,
            content_hash: CodeAnchor::hash_content(text),
            hash_algorithm: "sha256".into(),
            language: "unknown".into(),
            parent_node_type: None,
            parent_node_name: None,
            structural_hash: String::new(),
            start_byte: Some(start),
            end_byte: Some(end),
            version: 2,
        }
    }

    fn anchor_at(path: &str, content: &str, needle: &str) -> CodeAnchor {
        let start = content.find(needle).unwrap_or_else(|| panic!("{needle:?} not in content"));
        CodeAnchor::from_content_range(path, content, start..start + needle.len()).unwrap()
    }

    fn resolved<'a>(anchor: &CodeAnchor, content: &'a str) -> Option<&'a str> {
        anchor.resolve(content).map(|r| &content[r])
    }

    const COMPONENTS: &str = r#"import { memo, useEffect, useState } from "react";

export interface Props { user: string }
export type Mode = "a" | "b";
export enum Color { Red, Green }

export const API_URL = "https://example.test";

export const Login = ({ user }: Props) => {
  const [open, setOpen] = useState(false);
  useEffect(() => {
    setOpen(true);
  }, []);
  const handleClick = () => setOpen(!open);
  return <button onClick={() => handleClick()}>{user}</button>;
};

export const Header = memo(function Header(props: Props) {
  return <h1>{props.user}</h1>;
});

export const Footer = memo((props: Props) => <footer>{props.user}</footer>);

export function useAuth() {
  return useState(null);
}

export default function () {
  return <Login user="x" />;
}

class Panel extends React.Component<Props> {
  handleToggle = () => { this.setState({}); };
  render() { return <div />; }
}
"#;

    #[test]
    fn react_components_hooks_and_ts_declarations_are_named_targets() {
        let path = "src/App.tsx";
        let a = anchor_at(path, COMPONENTS, "setOpen(true);");
        assert_eq!((a.node_type.as_str(), a.node_name.as_deref()), ("variable_declarator", Some("Login")), "a callback rolls up to its component");
        let a = anchor_at(path, COMPONENTS, "setOpen(!open)");
        assert_eq!(a.node_name.as_deref(), Some("handleClick"));
        assert_eq!(a.parent_node_name.as_deref(), Some("Login"));
        let a = anchor_at(path, COMPONENTS, "handleClick()}");
        assert_eq!(a.node_name.as_deref(), Some("Login"), "an inline JSX handler belongs to the component");
        assert_eq!(anchor_at(path, COMPONENTS, "<h1>").node_name.as_deref(), Some("Header"));
        assert_eq!(anchor_at(path, COMPONENTS, "<footer>").node_name.as_deref(), Some("Footer"));
        assert_eq!(anchor_at(path, COMPONENTS, "return useState(null)").node_name.as_deref(), Some("useAuth"));
        assert_eq!(anchor_at(path, COMPONENTS, "<Login user").node_name.as_deref(), Some("default"));
        assert_eq!(anchor_at(path, COMPONENTS, "user: string").node_type, "interface_declaration");
        assert_eq!(anchor_at(path, COMPONENTS, "\"a\" | \"b\"").node_name.as_deref(), Some("Mode"));
        assert_eq!(anchor_at(path, COMPONENTS, "Red, Green").node_name.as_deref(), Some("Color"));
        assert_eq!(anchor_at(path, COMPONENTS, "https://example.test").node_name.as_deref(), Some("API_URL"));
        assert_eq!(anchor_at(path, COMPONENTS, "this.setState").node_name.as_deref(), Some("handleToggle"));
        assert_eq!(anchor_at(path, COMPONENTS, "<div />").node_name.as_deref(), Some("render"));

        // Imports, or several declarations at once, are not one declaration.
        let imports = COMPONENTS.find("import").unwrap();
        assert!(CodeAnchor::from_content_range(path, COMPONENTS, imports..imports + 10).is_err());
        let span = COMPONENTS.find("export interface").unwrap()..COMPONENTS.find("export enum").unwrap();
        assert!(CodeAnchor::from_content_range(path, COMPONENTS, span).is_err());
    }

    #[test]
    fn react_component_anchors_survive_edits_and_moves() {
        let path = "src/App.tsx";
        let login = anchor_at(path, COMPONENTS, "setOpen(true);");
        let handle = anchor_at(path, COMPONENTS, "setOpen(!open)");
        // Edit the component body, add a new component above it.
        let edited = COMPONENTS
            .replace("setOpen(true);", "setOpen(true);\n    console.log(user);")
            .replace("export const API_URL", "export const Banner = () => <p />;\nexport const API_URL");
        assert!(resolved(&login, &edited).unwrap().starts_with("Login = ({ user }: Props) => {"));
        assert_eq!(resolved(&handle, &edited), Some("handleClick = () => setOpen(!open)"));

        // Deleting the component orphans the hook-local handler instead of guessing.
        let start = edited.find("export const Login").unwrap();
        let end = edited.find("export const Header").unwrap();
        let without = format!("{}{}", &edited[..start], &edited[end..]);
        assert!(handle.resolve(&without).is_none());
        assert!(login.resolve(&without).is_none());
    }

    #[test]
    fn rust_trait_impls_are_told_apart() {
        let src = "struct A;\nstruct B;\nimpl Default for A {\n    fn default() -> Self { A }\n}\nimpl Default for B {\n    fn default() -> Self { B }\n}\n";
        let a = anchor_at("lib.rs", src, "B }");
        assert_eq!(a.parent_node_name.as_deref(), Some("Default for B"));
        assert_eq!(resolved(&a, src), Some("fn default() -> Self { B }"));
        let edited = src.replace("Self { B }", "Self { B::new() }");
        assert_eq!(resolved(&a, &edited), Some("fn default() -> Self { B::new() }"));

        // In v1 both impls share the trait name, so the text hash breaks the tie.
        let legacy = TaskAnchor {
            file_path: "lib.rs".into(),
            extra: serde_json::from_value(serde_json::json!({
                "node_type": "function_item", "node_name": "default", "language": "rust",
                "content_hash": CodeAnchor::hash_content("fn default() -> Self { B }"),
                "hash_algorithm": "sha256", "structural_hash": "",
                "parent_node_type": "impl_item", "parent_node_name": "Default"
            }))
            .unwrap(),
        };
        let legacy = CodeAnchor::from_task_anchor(&legacy).unwrap();
        assert_eq!(legacy.version, 1);
        assert_eq!(resolved(&legacy, src), Some("fn default() -> Self { B }"));
    }

    #[test]
    fn named_anchors_never_jump_to_a_same_shape_sibling() {
        let src = "class P:\n    def get_x(self):\n        return self.x\n\n    def get_y(self):\n        return self.y\n";
        let a = anchor_at("p.py", src, "return self.x");
        assert_eq!(a.node_name.as_deref(), Some("get_x"));
        let without = src.replace("    def get_x(self):\n        return self.x\n\n", "");
        assert!(a.resolve(&without).is_none(), "get_y has the same shape but is not get_x");
        // Moving it unchanged into another class still resolves (exact text match).
        let moved = format!("{without}\nclass Q:\n    def get_x(self):\n        return self.x\n");
        assert!(a.resolve(&moved).is_some_and(|r| moved[r].contains("return self.x")));
        // A rename changes its text and its name: orphaned (re-anchor it), not guessed.
        assert!(a.resolve(&src.replace("get_x", "get_x_value")).is_none());
    }

    #[test]
    fn python_decorators_and_module_constants() {
        let src = "TIMEOUT = 42\n\n@app.route(\"/\")\ndef index():\n    return \"hi\"\n";
        let a = anchor_at("app.py", src, "@app.route");
        assert_eq!((a.node_type.as_str(), a.node_name.as_deref()), ("function_definition", Some("index")));
        let c = anchor_at("app.py", src, "42");
        assert_eq!((c.node_type.as_str(), c.node_name.as_deref()), ("assignment", Some("TIMEOUT")));
        assert_eq!(resolved(&c, &src.replace("42", "43")), Some("TIMEOUT = 43"));
    }

    #[test]
    fn languages_come_from_the_extension_only() {
        let cases = [
            ("a.JS", SupportedLanguage::JavaScript),
            ("a.mjs", SupportedLanguage::JavaScript),
            ("a.cjs", SupportedLanguage::JavaScript),
            ("a.jsx", SupportedLanguage::JavaScript),
            ("a.ts", SupportedLanguage::TypeScript),
            ("a.mts", SupportedLanguage::TypeScript),
            ("a.cts", SupportedLanguage::TypeScript),
            ("a.TSX", SupportedLanguage::TypeScript),
            ("a.pyi", SupportedLanguage::Python),
            ("a.rs", SupportedLanguage::Rust),
            ("Main.java", SupportedLanguage::Unknown),
            ("notes.md", SupportedLanguage::Unknown),
        ];
        for (file, lang) in cases {
            assert_eq!(SupportedLanguage::from_path(Path::new(file)), lang, "{file}");
        }
        // Upper-case .TSX still gets the TSX grammar (JSX parses without errors).
        let tree = parse_file(Path::new("App.TSX"), "const A = () => <div />;").unwrap();
        assert!(!tree.root_node().has_error());
        // Java with imports is plain text, not misparsed as Python.
        let a = CodeAnchor::from_content_range("Main.java", "import x;\nclass Main {}\n", 0..9).unwrap();
        assert_eq!(a.language, "unknown");
    }

    #[test]
    fn stored_anchors_round_trip_with_their_version() {
        let a = anchor_at("src/App.tsx", COMPONENTS, "<h1>");
        let stored = a.to_task_anchor();
        assert_eq!(stored.extra.get("anchor_version"), Some(&serde_json::json!(2)));
        let back = CodeAnchor::from_task_anchor(&stored).unwrap();
        assert_eq!(back.version, 2);
        assert_eq!(resolved(&back, COMPONENTS), resolved(&a, COMPONENTS));
        // A node anchor whose language is unknown to this build is orphaned, never range-matched.
        let mut odd = stored.clone();
        odd.extra.insert("language".into(), serde_json::json!("cobol"));
        assert!(CodeAnchor::from_task_anchor(&odd).unwrap().resolve(COMPONENTS).is_none());
    }

    #[test]
    fn previews_match_what_would_be_anchored() {
        let tree = parse_file(Path::new("App.tsx"), COMPONENTS).unwrap();
        let s = COMPONENTS.find("setOpen(true)").unwrap();
        match CodeAnchor::preview(Some(&tree), COMPONENTS, s..s + 5).unwrap() {
            AnchorPreview::Node { name, .. } => assert_eq!(name.as_deref(), Some("Login")),
            other => panic!("{other:?}"),
        }
        assert_eq!(CodeAnchor::preview(None, "plain text", 0..5), Ok(AnchorPreview::PlainText));
        assert!(CodeAnchor::preview(Some(&tree), COMPONENTS, 0..6).is_err(), "imports");
    }

    #[test]
    fn range_anchors_never_panic_on_bad_offsets() {
        let content = "city: Tromsø\nname: x\n";
        let o = content.find('ø').unwrap();
        // Inside a multi-byte character, reversed, and past the end: orphaned, not a crash.
        assert_eq!(range_anchor("x", o + 1, o + 3).resolve(content), None);
        assert_eq!(range_anchor("x", 5, 2).resolve(content), None);
        assert_eq!(range_anchor("x", 2, 999).resolve(content), None);
        let s = content.find("name").unwrap();
        assert_eq!(range_anchor("name", s, s + 4).resolve(content), Some(s..s + 4));
    }

    #[test]
    fn test_parse_source_code() {
        let source_code =
            "function helloWorld() {\n    console.log('Hello, world!');\n}\nhelloWorld();";
        let parse_result = parse_javascript(source_code);

        assert!(
            parse_result.is_ok(),
            "Failed to parse JavaScript source code"
        );

        let tree = parse_result.unwrap();
        let root_node = tree.root_node();

        assert_eq!(root_node.kind(), "program");

        let mut cursor = root_node.walk();
        let mut found_function = false;

        if cursor.goto_first_child() {
            loop {
                let node = cursor.node();
                if node.kind() == "function_declaration" {
                    let mut func_cursor = node.walk();
                    if func_cursor.goto_first_child() {
                        let mut found_name = false;
                        loop {
                            let child = func_cursor.node();
                            if child.kind() == "identifier" {
                                let name = child.utf8_text(source_code.as_bytes()).unwrap_or("");
                                if name == "helloWorld" {
                                    found_name = true;
                                    break;
                                }
                            }
                            if !func_cursor.goto_next_sibling() {
                                break;
                            }
                        }
                        if found_name {
                            found_function = true;
                            break;
                        }
                    }
                }

                if !cursor.goto_next_sibling() {
                    break;
                }
            }
        }

        assert!(
            found_function,
            "Could not find helloWorld function definition"
        );
    }

    #[test]
    fn test_parse_source_code_invalid() {
        let result = parse_javascript("");
        assert!(result.is_ok());

        let _tree = result.unwrap();
    }

    #[test]
    fn test_anchor_creation_and_resolution() -> Result<(), Box<dyn std::error::Error>> {
        let file_path = std::env::temp_dir().join("nexus_test_tree_sitter_anchor.js");
        let mut file = fs::File::create(&file_path)?;
        writeln!(file, "function helloWorld() {{")?;
        writeln!(file, "    console.log('Hello, world!');")?;
        writeln!(file, "}}")?;
        writeln!(file, "helloWorld();")?;
        drop(file);

        let content = fs::read_to_string(&file_path)?;

        let function_start = content.find("function helloWorld").unwrap();
        let function_end = content[function_start..].find("}").unwrap() + function_start + 1;
        let byte_range = function_start..function_end;

        let anchor = CodeAnchor::from_range(&file_path, byte_range.clone())
            .expect("Failed to create anchor");

        assert_eq!(anchor.node_type, "function_declaration");
        assert_eq!(anchor.node_name.as_deref(), Some("helloWorld"));
        assert_eq!(anchor.language, "javascript");

        let task_anchor = anchor.to_task_anchor();

        let mut new_content = String::new();
        new_content.push_str("// Added comment\n");
        new_content.push_str(&content);

        let restored_range = CodeAnchor::from_task_anchor(&task_anchor)
            .expect("Failed to convert task anchor")
            .resolve(&new_content)
            .expect("Failed to resolve anchor after modification");

        let expected_start = function_start + "// Added comment\n".len();
        let expected_end = function_end + "// Added comment\n".len();
        assert_eq!(restored_range.start, expected_start);
        assert_eq!(restored_range.end, expected_end);

        let restored_text = &new_content[restored_range.start..restored_range.end];
        assert_eq!(
            restored_text,
            "function helloWorld() {\n    console.log('Hello, world!');\n}"
        );

        fs::remove_file(&file_path)?;

        Ok(())
    }

    #[test]
    fn test_anchor_orphaned_when_deleted() {
        let file_path = std::env::temp_dir().join("nexus_test_tree_sitter_orphaned.js");
        let mut file = fs::File::create(&file_path).unwrap();
        writeln!(file, "function test() {{}}").unwrap();
        drop(file);

        let content = fs::read_to_string(&file_path).unwrap();
        let start = content.find("function").unwrap();
        let end = content[start..].find("}").unwrap() + start + 1;
        let range = start..end;

        let anchor = CodeAnchor::from_range(&file_path, range).unwrap();
        let task_anchor = anchor.to_task_anchor();

        let new_content = "";

        let result =
            CodeAnchor::from_task_anchor(&task_anchor).and_then(|a| a.resolve(new_content));

        assert!(result.is_none(), "Expected None when code is deleted");

        fs::remove_file(&file_path).unwrap();
    }

    #[test]
    fn test_resolve_anchor_command() {
        let temp_dir = std::env::temp_dir();
        let project_path = temp_dir.to_string_lossy().to_string();

        let file_path = temp_dir.join("nexus_test_resolve_command.js");
        let mut file = fs::File::create(&file_path).unwrap();
        writeln!(file, "function myTestFunction() {{}}").unwrap();
        drop(file);

        let anchor_file_rel = "nexus_test_resolve_command.js".to_string();
        let mut extra = BTreeMap::new();
        extra.insert(
            "node_type".to_string(),
            serde_json::Value::String("function_declaration".to_string()),
        );
        extra.insert(
            "node_name".to_string(),
            serde_json::Value::String("myTestFunction".to_string()),
        );
        extra.insert(
            "content_hash".to_string(),
            serde_json::Value::String(CodeAnchor::hash_content("function myTestFunction() {}")),
        );
        extra.insert(
            "language".to_string(),
            serde_json::Value::String("javascript".to_string()),
        );

        let task_anchor = TaskAnchor {
            file_path: anchor_file_rel,
            extra,
        };

        let result = crate::project::resolve_anchor(&project_path, task_anchor.clone()).unwrap();
        assert_eq!(
            result,
            AnchorResolution::Resolved {
                start_byte: 0,
                end_byte: 28
            }
        );

        fs::write(&file_path, "// Empty file").unwrap();
        let result_modified = crate::project::resolve_anchor(&project_path, task_anchor.clone()).unwrap();
        assert_eq!(result_modified, AnchorResolution::Orphaned);

        fs::remove_file(&file_path).unwrap();
        let result_deleted = crate::project::resolve_anchor(&project_path, task_anchor.clone()).unwrap();
        assert_eq!(result_deleted, AnchorResolution::Orphaned);
    }

    #[test]
    fn test_find_enclosing_function_or_class() {
        let source_code = "
class MyClass {
    myMethod() {
        let x = 10;
        console.log(x);
    }
}
function standaloneFunc() {
    return 42;
}
";
        let tree = parse_javascript(source_code).unwrap();

        let selection_start = source_code.find("let x = 10;").unwrap();
        let selection_end = selection_start + "let x = 10;".len();

        let enclosing =
            find_enclosing_function_or_class(&tree, selection_start..selection_end, source_code)
                .unwrap();
        assert_eq!(enclosing.node_type, "method_definition");
        assert_eq!(enclosing.name.as_deref(), Some("myMethod"));

        let selection_start = source_code.find("return 42;").unwrap();
        let selection_end = selection_start + "return 42;".len();

        let enclosing =
            find_enclosing_function_or_class(&tree, selection_start..selection_end, source_code)
                .unwrap();
        assert_eq!(enclosing.node_type, "function_declaration");
        assert_eq!(enclosing.name.as_deref(), Some("standaloneFunc"));

        let selection_start = source_code.find("MyClass").unwrap();
        let selection_end = selection_start + "MyClass".len();
        let enclosing =
            find_enclosing_function_or_class(&tree, selection_start..selection_end, source_code)
                .unwrap();
        assert_eq!(enclosing.node_type, "class_declaration");
        assert_eq!(enclosing.name.as_deref(), Some("MyClass"));
    }

    #[test]
    fn test_from_range_prefers_enclosing_function() {
        let source_code = "\
function outer() {
    let x = 1;
    function inner() {
        return x;
    }
    return inner();
}
";
        let inner_return_start = source_code.find("return x;").unwrap();
        let inner_return_end = inner_return_start + "return x;".len();
        let range = inner_return_start..inner_return_end;

        let file_path = std::env::temp_dir().join("nexus_test_enclosing.js");
        std::fs::write(&file_path, source_code).unwrap();

        let anchor = CodeAnchor::from_range(&file_path, range).expect("Should create anchor");

        assert_eq!(
            anchor.node_type, "function_declaration",
            "Expected enclosing function_declaration, got node_type '{}' with name '{:?}'",
            anchor.node_type, anchor.node_name
        );
        assert_eq!(anchor.node_name.as_deref(), Some("inner"));

        let outer_let_start = source_code.find("let x = 1;").unwrap();
        let outer_let_end = outer_let_start + "let x = 1;".len();
        let outer_range = outer_let_start..outer_let_end;

        let anchor2 =
            CodeAnchor::from_range(&file_path, outer_range).expect("Should create anchor");
        assert_eq!(
            anchor2.node_name.as_deref(),
            Some("outer"),
            "Expected outer, got '{:?}'",
            anchor2.node_name
        );

        std::fs::remove_file(&file_path).unwrap();
    }

    #[test]
    fn test_from_range_falls_back_when_no_function() {
        let source_code = "const x = 42;\n";
        let forty_two_start = source_code.find("42").unwrap();
        let forty_two_end = forty_two_start + "42".len();
        let range = forty_two_start..forty_two_end;

        let file_path = std::env::temp_dir().join("nexus_test_no_func.js");
        std::fs::write(&file_path, source_code).unwrap();

        let anchor = CodeAnchor::from_range(&file_path, range).expect("Should create anchor");

        // No function: a top-level constant is anchored by its declaration
        // (never by the bare literal, whose shape matches any other number).
        assert_eq!(anchor.node_type, "variable_declarator");
        assert_eq!(anchor.node_name.as_deref(), Some("x"));

        std::fs::remove_file(&file_path).unwrap();
    }

    #[test]
    fn test_anchor_creation_from_node() {
        let source_code = "function testFunction() {}";
        let tree = parse_javascript(source_code).unwrap();
        let root = tree.root_node();
        let node = root
            .descendant_for_byte_range(0, source_code.len())
            .unwrap();

        let mut stack = vec![node];
        let mut target_node = None;
        while let Some(n) = stack.pop() {
            if n.kind() == "function_declaration" {
                target_node = Some(n);
                break;
            }
            let mut cursor = n.walk();
            if cursor.goto_first_child() {
                loop {
                    stack.push(cursor.node());
                    if !cursor.goto_next_sibling() {
                        break;
                    }
                }
            }
        }

        let function_node = target_node.expect("Could not find function declaration node");
        let anchor = CodeAnchor::from_node("dummy.js", &function_node, source_code).unwrap();

        assert_eq!(anchor.node_type, "function_declaration");
        assert_eq!(anchor.node_name.as_deref(), Some("testFunction"));
        assert_eq!(anchor.language, "javascript");
        assert_eq!(anchor.content_hash, CodeAnchor::hash_content(source_code));
    }

    #[test]
    fn test_resolve_edited_not_renamed() {
        let file_path = "dummy_edited.js";
        let original_code = "function testFunction() {\n    return 1;\n}";
        let edited_code =
            "function testFunction() {\n    // Some comment addition\n    return 100;\n}";

        let anchor = CodeAnchor {
            file_path: file_path.to_string(),
            node_type: "function_declaration".to_string(),
            node_name: Some("testFunction".to_string()),
            content_hash: CodeAnchor::hash_content(original_code),
            hash_algorithm: CodeAnchor::HASH_ALGORITHM.to_string(),
            language: "javascript".to_string(),
            parent_node_type: None,
            parent_node_name: None,
            structural_hash: CodeAnchor::hash_structure(original_code),
            start_byte: None,
            end_byte: None,
            version: 1,
        };

        let range = anchor
            .resolve(edited_code)
            .expect("Should resolve even when body changed");
        let matched_text = &edited_code[range];
        assert_eq!(
            matched_text,
            "function testFunction() {\n    // Some comment addition\n    return 100;\n}"
        );
    }

    #[test]
    fn test_resolve_multiple_same_name_by_hash() {
        let file_path = "dummy_multi.js";
        let code = "
class ClassA {
    myMethod() { return 'A'; }
}
class ClassB {
    myMethod() { return 'B'; }
}
";
        let method_b_text = "myMethod() { return 'B'; }";
        let anchor = CodeAnchor {
            file_path: file_path.to_string(),
            node_type: "method_definition".to_string(),
            node_name: Some("myMethod".to_string()),
            content_hash: CodeAnchor::hash_content(method_b_text),
            hash_algorithm: CodeAnchor::HASH_ALGORITHM.to_string(),
            language: "javascript".to_string(),
            parent_node_type: None,
            parent_node_name: None,
            structural_hash: CodeAnchor::hash_structure(method_b_text),
            start_byte: None,
            end_byte: None,
            version: 1,
        };

        let range = anchor
            .resolve(code)
            .expect("Should resolve to the correct method definition using content hash");
        let matched_text = &code[range];
        assert_eq!(matched_text, method_b_text);
    }

    #[test]
    fn test_resolve_duplicate_method_after_edit_uses_class_context() {
        let original = "\
class ClassA {
    myMethod() { return 'A'; }
}
class ClassB {
    myMethod() { return 'B'; }
}
";
        let changed = "\
class ClassA {
    myMethod() { return 'A'; }
}
class ClassB {
    myMethod() { return 'B updated'; }
}
";
        let file_path =
            std::env::temp_dir().join(format!("nexus_anchor_context_{}.js", std::process::id()));
        fs::write(&file_path, original).unwrap();
        let selection_start = original.find("return 'B'").unwrap();
        let anchor = CodeAnchor::from_range(
            &file_path,
            selection_start..selection_start + "return 'B'".len(),
        )
        .unwrap();

        assert_eq!(
            anchor.parent_node_type.as_deref(),
            Some("class_declaration")
        );
        assert_eq!(anchor.parent_node_name.as_deref(), Some("ClassB"));

        let resolved = anchor
            .resolve(changed)
            .expect("Class context should disambiguate the method");
        assert_eq!(&changed[resolved], "myMethod() { return 'B updated'; }");
        fs::remove_file(&file_path).unwrap();
    }

    #[test]
    fn test_resolve_does_not_match_a_different_node_type() {
        let original = "function sameName() { return 1; }";
        let changed = "class sameName { method() {} }";
        let file_path =
            std::env::temp_dir().join(format!("nexus_anchor_type_{}.js", std::process::id()));
        fs::write(&file_path, original).unwrap();
        let anchor = CodeAnchor::from_range(&file_path, 0..original.len()).unwrap();

        assert!(anchor.resolve(changed).is_none());
        fs::remove_file(&file_path).unwrap();
    }

    #[test]
    fn test_from_range_rejects_non_utf8_byte_boundaries() {
        let source = "const café = 1;";
        let file_path =
            std::env::temp_dir().join(format!("nexus_anchor_utf8_{}.js", std::process::id()));
        fs::write(&file_path, source).unwrap();
        let inside_e_acute = source.find('é').unwrap() + 1;

        assert!(CodeAnchor::from_range(&file_path, inside_e_acute..source.len()).is_none());
        fs::remove_file(&file_path).unwrap();
    }

    #[test]
    fn test_tsx_sample_needs_tsx_grammar() {
        let tsx_source = r#"
import { useState } from "react";

interface Props { items: string[]; onPick: (item: string) => void }

export default function List({ items, onPick }: Props) {
  const [active, setActive] = useState<string | null>(null);
  return (
    <ul>
      {items.map((item) => (
        <li key={item} onClick={() => { setActive(item); onPick(item); }}>
          {item === active ? <b>{item}</b> : item}
        </li>
      ))}
    </ul>
  );
}
"#;

        let mut parser = Parser::new();
        parser
            .set_language(&tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into())
            .unwrap();
        let tree_ts = parser.parse(tsx_source, None).unwrap();
        let root_ts = tree_ts.root_node();
        let error_count_ts = count_nodes_of_kind(&root_ts, "ERROR");

        parser
            .set_language(&tree_sitter_typescript::LANGUAGE_TSX.into())
            .unwrap();
        let tree_tsx = parser.parse(tsx_source, None).unwrap();
        let root_tsx = tree_tsx.root_node();
        let error_count_tsx = count_nodes_of_kind(&root_tsx, "ERROR");

        assert_eq!(
            error_count_tsx, 0,
            "LANGUAGE_TSX should parse .tsx without errors"
        );
        assert!(
            error_count_ts > 0,
            "The plain TypeScript grammar must reject this JSX sample"
        );
    }

    #[test]
    fn test_tsx_grammar_has_no_errors() {
        let tsx_source = "\
import { useState } from \"react\";
function App() {
  const [x, setX] = useState(0);
  return <div>{x}</div>;
}
";
        let mut parser = Parser::new();
        parser
            .set_language(&tree_sitter_typescript::LANGUAGE_TSX.into())
            .unwrap();
        let tree = parser.parse(tsx_source, None).unwrap();
        let errors = count_nodes_of_kind(&tree.root_node(), "ERROR");
        assert_eq!(errors, 0, "LANGUAGE_TSX must parse JSX without ERROR nodes");
    }

    #[test]
    fn partial_tsx_selections_find_the_enclosing_function() {
        let source = "\
function App() {
    const [count, setCount] = useState(0);
    return <div>{count}</div>;
}
";
        let mut parser = Parser::new();
        parser
            .set_language(&tree_sitter_typescript::LANGUAGE_TSX.into())
            .unwrap();
        let tree = parser.parse(source, None).unwrap();
        let root = tree.root_node();

        let errors = count_nodes_of_kind(&root, "ERROR");
        assert_eq!(errors, 0, "Source must parse cleanly under LANGUAGE_TSX");

        let func_start = source.find("function App()").unwrap();

        let partial_end = source.find("useState").unwrap() + "useState".len();
        let info_partial = find_enclosing_function_or_class(&tree, func_start..partial_end, source);

        let inside_body = source.find("useState(0)").unwrap();
        let info_inside = find_enclosing_function_or_class(
            &tree,
            inside_body..inside_body + "useState(0)".len(),
            source,
        );

        let mid_token = source.find("useState").unwrap() + 2;
        let info_mid = find_enclosing_function_or_class(&tree, mid_token..mid_token + 3, source);

        let all_ok = info_partial.is_some() && info_inside.is_some() && info_mid.is_some();
        assert!(
            all_ok,
            "Partial or unbalanced selections must still find enclosing function/class"
        );
    }

    fn count_nodes_of_kind(root: &Node, kind: &str) -> usize {
        let mut count = 0;
        let mut stack = vec![*root];
        while let Some(node) = stack.pop() {
            if node.kind() == kind {
                count += 1;
            }
            let mut cursor = node.walk();
            if cursor.goto_first_child() {
                let mut children = Vec::new();
                loop {
                    children.push(cursor.node());
                    if !cursor.goto_next_sibling() {
                        break;
                    }
                }
                for child in children.into_iter().rev() {
                    stack.push(child);
                }
            }
        }
        count
    }

    #[test]
    fn test_resolve_nameless_by_hash_fallback() {
        let file_path = "dummy_nameless.js";
        let _original_code = "const f = () => {\n    return 'hello';\n};";
        let shifted_code = "\n\n// Shift line\nconst f = () => {\n    return 'hello';\n};";

        let arrow_func_text = "() => {\n    return 'hello';\n}";
        let anchor = CodeAnchor {
            file_path: file_path.to_string(),
            node_type: "arrow_function".to_string(),
            node_name: None,
            content_hash: CodeAnchor::hash_content(arrow_func_text),
            hash_algorithm: CodeAnchor::HASH_ALGORITHM.to_string(),
            language: "javascript".to_string(),
            parent_node_type: None,
            parent_node_name: None,
            structural_hash: CodeAnchor::hash_structure(arrow_func_text),
            start_byte: None,
            end_byte: None,
            version: 1,
        };

        let range = anchor
            .resolve(shifted_code)
            .expect("Should resolve nameless node by hash");
        let matched_text = &shifted_code[range];
        assert_eq!(matched_text, arrow_func_text);
    }
}
