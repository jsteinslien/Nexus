//! C/C++ anchoring tests.

#![allow(unused_imports)]
use super::*;

fn anchor_range(path: &str, content: &str, start: usize, end: usize) -> Option<CodeAnchor> {
    CodeAnchor::from_content_range(path, content, start..end).ok()
}

/// Anchor for the selection of `needle` (its first occurrence) in `content`.
fn anchor_at(path: &str, content: &str, needle: &str) -> CodeAnchor {
    let start = content.find(needle).unwrap_or_else(|| panic!("{needle:?} not in source"));
    anchor_range(path, content, start, start + needle.len()).unwrap_or_else(|| panic!("no anchor for {needle:?}"))
}

fn resolved<'a>(anchor: &CodeAnchor, content: &'a str) -> Option<&'a str> {
    anchor.resolve(content).map(|r| &content[r])
}

/// (node kind, name) of what a selection would anchor to.
fn target(path: &str, content: &str, needle: &str) -> Option<(String, Option<String>)> {
    let start = content.find(needle)?;
    let tree = parse_file(Path::new(path), content)?;
    let node = anchor_target(&tree, start..start + needle.len(), content)?;
    Some((node.kind().to_string(), declaration_name(&node, content)))
}

fn t(path: &str, content: &str, needle: &str) -> (String, String) {
    let (k, n) = target(path, content, needle).unwrap_or_else(|| panic!("no target for {needle:?}"));
    (k, n.unwrap_or_default())
}

#[test]
fn c_functions_are_named_through_the_declarator_chain() {
    let src = "static int add(int a, int b) { return a + b; }\nchar *dup(const char *s) { return 0; }\nint (*getcb(void))(int) { return 0; }\n";
    assert_eq!(t("a.c", src, "return a + b;"), ("function_definition".into(), "add(int, int)".into()));
    assert_eq!(t("a.c", src, "const char *s"), ("function_definition".into(), "dup(const char*)".into()));
    assert_eq!(t("a.c", src, "getcb"), ("function_definition".into(), "getcb(void)".into()));
}

#[test]
fn cpp_function_names() {
    let src = r#"
void Foo::bar() { int a; }
Foo::~Foo() { int b; }
bool Foo::operator==(const Foo &o) const { return true; }
Foo::operator bool() const { return true; }
int &ns::Foo::ref() { static int x; return x; }
template <typename T> void tf(T t) { T u; }
template <> void tf<int>(int t) { int u; }
Foo::Foo(int x) : x_(x), y_(0) { int c; }
"#;
    let n = |needle: &str| t("a.cpp", src, needle);
    assert_eq!(n("int a;"), ("function_definition".into(), "Foo::bar()".into()));
    assert_eq!(n("int b;"), ("function_definition".into(), "Foo::~Foo()".into()));
    assert_eq!(n("const Foo &o").1, "Foo::operator==(const Foo&) const");
    assert_eq!(n("operator bool").1, "Foo::operator bool");
    assert_eq!(n("static int x;").1, "ns::Foo::ref()");
    assert_eq!(n("T u;"), ("function_definition".into(), "tf(T)".into()));
    assert_eq!(n("int u;"), ("function_definition".into(), "tf<int>(int)".into()));
    assert_eq!(n("int c;"), ("function_definition".into(), "Foo::Foo(int)".into()));
    assert_eq!(n("x_(x)"), ("function_definition".into(), "Foo::Foo(int)".into()));
}

#[test]
fn python_function_definitions_are_unchanged() {
    let src = "def run(a):\n    return a\n";
    assert_eq!(t("a.py", src, "return a"), ("function_definition".into(), "run".into()));
}

#[test]
fn bodyless_specifiers_are_not_declarations() {
    let src = "struct foo;\nstruct foo { int a; };\nvoid f(struct foo x) { struct foo *p = 0; }\nstruct foo *g(void) { return 0; }\n";
    // the type uses anchor the enclosing function
    assert_eq!(t("a.c", src, "struct foo x"), ("function_definition".into(), "f(struct foo)".into()));
    assert_eq!(t("a.c", src, "struct foo *p"), ("function_definition".into(), "f(struct foo)".into()));
    assert_eq!(t("a.c", src, "struct foo *g").1, "g(void)");
    // a bare forward declaration is nothing
    assert!(target("a.c", src, "struct foo;").is_none());
    // the definition
    assert_eq!(t("a.c", src, "int a;"), ("struct_specifier".into(), "foo".into()));
}

