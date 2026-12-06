"""Unit tests of the splitter's lexical layer.

Run from the repository root::

    python3 -m unittest discover -s scripts/refactor -p 'test_*.py'
"""

from __future__ import annotations

import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import rust_lex as lx  # noqa: E402

SAMPLE = '''//! Module docs.
#![allow(dead_code)]

use std::collections::BTreeMap;
use std::fmt::{self, Debug as Dbg};

/// A struct.
#[derive(Clone)]
pub struct Foo {
    pub x: u8,
    priv_y: u8,
}

impl Foo {
    /// Method.
    #[inline]
    pub fn new(x: u8) -> Self {
        Self { x, priv_y: 0 }
    }

    fn helper(
        &self,
        flag: bool,
    ) -> u8 {
        if flag { self.x } else { self.priv_y }
    }
}

pub(crate) async unsafe extern "C" fn long_name(
    a: u8,
) -> u8 {
    a
}

pub const fn cf() {}
pub static mut SM: u8 = 0;
pub type Alias = Foo;
pub trait T {}
pub enum E {
    A,
}
pub union U {
    a: u8,
}
pub mod inner;
macro_rules! add {
    ($a:expr) => { $a + 1 };
}
extern "C" {
    pub fn ext();
}
'''

RULES: list[lx.Rule] = [
    (("crate", "facts"), ("utiny_frontend_spi", "facts")),
    (("crate", "spi"), ("utiny_frontend_spi", "spi")),
    (("crate", "stdlib"), ("utiny_stdlib",)),
    (("crate", "BodyCache"), ("utiny_frontend_spi", "BodyCache")),
    (("crate", "LocalCache"), ("utiny_frontend_spi", "LocalCache")),
    (("crate", "c11", "preproc"), ("utiny_frontend_cpreproc",)),
]


def items_of(text: str) -> list[tuple[str, str | None, str, int, int]]:
    return [(i.kind, i.name, i.vis, i.start_line, i.end_line) for i in lx.top_level_items(lx.Source(text))]


