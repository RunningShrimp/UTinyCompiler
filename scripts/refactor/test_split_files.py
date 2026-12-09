"""Phase B of the frontend split: the file cutting rules (`ADR-019`).

`TEST-LAYOUT-05` can only hold what these hold first: a file is cut without a
line lost or changed but by the edits a move demands, the resources hold the
very bytes of the literals they replace, and the table (`split_fixes.FIXES`)
names nothing the render does not use.
"""

from __future__ import annotations

import re
import unittest
from collections import Counter
from collections.abc import Iterator, Sequence
from pathlib import Path

import rust_lex as lx
import split_engine as engine
import split_files as files
import split_spec as spec

REPO = Path(__file__).resolve().parents[2]
ROOT = "crates/sample/src/lib.rs"
TOOLS = "crates/sample/src/tools.rs"
SEMA = "crates/sample/src/sema.rs"
LAYOUT_TEST = REPO / "tests" / "frontend_crate_layout.rs"
MARK = "«literal»"
INCLUDE = re.compile(r'include_str!\("[^"\n]*"\)')
ADDED = re.compile(r"mod \w+;|(?:pub(?:\([^)]*\))? )?use \w+::(?:\w+|\{[^}]*\});")
VIEWS = (
    "use crate::core::Span;\n"
    "\n"
    "pub(super) fn visible(span: Span) -> usize {\n"
    "    span.line() + private_helper()\n"
    "}\n"
    "\n"
    "fn private_helper() -> usize {\n"
    "    match super::lookup::find(super::keys::MAIN) {\n"
    "        Some(found) => found,\n"
    "        None => 0,\n"
    "    }\n"
    "}\n"
)
TOOL = (
    "pub struct Tool {\n"
    "    pub name: String,\n"
    "    size: usize,\n"
    "}\n"
    "\n"
    "impl Tool {\n"
    "    pub fn new(name: String) -> Self {\n"
    "        Self { name, size: 0 }\n"
    "    }\n"
    "\n"
    "    fn grow(&mut self, by: usize) {\n"
    "        self.size += by;\n"
    "    }\n"
    "\n"
    "    fn shrink(&mut self, by: usize) {\n"
    "        self.grow(by.wrapping_neg());\n"
    "    }\n"
    "}\n"
)


def small_fn(name: str, vis: str = "") -> str:
    """A four-line function and the blank line rustfmt leaves after it."""
    return f"{vis}fn {name}() -> usize {{\n    let value = 1;\n    value\n}}\n\n"


def long_fn(name: str, lines: int, vis: str = "", calls: str = "") -> str:
    """A function of ``lines`` lines: a signature, ``let`` lines, a tail and its brace."""
    body = "".join(f"    let value_{number} = {number}usize;\n" for number in range(lines - 4))
    return f"{vis}fn {name}(n: usize) -> usize {{\n{body}    let total = n{calls};\n    total\n}}\n\n"


def long_method(name: str, lines: int) -> str:
    """A method of ``lines`` lines, indented as an ``impl`` member."""
    body = "".join(f"        let value_{number} = {number}usize;\n" for number in range(lines - 3))
    return f"    fn {name}(&self) -> usize {{\n{body}        0\n    }}\n"


def names(text: str) -> set[str]:
    return {tok.text for tok in lx.Source(text).tokens if tok.kind == "ident"}


def mask(text: str) -> str:
    """``text`` with every raw literal that spans lines, and every ``include_str!``, as one mark."""
    out: list[str] = []
    pos = 0
    for lit in lx.Source(text).strings:
        if lit.raw and "\n" in text[lit.start : lit.end]:
            out.append(text[pos : lit.start])
            out.append(MARK)
            pos = lit.end
    out.append(text[pos:])
    return INCLUDE.sub(MARK, "".join(out))


def counted(text: str) -> Counter:
    return Counter(line.rstrip() for line in mask(text).split("\n") if line.strip())


def moved_forms(line: str) -> list[str]:
    """What a move one module deeper may make of a line (``split_files.cut_file``)."""
    indent = line[: len(line) - len(line.lstrip())]
    spelled = [line, indent + "pub(super) " + line.lstrip(), indent + "pub(crate) " + line.lstrip()]
    forms: list[str] = []
    for variant in spelled:
        shifted = variant.replace("super::", "super::super::")
        forms += [shifted, shifted.replace("pub(super)", "pub(in super::super)")]
    return forms


class Lines(unittest.TestCase):
    def assertNoLineLost(self, before: str, after: Sequence[str], repeated: Sequence[str] = ()) -> None:
        """Every line of ``before`` is in ``after`` as it was or as the move makes it;
        what ``after`` holds besides is a ``mod``, a re-export, the glob, a closing
        brace or one of ``repeated`` (the header of an ``impl`` that continues)."""
        original, produced = counted(before), Counter()
        for text in after:
            produced += counted(text)
        extra, lost = produced - original, original - produced
        for line in list(+lost):
            for form in moved_forms(line):
                if not +lost or not lost[line]:
                    break
                used = min(lost[line], extra[form])
                lost[line] -= used
                extra[form] -= used
        self.assertFalse(+lost, f"lost or changed: {list(+lost)[:4]}")
        newcomers = [line for line in +extra if line not in ("use super::*;", "}", "#[cfg(test)]", *repeated) and not ADDED.fullmatch(line)]
        self.assertEqual(newcomers, [], "lines that came from nowhere")