#[test]
fn struct_anchor_survives_edits_with_many_uses() {
    let src = "struct foo;\nstruct foo { int a; };\nvoid f(struct foo x) { struct foo *p = 0; }\nstruct foo *g(void);\nstruct foo *h(void) { return 0; }\n";
    let a = anchor_at("a.c", src, "int a;");
    assert_eq!(a.node_type, "struct_specifier");
    assert_eq!(resolved(&a, src), Some("struct foo { int a; }"));
    let edited = src.replace("int a;", "int a; double b; char c;");
    assert_eq!(resolved(&a, &edited), Some("struct foo { int a; double b; char c; }"));
    let moved = format!("// banner\n\n{edited}");
    assert_eq!(resolved(&a, &moved), Some("struct foo { int a; double b; char c; }"));
    let renamed = edited.replace("struct foo {", "struct bar {");
    assert_eq!(resolved(&a, &renamed), None);
}

#[test]
fn enums_unions_classes_and_enum_classes() {
    let src = "enum color { RED, GREEN };\nunion u { int a; float b; };\nenum class Mode : int { On, Off };\nclass K { public: int m; };\nenum class Fwd : int;\n";
    assert_eq!(t("a.cpp", src, "RED"), ("enum_specifier".into(), "color".into()));
    assert_eq!(t("a.cpp", src, "float b"), ("union_specifier".into(), "u".into()));
    assert_eq!(t("a.cpp", src, "Off"), ("enum_specifier".into(), "Mode".into()));
    assert_eq!(t("a.cpp", src, "int m"), ("class_specifier".into(), "K".into()));
    assert!(target("a.cpp", src, "enum class Fwd : int;").is_none());
}

#[test]
fn typedefs_names() {
    let src = "typedef struct { int x; } Point;\ntypedef int (*cb)(int);\ntypedef struct node { int v; } node_t;\n";
    assert_eq!(t("a.c", src, "int x;"), ("type_definition".into(), "Point".into()));
    assert_eq!(t("a.c", src, "(*cb)"), ("type_definition".into(), "cb".into()));
    // inside the named struct: the struct itself
    assert_eq!(t("a.c", src, "int v;"), ("struct_specifier".into(), "node".into()));
    // the whole typedef statement
    assert_eq!(t("a.c", src, "typedef struct node { int v; } node_t;"), ("type_definition".into(), "node_t".into()));
    let a = anchor_at("a.c", src, "int x;");
    let edited = src.replace("int x;", "int x; int y;");
    assert_eq!(resolved(&a, &edited), Some("typedef struct { int x; int y; } Point;"));
}

#[test]
fn namespaces_and_aliases() {
    let src = "namespace a::b { void f() { int q; } }\nnamespace { int hidden = 1; }\nusing Id = unsigned;\ntemplate <class T> using Vec = std::vector<T>;\ntemplate <class T> concept Num = requires { true; };\n";
    assert_eq!(t("a.cpp", src, "int q;"), ("function_definition".into(), "f()".into()));
    assert_eq!(t("a.cpp", src, "namespace a::b"), ("namespace_definition".into(), "a::b".into()));
    // anonymous namespace: the global inside it
    assert_eq!(t("a.cpp", src, "hidden"), ("declaration".into(), "hidden".into()));
    assert_eq!(t("a.cpp", src, "using Id"), ("alias_declaration".into(), "Id".into()));
    assert_eq!(t("a.cpp", src, "std::vector").1, "Vec");
    assert_eq!(t("a.cpp", src, "requires").1, "Num");
}

