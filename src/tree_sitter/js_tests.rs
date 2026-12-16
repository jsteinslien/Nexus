//! JavaScript/TypeScript anchoring tests.

#![allow(unused_imports)]
use super::*;

fn anchor_at(path: &str, content: &str, needle: &str) -> CodeAnchor {
    let start = content.find(needle).unwrap_or_else(|| panic!("{needle:?} not in content"));
    CodeAnchor::from_content_range(path, content, start..start + needle.len()).unwrap()
}

fn try_anchor(path: &str, content: &str, needle: &str) -> Result<CodeAnchor, String> {
    let start = content.find(needle).unwrap_or_else(|| panic!("{needle:?} not in content"));
    CodeAnchor::from_content_range(path, content, start..start + needle.len())
}

fn resolved<'a>(anchor: &CodeAnchor, content: &'a str) -> Option<&'a str> {
    anchor.resolve(content).map(|r| &content[r])
}

/// (node kind, name) a selection of `needle` would anchor to.
fn target(path: &str, content: &str, needle: &str) -> Option<(String, Option<String>)> {
    let start = content.find(needle).unwrap_or_else(|| panic!("{needle:?} not in content"));
    let tree = parse_file(Path::new(path), content)?;
    let node = anchor_target(&tree, start..start + needle.len(), content)?;
    Some((node.kind().to_string(), declaration_name(&node, content)))
}

fn assert_target(path: &str, content: &str, needle: &str, kind: &str, name: &str) {
    assert_eq!(target(path, content, needle), Some((kind.to_string(), Some(name.to_string()))), "selecting {needle:?}");
}

fn has_error(path: &str, content: &str) -> bool {
    parse_file(Path::new(path), content).unwrap().root_node().has_error()
}

/// Anchor `needle`, then check it survives a body edit and a move.
fn survives_edit(path: &str, content: &str, needle: &str, inner: &str) {
    let anchor = anchor_at(path, content, needle);
    let edited = content.replacen(inner, &format!("{inner} /* edited */"), 1);
    assert_ne!(edited, content);
    let found = resolved(&anchor, &edited).unwrap_or_else(|| panic!("orphaned after edit: {needle:?}"));
    assert!(found.contains("/* edited */"), "resolved to the wrong node: {found:?}");
    let moved = format!("// header\nconst pad = 1;\n\n{edited}");
    assert!(resolved(&anchor, &moved).is_some(), "orphaned after move: {needle:?}");
}

// ---- JSX ---------------------------------------------------------------------

const JSX: &str = r#"import React from "react";

export function App({ title, ...props }) {
  return (
    <>
      <Header {...props} title={title} />
      <ul>{items.map((x) => <li key={x}>{x}</li>)}</ul>
      <Menu.Item onClick={() => go()} />
    </>
  );
}

const Card = ({ children }) => <div className="card">{children}</div>;

export default class Panel extends React.Component {
  render() {
    return <section>{this.props.children}</section>;
  }
}
"#;

#[test]
fn jsx_parses_without_errors_and_components_anchor() {
    for p in ["a.jsx", "a.js", "a.mjs", "a.cjs"] {
        assert!(!has_error(p, JSX), "{p}");
    }
    assert_target("a.jsx", JSX, "<Header {...props} title={title} />", "function_declaration", "App");
    assert_target("a.jsx", JSX, "<li key={x}>{x}</li>", "function_declaration", "App");
    assert_target("a.jsx", JSX, "<div className=\"card\">", "variable_declarator", "Card");
    assert_target("a.jsx", JSX, "<section>", "method_definition", "render");
    survives_edit("a.jsx", JSX, "<div className=\"card\">{children}</div>", "{children}");
}

#[test]
fn tsx_components_anchor() {
    let src = "export const Row = <T,>({ item }: { item: T }) => <tr>{String(item)}</tr>;\nexport default function Page(): JSX.Element { return <><Row item={1} /></>; }\n";
    assert!(!has_error("a.tsx", src));
    assert_target("a.tsx", src, "<tr>", "variable_declarator", "Row");
    assert_target("a.tsx", src, "<Row item={1} />", "function_declaration", "Page");
}

