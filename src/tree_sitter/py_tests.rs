//! Python anchoring tests.

#![allow(unused_imports)]
use super::*;
use crate::structure;

fn anchor_at(path: &str, content: &str, needle: &str) -> CodeAnchor {
    let start = content.find(needle).unwrap_or_else(|| panic!("{needle:?} not in content"));
    CodeAnchor::from_content_range(path, content, start..start + needle.len()).unwrap()
}

fn resolved<'a>(anchor: &CodeAnchor, content: &'a str) -> Option<&'a str> {
    anchor.resolve(content).map(|r| &content[r])
}

/// (node kind, name) a selection of `needle` would anchor to.
fn target(src: &str, needle: &str) -> Option<(String, Option<String>)> {
    let tree = parse_file(Path::new("a.py"), src)?;
    let start = src.find(needle).unwrap_or_else(|| panic!("{needle:?} not in source"));
    let node = anchor_target(&tree, start..start + needle.len(), src)?;
    Some((node.kind().to_string(), declaration_name(&node, src)))
}

fn t(kind: &str, name: &str) -> Option<(String, Option<String>)> {
    Some((kind.to_string(), Some(name.to_string())))
}

/// What the structure view lists for a file named `file` holding `src`.
fn listed(file: &str, src: &str) -> Vec<(String, Option<String>)> {
    let dir = std::env::temp_dir().join(format!("nexus-py-structure-{}-{}", std::process::id(), file));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(file), src).unwrap();
    let structure = structure::build_project_structure(dir.to_str().unwrap()).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    let f = structure.directories[0].files.iter().find(|f| f.name == file).unwrap();
    f.declarations.iter().map(|d| (d.node_type.clone(), d.name.clone())).collect()
}

fn l(kind: &str, name: &str) -> (String, Option<String>) {
    (kind.to_string(), Some(name.to_string()))
}

const CLASSES: &str = r#"import functools
from dataclasses import dataclass


@dataclass(frozen=True)
class Point:
    x: int = 0
    y: int = 0

    @property
    def norm(self):
        return (self.x ** 2 + self.y ** 2) ** 0.5

    @staticmethod
    @functools.lru_cache(maxsize=None)
    def origin():
        return Point()

    async def fetch(self, url):
        async def inner():
            return url
        return await inner()

    class Meta:
        ordering = ["x"]

        def describe(self):
            return "meta"


class Other:
    """Only a docstring."""


class Shape:
    def area(self):
        return 1

    def name(self):
        return "shape"


class Square:
    def area(self):
        return 4

    def name(self):
        return "square"
"#;

#[test]
fn methods_nested_functions_and_decorated_members_are_targets() {
    assert_eq!(target(CLASSES, "return (self.x"), t("function_definition", "norm"));
    assert_eq!(target(CLASSES, "@property"), t("function_definition", "norm"));
    assert_eq!(target(CLASSES, "@functools.lru_cache(maxsize=None)"), t("function_definition", "origin"));
    assert_eq!(target(CLASSES, "@staticmethod"), t("function_definition", "origin"));
    assert_eq!(target(CLASSES, "maxsize=None"), t("function_definition", "origin"));
    assert_eq!(target(CLASSES, "return await inner()"), t("function_definition", "fetch"));
    assert_eq!(target(CLASSES, "return url"), t("function_definition", "inner"));
    assert_eq!(target(CLASSES, "return \"meta\""), t("function_definition", "describe"));
    assert_eq!(target(CLASSES, "ordering"), t("class_definition", "Meta"));
    assert_eq!(target(CLASSES, "\"\"\"Only a docstring.\"\"\""), t("class_definition", "Other"));
    assert_eq!(target(CLASSES, "@dataclass(frozen=True)"), t("class_definition", "Point"));
}

#[test]
fn class_attributes_anchor_the_enclosing_class() {
    assert_eq!(target(CLASSES, "x: int = 0"), t("class_definition", "Point"));
    assert_eq!(target(CLASSES, "y: int = 0\n"), t("class_definition", "Point"));
}

#[test]
fn same_named_methods_in_different_classes_resolve_to_their_own_class() {
    let a = anchor_at("shapes.py", CLASSES, "def area(self):\n        return 4");
    assert_eq!((a.parent_node_type.as_deref(), a.parent_node_name.as_deref()), (Some("class_definition"), Some("Square")));
    let edited = CLASSES.replace("return 4", "return 4 * 1.0").replace("return 1\n", "return 1.5\n");
    assert_eq!(resolved(&a, &edited), Some("def area(self):\n        return 4 * 1.0"));
    // Moved to a different order, still its own class.
    let b = anchor_at("shapes.py", CLASSES, "def name(self):\n        return \"shape\"");
    let edited = CLASSES.replace("return \"shape\"", "return \"a shape\"");
    assert_eq!(resolved(&b, &edited), Some("def name(self):\n        return \"a shape\""));
}