#[test]
fn globals_prototypes_and_lambdas() {
    let src = "static const int MAX = 10;\nextern int counter;\nint foo(int);\nint a, b;\nauto f = [](int x) { return x + 1; };\nconstexpr auto kX = 3;\nvoid body(void) { int local = 1; auto g = [](int y) { return y; }; }\n";
    assert_eq!(t("a.cpp", src, "MAX"), ("declaration".into(), "MAX".into()));
    assert_eq!(t("a.cpp", src, "extern int counter;").1, "counter");
    assert_eq!(t("a.cpp", src, "int foo(int);"), ("declaration".into(), "foo(int)".into()));
    assert_eq!(t("a.cpp", src, "return x + 1").1, "f");
    assert_eq!(t("a.cpp", src, "kX").1, "kX");
    // locals are not declarations; the function wins
    assert_eq!(t("a.cpp", src, "int local").1, "body(void)");
    assert_eq!(t("a.cpp", src, "return y").1, "body(void)");
    // the whole statement
    assert_eq!(t("a.cpp", src, "static const int MAX = 10;"), ("declaration".into(), "MAX".into()));
    let a = anchor_at("a.cpp", src, "MAX");
    let edited = src.replace("= 10", "= 99");
    assert_eq!(resolved(&a, &edited), Some("static const int MAX = 99;"));
}

#[test]
fn macros_anchor_at_file_scope_only() {
    let src = "#define MAX(a, b) ((a) > (b) ? (a) : (b))\n#define LIMIT 10\nvoid f(void) {\n#define LOCAL 1\n int x; }\n";
    assert_eq!(t("a.c", src, "MAX(a, b)"), ("preproc_function_def".into(), "MAX".into()));
    assert_eq!(t("a.c", src, "LIMIT"), ("preproc_def".into(), "LIMIT".into()));
    assert_eq!(t("a.c", src, "LOCAL").1, "f(void)");
    let a = anchor_at("a.c", src, "LIMIT");
    assert_eq!(resolved(&a, &src.replace("LIMIT 10", "LIMIT 20")), Some("#define LIMIT 20\n"));
}

#[test]
fn wrappers_templates_and_linkage() {
    let src = "template <typename T>\nclass Box { public: T v; };\ntemplate <typename T>\nT twice(T x) { return x * 2; }\nextern \"C\" void cfun(void) { int z; }\nextern \"C\" {\nint one(void) { return 1; }\nint two(void) { return 2; }\n}\n";
    assert_eq!(t("a.cpp", src, "T v;"), ("class_specifier".into(), "Box".into()));
    assert_eq!(t("a.cpp", src, "return x * 2"), ("function_definition".into(), "twice(T)".into()));
    // the `template <...>` header and the whole template declaration
    assert_eq!(t("a.cpp", src, "typename T>\nT twice").1, "twice(T)");
    assert_eq!(t("a.cpp", src, "template <typename T>\nT twice(T x) { return x * 2; }").1, "twice(T)");
    assert_eq!(t("a.cpp", src, "extern \"C\" void cfun(void) { int z; }").1, "cfun(void)");
    assert_eq!(t("a.cpp", src, "int z;").1, "cfun(void)");
    assert_eq!(t("a.cpp", src, "return 2;").1, "two(void)");
    // the whole extern block holds several declarations: not one target
    assert!(target("a.cpp", src, "extern \"C\" {\nint one").is_none());
}

#[test]
fn methods_in_classes_resolve_by_class() {
    let src = "class A {\npublic:\n  int get() { return 1; }\n  void set(int v);\n};\nclass B {\npublic:\n  int get() { return 2; }\n};\nstruct S { int run() { return 3; } };\nnamespace n { int get() { return 4; } }\n";
    let a = anchor_at("a.cpp", src, "return 1;");
    let b = anchor_at("a.cpp", src, "return 2;");
    let n = anchor_at("a.cpp", src, "return 4;");
    assert_eq!(a.parent_node_name.as_deref(), Some("A"));
    assert_eq!(b.parent_node_name.as_deref(), Some("B"));
    assert_eq!(n.parent_node_type.as_deref(), Some("namespace_definition"));
    assert_eq!(anchor_at("a.cpp", src, "return 3;").parent_node_type.as_deref(), Some("struct_specifier"));
    let edited = src.replace("return 1;", "return 10;").replace("return 2;", "return 20;");
    assert_eq!(resolved(&a, &edited), Some("int get() { return 10; }"));
    assert_eq!(resolved(&b, &edited), Some("int get() { return 20; }"));
    assert_eq!(resolved(&n, &edited), Some("int get() { return 4; }"));
    // a prototype inside the class body anchors the class
    assert_eq!(t("a.cpp", src, "void set").1, "A");
}