#[test]
fn module_extensions_use_the_right_grammar() {
    for p in ["a.mjs", "a.cjs"] {
        assert_eq!(SupportedLanguage::from_path(Path::new(p)), SupportedLanguage::JavaScript);
        assert_target(p, "export function f() { return 1; }\n", "return 1", "function_declaration", "f");
    }
    for p in ["a.mts", "a.cts", "a.ts"] {
        assert_eq!(SupportedLanguage::from_path(Path::new(p)), SupportedLanguage::TypeScript);
        assert_target(p, "export function f(a: number): number { return a; }\n", "return a", "function_declaration", "f");
    }
}

// ---- TypeScript declarations -------------------------------------------------

const TS_DECLS: &str = r#"namespace Shapes {
  export function area(r: number) { return r * r; }
  export class Circle { radius = 1; }
}

export namespace Outer.Inner {
  export const value = 1;
}

declare module "legacy-lib" {
  export function legacy(a: string): void;
}

declare function ping(host: string): void;

function parse(a: string): string;
function parse(a: number): number;
function parse(a: any) { return a; }

export abstract class Base {
  abstract run(): void;
  abstract get id(): number;
  describe(a: string): string;
  describe(a: number): string;
  describe(a: any) { return String(a); }
}

export interface Repo {
  find(id: string): Promise<void>;
  name: string;
}

export const enum Level { Low, High }
declare const VERSION: string;
export default class {}
"#;

#[test]
fn ts_namespaces_and_modules_anchor() {
    assert!(!has_error("a.ts", TS_DECLS));
    // Members of a namespace are part of it; their own functions and classes anchor.
    assert_target("a.ts", TS_DECLS, "export const value = 1;", "internal_module", "Outer.Inner");
    assert_target("a.ts", TS_DECLS, "namespace Shapes {\n  export function area(r: number) { return r * r; }\n  export class Circle { radius = 1; }\n}", "internal_module", "Shapes");
    assert_target("a.ts", TS_DECLS, "export namespace Outer.Inner {\n  export const value = 1;\n}", "internal_module", "Outer.Inner");
    assert_target("a.ts", TS_DECLS, "declare module \"legacy-lib\" {\n  export function legacy(a: string): void;\n}", "module", "\"legacy-lib\"");
    assert_target("a.ts", TS_DECLS, "return r * r", "function_declaration", "area");
    let a = anchor_at("a.ts", TS_DECLS, "return r * r");
    assert_eq!(a.parent_node_type.as_deref(), Some("internal_module"));
    assert_eq!(a.parent_node_name.as_deref(), Some("Shapes"));
    survives_edit("a.ts", TS_DECLS, "return r * r", "return r * r;");
}

#[test]
fn ts_namespace_whole_declaration_anchors_and_survives() {
    let needle = "namespace Shapes {\n  export function area(r: number) { return r * r; }\n  export class Circle { radius = 1; }\n}";
    let a = anchor_at("a.ts", TS_DECLS, needle);
    assert_eq!(a.node_name.as_deref(), Some("Shapes"));
    let edited = TS_DECLS.replace("radius = 1;", "radius = 2;");
    assert!(resolved(&a, &edited).unwrap().starts_with("namespace Shapes"));
    let renamed = edited.replace("namespace Shapes", "namespace Figures");
    assert!(a.resolve(&renamed).is_none());
}

#[test]
fn ts_ambient_and_overload_signatures_anchor() {
    assert_target("a.ts", TS_DECLS, "declare function ping(host: string): void;", "function_signature", "ping(string)");
    assert_target("a.ts", TS_DECLS, "function parse(a: string): string;", "function_signature", "parse(string)");
    assert_target("a.ts", TS_DECLS, "function parse(a: any) { return a; }", "function_declaration", "parse");
    // Overloads of one name stay distinguishable.
    let sig_a = anchor_at("a.ts", TS_DECLS, "function parse(a: string): string;");
    let sig_b = anchor_at("a.ts", TS_DECLS, "function parse(a: number): number;");
    assert_eq!(resolved(&sig_a, TS_DECLS), Some("function parse(a: string): string;"));
    assert_eq!(resolved(&sig_b, TS_DECLS), Some("function parse(a: number): number;"));
    let moved = format!("const x = 1;\n{TS_DECLS}");
    assert_eq!(resolved(&sig_b, &moved), Some("function parse(a: number): number;"));
}

