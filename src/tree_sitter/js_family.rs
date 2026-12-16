//! JavaScript/TypeScript naming rules that go beyond the shared ones in the
//! parent module: object-literal properties, CommonJS assignments, anonymous
//! default-exported classes and TypeScript module/signature declarations.
//!
//! Every rule here is keyed on grammar kinds that only the JavaScript and
//! TypeScript grammars have (`object`, `member_expression`, `arrow_function`,
//! ...), so Python and C/C++ nodes of the same-looking kinds (`pair`,
//! `assignment_expression`) are never named by it.

use super::{at_top_level, text_of, FUNCTION_VALUES, NAMING_KINDS, VALUE_WRAPPERS};
use tree_sitter::Node;

/// TypeScript declarations an anchor can attach to directly (named by the
/// `name` field): namespaces, ambient modules, overload / `declare` function
/// signatures, and body-less class and interface methods.
pub(super) const DECLARATION_KINDS: &[&str] =
    &["internal_module", "module", "function_signature", "abstract_method_signature", "method_signature"];

/// A class expression: `const Foo = class {}`, `export default class {}`.
/// (`class` is also an anonymous keyword token in some grammars, so it must be named.)
pub(super) fn is_class_value(node: &Node) -> bool {
    node.kind() == "class" && node.is_named()
}

/// Whether `node` is (a wrapper around) something that holds a function or
/// an object of functions: the values whose property name is worth anchoring.
fn holds_function(node: Node) -> bool {
    match node.kind() {
        k if FUNCTION_VALUES.contains(&k) => node.is_named(),
        "object" | "class" => true,
        "parenthesized_expression" | "as_expression" | "satisfies_expression" | "non_null_expression" | "type_assertion" => {
            let mut cursor = node.walk();
            let first = node.named_children(&mut cursor).next();
            first.is_some_and(holds_function)
        }
        "call_expression" => {
            let Some(args) = node.child_by_field_name("arguments").filter(|a| a.kind() == "arguments") else { return false };
            let mut cursor = args.walk();
            let found = args.named_children(&mut cursor).any(holds_function);
            found
        }
        _ => false,
    }
}

/// Whether the object literal `object` is the value of something that names
/// it: `const api = {...}`, `export default {...}`, a top-level
/// `module.exports = {...}`, or a property of such an object. `foo({...})` is
/// not named, so its callbacks keep rolling up to the enclosing declaration.
fn object_is_named(object: Node) -> bool {
    let mut current = object;
    while let Some(parent) = current.parent() {
        let kind = parent.kind();
        if NAMING_KINDS.contains(&kind) {
            return parent.child_by_field_name("value").is_some_and(|v| v.byte_range().contains(&object.start_byte()));
        }
        match kind {
            "export_statement" => return true,
            "assignment_expression" => return assignment_names(&parent, &current),
            "pair" => {
                let Some(outer) = parent.parent().filter(|o| o.kind() == "object") else { return false };
                if parent.child_by_field_name("value").map(|v| v.id()) != Some(current.id()) {
                    return false;
                }
                current = outer;
            }
            "call_expression" if parent.child_by_field_name("function").is_some_and(|f| f.id() == current.id()) => return false,
            k if VALUE_WRAPPERS.contains(&k) => current = parent,
            _ => return false,
        }
    }
    false
}

/// Whether the `pair` (`key: value` in an object literal) names its value.
pub(super) fn pair_names(pair: &Node, value: &Node) -> bool {
    pair.kind() == "pair"
        && pair.parent().is_some_and(|o| o.kind() == "object" && object_is_named(o))
        && pair.child_by_field_name("value").is_some_and(|v| v.byte_range().contains(&value.start_byte()))
}

/// Whether a top-level assignment names `value` (the node, or a wrapper
/// around the function, that is the assignment's right-hand side):
/// `module.exports = ...`, `exports.handler = ...`, `Foo.prototype.bar = ...`
/// or `setup = () => ...`. Inside functions an assignment stays part of
/// the function (`this.onClick = () => ...`).
pub(super) fn assignment_names(assignment: &Node, value: &Node) -> bool {
    assignment.kind() == "assignment_expression"
        && assignment.child_by_field_name("right").is_some_and(|r| r.byte_range().contains(&value.start_byte()))
        && assignment.child_by_field_name("left").is_some_and(|l| matches!(l.kind(), "member_expression" | "identifier"))
        && at_top_level(assignment)
}

/// Names for `pair`, `assignment_expression` and `class` nodes.
pub(super) fn declaration_name(node: &Node, content: &str) -> Option<String> {
    match node.kind() {
        "class" => {
            if !node.is_named() {
                return None;
            }
            match node.child_by_field_name("name").and_then(|n| text_of(&n, content)) {
                Some(n) => Some(n.to_string()),
                None => node.parent().filter(|p| p.kind() == "export_statement").map(|_| "default".to_string()),
            }
        }
        "pair" => {
            let value = node.child_by_field_name("value")?;
            if !node.parent().is_some_and(|o| o.kind() == "object") || !holds_function(value) || !pair_names(node, &value) {
                return None;
            }
            let key = node.child_by_field_name("key")?;
            let text = text_of(&key, content)?;
            Some(if key.kind() == "string" { text.trim_matches(['"', '\'']).to_string() } else { text.to_string() })
        }
        "assignment_expression" => {
            let left = node.child_by_field_name("left")?;
            let right = node.child_by_field_name("right")?;
            let function_value = FUNCTION_VALUES.contains(&right.kind()) && right.is_named();
            let ok = match left.kind() {
                "member_expression" => true,
                "identifier" => function_value,
                _ => false,
            };
            if !ok || !at_top_level(node) {
                return None;
            }
            text_of(&left, content).map(str::to_string)
        }
        _ => None,
    }
}

/// Name of a TypeScript overload or ambient signature (`function_signature`,
/// `method_signature`, `abstract_method_signature`): the name and parameter
/// types, `parse(Foo, Opts?)`. Overloads share a name and often a shape, so
/// without the types an edited overload's anchor could move to a sibling.
/// Parameter names are left out, so renaming one keeps the anchor.
pub(super) fn signature_name(node: &Node, content: &str) -> Option<String> {
    let name = text_of(&node.child_by_field_name("name")?, content)?;
    let params = node.child_by_field_name("parameters")?;
    let mut cursor = params.walk();
    let types: Vec<String> = params
        .named_children(&mut cursor)
        .filter(|p| !p.kind().contains("comment"))
        .map(|p| {
            let ty = p
                .child_by_field_name("type")
                .and_then(|t| text_of(&t, content))
                .map(|t| t.trim_start_matches(':').split_whitespace().collect::<Vec<_>>().join(" "))
                .unwrap_or_default();
            let rest = p.child_by_field_name("pattern").is_some_and(|pt| pt.kind() == "rest_pattern");
            let optional = p.kind() == "optional_parameter";
            format!("{}{ty}{}", if rest { "..." } else { "" }, if optional { "?" } else { "" })
        })
        .collect();
    Some(format!("{name}({})", types.join(", ")))
}