class TextEdits(unittest.TestCase):
    def test_snake(self) -> None:
        self.assertEqual(
            [files.snake(name) for name in ("FnLowerer", "Ck", "PY_STD_RE", "HTTPServer2")],
            ["fn_lowerer", "ck", "py_std_re", "http_server2"],
        )

    def test_super_paths_get_one_more_super_in_code_and_doc_links_only(self) -> None:
        text = (
            "use super::x::Y;\n"
            "/// See [super::a].\n"
            "let q = super::super::z;\n"
            'let s = "super::stay";\n'
            "// super::kept\n"
        )
        self.assertEqual(
            files.shift_super(text),
            "use super::super::x::Y;\n"
            "/// See [super::super::a].\n"
            "let q = super::super::super::z;\n"
            'let s = "super::stay";\n'
            "// super::kept\n",
        )

    def test_pub_super_becomes_pub_in_the_grandparent_once(self) -> None:
        text = 'pub(super) fn visible() {}\npub(crate) fn inner() {}\nlet text = "pub(super)";\n'
        self.assertEqual(
            files.shift_pub_super(text),
            'pub(in super::super) fn visible() {}\npub(crate) fn inner() {}\nlet text = "pub(super)";\n',
        )

    def test_widen_field_names_one_field_at_depth_one(self) -> None:
        text = "struct Tool {\n    name: String,\n    size: usize,\n}\n"
        self.assertEqual(files.widen_field(text, "size", "pub(super)"), (text.replace("    size:", "    pub(super) size:"), 1))
        self.assertEqual(files.widen_field(text, "Tool", "pub(super)"), (text, 0))

    def test_widen_tuple_field_names_one_position(self) -> None:
        text = (
            "struct S<T>(T, Vec<(u8, u16)>, fn(A) -> B, [u64; 4], HashMap<String, Box<dyn Fn() -> u8>>);\n"
        )
        self.assertEqual(
            files.widen_tuple_field(text, 1, "pub(super)"),
            (text.replace("(T, Vec<", "(T, pub(super) Vec<"), 1),
        )
        self.assertEqual(
            files.widen_tuple_field(text, 4, "pub(super)"),
            (text.replace(", HashMap<", ", pub(super) HashMap<"), 1),
        )
        self.assertEqual(files.widen_tuple_field(text, 5, "pub(super)"), (text, 0))
        block = "pub struct Words(\n    u64,\n    [u64; 8],\n);\n"
        self.assertEqual(
            files.widen_tuple_field(block, 0, "pub(super)"),
            (block.replace("\n    u64,", "\n    pub(super) u64,"), 1),
        )
        shown = "struct Pair(pub String, usize);\n"
        self.assertEqual(files.widen_tuple_field(shown, 0, "pub(super)"), (shown, 0))
        self.assertEqual(
            files.widen_tuple_field(shown, 1, "pub(super)"),
            ("struct Pair(pub String, pub(super) usize);\n", 1),
        )
        for other in ("struct Unit;\n", "pub struct Braced {\n    a: u8,\n}\n"):
            self.assertEqual(files.widen_tuple_field(other, 0, "pub(super)"), (other, 0))

    def test_an_impl_header_names_its_trait_and_type(self) -> None:
        header = "impl<'a, T: Clone> Visit<'a> for Node<T> {"
        self.assertLessEqual({"Visit", "Node"}, files.header_names(header))
        self.assertTrue(files._trait_impl(header))
        self.assertFalse(files._trait_impl("impl<'a> Lexer<'a> {"))
        self.assertFalse(files._trait_impl("impl<T: FnMut() -> bool> S<T> {"))


class Externalizing(unittest.TestCase):
    body = "".join(f"line {number}\n" for number in range(files.PIECE + 5))
    resources = "crates/utiny-stdlib/resources/"

    def test_a_giant_constant_becomes_an_include_of_a_resource_file(self) -> None:
        text = f'pub const LIBC_STDLIB_CORE_SRC: &str = r#"{self.body}"#;\n'
        cut, written = files.externalize(text, "const", "LIBC_STDLIB_CORE_SRC", files.PIECE + 6, "../resources/", self.resources)
        self.assertEqual(cut, 'pub const LIBC_STDLIB_CORE_SRC: &str = include_str!("../resources/libc_stdlib_core_src.c");\n')
        self.assertEqual(written, [(self.resources + "libc_stdlib_core_src.c", self.body)])

    def test_a_header_table_becomes_one_file_per_header(self) -> None:
        stdio, stdint = "int printf(const char *fmt, ...);\nlong printf_value;\n", "typedef int int32_t;\ntypedef long int64_t;\n"
        text = (
            "fn virtual_c11_headers() -> Vec<(&'static str, &'static str)> {\n"
            "    vec![\n"
            f'        ("<stdio.h>", r#"{stdio}"#),\n'
            f'        ("<stdint.h>", r#"{stdint}"#),\n'
            "    ]\n"
            "}\n"
        )
        cut, written = files.externalize(text, "fn", "virtual_c11_headers", files.PIECE + 6, "../../resources/", self.resources)
        self.assertEqual(
            cut,
            text.replace(f'r#"{stdio}"#', 'include_str!("../../resources/c11_headers/stdio.h")').replace(
                f'r#"{stdint}"#', 'include_str!("../../resources/c11_headers/stdint.h")'
            ),
        )
        self.assertEqual(
            written,
            [(self.resources + "c11_headers/stdio.h", stdio), (self.resources + "c11_headers/stdint.h", stdint)],
        )

    def test_what_fits_is_never_touched(self) -> None:
        text = 'pub const LIBC_STDLIB_CORE_SRC: &str = r#"\nlet x = 1;\n"#;\n'
        self.assertEqual(files.externalize(text, "const", "LIBC_STDLIB_CORE_SRC", files.PIECE, "../", self.resources), (text, []))
        self.assertEqual(files.externalize(text, "fn", "other", files.PIECE + 1, "../", self.resources), (text, []))

    def test_what_has_no_resource_is_refused(self) -> None:
        with self.assertRaisesRegex(spec.SplitError, "`OTHER` is 300 lines and CONSTANT_RESOURCES names no file for it"):
            files.externalize(f'const OTHER: &str = r#"{self.body}"#;\n', "const", "OTHER", 300, "../", self.resources)
        table = 'fn virtual_c11_headers() -> u8 {\n    let _ = r#"a\nb\n"#;\n    0\n}\n'
        with self.assertRaisesRegex(spec.SplitError, "a header body does not follow its header name"):
            files.externalize(table, "fn", "virtual_c11_headers", files.PIECE + 6, "../", self.resources)