class MaskAndTokenTest(unittest.TestCase):
    def test_nested_block_comments(self):
        head = "/* outer /* inner */ still comment */"
        src = lx.Source(head + "\nfn f() {}\n")
        self.assertEqual(src.comments, [(0, len(head))])
        self.assertEqual([t.text for t in src.tokens], ["fn", "f", "(", ")", "{", "}"])

    def test_raw_strings(self):
        body = 'he said "hi" /* not a comment */ // nor this'
        src = lx.Source(f'const A: &str = r#"{body}"#;\nfn g() {{}}\n')
        self.assertEqual(src.comments, [])
        self.assertEqual(len(src.strings), 1)
        lit = src.strings[0]
        self.assertTrue(lit.raw)
        self.assertEqual(lit.hashes, 1)
        self.assertEqual(src.text[lit.body_start : lit.body_end], body)
        self.assertEqual([i.name for i in lx.top_level_items(src)], ["A", "g"])

    def test_raw_string_with_more_hashes(self):
        body = "a \"# b ## c"
        src = lx.Source(f'const B: &str = r##"{body}"##;\nconst C: u8 = 1;\n')
        self.assertEqual(len(src.strings), 1)
        self.assertEqual(src.text[src.strings[0].body_start : src.strings[0].body_end], body)
        self.assertEqual([i.name for i in lx.top_level_items(src)], ["B", "C"])

    def test_unterminated_raw_string_hides_the_rest(self):
        src = lx.Source('const A: &str = r#"no close;\nfn g() {}\n')
        self.assertEqual([i.name for i in lx.top_level_items(src)], ["A"])

    def test_char_literals_with_braces_and_quotes(self):
        src = lx.Source("static OPEN: char = '{';\nstatic Q: char = '\"';\nfn h() {}\n")
        self.assertEqual([t.text for t in src.tokens if t.text in ("{", "}")], ["{", "}"])
        self.assertEqual(src.layout().depth_before[2], 0)
        self.assertEqual([i.name for i in lx.top_level_items(src)], ["OPEN", "Q", "h"])

    def test_unicode_escape_char_literal(self):
        src = lx.Source("const C: char = '\\u{1F600}';\nfn h() {}\n")
        self.assertEqual([i.name for i in lx.top_level_items(src)], ["C", "h"])

    def test_escaped_quote_char_literal(self):
        src = lx.Source("const C: char = '\\'';\nfn h() {}\n")
        self.assertEqual([i.name for i in lx.top_level_items(src)], ["C", "h"])

    def test_lifetimes_are_tokens_not_literals(self):
        src = lx.Source("fn f<'a>(x: &'a str, y: &'_ u8) -> &'a str { x }\n")
        self.assertEqual([t.kind for t in src.tokens].count("lifetime"), 4)
        self.assertEqual(src.strings, [])

    def test_strings_with_comment_markers(self):
        src = lx.Source('const U: &str = "http://x /* y */";\nfn h() {}\n')
        self.assertEqual(src.comments, [])
        self.assertEqual([i.name for i in lx.top_level_items(src)], ["U", "h"])

    def test_byte_strings(self):
        src = lx.Source('const A: &[u8] = b"//";\nconst B: &[u8] = br#"/*"#;\nconst C: u8 = 1;\n')
        self.assertEqual(len(src.strings), 2)
        self.assertEqual([i.name for i in lx.top_level_items(src)], ["A", "B", "C"])

    def test_byte_char_literals(self):
        src = lx.Source("const A: u8 = b'x';\nconst B: u8 = b'\\n';\nfn h() {}\n")
        self.assertEqual([i.name for i in lx.top_level_items(src)], ["A", "B", "h"])

    def test_raw_identifiers(self):
        src = lx.Source("pub mod r#type;\nfn f(r#match: u8) -> u8 { r#match }\n")
        texts = [t.text for t in src.tokens]
        self.assertIn("r#type", texts)
        self.assertEqual(texts.count("r#match"), 2)

    def test_identifier_letters_are_not_prefixes(self):
        src = lx.Source("fn bar_b() -> u8 { 1 }\nfn rab() -> u8 { 2 }\n")
        self.assertEqual([i.name for i in lx.top_level_items(src)], ["bar_b", "rab"])

    def test_line_table(self):
        src = lx.Source("a\nb\n")
        self.assertEqual(src.line_count, 2)
        self.assertEqual(src.lines(0, 1), "a\nb\n")
        src = lx.Source("a\nb")
        self.assertEqual((src.line_count, src.line(1)), (2, "b"))
        self.assertEqual(lx.Source("").line_count, 0)