#[test]
fn ts_abstract_and_interface_members_anchor() {
    assert_target("a.ts", TS_DECLS, "abstract run(): void", "abstract_method_signature", "run()");
    assert_target("a.ts", TS_DECLS, "describe(a: any) { return String(a); }", "method_definition", "describe");
    assert_target("a.ts", TS_DECLS, "describe(a: string): string", "method_signature", "describe(string)");
    assert_target("a.ts", TS_DECLS, "find(id: string): Promise<void>", "method_signature", "find(string)");
    let a = anchor_at("a.ts", TS_DECLS, "abstract run(): void");
    assert_eq!(a.parent_node_name.as_deref(), Some("Base"));
    let moved = TS_DECLS.replace("export abstract class Base {", "export abstract class Base {\n  extra = 1;");
    assert_eq!(resolved(&a, &moved), Some("abstract run(): void"));
    // A property of an interface still anchors the interface.
    assert_target("a.ts", TS_DECLS, "name: string;", "interface_declaration", "Repo");
}

#[test]
fn ts_enums_and_ambient_consts() {
    assert_target("a.ts", TS_DECLS, "export const enum Level { Low, High }", "enum_declaration", "Level");
    assert_target("a.ts", TS_DECLS, "declare const VERSION: string;", "variable_declarator", "VERSION");
}

#[test]
fn export_default_anonymous_class_and_function() {
    assert_target("a.ts", TS_DECLS, "export default class {}", "class", "default");
    let js = "export default function () { return 1; }\n";
    assert_target("a.js", js, "return 1", "function_expression", "default");
    let cls = "export default class {\n  go() { return 1; }\n}\n";
    assert_target("a.js", cls, "return 1", "method_definition", "go");
    assert_target("a.js", cls, "export default class {\n  go() { return 1; }\n}", "class", "default");
    let arrow = "export default async () => { await run(); };\n";
    assert_target("a.js", arrow, "await run()", "arrow_function", "default");
    survives_edit("a.js", cls, "export default class {\n  go() { return 1; }\n}", "return 1;");
}

// ---- object literals, classes, expressions ----------------------------------

const OBJ: &str = r#"const api = {
  load() { return fetch("/a"); },
  save: async () => { await post(); },
  get size() { return 1; },
  nested: { run: function () { return 2; } },
  list: items.map((x) => x + 1),
};

foo({ onClick: () => { click(); } });

export default {
  data: () => ({ a: 1 }),
  methods: { go() { return 3; } },
};
"#;

#[test]
fn object_literal_functions_anchor_by_property_name() {
    assert_target("a.js", OBJ, "return fetch", "method_definition", "load");
    assert_target("a.js", OBJ, "await post()", "pair", "save");
    assert_target("a.js", OBJ, "return 2", "pair", "run");
    assert_target("a.js", OBJ, "return 1; }", "method_definition", "size");
    let a = anchor_at("a.js", OBJ, "await post()");
    assert_eq!(a.parent_node_type.as_deref(), Some("variable_declarator"));
    assert_eq!(a.parent_node_name.as_deref(), Some("api"));
    survives_edit("a.js", OBJ, "await post()", "await post();");
    assert_target("a.js", OBJ, "a: 1", "pair", "data");
    assert_target("a.js", OBJ, "return 3", "method_definition", "go");
}

#[test]
fn object_property_with_nested_object_is_context() {
    let a = anchor_at("a.js", OBJ, "return 2");
    assert_eq!(a.parent_node_type.as_deref(), Some("pair"));
    assert_eq!(a.parent_node_name.as_deref(), Some("nested"));
}