class Cutting(Lines):
    def test_a_long_file_becomes_a_module_file_and_pieces(self) -> None:
        text = (
            "use crate::core::Span;\n"
            "use crate::token::Token;\n"
            "\n"
            + small_fn("run", "pub ")
            + "struct Helper {\n    span: Span,\n}\n\n"
            + "pub struct Tool {\n    pub name: String,\n}\n\n"
            + "".join(small_fn(f"step_{number}") for number in range(70))
        )
        cut = files.cut_file(TOOLS, text, idents={TOOLS: names(text)})
        self.assertEqual(cut.module_path, "crates/sample/src/tools/mod.rs")
        self.assertEqual(cut.resources, [])
        self.assertEqual(cut.edits, [])
        declared = re.findall(r"^mod (\w+);$", cut.module, re.M)
        self.assertEqual(len(cut.pieces), 2)
        self.assertEqual([piece.name for piece in cut.pieces], declared)
        self.assertEqual(cut.module, f"use crate::core::Span;\nuse crate::token::Token;\n\nmod {declared[0]};\nmod {declared[1]};\n\npub use {declared[0]}::{{Tool, run}};\n")
        self.assertTrue(cut.pieces[0].text.startswith("use super::*;\n\npub fn run() -> usize {"))
        self.assertTrue(cut.pieces[1].text.startswith("pub(super) fn step_"))
        for piece in cut.pieces:
            self.assertLessEqual(piece.text.count("\n"), files.PIECE, piece.name)
        self.assertNoLineLost(text, [cut.module, *(piece.text for piece in cut.pieces)])

    def test_a_move_one_module_deeper_edits_what_the_move_demands(self) -> None:
        others = {"crates/sample/src/main.rs": {"visible"}}
        piece = (
            "use super::*;\n\n"
            "pub(in super::super) fn visible(span: Span) -> usize {\n"
            "    span.line() + private_helper()\n"
            "}\n\n"
            "pub(super) fn private_helper() -> usize {\n"
            "    match super::super::lookup::find(super::super::keys::MAIN) {\n"
            "        Some(found) => found,\n"
            "        None => 0,\n"
            "    }\n"
            "}\n"
        )
        cut = files.cut_file(TOOLS, VIEWS, idents={TOOLS: names(VIEWS), **others})
        self.assertEqual(cut.pieces[0].name, "visible_fn")
        self.assertEqual(cut.pieces[0].text, piece)
        self.assertEqual(cut.module, "use crate::core::Span;\n\nmod visible_fn;\n\npub(super) use visible_fn::visible;\n")
        self.assertNoLineLost(VIEWS, [cut.module, cut.pieces[0].text])

    def test_a_crate_root_keeps_its_place(self) -> None:
        others = {"crates/sample/src/tools.rs": {"visible"}}
        cut = files.cut_file(ROOT, VIEWS, idents={ROOT: names(VIEWS), **others})
        self.assertEqual(cut.module_path, ROOT)
        self.assertEqual(cut.module, "use crate::core::Span;\n\nmod visible_fn;\n\npub(super) use visible_fn::visible;\n")
        self.assertEqual(
            cut.pieces[0].text,
            "use super::*;\n\n"
            "pub(super) fn visible(span: Span) -> usize {\n"
            "    span.line() + private_helper()\n"
            "}\n\n"
            "pub(crate) fn private_helper() -> usize {\n"
            "    match super::lookup::find(super::keys::MAIN) {\n"
            "        Some(found) => found,\n"
            "        None => 0,\n"
            "    }\n"
            "}\n",
        )
        notes = spec.Notes()
        files.cut_file(ROOT, VIEWS, idents={ROOT: names(VIEWS), **others}, notes=notes)
        self.assertEqual(notes.visibility, [f"{ROOT}: 1 private items -> pub(crate): `private_helper`"])
        self.assertNoLineLost(VIEWS, [cut.module, cut.pieces[0].text])

    def test_a_binary_crate_root_keeps_its_place_and_its_main(self) -> None:
        main = "crates/sample/src/main.rs"
        text = (
            "use crate::core::Span;\n\n"
            + small_fn("dispatch", "pub ")
            + "fn main() -> usize {\n    dispatch()\n}\n\n"
            + small_fn("visible", "pub ")
            + small_fn("private_helper")
        )
        cut = files.cut_file(main, text, idents={main: names(text)})
        self.assertEqual(cut.module_path, main)
        self.assertEqual(files.piece_dir(main), "crates/sample/src/")
        self.assertEqual([piece.name for piece in cut.pieces], ["dispatch_fn"])
        # The entry point stays in the root, after the declarations; what it
        # names from a piece is imported for it like for any other user.
        self.assertEqual(
            cut.module,
            "use crate::core::Span;\n\nmod dispatch_fn;\n\npub use dispatch_fn::{dispatch, visible};\n\n"
            "fn main() -> usize {\n    dispatch()\n}\n",
        )
        self.assertFalse(any("fn main" in piece.text for piece in cut.pieces))
        self.assertTrue(cut.pieces[0].text.startswith("pub fn dispatch()"))
        self.assertNoLineLost(text, [cut.module, cut.pieces[0].text])
        ops = files.split_file(main, text, idents={main: names(text)})
        self.assertEqual(list(ops), [main, "crates/sample/src/dispatch_fn.rs"])

    def test_an_inline_module_stays_in_the_module_file(self) -> None:
        tests = (
            "#[cfg(test)]\n"
            "mod tests {\n"
            "    use super::*;\n"
            "\n"
            "    #[test]\n"
            "    fn helper_is_one() {\n"
            "        assert_eq!(helper(), 1);\n"
            "    }\n"
            "}\n"
        )
        text = (
            "use crate::core::Span;\n\n"
            + small_fn("run", "pub ")
            + small_fn("helper")
            + "".join(small_fn(f"step_{number}") for number in range(75))
            + tests
        )
        cut = files.cut_file(TOOLS, text, idents={TOOLS: names(text)})
        self.assertEqual(cut.module_path, "crates/sample/src/tools/mod.rs")
        self.assertEqual([piece.name for piece in cut.pieces], ["run_fn", "step_55_fn"])
        # Verbatim, at the end of the module file; and a private item only it
        # names is still in reach there, so the parent imports that item.
        self.assertEqual(
            cut.module,
            "use crate::core::Span;\n\nmod run_fn;\nmod step_55_fn;\n\npub use run_fn::run;\nuse run_fn::helper;\n\n" + tests,
        )
        self.assertFalse(any("mod tests" in piece.text for piece in cut.pieces))
        self.assertIn("pub(super) fn helper()", cut.pieces[0].text)
        self.assertNoLineLost(text, [cut.module, *(piece.text for piece in cut.pieces)])
        kept = files.cut_file(TOOLS, text, idents={TOOLS: names(text)}, keep=True)
        self.assertEqual(kept.module_path, TOOLS)
        self.assertEqual(kept.module, cut.module)
        self.assertEqual([piece.text for piece in kept.pieces], [piece.text for piece in cut.pieces])

    def test_the_table_imports_an_item_for_the_tests_of_the_module_file_only(self) -> None:
        tests = (
            "#[cfg(test)]\n"
            "mod tests {\n"
            "    use super::*;\n"
            "\n"
            "    #[test]\n"
            "    fn helper_is_one() {\n"
            "        assert_eq!(helper(), 1);\n"
            "    }\n"
            "}\n"
        )
        text = (
            "use crate::core::Span;\n\n"
            + small_fn("run", "pub ")
            + small_fn("helper")
            + "".join(small_fn(f"step_{number}") for number in range(75))
            + tests
        )
        idents = {TOOLS: names(text)}
        # The inline tests are the only user of `helper`, so the parent imports
        # it; in a build without tests the compiler calls that import unused.
        self.assertIn("\nuse run_fn::helper;\n", files.cut_file(TOOLS, text, idents=idents).module)
        notes = spec.Notes()
        cut = files.cut_file(TOOLS, text, spec.Fix(test_uses={"helper"}), idents, notes)
        self.assertEqual(
            cut.module,
            "use crate::core::Span;\n\nmod run_fn;\nmod step_55_fn;\n\npub use run_fn::run;\n#[cfg(test)]\nuse run_fn::helper;\n\n"
            + tests,
        )
        self.assertEqual(cut.edits, ["`helper` imported under `#[cfg(test)]` (unused import)"])
        # The widened private items come first; the gated import is the note after them.
        self.assertEqual(len(notes.visibility), 2, notes.visibility)
        self.assertTrue(notes.visibility[0].startswith(f"{TOOLS}: 76 private items -> pub(super): `helper`"), notes.visibility[0])
        self.assertEqual(notes.visibility[1], f"{TOOLS}: `helper` imported under `#[cfg(test)]` (unused import)")
        self.assertNoLineLost(text, [cut.module, *(piece.text for piece in cut.pieces)])

    def test_the_table_gates_only_an_import_the_cut_makes(self) -> None:
        text = "use crate::core::Span;\n\n" + small_fn("run", "pub ") + small_fn("helper")
        for gated, message in (
            ({"missing"}, "the table names what this file does not hold: test_uses=missing"),
            ({"helper"}, "the table gates an import the cut does not make: test_uses=helper"),
        ):
            with self.assertRaisesRegex(spec.SplitError, message):
                files.cut_file(TOOLS, text, spec.Fix(test_uses=gated), idents={TOOLS: names(text)})

    def test_the_table_keeps_an_item_in_the_module_file(self) -> None:
        # An enum too long for a piece and not to be cut: only its module can
        # hold it. The table says it stays; the file is registered for it.
        enum = "pub enum Op {\n" + "".join(f"    Variant{number},\n" for number in range(320)) + "}\n\n"
        text = (
            "use crate::core::Span;\n\n"
            + enum
            + "pub fn size(op: &Op) -> usize {\n    1\n}\n\n"
            + small_fn("run", "pub ")
            + "".join(small_fn(f"step_{number}") for number in range(75))
        )
        idents = {TOOLS: names(text)}
        with self.assertRaisesRegex(spec.SplitError, "`Op` is a enum of 322 lines; only a function or an impl may sit alone over the limit"):
            files.cut_file(TOOLS, text, idents=idents)
        cut = files.cut_file(TOOLS, text, spec.Fix(stays={"Op"}), idents)
        # Verbatim, after the declarations and the re-exports; no piece holds it.
        self.assertEqual(
            cut.module,
            "use crate::core::Span;\n\nmod size_fn;\nmod step_55_fn;\n\npub use size_fn::{run, size};\n\n" + enum.rstrip("\n") + "\n",
        )
        self.assertEqual([piece.name for piece in cut.pieces], ["size_fn", "step_55_fn"])
        # A piece that names what stays reaches it through the glob, as any name its parent binds.
        self.assertTrue(cut.pieces[0].text.startswith("use super::*;\n\npub fn size(op: &Op) -> usize {"), cut.pieces[0].text[:60])
        self.assertTrue(cut.pieces[1].text.startswith("pub(super) fn step_55()"))
        self.assertNoLineLost(text, [cut.module, *(piece.text for piece in cut.pieces)])
        notes = spec.Notes()
        files.split_file(TOOLS, text, spec.Fix(stays={"Op"}), idents, notes)
        self.assertEqual(notes.exempt, [f"crates/sample/src/tools/mod.rs: over the limit; it keeps `Op` (322 lines)"])
        # A name the file does not hold, or one that would not move anyway, is a stale entry.
        for stale in ({"missing"}, {"Span"}):
            with self.assertRaisesRegex(spec.SplitError, f"the table names what this file does not hold: stays={min(stale)}"):
                files.cut_file(TOOLS, text, spec.Fix(stays=stale), idents)

    def test_the_table_names_a_piece_after_what_it_holds(self) -> None:
        # A piece is named after the first item it happens to hold, which says
        # little: `run_fn` holds `helper` too, and `step_55_fn` the function
        # that calls it. The table may call a piece by the name the cut gives it.
        text = (
            "use crate::core::Span;\n\n"
            + small_fn("run", "pub ")
            + small_fn("helper")
            + "".join(small_fn(f"step_{number}") for number in range(75))
            + "fn calls_helper() -> usize {\n    helper()\n}\n\n"
        )
        idents = {TOOLS: names(text)}
        self.assertEqual([piece.name for piece in files.cut_file(TOOLS, text, idents=idents).pieces], ["run_fn", "step_55_fn"])
        cut = files.cut_file(TOOLS, text, spec.Fix(names={"run_fn": "entry"}), idents)
        self.assertEqual([piece.name for piece in cut.pieces], ["entry", "step_55_fn"])
        self.assertEqual(
            cut.module,
            "use crate::core::Span;\n\nmod entry;\nmod step_55_fn;\n\npub use entry::run;\nuse entry::helper;\n",
        )
        self.assertNoLineLost(text, [cut.module, *(piece.text for piece in cut.pieces)])
        # What names a piece in the table names it as the table calls it.
        by_table = spec.Fix(names={"run_fn": "entry"}, globs={"entry"})
        self.assertTrue(files.cut_file(TOOLS, text, by_table, idents).pieces[0].text.startswith("use super::*;\n"))
        with self.assertRaisesRegex(spec.SplitError, "the table names what this file does not hold: globs=run_fn"):
            files.cut_file(TOOLS, text, spec.Fix(names={"run_fn": "entry"}, globs={"run_fn"}), idents)
        # A piece's name is a binding of the parent module: the new one must be
        # free, like any other, and a module name; and only a piece gets another.
        for table, message in (
            ({"missing": "x"}, "the table would rename a piece this cut does not make: names=missing"),
            ({"run_fn": "step_55_fn"}, "the table would call piece `run_fn` `step_55_fn`, which is taken"),
            ({"run_fn": "run"}, "the table would call piece `run_fn` `run`, which is taken"),
            ({"run_fn": "mod"}, "the table would call piece `run_fn` `mod`, which is taken"),
            ({"run_fn": "same", "step_55_fn": "same"}, "the table would call piece `step_55_fn` `same`, which is taken"),
            ({"run_fn": "Entry"}, "the table would call piece `run_fn` `Entry`, which is not a module name"),
        ):
            with self.assertRaisesRegex(spec.SplitError, message):
                files.cut_file(TOOLS, text, spec.Fix(names=table), idents)

    def test_a_file_may_keep_its_name_beside_its_pieces(self) -> None:
        text = "use crate::core::Span;\n\n" + small_fn("run", "pub ") + "".join(
            small_fn(f"step_{number}") for number in range(75)
        )
        idents = {TOOLS: names(text)}
        cut = files.cut_file(TOOLS, text, idents=idents, keep=True)
        self.assertEqual(cut.module_path, TOOLS)
        self.assertEqual([piece.name for piece in cut.pieces], ["run_fn", "step_56_fn"])
        self.assertEqual(cut.module, "use crate::core::Span;\n\nmod run_fn;\nmod step_56_fn;\n\npub use run_fn::run;\n")
        ops = files.split_file(TOOLS, text, idents=idents, keep=True)
        self.assertEqual(list(ops), [TOOLS, "crates/sample/src/tools/run_fn.rs", "crates/sample/src/tools/step_56_fn.rs"])
        self.assertEqual(ops[TOOLS], cut.module)
        notes = spec.Notes()
        files.split_file(TOOLS, text, idents=idents, notes=notes, keep=True)
        self.assertEqual(notes.cuts, {TOOLS: TOOLS})
        # Without the flag the file still gives way to a module file.
        self.assertEqual(files.cut_file(TOOLS, text, idents=idents).module_path, "crates/sample/src/tools/mod.rs")

    def test_the_table_widens_what_the_compiler_asked_for_and_nothing_else(self) -> None:
        fix = spec.Fix(fields=spec.members(Tool="size"), methods=spec.members(Tool="grow"))
        notes = spec.Notes()
        cut = files.cut_file(TOOLS, TOOL, fix, notes=notes)
        self.assertEqual(len(cut.pieces), 1)
        self.assertEqual(
            cut.pieces[0].text,
            TOOL.replace("    size:", "    pub(super) size:").replace("    fn grow(", "    pub(super) fn grow("),
        )
        self.assertEqual(
            cut.edits,
            ["`Tool.size` private -> pub(super) (private field)", "`Tool::grow` private -> pub(super) (private method)"],
        )
        self.assertEqual(
            notes.visibility,
            [
                f"{TOOLS}: `Tool.size` private -> pub(super) (private field)",
                f"{TOOLS}: `Tool::grow` private -> pub(super) (private method)",
            ],
        )

    def test_the_table_cannot_name_what_is_not_a_private_member(self) -> None:
        with self.assertRaisesRegex(spec.SplitError, "`Tool` has 0 private fields called `name` at depth one"):
            files.cut_file(TOOLS, TOOL, spec.Fix(fields=spec.members(Tool="name")))
        with self.assertRaisesRegex(spec.SplitError, "`Tool::new` is pub, not private"):
            files.cut_file(TOOLS, TOOL, spec.Fix(methods=spec.members(Tool="new")))

    def test_the_table_widens_a_tuple_field_by_its_position(self) -> None:
        text = "use crate::core::Span;\n\nstruct Pair(String, usize);\n\nfn size(pair: &Pair) -> usize {\n    pair.1\n}\n"
        notes = spec.Notes()
        cut = files.cut_file(TOOLS, text, spec.Fix(fields=spec.members(Pair="0 1")), notes=notes)
        self.assertEqual(len(cut.pieces), 1)
        self.assertEqual(
            cut.pieces[0].text,
            "pub(super) struct Pair(pub(super) String, pub(super) usize);\n\n"
            "pub(super) fn size(pair: &Pair) -> usize {\n    pair.1\n}\n",
        )
        self.assertEqual(
            notes.visibility,
            [
                f"{TOOLS}: 2 private items -> pub(super): `Pair`, `size`",
                f"{TOOLS}: `Pair.0` private -> pub(super) (private field)",
                f"{TOOLS}: `Pair.1` private -> pub(super) (private field)",
            ],
        )

    def test_the_table_cannot_name_a_tuple_field_the_struct_does_not_hold(self) -> None:
        text = "use crate::core::Span;\n\nstruct Pair(pub String, usize);\n\nfn size(pair: &Pair) -> usize {\n    pair.1\n}\n"
        for asked in ("0", "2"):
            with self.subTest(asked=asked), self.assertRaisesRegex(
                spec.SplitError, f"`Pair` has 0 private tuple fields at position {asked}"
            ):
                files.cut_file(TOOLS, text, spec.Fix(fields=spec.members(Pair=asked)))

    def test_the_table_cannot_name_what_the_file_does_not_hold(self) -> None:
        for fix, spelled in (
            (spec.Fix(fields=spec.members(Other="size")), "Other.size"),
            (spec.Fix(methods=spec.members(Other="run")), "Other::run"),
            (spec.Fix(uses={"Missing"}), "uses=Missing"),
            (spec.Fix(no_uses={"Missing"}), "no_uses=Missing"),
            (spec.Fix(globs={"nowhere"}), "globs=nowhere"),
            (spec.Fix(no_globs={"nowhere"}), "no_globs=nowhere"),
        ):
            with self.subTest(spelled=spelled), self.assertRaises(spec.SplitError) as caught:
                files.cut_file(TOOLS, TOOL, fix)
            self.assertRegex(str(caught.exception), rf"the table names what this file does not hold: `{re.escape(spelled)}`$|does not hold: {re.escape(spelled)}$")

    def test_pieces_take_names_that_are_free_in_the_parent(self) -> None:
        text = (
            "pub struct Sema {\n    pub debug: bool,\n}\n\n"
            "pub fn run() -> usize {\n    0\n}\n\n"
            + long_fn("long_one", 289)
            + long_fn("long_two", 289, "pub ")
            + "impl Sema {\n"
            + long_method("check", 289)
            + "}\n\n"
            + "type Check = u8;\n\n"
            + long_fn("long_three", 289)
            + "impl Sema {\n"
            + long_method("check", 289)
            + "}\n"
        )
        cut = files.cut_file(SEMA, text, idents={SEMA: names(text)})
        self.assertEqual(
            [piece.name for piece in cut.pieces],
            ["sema_def", "long_one_fn", "long_two_fn", "check", "check_2", "long_three_fn", "check_method"],
        )
        self.assertEqual(re.findall(r"^(?:pub )?use (\w+)::", cut.module, re.M), ["sema_def", "long_two_fn"])
        self.assertEqual([piece.exempt for piece in cut.pieces], [""] * 7)
        self.assertNoLineLost(text, [cut.module, *(piece.text for piece in cut.pieces)])

    def test_a_piece_does_not_take_the_name_of_the_crate(self) -> None:
        text = long_fn("sample", 289) + long_fn("other", 289)
        cut = files.cut_file("crates/sample/src/sample.rs", text)
        self.assertEqual([piece.name for piece in cut.pieces], ["sample_fn", "other_fn"])

    def test_a_long_inherent_impl_continues_under_its_header(self) -> None:
        members = "".join(f"    fn m_{number}(&self) -> usize {{\n        {number}\n    }}\n\n" for number in range(100))
        text = "pub struct Tool;\n\nimpl Tool {\n" + members.rstrip("\n") + "\n}\n"
        cut = files.cut_file(TOOLS, text)
        self.assertEqual([piece.name for piece in cut.pieces], ["tool", "m_70"])
        self.assertEqual(cut.module, "mod tool;\nmod m_70;\n\npub use tool::Tool;\n")
        self.assertTrue(cut.pieces[0].text.startswith("pub struct Tool;\n\nimpl Tool {\n    fn m_0(&self) -> usize {"))
        self.assertTrue(cut.pieces[0].text.endswith("        69\n    }\n}\n"))
        self.assertTrue(cut.pieces[1].text.startswith("use super::*;\n\nimpl Tool {\n    fn m_70(&self) -> usize {"))
        self.assertTrue(cut.pieces[1].text.endswith("        99\n    }\n}\n"))
        self.assertEqual(
            [atom.name for piece in cut.pieces for atom in piece.atoms if atom.kind == "member"],
            [f"m_{number}" for number in range(100)],
        )
        self.assertNoLineLost(text, [cut.module, *(piece.text for piece in cut.pieces)], repeated=["impl Tool {"])

    def test_a_trait_impl_stays_whole_and_is_registered_when_over_the_limit(self) -> None:
        body = "".join(f"        let value_{number} = {number}usize;\n" for number in range(300))
        text = "pub trait Core {\n    fn tick(&self);\n}\n\nimpl Core for Tool {\n    fn tick(&self) {\n" + body + "    }\n}\n"
        notes = spec.Notes()
        ops = files.split_file("crates/sample/src/traits.rs", text, notes=notes)
        self.assertEqual(ops["crates/sample/src/traits/core.rs"], "pub trait Core {\n    fn tick(&self);\n}\n")
        self.assertEqual(
            notes.exempt,
            ["crates/sample/src/traits/tool.rs: 306 lines, all a trait impl, which rustc does not let continue in a second block (E0119)"],
        )
        self.assertNoLineLost(text, [ops["crates/sample/src/traits/mod.rs"], ops["crates/sample/src/traits/core.rs"], ops["crates/sample/src/traits/tool.rs"]])

    def test_a_function_over_the_limit_is_registered_and_nothing_else_may_be(self) -> None:
        notes = spec.Notes()
        files.split_file(TOOLS, long_fn("solo", 400), notes=notes)
        self.assertEqual(notes.exempt, ["crates/sample/src/tools/solo_fn.rs: 400 lines, all its function body"])
        wide = "pub struct Wide {\n" + "".join(f"    field_{number}: u8,\n" for number in range(400)) + "}\n"
        with self.assertRaisesRegex(spec.SplitError, "`Wide` is a struct of 402 lines; only a function or an impl may sit alone over the limit"):
            files.cut_file(TOOLS, wide)

    def test_what_cannot_be_moved_is_refused(self) -> None:
        with self.assertRaisesRegex(spec.SplitError, "cannot move a"):
            files.cut_file(TOOLS, "macro_rules! m {\n    () => {};\n}\n")

    def test_a_piece_gets_the_glob_for_what_it_names_and_the_table_can_override(self) -> None:
        text = (
            "use crate::core::Span;\n\n"
            + small_fn("first", "pub ")
            + long_fn("big", 289)
            + "pub fn uses_span(span: Span) -> usize {\n    span.line()\n}\n\n"
        )
        cut = files.cut_file(TOOLS, text)
        self.assertEqual([piece.name for piece in cut.pieces], ["first_fn", "big_fn", "uses_span_fn"])
        self.assertTrue(cut.pieces[0].text.startswith("pub fn first()"))
        self.assertTrue(cut.pieces[1].text.startswith("pub(super) fn big("))
        self.assertTrue(cut.pieces[2].text.startswith("use super::*;\n\npub fn uses_span("))
        forced = files.cut_file(TOOLS, text, spec.Fix(globs={"big_fn"}))
        self.assertTrue(forced.pieces[1].text.startswith("use super::*;\n\n"))
        without = files.cut_file(TOOLS, text, spec.Fix(no_globs={"uses_span_fn"}))
        self.assertTrue(without.pieces[2].text.startswith("pub fn uses_span("))
        self.assertNoLineLost(text, [cut.module, *(piece.text for piece in cut.pieces)])

    def test_the_parent_imports_what_other_pieces_name_unless_the_table_says_otherwise(self) -> None:
        text = small_fn("helper") + long_fn("big", 289, calls=" + helper()")
        cut = files.cut_file(TOOLS, text)
        self.assertEqual([piece.name for piece in cut.pieces], ["helper_fn", "big_fn"])
        self.assertEqual(cut.module, "mod helper_fn;\nmod big_fn;\n\nuse helper_fn::helper;\n")
        self.assertTrue(cut.pieces[1].text.startswith("use super::*;\n\npub(super) fn big("))
        without = files.cut_file(TOOLS, text, spec.Fix(no_uses={"helper"}))
        self.assertEqual(without.module, "mod helper_fn;\nmod big_fn;\n")
        quiet = small_fn("helper") + long_fn("big", 289)
        self.assertEqual(files.cut_file(TOOLS, quiet).module, "mod helper_fn;\nmod big_fn;\n")
        asked = files.cut_file(TOOLS, quiet, spec.Fix(uses={"helper"}))
        self.assertEqual(asked.module, "mod helper_fn;\nmod big_fn;\n\nuse helper_fn::helper;\n")

    def test_an_item_visible_in_one_module_keeps_that_visibility(self) -> None:
        text = "pub(in crate::outer) fn seen() {}\n" + long_fn("big", 289)
        others = {"crates/sample/src/outer.rs": {"seen"}}
        cut = files.cut_file(TOOLS, text, idents={TOOLS: names(text), **others})
        self.assertEqual(cut.module, "mod seen_fn;\nmod big_fn;\n\npub(in crate::outer) use seen_fn::seen;\n")

    def test_split_file_lists_what_is_written_and_what_gives_way(self) -> None:
        text = long_fn("solo", 289) + long_fn("next", 289)
        notes = spec.Notes()
        ops = files.split_file(TOOLS, text, notes=notes)
        self.assertEqual(
            list(ops),
            [TOOLS, "crates/sample/src/tools/mod.rs", "crates/sample/src/tools/solo_fn.rs", "crates/sample/src/tools/next_fn.rs"],
        )
        self.assertIsNone(ops[TOOLS])
        self.assertEqual(notes.cuts, {TOOLS: "crates/sample/src/tools/mod.rs"})
        self.assertEqual(
            notes.pieces,
            {"crates/sample/src/tools/solo_fn.rs": TOOLS, "crates/sample/src/tools/next_fn.rs": TOOLS},
        )
        self.assertEqual(notes.exempt, [])
        root = files.split_file(ROOT, text)
        self.assertEqual(list(root), [ROOT, "crates/sample/src/solo_fn.rs", "crates/sample/src/next_fn.rs"])
        self.assertEqual(files.piece_dir("crates/sample/src/a/b/mod.rs"), "crates/sample/src/a/b/")

    def test_oversize_files_looks_at_the_frontend_crates_only(self) -> None:
        spi = next(crate for crate in spec.NEW_CRATES if crate.endswith("-spi"))
        tree = {
            f"{spi}/src/lib.rs": "a\n" * 301,
            f"{spec.FRONTENDS}/src/registry.rs": "a\n" * 300,
            "crates/utiny-driver/src/main.rs": "a\n" * 400,
        }
        self.assertEqual(files.oversize_files(tree), [(f"{spi}/src/lib.rs", 301)])


