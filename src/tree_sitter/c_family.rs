//! C and C++ declarations: names that live in declarator chains, specifiers
//! that only count when they have a body, and wrappers such as templates.
//!
//! Naming rules (v2 anchors):
//! * functions, methods and prototypes: the declarator's name as written plus
//!   the parameter types and `const`/`&` qualifiers, so an out-of-class
//!   definition is `Foo::bar(int) const`, a destructor `Foo::~Foo()`, an
//!   operator `operator==(const Foo&)`, a specialization `f<int>(int)`.
//!   Overloads therefore never share a name (the structural fallback could
//!   otherwise move an edited overload's anchor to its same-shaped sibling);
//!   parameter names and default values are left out, so renaming a
//!   parameter keeps the anchor, while changing a signature orphans it like
//!   a rename;
//! * `struct`/`union`/`enum`/`class` specifiers: their name, but only when they
//!   have a body (forward declarations and type uses are not declarations);
//! * `namespace`: its name (`a::b` for nested); anonymous ones have none;
//! * `typedef`, `using X = ...`, `concept`: the new name;
//! * file-scope `declaration`s (globals, constants, lambdas assigned to
//!   variables, function prototypes): the first declarator's name (with the
//!   signature for prototypes);
//! * `#define NAME` / `#define NAME(x)`: `NAME`, at file scope only.
//!
//! Every function returns `None`/does nothing for nodes that are not C-family
//! shaped (notably Python's `function_definition`, which has no `declarator`).

use tree_sitter::Node;

fn is_comment(n: &Node) -> bool {
    n.kind().contains("comment")
}

/// Whether `node` sits directly in the translation unit, looking through
/// preprocessor conditionals (include guards), `extern "C"`, namespaces and
/// templates.
pub(super) fn is_file_scope(node: &Node) -> bool {
    let mut cur = node.parent();
    while let Some(p) = cur {
        match p.kind() {
            "translation_unit" => return true,
            "preproc_ifdef" | "preproc_if" | "preproc_else" | "preproc_elif" | "preproc_elifdef" | "linkage_specification"
            | "declaration_list" | "namespace_definition" | "template_declaration" => cur = p.parent(),
            _ => return false,
        }
    }
    false
}

/// Source text with whitespace collapsed, and dropped wherever it only
/// separates punctuation (`Foo :: bar` -> `Foo::bar`, `operator ==` ->
/// `operator==`, but `operator new` stays).
fn normalized(node: &Node, content: &str) -> Option<String> {
    // A conversion operator's node also spans its parameter list and `const`:
    // the name stops after the target type (`Foo::operator bool`).
    let mut inner = *node;
    while inner.kind() == "qualified_identifier" {
        match inner.child_by_field_name("name") {
            Some(n) => inner = n,
            None => break,
        }
    }
    let end = match inner.child_by_field_name("type") {
        Some(ty) if inner.kind() == "operator_cast" => ty.end_byte(),
        _ => node.end_byte(),
    };
    let text = content.get(node.start_byte()..end)?;
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let chars: Vec<char> = text.split_whitespace().collect::<Vec<_>>().join(" ").chars().collect();
    let mut out = String::new();
    for (i, &c) in chars.iter().enumerate() {
        if c == ' ' {
            let prev = i.checked_sub(1).and_then(|j| chars.get(j)).copied().unwrap_or(' ');
            let next = chars.get(i + 1).copied().unwrap_or(' ');
            if !(is_word(prev) && is_word(next)) {
                continue;
            }
        }
        out.push(c);
    }
    (!out.is_empty()).then_some(out)
}

/// The name at the bottom of a declarator chain
/// (`*Foo::bar(int)` -> `Foo::bar`).
fn declarator_name(declarator: Node, content: &str) -> Option<String> {
    let mut cur = declarator;
    for _ in 0..64 {
        match cur.kind() {
            "identifier" | "field_identifier" | "qualified_identifier" | "destructor_name" | "operator_name" | "template_function"
            | "template_method" | "operator_cast" | "type_identifier" => return normalized(&cur, content),
            "parenthesized_declarator" | "attributed_declarator" | "reference_declarator" => {
                let mut c = cur.walk();
                let next = cur.named_children(&mut c).find(|n| !is_comment(n) && !n.kind().starts_with("attribute"));
                cur = next?;
            }
            _ => cur = cur.child_by_field_name("declarator")?,
        }
    }
    None
}