#[test]
fn decorated_method_anchor_survives_decorator_and_body_edits() {
    let a = anchor_at("p.py", CLASSES, "@property");
    assert_eq!(a.node_name.as_deref(), Some("norm"));
    let edited = CLASSES.replace("** 0.5", "** 0.5 + 0");
    assert!(resolved(&a, &edited).is_some_and(|s| s.contains("+ 0")));
}

#[test]
fn module_constants_follow_one_rule() {
    let src = "X = 1\nY: int = 2\nZ: int\nA = B = 3\nC, D = 4, 5\n__all__ = [\"X\", \"Y\"]\nT = TypeVar(\"T\")\nUserId = NewType(\"UserId\", int)\nhandler = lambda x: x\n";
    assert_eq!(target(src, "X = 1"), t("assignment", "X"));
    assert_eq!(target(src, "Y: int = 2"), t("assignment", "Y"));
    assert_eq!(target(src, "Z: int"), t("assignment", "Z"));
    assert_eq!(target(src, "A = B = 3"), t("assignment", "A"));
    assert_eq!(target(src, "B = 3"), t("assignment", "A"));
    assert_eq!(target(src, "C, D = 4, 5"), None);
    assert_eq!(target(src, "__all__ = [\"X\", \"Y\"]"), t("assignment", "__all__"));
    assert_eq!(target(src, "\"X\", \"Y\""), t("assignment", "__all__"));
    assert_eq!(target(src, "T = TypeVar(\"T\")"), t("assignment", "T"));
    assert_eq!(target(src, "UserId = NewType(\"UserId\", int)"), t("assignment", "UserId"));
    assert_eq!(target(src, "handler = lambda x: x"), t("assignment", "handler"));
    assert_eq!(target(src, "lambda x: x"), t("assignment", "handler"));
    // Resolution after an edit.
    let a = anchor_at("c.py", src, "Y: int = 2");
    assert_eq!(resolved(&a, &src.replace("= 2", "= 20")), Some("Y: int = 20"));
}

#[test]
fn local_variables_are_not_constants() {
    let src = "def f():\n    local = 1\n    return local\n";
    assert_eq!(target(src, "local = 1"), t("function_definition", "f"));
}

#[test]
fn type_aliases_and_pep695_generics() {
    let src = "type Alias = int | str\ntype Pair[T] = tuple[T, T]\n\ndef first[T](items: list[T]) -> T:\n    return items[0]\n\nclass Box[T]:\n    def get(self) -> T: ...\n";
    assert_eq!(target(src, "type Alias = int | str"), t("type_alias_statement", "Alias"));
    assert_eq!(target(src, "type Pair[T] = tuple[T, T]"), t("type_alias_statement", "Pair"));
    assert_eq!(target(src, "tuple[T, T]"), t("type_alias_statement", "Pair"));
    assert_eq!(target(src, "return items[0]"), t("function_definition", "first"));
    assert_eq!(target(src, "def first[T]"), t("function_definition", "first"));
    assert_eq!(target(src, "def get(self)"), t("function_definition", "get"));
    let a = anchor_at("t.py", src, "type Pair[T] = tuple[T, T]");
    assert_eq!(resolved(&a, &src.replace("tuple[T, T]", "tuple[T, T, T]")), Some("type Pair[T] = tuple[T, T, T]"));
    let b = anchor_at("t.py", src, "def get(self)");
    assert_eq!((b.parent_node_type.as_deref(), b.parent_node_name.as_deref()), (Some("class_definition"), Some("Box")));
}

#[test]
fn definitions_under_module_level_blocks_anchor() {
    let src = "import sys\n\nif TYPE_CHECKING:\n    def only_typing(): ...\n\ntry:\n    import ujson\n    def parse(s):\n        return ujson.loads(s)\nexcept ImportError:\n    def parse(s):\n        return json.loads(s)\n\nif __name__ == \"__main__\":\n    def main():\n        print(1)\n    class Cli:\n        pass\n    main()\n";
    assert_eq!(target(src, "def only_typing(): ..."), t("function_definition", "only_typing"));
    assert_eq!(target(src, "return ujson.loads(s)"), t("function_definition", "parse"));
    assert_eq!(target(src, "print(1)"), t("function_definition", "main"));
    assert_eq!(target(src, "class Cli:\n        pass"), t("class_definition", "Cli"));
    // The two `parse` variants are told apart by their text.
    let a = anchor_at("m.py", src, "def parse(s):\n        return json.loads(s)");
    let edited = src.replace("print(1)", "print(2)");
    assert_eq!(resolved(&a, &edited), Some("def parse(s):\n        return json.loads(s)"));
    // `import sys` and a bare call are still not declarations.
    assert_eq!(target(src, "import sys"), None);
    assert_eq!(target(src, "main()\n"), None);
}