class ItemTest(unittest.TestCase):
    def test_items_of_the_sample(self):
        self.assertEqual(
            items_of(SAMPLE),
            [
                ("use", None, "private", 3, 3),
                ("use", None, "private", 4, 4),
                ("struct", "Foo", "pub", 6, 11),
                ("impl", "Foo", "private", 13, 26),
                ("fn", "long_name", "pub(crate)", 28, 32),
                ("fn", "cf", "pub", 34, 34),
                ("static", "SM", "pub", 35, 35),
                ("type", "Alias", "pub", 36, 36),
                ("trait", "T", "pub", 37, 37),
                ("enum", "E", "pub", 38, 40),
                ("union", "U", "pub", 41, 43),
                ("mod", "inner", "pub", 44, 44),
                ("macro", "add", "private", 45, 47),
                ("extern", None, "private", 48, 50),
            ],
        )

    def test_modifiers_and_visibility_forms(self):
        text = (
            "pub(super) const unsafe fn a() {}\n"
            "pub(in crate::x) async fn b() {}\n"
            "unsafe impl Send for S {}\n"
            "impl<'a> fmt::Debug for &'a S {}\n"
            "impl<T: Fn(u8) -> u8, U> Trait<T> for dyn Wrapper<U> {}\n"
        )
        self.assertEqual(
            [(i.kind, i.name, i.vis, i.prefix) for i in lx.top_level_items(lx.Source(text))],
            [
                ("fn", "a", "pub(super)", "const unsafe"),
                ("fn", "b", "pub(in crate::x)", "async"),
                ("impl", "S", "private", "unsafe"),
                ("impl", "S", "private", ""),
                ("impl", "Wrapper", "private", ""),
            ],
        )

    def test_preamble(self):
        src = lx.Source(SAMPLE)
        self.assertEqual(src.preamble_end(), 2)
        self.assertEqual(lx.Source("use a::b;\n").preamble_end(), 0)
        self.assertEqual(lx.Source("//! doc\n#![attr(\n    a,\n)]\nfn f() {}\n").preamble_end(), 4)

    def test_impl_parts(self):
        src = lx.Source(SAMPLE)
        impl = lx.top_level_items(src)[3]
        header, members, open_line = lx.impl_parts(src, impl)
        self.assertEqual((header, open_line), ("impl Foo {\n", 13))
        self.assertEqual(
            [(m.kind, m.name, m.vis, m.start_line, m.head_line, m.end_line) for m in members],
            [
                ("fn", "new", "pub", 14, 16, 18),
                ("fn", "helper", "private", 20, 20, 25),
            ],
        )

    def test_body_open_line(self):
        src = lx.Source(SAMPLE)
        items = lx.top_level_items(src)
        new, helper = lx.impl_parts(src, items[3])[1]
        self.assertEqual(
            (lx.body_open_line(src, new), lx.body_open_line(src, helper), lx.body_open_line(src, items[4])),
            (16, 23, 30),
        )

    def test_no_anomalies_in_sample(self):
        self.assertEqual(lx.anomalies(lx.Source(SAMPLE)), [])

    def test_anomalies_are_reported(self):
        src = lx.Source("/* doc */ pub fn f() {}\nfn g() { ) }\n")
        self.assertEqual(lx.anomalies(src), ["1: code after a leading comment: ['pub', 'fn', 'f', '(', ')', '{']"])

    def test_a_return_type_that_closes_on_its_own_line_continues_the_signature(self):
        # rustfmt breaks a long `Result<…>` return type and puts its `>` and the
        # body's `{` back in column 0 (utiny-driver/src/lib.rs).
        text = (
            "pub(crate) fn analyze(\n"
            "    input: &str,\n"
            ") -> Result<\n"
            "    (String, Vec<u8>),\n"
            "    Box<CompileFailure>,\n"
            "> {\n"
            "    analyze_extern(input, false)\n"
            "}\n"
        )
        src = lx.Source(text)
        self.assertEqual(lx.anomalies(src), [])
        items = lx.top_level_items(src)
        self.assertEqual([(i.kind, i.name, i.start_line, i.end_line) for i in items], [("fn", "analyze", 0, 7)])
        self.assertEqual(lx.body_open_line(src, items[0]), 5)
        self.assertEqual(lx.item_text(src, items[0]), text)

    def test_replace_visibility(self):
        self.assertEqual(lx.replace_visibility(SAMPLE, 35, "pub(crate)").splitlines()[35], "pub(crate) static mut SM: u8 = 0;")
        self.assertEqual(lx.replace_visibility(SAMPLE, 20, "pub(super)").splitlines()[20], "    pub(super) fn helper(")
        self.assertEqual(lx.replace_visibility(SAMPLE, 8, "private").splitlines()[8], "struct Foo {")
        self.assertEqual(lx.replace_visibility(SAMPLE, 28, "pub").splitlines()[28], 'pub async unsafe extern "C" fn long_name(')
        self.assertEqual(lx.replace_visibility(SAMPLE, 34, "pub"), SAMPLE)