def render_cut() -> tuple[list[engine.Rendered], list[engine.Rendered], dict[str, str]]:
    """The split rendered in memory from the baseline commit: what phase A made,
    what phase B then made of it, and the tree phase B ends with."""
    split = engine.render_steps(engine.tree_at(REPO, engine.DEFAULT_BASELINE))
    cut = engine.render_steps(split[-1].tree, files.STEPS)
    return split, cut, cut[-1].tree


class PhaseB(Lines):
    """What the eight steps make of the baseline commit, in memory and unformatted."""

    @classmethod
    def setUpClass(cls) -> None:
        cls.split, cls.cut, cls.final = render_cut()

    def cut_files(self) -> Iterator[tuple[engine.Rendered, str, list[str], dict[str, str]]]:
        """(step, cut file, what it became, the tree before the step) for every file phase B cuts."""
        before = self.split[-1].tree
        for rendered in self.cut:
            for origin, module in rendered.notes.cuts.items():
                pieces = [target for target, source in rendered.notes.pieces.items() if source == origin]
                yield rendered, origin, [rendered.ops[module], *(rendered.ops[target] for target in pieces)], before
            before = rendered.tree

    def test_every_step_touches_only_its_own_crate(self) -> None:
        self.assertEqual([rendered.step.name for rendered in self.cut], [f"B{number}" for number in range(1, 9)])
        for rendered in self.cut:
            crate = rendered.step.crates[0]
            self.assertEqual(rendered.step.commit, f"refactor(frontends): modularize {spec.package_name(crate)} into ≤300-line modules")
            self.assertTrue(rendered.ops, rendered.step.name)
            self.assertTrue(all(path.startswith(crate + "/") for path in rendered.ops), rendered.step.name)

    def test_no_line_is_lost_or_changed_but_by_a_move(self) -> None:
        for rendered, origin, after, before_tree in self.cut_files():
            source = lx.Source(before_tree[origin])
            repeated: list[str] = []
            for item in lx.top_level_items(source):
                header = lx.impl_parts(source, item)[0]
                if item.kind == "impl" and item.end_line - item.start_line + 1 > files.PIECE and not files._trait_impl(header):
                    repeated += header.rstrip("\n").split("\n")
            with self.subTest(step=rendered.step.name, file=origin):
                self.assertNoLineLost(before_tree[origin], after, repeated)

    def test_every_visibility_keeps_its_path(self) -> None:
        """A re-export spells the visibility the item had; one that is ``pub``, or
        that another file of the crate names, is always re-exported (one nothing
        names is left where it sits: an unused import would fail ``-D warnings``)."""
        for rendered, origin, after, before_tree in self.cut_files():
            crate = rendered.step.crates[0] + "/"
            pieces = "|".join(target.rsplit("/", 1)[1][:-3] for target, source in rendered.notes.pieces.items() if source == origin)
            items = lx.top_level_items(lx.Source(before_tree[origin]))
            visible = {
                (item.vis, item.name)
                for item in items
                if item.vis not in ("private", None) and item.kind not in ("use", "mod", "impl")
            }
            named = set().union(
                *(names(text) for path, text in before_tree.items() if path.startswith(crate) and path.endswith(".rs") and path != origin)
            )
            kept = set()
            for keyword, listing in re.findall(rf"^(pub(?:\([^)]*\))?|) use (?:{pieces})::(\{{[^}}]*\}}|\w+);$", after[0], re.M):
                if keyword:
                    kept.update((keyword, name) for name in listing.strip("{}").split(", "))
            with self.subTest(step=rendered.step.name, file=origin):
                self.assertLessEqual(kept, visible)
                self.assertLessEqual({pair for pair in visible if pair[1] in named or pair[0] == "pub"}, kept)

    def test_resources_hold_the_very_bytes_of_the_literals(self) -> None:
        literals: dict[str, set[str]] = {}
        written = [path for rendered in self.cut for path in rendered.notes.resources]
        self.assertEqual(len(written), 52)
        for rendered in self.cut:
            for path in rendered.notes.resources:
                crate = path.split("/resources/", 1)[0]
                if crate not in literals:
                    literals[crate] = {
                        text[lit.body_start : lit.body_end]
                        for other, text in self.split[-1].tree.items()
                        if other.startswith(crate + "/src/") and other.endswith(".rs")
                        for lit in lx.Source(text).strings
                        if lit.raw
                    }
                with self.subTest(resource=path):
                    self.assertIn(rendered.ops[path], literals[crate])

    def test_files_over_the_limit_are_one_function_or_one_trait_impl_each(self) -> None:
        registered = {note.split(": ", 1)[0] for rendered in self.cut for note in rendered.notes.exempt}
        self.assertEqual([path for path, _ in files.oversize_files(self.final)], sorted(registered))
        self.assertEqual(len(registered), 45)
        for path in registered:
            source = lx.Source(self.final[path])
            items = [item for item in lx.top_level_items(source) if item.kind != "use"]
            self.assertEqual(len(items), 1, path)
            if items[0].kind == "impl" and not files._trait_impl(lx.impl_parts(source, items[0])[0]):
                self.assertEqual(len(lx.impl_parts(source, items[0])[1]), 1, path)
            else:
                self.assertIn(items[0].kind, ("fn", "impl"), path)

    def test_pieces_of_several_items_stay_within_a_piece_and_every_other_within_the_limit(self) -> None:
        for rendered, origin, after, before_tree in self.cut_files():
            crate_src = origin.split("/src/", 1)[0] + "/src/"
            idents = {path: names(text) for path, text in before_tree.items() if path.startswith(crate_src) and path.endswith(".rs")}
            cut = files.cut_file(origin, before_tree[origin], files.FIXES.get(origin), idents)
            for piece in cut.pieces:
                lines = piece.text.count("\n")
                with self.subTest(step=rendered.step.name, piece=f"{origin}: {piece.name}"):
                    if piece.exempt:
                        self.assertGreater(lines, files.LIMIT)
                    else:
                        self.assertLessEqual(lines, files.LIMIT)
                        if len(piece.atoms) > 1:
                            self.assertLessEqual(lines, files.PIECE)

    def test_the_table_names_what_the_render_uses(self) -> None:
        for rendered in self.cut:
            prefix = rendered.step.crates[0] + "/"
            asked = set()
            for origin, fix in files.FIXES.items():
                if origin.startswith(prefix):
                    asked.update(f"`{owner}.{member}`" for owner, member in fix.fields)
                    asked.update(f"`{owner}::{member}`" for owner, member in fix.methods)
            answered = {name for note in rendered.notes.visibility for name in re.findall(r"(`[^`]+`) private -> ", note)}
            with self.subTest(step=rendered.step.name):
                self.assertLessEqual(asked, answered)


if __name__ == "__main__":
    unittest.main()


class Naming(unittest.TestCase):
    """Pieces are named after what they hold, never after a configuration constant."""

    def test_a_piece_is_never_named_after_a_constant(self) -> None:
        table = "".join(f'    ("k{number}", {number}),\n' for number in range(12))
        text = (
            "pub const LOOKUP_TABLE: [(&str, usize); 12] = [\n"
            + table
            + "];\n\n"
            + small_fn("run", "pub ")
            + "".join(small_fn(f"step_{number}") for number in range(70))
        )
        with self.assertRaisesRegex(spec.SplitError, "is a const; a piece is not named after a constant"):
            files.cut_file(TOOLS, text, idents={TOOLS: names(text)})

    def test_constant_named_entry_files_are_gone(self) -> None:
        gone = (
            "crates/utiny-cli/src/render/tab_width.rs",
            "crates/utiny-core/src/diagnostic/default_max_diagnostics.rs",
            "crates/utiny-frontend-cpreproc/src/max_include_depth.rs",
        )
        for rel in gone:
            self.assertFalse((REPO / rel).exists(), rel)