#[test]
fn structure_lists_definitions_inside_module_level_blocks() {
    let src = "X = 1\n\nif TYPE_CHECKING:\n    def only_typing(): ...\n\ntry:\n    import ujson\n    def parse(s):\n        return 1\nexcept ImportError:\n    def parse(s):\n        return 2\nelse:\n    class Ok: ...\n\nif __name__ == \"__main__\":\n    def main():\n        local = 1\n    main()\n\n@dec\nclass Last:\n    def method(self): ...\n";
    assert_eq!(
        listed("m.py", src),
        vec![
            l("assignment", "X"),
            l("function_definition", "only_typing"),
            l("function_definition", "parse"),
            l("function_definition", "parse"),
            l("class_definition", "Ok"),
            l("function_definition", "main"),
            l("class_definition", "Last"),
        ]
    );
}

#[test]
fn structure_lists_aliases_and_stub_overloads() {
    let src = "type A = int\n\n@overload\ndef f(x: int) -> int: ...\n@overload\ndef f(x: str) -> str: ...\ndef f(x): return x\n";
    assert_eq!(
        listed("m.pyi", src),
        vec![l("type_alias_statement", "A"), l("function_definition", "f"), l("function_definition", "f"), l("function_definition", "f")]
    );
}

#[test]
fn overloads_resolve_by_content() {
    let src = "from typing import overload\n\n@overload\ndef f(x: int) -> int: ...\n@overload\ndef f(x: str) -> str: ...\ndef f(x):\n    return x\n";
    let a = anchor_at("s.pyi", src, "def f(x: str) -> str: ...");
    assert_eq!(a.node_name.as_deref(), Some("f"));
    let moved = format!("# header\n\n{src}");
    assert_eq!(resolved(&a, &moved), Some("def f(x: str) -> str: ..."));
    let b = anchor_at("s.pyi", src, "def f(x):\n    return x");
    assert_eq!(resolved(&b, &moved), Some("def f(x):\n    return x"));
    // Editing the implementation's body changes its shape too: orphaned is fine, a stub is not.
    let edited = src.replace("    return x", "    return x + 1");
    assert!(resolved(&b, &edited).is_none_or(|s| s.contains("x + 1")));
}

#[test]
fn selections_across_definitions_are_refused() {
    let src = "def a():\n    pass\n\ndef b():\n    pass\n";
    assert_eq!(target(src, "pass\n\ndef b"), None);
    assert_eq!(target(src, src), None);
    let r = CodeAnchor::preview(parse_file(Path::new("x.py"), src).as_ref(), src, 0..src.len());
    assert!(r.is_err());
}

#[test]
fn broken_tabbed_crlf_and_unicode_sources_never_panic() {
    let broken = "def f(:\n    x = \nclass\n    def g(self\n";
    let tree = parse_file(Path::new("b.py"), broken).unwrap();
    for end in 0..=broken.len() {
        let _ = CodeAnchor::from_content_range("b.py", broken, 0..end);
        let _ = CodeAnchor::preview(Some(&tree), broken, 0..end);
    }
    let tabs = "class A:\n\tdef m(self):\n\t\treturn 1\n";
    assert_eq!(target(tabs, "return 1"), t("function_definition", "m"));
    let crlf = "class A:\r\n    def m(self):\r\n        return 1\r\n\r\nX = 1\r\n";
    assert_eq!(target(crlf, "return 1"), t("function_definition", "m"));
    assert_eq!(target(crlf, "X = 1"), t("assignment", "X"));
    let a = anchor_at("c.py", crlf, "def m(self):\r\n        return 1");
    assert_eq!(resolved(&a, &crlf.replace("return 1", "return 2")), Some("def m(self):\r\n        return 2"));
    let uni = "def größe(π):\n    return π\n\nclass Ünï:\n    def méthode(self): return \"日本語\"\n\nπ_const = 3\n";
    assert_eq!(target(uni, "return π"), t("function_definition", "größe"));
    assert_eq!(target(uni, "日本語"), t("function_definition", "méthode"));
    assert_eq!(target(uni, "π_const = 3"), t("assignment", "π_const"));
    let a = anchor_at("u.py", uni, "def méthode(self)");
    assert_eq!(a.parent_node_name.as_deref(), Some("Ünï"));
    let tree = parse_file(Path::new("u.py"), uni).unwrap();
    for end in 0..=uni.len() {
        let _ = CodeAnchor::preview(Some(&tree), uni, 0..end);
        let _ = CodeAnchor::preview(Some(&tree), uni, end..uni.len());
    }
}