/// The innermost name node of a declarator chain (`*a[3]` -> `a`), if any.
fn declarator_name_node(declarator: Node) -> Option<Node> {
    let mut cur = declarator;
    for _ in 0..64 {
        match cur.kind() {
            "identifier" | "field_identifier" | "qualified_identifier" | "destructor_name" | "operator_name" | "template_function"
            | "template_method" | "operator_cast" | "type_identifier" => return Some(cur),
            _ => {
                let next = cur.child_by_field_name("declarator").or_else(|| {
                    let mut c = cur.walk();
                    let found = cur.named_children(&mut c).find(|n| !is_comment(n) && !n.kind().starts_with("attribute"));
                    found
                });
                cur = next?;
            }
        }
    }
    None
}

/// The `function_declarator` that makes `declarator` a function (as opposed
/// to a pointer to one: in `int (*cb)(int)` the pointer sits between the
/// function declarator and the name, so `cb` is a variable).
fn own_function_declarator(declarator: Node) -> Option<Node> {
    let mut cur = declarator;
    let mut function = None;
    for _ in 0..64 {
        match cur.kind() {
            "identifier" | "field_identifier" | "qualified_identifier" | "destructor_name" | "operator_name" | "template_function"
            | "template_method" | "operator_cast" | "type_identifier" => return function,
            "function_declarator" => {
                function = Some(cur);
                cur = cur.child_by_field_name("declarator")?;
            }
            "pointer_declarator" | "reference_declarator" | "array_declarator" => {
                function = None;
                let mut c = cur.walk();
                let next = cur
                    .child_by_field_name("declarator")
                    .or_else(|| cur.named_children(&mut c).find(|n| !is_comment(n) && !n.kind().starts_with("attribute")));
                cur = next?;
            }
            "parenthesized_declarator" | "attributed_declarator" => {
                let mut c = cur.walk();
                let next = cur.named_children(&mut c).find(|n| !is_comment(n) && !n.kind().starts_with("attribute"));
                cur = next?;
            }
            _ => cur = cur.child_by_field_name("declarator")?,
        }
    }
    None
}

/// Whitespace-normalized text of `content[start..end]` with the `cut` range removed.
fn normalized_without(content: &str, start: usize, end: usize, cut: Option<std::ops::Range<usize>>) -> Option<String> {
    let mut text = String::new();
    match cut.filter(|c| c.start >= start && c.end <= end) {
        Some(c) => {
            text.push_str(content.get(start..c.start)?);
            text.push(' ');
            text.push_str(content.get(c.end..end)?);
        }
        None => text.push_str(content.get(start..end)?),
    }
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let chars: Vec<char> = text.split_whitespace().collect::<Vec<_>>().join(" ").chars().collect();
    let mut out = String::new();
    for (i, &c) in chars.iter().enumerate() {
        if c == ' ' {
            let prev = i.checked_sub(1).and_then(|j| chars.get(j)).copied().unwrap_or(' ');
            let next = chars.get(i + 1).copied().unwrap_or(' ');
            if !(is_word(prev) && is_word(next)) {
                continue;
            }
        }
        out.push(c);
    }
    Some(out)
}

/// One parameter's type as written, without its name or default value
/// (`const std::string& name = ""` -> `const std::string&`).
fn parameter_type(param: Node, content: &str) -> Option<String> {
    if param.kind() == "variadic_parameter" || param.kind() == "..." {
        return Some("...".to_string());
    }
    let declarator = param.child_by_field_name("declarator");
    let end = match (declarator, param.child_by_field_name("type")) {
        (Some(d), _) => d.end_byte(),
        (None, Some(t)) if param.child_by_field_name("default_value").is_some() => t.end_byte(),
        _ => param.end_byte(),
    };
    let cut = declarator.and_then(declarator_name_node).filter(|n| n.kind() == "identifier").map(|n| n.byte_range());
    normalized_without(content, param.start_byte(), end, cut)
}