#[test]
fn callbacks_in_unowned_objects_and_arrays_roll_up() {
    // `foo({ onClick: ... })` is not a declaration: nothing at top level to anchor.
    assert!(try_anchor("a.js", OBJ, "click()").is_err());
    // A non-function property of a named object anchors the object.
    assert_target("a.js", OBJ, "items.map((x) => x + 1)", "variable_declarator", "api");
    let comp = "function C() {\n  return use({ onClick: () => { go(); } });\n}\n";
    assert_target("a.js", comp, "go()", "function_declaration", "C");
}

const CLASSES: &str = r#"class Store {
  static create() { return new Store(); }
  #secret() { return 1; }
  #handler = () => { log(); };
  get value() { return this.v; }
  set value(v) { this.v = v; }
  *items() { yield 1; }
  async load() { await x; }
  static { init(); }
  static count = 0;
  onTick = async () => { tick(); };
}

const Foo = class { m() { return 1; } };
const Bar = class Baz { n() { return 2; } };
function* gen() { yield 1; }
async function* agen() { yield 2; }
export async function load() { await y; }
export const fetchAll = async () => { await z; };
"#;

#[test]
fn class_features_anchor() {
    assert!(!has_error("a.js", CLASSES));
    assert_target("a.js", CLASSES, "return new Store()", "method_definition", "create");
    assert_target("a.js", CLASSES, "#secret() { return 1; }", "method_definition", "#secret");
    assert_target("a.js", CLASSES, "log()", "field_definition", "#handler");
    assert_target("a.js", CLASSES, "*items() { yield 1; }", "method_definition", "items");
    assert_target("a.js", CLASSES, "await x", "method_definition", "load");
    assert_target("a.js", CLASSES, "tick()", "field_definition", "onTick");
    // Static blocks belong to the class.
    assert_target("a.js", CLASSES, "init()", "class_declaration", "Store");
    assert_target("a.js", CLASSES, "static count = 0;", "class_declaration", "Store");
    survives_edit("a.js", CLASSES, "log()", "log();");
}

#[test]
fn class_expressions_and_generators_anchor() {
    assert_target("a.js", CLASSES, "m() { return 1; }", "method_definition", "m");
    assert_target("a.js", CLASSES, "const Foo = class { m() { return 1; } };", "variable_declarator", "Foo");
    let a = anchor_at("a.js", CLASSES, "m() { return 1; }");
    assert_eq!(a.parent_node_name.as_deref(), Some("Foo"));
    assert_target("a.js", CLASSES, "const Bar = class Baz { n() { return 2; } };", "variable_declarator", "Bar");
    assert_target("a.js", CLASSES, "function* gen() { yield 1; }", "generator_function_declaration", "gen");
    assert_target("a.js", CLASSES, "yield 2", "generator_function_declaration", "agen");
    assert_target("a.js", CLASSES, "await y", "function_declaration", "load");
    assert_target("a.js", CLASSES, "await z", "variable_declarator", "fetchAll");
}

#[test]
fn hoc_and_tagged_template_wrappers() {
    let src = "const A = React.memo(function Named() { return 1; });\nconst B = styled.div`color: red;`;\nconst C = memo(forwardRef((p, r) => { return 3; }));\nexport const D = styled(Button)`\n  color: ${(p) => p.c};\n`;\n";
    assert!(!has_error("a.jsx", src));
    assert_target("a.jsx", src, "return 1", "variable_declarator", "A");
    assert_target("a.jsx", src, "color: red;", "variable_declarator", "B");
    assert_target("a.jsx", src, "return 3", "variable_declarator", "C");
    assert_target("a.jsx", src, "p.c", "variable_declarator", "D");
    survives_edit("a.jsx", src, "return 3", "return 3;");
}

// ---- CommonJS ----------------------------------------------------------------

const CJS: &str = r#"const fs = require("fs");

module.exports = function () { return 1; };

exports.handler = async (event) => { await run(event); };

exports.other = function other() { return 5; };

Foo.prototype.bar = function () { return 2; };

module.exports.config = { a: 1, b: 2 };

module.exports = { a, b };