#[test]
fn cpp_template_out_of_class_method_end_to_end() {
    let src = r#"#include <vector>

namespace app {

template <typename T>
class Stack {
public:
    void push(const T &v);
    T pop();
private:
    std::vector<T> items_;
};

template <typename T>
void Stack<T>::push(const T &v) {
    items_.push_back(v);
}

template <typename T>
T Stack<T>::pop() {
    T v = items_.back();
    items_.pop_back();
    return v;
}

void Other::push(int v) { }

}
"#;
    let a = anchor_at("s.cpp", src, "items_.push_back(v);");
    assert_eq!(a.node_type, "function_definition");
    assert_eq!(a.node_name.as_deref(), Some("Stack<T>::push(const T&)"));
    assert_eq!(a.parent_node_name.as_deref(), Some("app"));
    let want = "void Stack<T>::push(const T &v) {\n    items_.push_back(v);\n}";
    assert_eq!(resolved(&a, src), Some(want));
    // edit the body
    let edited = src.replace("items_.push_back(v);", "items_.push_back(v);\n    ++count_;");
    assert_eq!(resolved(&a, &edited), Some("void Stack<T>::push(const T &v) {\n    items_.push_back(v);\n    ++count_;\n}"));
    // lines inserted above
    let above = format!("// a\n// b\n{}", src.replacen("namespace app {", "namespace app {\nint extra;\n", 1));
    assert_eq!(resolved(&a, &above), Some(want));
    // moved out of the namespace's top, below the other definitions
    let moved = src.replace(&format!("{want}\n\n"), "").replace("void Other::push(int v) { }", &format!("void Other::push(int v) {{ }}\n\n{want}"));
    assert_eq!(resolved(&a, &moved), Some(want));
    // free function with the same short name does not collide
    let with_free = src.replace("void Other::push(int v) { }", "void push(int v) { }");
    assert_eq!(resolved(&a, &with_free), Some(want));
    // renamed -> orphaned
    let renamed = src.replace("Stack<T>::push", "Stack<T>::append");
    assert_eq!(resolved(&a, &renamed), None);
    // deleted -> orphaned
    let deleted = src.replace(&format!("{want}\n\n"), "");
    assert_eq!(resolved(&a, &deleted), None);
}

#[test]
fn c_header_with_include_guard_parsed_as_cpp() {
    let src = "#ifndef FOO_H\n#define FOO_H\n\n#include <stdint.h>\n\ntypedef struct {\n  int x;\n} Foo;\n\nstruct Bar { int y; };\n\nint foo_make(Foo *f);\nvoid foo_free(Foo *f);\n#define FOO_MAX 5\n\n#ifdef __cplusplus\nextern \"C\" {\n#endif\nint ext(void);\n#ifdef __cplusplus\n}\n#endif\n\n#endif /* FOO_H */\n";
    assert_eq!(t("foo.h", src, "int x;"), ("type_definition".into(), "Foo".into()));
    assert_eq!(t("foo.h", src, "foo_make"), ("declaration".into(), "foo_make(Foo*)".into()));
    assert_eq!(t("foo.h", src, "FOO_MAX").1, "FOO_MAX");
    let a = anchor_at("foo.h", src, "foo_free");
    // Renaming a parameter keeps the anchor; a new signature is another overload.
    let renamed = src.replace("void foo_free(Foo *f);", "void foo_free(Foo *ptr);");
    assert_eq!(resolved(&a, &renamed), Some("void foo_free(Foo *ptr);"));
    let edited = src.replace("void foo_free(Foo *f);", "void foo_free(Foo *f, int flags);");
    assert_eq!(resolved(&a, &edited), None);
}

#[test]
fn cpp_keywords_as_c_identifiers_do_not_panic() {
    let src = "int new = 1;\nint class;\nint good(void) { return 1; }\nint also(int namespace) { return namespace; }\nstruct S { int a; };\n";
    let a = anchor_at("k.c", src, "return 1;");
    assert_eq!(resolved(&a, src), Some("int good(void) { return 1; }"));
    let h = anchor_at("k.h", src, "return 1;");
    assert_eq!(resolved(&h, src), Some("int good(void) { return 1; }"));
    let s = anchor_at("k.c", src, "int a;");
    assert_eq!(resolved(&s, &src.replace("int a;", "int a; int b;")), Some("struct S { int a; int b; }"));
    // whatever the selections inside the broken parts do, nothing panics
    for i in 0..src.len() {
        let _ = CodeAnchor::from_content_range("k.h", src, i..(i + 3).min(src.len()));
    }
}