class UseTreeTest(unittest.TestCase):
    def test_parse_and_render_roundtrip(self):
        for text in [
            "use std::collections::BTreeMap;",
            "use std::fmt::{self, Debug as Dbg};",
            "use a::{b::{c, d}, e};",
            "use super::{Token, go1_error};",
            "use crate::x::*;",
            "use {a::b, c};",
            "use a::b::self;",
        ]:
            with self.subTest(text=text):
                self.assertEqual(lx.render_use(lx.parse_use([t.text for t in lx.Source(text).tokens])), text)

    def test_leaves(self):
        tree = lx.parse_use([t.text for t in lx.Source("use std::fmt::{self, Debug as Dbg};").tokens])
        self.assertEqual(lx.use_leaves(tree), [("std::fmt::self", "fmt"), ("std::fmt::Debug", "Dbg")])

    def test_filter(self):
        tree = lx.parse_use([t.text for t in lx.Source("use std::fmt::{self, Debug as Dbg};").tokens])
        self.assertEqual(lx.render_use(lx.filter_use(tree, {"Dbg"})), "use std::fmt::Debug as Dbg;")
        self.assertEqual(lx.render_use(lx.filter_use(tree, {"fmt"})), "use std::fmt;")
        self.assertIsNone(lx.filter_use(tree, {"Other"}))
        glob = lx.parse_use([t.text for t in lx.Source("use super::*;").tokens])
        self.assertEqual(lx.render_use(lx.filter_use(glob, set())), "use super::*;")


class RewriteTest(unittest.TestCase):
    def test_plain_paths(self):
        self.assertEqual(
            lx.rewrite_paths("use crate::facts::AnalysisFacts;\n", RULES),
            ("use utiny_frontend_spi::facts::AnalysisFacts;\n", []),
        )
        self.assertEqual(
            lx.rewrite_paths("crate::unsupported_feature(d)?;\n", RULES),
            ("crate::unsupported_feature(d)?;\n", ["crate::unsupported_feature"]),
        )
        self.assertEqual(
            lx.rewrite_paths("crate::c11::preproc::tokenize(x)\n", RULES),
            ("utiny_frontend_cpreproc::tokenize(x)\n", []),
        )

    def test_groups_take_the_common_prefix(self):
        self.assertEqual(
            lx.rewrite_paths("use crate::{BodyCache, LocalCache};\n", RULES),
            ("use utiny_frontend_spi::{BodyCache, LocalCache};\n", []),
        )
        self.assertEqual(
            lx.rewrite_paths("use crate::facts::{AnalysisFacts, EntityKind};\n", RULES),
            ("use utiny_frontend_spi::facts::{AnalysisFacts, EntityKind};\n", []),
        )
        self.assertEqual(
            lx.rewrite_paths("use crate::{facts::X, spi::Y as Z};\n", RULES),
            ("use utiny_frontend_spi::{facts::X, spi::Y as Z};\n", []),
        )
        self.assertEqual(
            lx.rewrite_paths("use crate::stdlib::{py3_stdlib, py3_stdlib::Foo};\n", RULES),
            ("use utiny_stdlib::{py3_stdlib, py3_stdlib::Foo};\n", []),
        )
        self.assertEqual(
            lx.rewrite_paths("use crate::{stdlib::py3_stdlib, stdlib::py3_stdlib::Foo};\n", RULES),
            ("use utiny_stdlib::py3_stdlib::{self, Foo};\n", []),
        )
        self.assertEqual(
            lx.rewrite_paths("use crate::{BodyCache};\n", RULES),
            ("use utiny_frontend_spi::BodyCache;\n", []),
        )

    def test_group_without_a_common_crate_is_left_alone(self):
        self.assertEqual(
            lx.rewrite_paths("use crate::{stdlib::A, BodyCache};\n", RULES),
            ("use crate::{stdlib::A, BodyCache};\n", ["crate::{stdlib::A, BodyCache}"]),
        )
        self.assertEqual(
            lx.rewrite_paths("use crate::{BodyCache, other::B};\n", RULES),
            ("use crate::{BodyCache, other::B};\n", ["crate::{BodyCache, other::B}"]),
        )

    def test_longest_prefix_wins(self):
        self.assertEqual(
            lx.rewrite_paths("use crate::c11::preproc::X;\nuse crate::c11::compile_single_tu_module;\n", RULES),
            ("use utiny_frontend_cpreproc::X;\nuse crate::c11::compile_single_tu_module;\n", ["crate::c11::compile_single_tu_module"]),
        )

    def test_strings_and_comments_keep_their_text(self):
        text = (
            'const DOC: &str = "crate::facts::X";\n// crate::facts::X\n'
            "/// See [crate::facts::AnalysisFacts] and [crate::stdlib::virtual_go_stdlib_source].\nfn f() {}\n"
        )
        self.assertEqual(
            lx.rewrite_paths(text, RULES),
            (
                'const DOC: &str = "crate::facts::X";\n// crate::facts::X\n'
                "/// See [utiny_frontend_spi::facts::AnalysisFacts] and [utiny_stdlib::virtual_go_stdlib_source].\nfn f() {}\n",
                [],
            ),
        )

    def test_alias_and_relative_heads(self):
        rules = [
            (("c11", "preproc"), ("utiny_frontend_cpreproc",)),
            (("c11", "CStandardMode"), ("utiny_frontend_cpreproc", "CStandardMode")),
            (("super", "c11_error"), ("c11_error",)),
        ]
        text = (
            "use c11::{preproc, CStandardMode};\n"
            "let mode = c11::CStandardMode::C23;\n"
            "c11::preproc::preprocess_unit_with_mode(x);\n"
            "if let c11::PreprocessedUnit { .. } = unit {}\n"
            "super::c11_error(file, span, code, msg);\n"
            "impl c11::Unit {}\n"
            "type Mode = c11::CStandardMode;\n"
            "fn c11() -> u8 { c11::compile(x) }\n"
        )
        self.assertEqual(
            lx.rewrite_paths(text, rules),
            (
                "use utiny_frontend_cpreproc::{self, CStandardMode};\n"
                "let mode = utiny_frontend_cpreproc::CStandardMode::C23;\n"
                "utiny_frontend_cpreproc::preprocess_unit_with_mode(x);\n"
                "if let c11::PreprocessedUnit { .. } = unit {}\n"
                "c11_error(file, span, code, msg);\n"
                "impl c11::Unit {}\n"
                "type Mode = utiny_frontend_cpreproc::CStandardMode;\n"
                "fn c11() -> u8 { c11::compile(x) }\n",
                [],
            ),
        )

    def test_apply_rules(self):
        self.assertEqual(lx.apply_rules(("crate", "stdlib", "x"), RULES), ("utiny_stdlib", "x"))
        self.assertEqual(lx.apply_rules(("crate", "c11"), RULES), None)