setup = () => { return 4; };

function helper() {
  this.x = () => { return 3; };
}
"#;

#[test]
fn commonjs_exports_anchor() {
    assert!(!has_error("a.cjs", CJS));
    assert_target("a.cjs", CJS, "return 1", "assignment_expression", "module.exports");
    assert_target("a.cjs", CJS, "await run(event)", "assignment_expression", "exports.handler");
    assert_target("a.cjs", CJS, "return 5", "assignment_expression", "exports.other");
    assert_target("a.cjs", CJS, "return 2", "assignment_expression", "Foo.prototype.bar");
    assert_target("a.cjs", CJS, "a: 1", "assignment_expression", "module.exports.config");
    assert_target("a.cjs", CJS, "{ a, b }", "assignment_expression", "module.exports");
    assert_target("a.cjs", CJS, "return 4", "assignment_expression", "setup");
    // Inside a function, `this.x = () => ...` is part of the function.
    assert_target("a.cjs", CJS, "return 3", "function_declaration", "helper");
    // `const fs = require(...)` is still an ordinary top-level constant.
    assert_target("a.cjs", CJS, "require(\"fs\")", "variable_declarator", "fs");
}

#[test]
fn commonjs_anchors_survive_edits_and_moves() {
    survives_edit("a.cjs", CJS, "await run(event)", "await run(event);");
    survives_edit("a.cjs", CJS, "return 2", "return 2;");
    // Two `module.exports =` statements: the text decides.
    let a = anchor_at("a.cjs", CJS, "module.exports = { a, b };");
    assert_eq!(resolved(&a, CJS), Some("module.exports = { a, b }"));
    let b = anchor_at("a.cjs", CJS, "module.exports = function () { return 1; }");
    assert_eq!(resolved(&b, CJS), Some("module.exports = function () { return 1; }"));
}

#[test]
fn whole_statement_selection_of_commonjs_export() {
    let a = anchor_at("a.js", CJS, "exports.handler = async (event) => { await run(event); };");
    assert_eq!(a.node_type, "assignment_expression");
    assert_eq!(a.node_name.as_deref(), Some("exports.handler"));
}

// ---- structure ---------------------------------------------------------------

fn declared(path: &str, content: &str) -> Vec<(String, Option<String>)> {
    let dir = std::env::temp_dir().join(format!("nexus-js-structure-{}-{}", std::process::id(), path.replace('.', "_")));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join(path), content).unwrap();
    let s = crate::structure::build_project_structure(dir.to_str().unwrap()).unwrap();
    let file = s.directories[0].files.iter().find(|f| f.name == path).unwrap().clone();
    let _ = fs::remove_dir_all(&dir);
    file.declarations.into_iter().map(|d| (d.node_type, d.name)).collect()
}

fn has_decl(list: &[(String, Option<String>)], kind: &str, name: &str) -> bool {
    list.iter().any(|(k, n)| k == kind && n.as_deref() == Some(name))
}

#[test]
fn structure_lists_ts_declarations() {
    let d = declared("decls.ts", TS_DECLS);
    for (k, n) in [
        ("internal_module", "Shapes"),
        ("internal_module", "Outer.Inner"),
        ("module", "\"legacy-lib\""),
        ("function_signature", "ping(string)"),
        ("function_signature", "parse(string)"),
        ("function_signature", "parse(number)"),
        ("function_declaration", "parse"),
        ("abstract_class_declaration", "Base"),
        ("interface_declaration", "Repo"),
        ("enum_declaration", "Level"),
        ("variable_declarator", "VERSION"),
        ("class", "default"),
    ] {
        assert!(has_decl(&d, k, n), "missing {k} {n}: {d:?}");
    }
}