/// `(int, const char*) const` for a function declarator: the parameter types
/// and the qualifiers C++ overloads on, so overloads get distinct names.
fn signature(function: Node, content: &str) -> Option<String> {
    let params = function.child_by_field_name("parameters")?;
    let mut c = params.walk();
    let types: Vec<String> = params
        .children(&mut c)
        .filter(|p| p.is_named() && !is_comment(p) || p.kind() == "...")
        .map(|p| parameter_type(p, content))
        .collect::<Option<_>>()?;
    let mut out = format!("({})", types.join(", "));
    let mut c = function.walk();
    for q in function.named_children(&mut c).filter(|q| matches!(q.kind(), "type_qualifier" | "ref_qualifier")) {
        let text = normalized_without(content, q.start_byte(), q.end_byte(), None)?;
        if !text.starts_with('&') {
            out.push(' ');
        }
        out.push_str(&text);
    }
    Some(out)
}

/// A function's name with its signature (`Foo::bar(int) const`); other
/// declarators just their name.
fn function_or_declarator_name(declarator: Node, content: &str) -> Option<String> {
    let name = declarator_name(declarator, content)?;
    match own_function_declarator(declarator) {
        Some(function) => Some(format!("{name}{}", signature(function, content)?)),
        None => Some(name),
    }
}

fn has_body_specifier(node: &Node) -> bool {
    node.child_by_field_name("type").is_some_and(|t| {
        matches!(t.kind(), "struct_specifier" | "union_specifier" | "enum_specifier" | "class_specifier") && t.child_by_field_name("body").is_some()
    })
}

/// `Some(name)` (possibly `Some(None)`) when `node` is a C/C++ kind that this
/// module names; `None` to leave the node to the other languages' rules.
pub(super) fn declaration_name(node: &Node, content: &str) -> Option<Option<String>> {
    Some(match node.kind() {
        // Python's `function_definition` has `name`, not `declarator`.
        "function_definition" => function_or_declarator_name(node.child_by_field_name("declarator")?, content),
        "struct_specifier" | "union_specifier" | "enum_specifier" | "class_specifier" => {
            if node.child_by_field_name("body").is_some() {
                node.child_by_field_name("name").and_then(|n| normalized(&n, content))
            } else {
                None
            }
        }
        "namespace_definition" | "concept_definition" => node.child_by_field_name("name").and_then(|n| normalized(&n, content)),
        "alias_declaration" => node.child_by_field_name("name").filter(|_| is_file_scope(node)).and_then(|n| normalized(&n, content)),
        "preproc_def" | "preproc_function_def" => node.child_by_field_name("name").filter(|_| is_file_scope(node)).and_then(|n| normalized(&n, content)),
        "type_definition" => {
            if !is_file_scope(node) {
                return Some(None);
            }
            let mut c = node.walk();
            let first = node.children_by_field_name("declarator", &mut c).next();
            first.and_then(|d| declarator_name(d, content))
        }
        "declaration" => {
            if !is_file_scope(node) || has_body_specifier(node) {
                return Some(None);
            }
            let mut c = node.walk();
            let first = node.children_by_field_name("declarator", &mut c).next();
            first.and_then(|d| function_or_declarator_name(d, content))
        }
        _ => return None,
    })
}

/// The single declaration a wrapper holds: the inside of a `template <...>`,
/// of `extern "C" ...`, or the struct in `struct S { ... } s;`.
pub(super) fn unwrap<'t>(node: &Node<'t>) -> Option<Node<'t>> {
    let single = |parent: &Node<'t>, skip: Option<usize>| -> Option<Node<'t>> {
        let mut c = parent.walk();
        let named: Vec<Node> = parent.named_children(&mut c).filter(|n| !is_comment(n) && Some(n.id()) != skip).collect();
        (named.len() == 1).then(|| named[0])
    };
    match node.kind() {
        "template_declaration" => {
            let params = node.child_by_field_name("parameters").map(|p| p.id());
            let mut c = node.walk();
            let named: Vec<Node> = node
                .named_children(&mut c)
                .filter(|n| !is_comment(n) && Some(n.id()) != params && n.kind() != "requires_clause")
                .collect();
            (named.len() == 1).then(|| named[0])
        }
        "linkage_specification" => {
            let body = node.child_by_field_name("body")?;
            if body.kind() == "declaration_list" {
                single(&body, None)
            } else {
                Some(body)
            }
        }
        "declaration" if has_body_specifier(node) => node.child_by_field_name("type"),
        _ => None,
    }
}