#[test]
fn preview_and_structure_for_c_family() {
    let src = "struct foo { int a; };\nvoid f(struct foo x) { }\n";
    let tree = parse_file(Path::new("a.c"), src);
    let start = src.find("struct foo x").unwrap();
    match CodeAnchor::preview(tree.as_ref(), src, start..start + 12).unwrap() {
        AnchorPreview::Node { node_type, name, .. } => {
            assert_eq!(node_type, "function_definition");
            assert_eq!(name.as_deref(), Some("f(struct foo)"));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn structure_lists_guarded_headers_and_sources() {
    let dir = std::env::temp_dir().join(format!("nexus-c-structure-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("foo.h"),
        "#ifndef FOO_H\n#define FOO_H\n#include <stdio.h>\ntypedef struct { int x; } Foo;\nstruct Bar { int y; };\nint foo_make(Foo *f);\n#ifdef __cplusplus\nextern \"C\" {\n#endif\nvoid ext(void);\n#ifdef __cplusplus\n}\n#endif\n#endif\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("a.cpp"),
        "#include \"foo.h\"\nnamespace app { void hidden() {} class Widget { int w; }; }\nnamespace { int local_helper() { return 0; } }\ntemplate <class T> T id(T x) { return x; }\nvoid Foo::go() {}\nextern \"C\" { int one(void) { return 1; } }\nstatic int g = 0;\n",
    )
    .unwrap();
    let structure = crate::structure::build_project_structure(dir.to_str().unwrap()).unwrap();
    let files = &structure.directories[0].files;
    let list = |name: &str| -> Vec<(String, String)> {
        files
            .iter()
            .find(|f| f.name == name)
            .unwrap_or_else(|| panic!("{name} missing"))
            .declarations
            .iter()
            .map(|d| (d.node_type.clone(), d.name.clone().unwrap_or_default()))
            .collect()
    };
    let h = list("foo.h");
    assert!(!h.iter().any(|(_, n)| n == "FOO_H"), "include guards are not listed: {h:?}");
    for want in [("type_definition", "Foo"), ("struct_specifier", "Bar"), ("declaration", "foo_make(Foo*)"), ("declaration", "ext(void)")] {
        assert!(h.contains(&(want.0.to_string(), want.1.to_string())), "{want:?} not in {h:?}");
    }
    let c = list("a.cpp");
    for want in [("namespace_definition", "app"), ("function_definition", "hidden()"), ("class_specifier", "Widget"), ("function_definition", "local_helper()"), ("function_definition", "id(T)"), ("function_definition", "Foo::go()"), ("function_definition", "one(void)"), ("declaration", "g")] {
        assert!(c.contains(&(want.0.to_string(), want.1.to_string())), "{want:?} not in {c:?}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn same_named_overloads_never_swap_after_an_edit() {
    let cases = [
        ("a.cpp", "struct S {\n  int a; float b;\n  void set(int v) { a = v; }\n  void set(float v) { b = v; }\n};\n", "a = v;", "a = v + 1;"),
        (
            "a.cpp",
            "std::ostream& operator<<(std::ostream& os, const A& a) { return os << a.x; }\nstd::ostream& operator<<(std::ostream& os, const B& b) { return os << b.y; }\n",
            "a.x;",
            "a.x << 1;",
        ),
        ("a.h", "int scale(int v);\nint scale(double v);\n", "int scale(int v);", "int scale(int v, int w);"),
    ];
    for (path, src, needle, replacement) in cases {
        let a = anchor_at(path, src, needle);
        let edited = src.replacen(needle, replacement, 1);
        let start = edited.find(replacement).unwrap();
        match a.resolve(&edited) {
            None => {}
            Some(r) => assert!(r.contains(&start), "{path}: anchor on the first overload moved to {:?}", &edited[r]),
        }
    }
}