class PruneImportTest(unittest.TestCase):
    def test_drops_only_unused_leaves(self):
        text = (
            "use std::collections::BTreeMap;\n"
            "use std::fmt::Debug;\n"
            "use std::sync::{Arc, Mutex};\n"
            "\n"
            "pub fn f() -> BTreeMap<u8, u8> {\n"
            "    let m = BTreeMap::new();\n"
            "    let a = Arc::new(1);\n"
            "    m\n"
            "}\n"
        )
        self.assertEqual(
            lx.prune_unused_imports(text),
            (
                "use std::collections::BTreeMap;\nuse std::sync::Arc;\n\npub fn f() -> BTreeMap<u8, u8> {\n"
                "    let m = BTreeMap::new();\n    let a = Arc::new(1);\n    m\n}\n",
                ["Debug", "Mutex"],
            ),
        )

    def test_trait_in_impl_position_is_a_use(self):
        text = (
            "use std::fmt::Display;\n\nimpl Display for S {\n"
            "    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {\n        unimplemented!()\n    }\n}\n"
        )
        self.assertEqual(lx.prune_unused_imports(text), (text, []))

    def test_fields_and_variants_do_not_count(self):
        text = "use std::fmt::Debug;\n\nstruct S {\n    Debug: u8,\n}\n\nfn f(s: S, e: E) -> u8 {\n    s.Debug + match e {\n        E::Debug => 1,\n    }\n}\n"
        self.assertEqual(lx.prune_unused_imports(text)[1], ["Debug"])

    def test_glob_is_kept(self):
        text = "use super::*;\n\nfn f() -> u8 {\n    1\n}\n"
        self.assertEqual(lx.prune_unused_imports(text), (text, []))

    def test_use_with_attribute_is_untouched(self):
        text = "#[allow(unused_imports)]\nuse std::fmt::Debug;\n\nfn f() -> u8 {\n    1\n}\n"
        self.assertEqual(lx.prune_unused_imports(text), (text, []))


if __name__ == "__main__":
    unittest.main()