#[test]
fn structure_lists_commonjs_and_object_exports() {
    let d = declared("cjs.js", CJS);
    for (k, n) in [
        ("variable_declarator", "fs"),
        ("assignment_expression", "module.exports"),
        ("assignment_expression", "exports.handler"),
        ("assignment_expression", "Foo.prototype.bar"),
        ("function_declaration", "helper"),
    ] {
        assert!(has_decl(&d, k, n), "missing {k} {n}: {d:?}");
    }
    let o = declared("obj.js", OBJ);
    assert!(has_decl(&o, "variable_declarator", "api"), "{o:?}");
    let e = declared("anon.js", "export default function () {}\n");
    assert!(has_decl(&e, "function_expression", "default"), "{e:?}");
    let j = declared("view.jsx", JSX);
    assert!(has_decl(&j, "function_declaration", "App"), "{j:?}");
    assert!(has_decl(&j, "variable_declarator", "Card"), "{j:?}");
    assert!(has_decl(&j, "class_declaration", "Panel"), "{j:?}");
}

// ---- robustness --------------------------------------------------------------

#[test]
fn selections_across_declarations_are_refused() {
    let src = "function a() { return 1; }\nfunction b() { return 2; }\n";
    assert!(try_anchor("a.js", src, "return 1; }\nfunction b() { return 2;").is_err());
    let ts = "namespace N { export const a = 1; }\nnamespace M { export const b = 2; }\n";
    assert!(try_anchor("a.ts", ts, "a = 1; }\nnamespace M { export const b").is_err());
    let cjs = "exports.a = () => 1;\nexports.b = () => 2;\n";
    assert!(try_anchor("a.js", cjs, "1;\nexports.b = () => 2").is_err());
}

#[test]
fn empty_and_broken_files_do_not_panic() {
    for p in ["a.js", "a.jsx", "a.ts", "a.tsx"] {
        assert!(CodeAnchor::from_content_range(p, "", 0..0).is_err());
        assert!(CodeAnchor::from_content_range(p, "   \n", 0..2).is_err());
        let broken = "export const A = ( => { <div>\nclass { get\nnamespace {{ module \"\nconst x = {a: () =>\n";
        for needle in ["<div>", "get", "module", "a: ()", "export"] {
            let start = broken.find(needle).unwrap();
            let _ = CodeAnchor::from_content_range(p, broken, start..start + needle.len());
            let tree = parse_file(Path::new(p), broken);
            let _ = CodeAnchor::preview(tree.as_ref(), broken, start..start + needle.len());
        }
        let _ = declared(p, broken);
        let _ = declared(p, "");
    }
    // Resolving an anchor against garbage orphans it rather than panicking.
    let a = anchor_at("a.js", CJS, "return 4");
    assert!(a.resolve("").is_none());
    assert!(a.resolve("exports.x = ( =>").is_none());
}

#[test]
fn preview_matches_anchor_for_new_kinds() {
    let start = TS_DECLS.find("abstract run").unwrap();
    let tree = parse_file(Path::new("a.ts"), TS_DECLS);
    let p = CodeAnchor::preview(tree.as_ref(), TS_DECLS, start..start + 5).unwrap();
    assert!(matches!(p, AnchorPreview::Node { ref node_type, name: Some(ref n), .. } if node_type == "abstract_method_signature" && n == "run()"), "{p:?}");
}

#[test]
fn same_named_ts_overloads_never_swap_after_an_edit() {
    let src = "export function parse(a: Foo): Foo;\nexport function parse(a: Bar): Bar;\nexport function parse(a: any) { return a; }\ninterface Api {\n  get(id: Foo): Res;\n  get(id: Bar): Res;\n}\n";
    for (needle, replacement) in [
        ("parse(a: Foo): Foo;", "parse(a: Foo, strict?: Opts): Foo;"),
        ("get(id: Foo): Res;", "get(id: Foo, opts?: Opts): Res;"),
    ] {
        let a = anchor_at("a.ts", src, needle);
        let edited = src.replacen(needle, replacement, 1);
        let start = edited.find(replacement).unwrap();
        if let Some(r) = a.resolve(&edited) {
            assert!(r.contains(&start), "anchor on the first overload moved to {:?}", &edited[r]);
        }
        // Unchanged, each overload resolves to itself.
        assert_eq!(resolved(&a, src).map(|t| t.contains(needle.trim_end_matches(';'))), Some(true), "{needle}");
    }
}
