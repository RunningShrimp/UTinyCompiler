"""The registrations the layout tests keep for files a cut leaves over the limit (`ADR-019`, T12).

The frontend layout test (`tests/frontend_oversize/mod.rs`) registers every
file the cut cannot bring within 300 lines with the line count it had when it
was registered. This checks that table against the render: the same files, no
other, a trait impl only in the table of trait impls, and each with the line
count `apply` leaves.

The layout test of the other crates (`tests/crate_file_oversize/mod.rs`,
TEST-LAYOUT-07/08) registers what is over the limit before those files are
cut. `CrateRegistration` checks that table against the working tree.
"""

from __future__ import annotations

import re
import tempfile
import unittest
from pathlib import Path

import rust_lex as lx
import split_engine as engine
import split_files as files
from test_split_files import render_cut

REPO = Path(__file__).resolve().parents[2]
OVERSIZE_TEST = REPO / "tests" / "frontend_oversize" / "mod.rs"
ENTRY = re.compile(r'"(crates/[^"]+\.rs)",\s*(\d+)')
CRATE_OVERSIZE_TEST = REPO / "tests" / "crate_file_oversize" / "mod.rs"
# (path, line cap, reason). The reason holds no escaped quote; it may hold a
# `\` line continuation, which the scan has to pass.
CRATE_ENTRY = re.compile(r'"(crates/[^"]+\.rs)",\s*(\d+),\s*"((?:[^"\\]|\\.)*)"', re.DOTALL)
# The crates TEST-LAYOUT-05 covers; `tests/crate_file_layout.rs` lists the same ten.
FRONTEND_CRATES = (
    "utiny-frontends",
    "utiny-frontend-c",
    "utiny-frontend-cpp",
    "utiny-frontend-cpreproc",
    "utiny-frontend-go",
    "utiny-frontend-minilang",
    "utiny-frontend-python",
    "utiny-frontend-rust",
    "utiny-frontend-spi",
    "utiny-stdlib",
)
# The files below were over the limit when the cut rendered them and have since
# been decomposed by hand; the frontend table no longer lists them. The render
# stays historical, so these lists keep it accounted for: a rendered exemption is
# either still registered or named here, and each file named here fits now.
DECOMPOSED_FUNCTIONS: tuple[str, ...] = (
    "crates/utiny-frontend-python/src/explain/py3_explain_rules_fn.rs",
    "crates/utiny-frontend-c/src/c11/body/emit_implicit_convert.rs",
    "crates/utiny-frontend-c/src/c11/compile_tu_module_with_mode_bag_fn.rs",
    "crates/utiny-frontend-go/src/go1/body/store_lvalue.rs",
    "crates/utiny-frontend-minilang/src/check_lower/lower_stmt.rs",
    "crates/utiny-frontend-go/src/go1/body/parse_select.rs",
    "crates/utiny-frontend-cpp/src/check_expr/convert.rs",
    "crates/utiny-frontend-go/src/go1/body/parse_closure_literal.rs",
    "crates/utiny-frontend-cpp/src/check/range_for.rs",
    "crates/utiny-frontend-go/src/go1/body/parse_defer_stmt.rs",
    "crates/utiny-frontend-python/src/lower/emit_main_fn.rs",
    "crates/utiny-frontend-c/src/c11/body/lower_assignment.rs",
    "crates/utiny-frontend-minilang/src/check_lower/compile_module_fn.rs",
    "crates/utiny-frontend-rust/src/lexer/lex_file_fn.rs",
    "crates/utiny-frontend-c/src/c11/parse_top_level.rs",
    "crates/utiny-frontend-python/src/lower/emit_stmt.rs",
    "crates/utiny-frontend-minilang/src/check_lower/lower_expr.rs",
    "crates/utiny-frontend-python/src/lower/emit_expr.rs",
    "crates/utiny-frontend-python/src/checker/check_expr.rs",
    "crates/utiny-frontend-rust/src/parser/parse_prefix_expr.rs",
    "crates/utiny-frontend-python/src/checker/check_stmt.rs",
    "crates/utiny-frontend-cpp/src/check_expr/ident.rs",
    "crates/utiny-frontend-rust/src/sema/check_expr_inner.rs",
    "crates/utiny-frontend-c/src/c11/parse_type_specifier_with_quals_fn.rs",
    "crates/utiny-frontend-cpp/src/check_expr/stl_member_call.rs",
    "crates/utiny-frontend-go/src/go1/body/parse_postfix_step.rs",
    "crates/utiny-frontend-c/src/c11/body/lower_binary.rs",
    "crates/utiny-frontend-cpp/src/lower/lower_expr.rs",
    "crates/utiny-frontend-go/src/go1/compile_with_cache_bag_inner_fn.rs",
    "crates/utiny-frontend-c/src/c11/body/parse_local_decl_with_attrs.rs",
    "crates/utiny-frontend-c/src/c11/parse_struct_specifier_fn.rs",
    "crates/utiny-frontend-c/src/c11/body/parse_statement.rs",
    "crates/utiny-frontend-rust/src/sema/try_builtin_method.rs",
    "crates/utiny-frontend-cpp/src/lower/lower_stmt.rs",
    "crates/utiny-frontend-cpp/src/sema/register_concrete_class.rs",
    "crates/utiny-frontend-go/src/go1/body/parse_named_statement.rs",
    "crates/utiny-frontend-go/src/go1/body/parse_primary_non_paren.rs",
    "crates/utiny-frontend-rust/src/lower/lower_builtin_call.rs",
    "crates/utiny-frontend-c/src/c11/body/lower_expr.rs",
    "crates/utiny-frontend-go/src/go1/body/parse_for_range.rs",
    "crates/utiny-frontend-go/src/go1/body/emit_expr.rs",
    "crates/utiny-frontend-cpp/src/lower/lower_stl_op.rs",
    "crates/utiny-stdlib/src/cpp20_stdlib/build_cpp20_builtins_module_fn.rs",
    "crates/utiny-frontend-python/src/runtime/emit_all_intrinsics_fn.rs",
)
DECOMPOSED_TRAIT_IMPLS: tuple[str, ...] = (
    "crates/utiny-frontend-minilang/src/mini_lang_frontend.rs",
)


def rust_lines(text: str) -> int:
    """What Rust's `str::lines().count()` yields for ``text``."""
    if not text:
        return 0
    return (text[:-1] if text.endswith("\n") else text).count("\n") + 1


def other_crate_sources() -> dict[str, str]:
    """Text of every `.rs` file under `src/` of every workspace member that is not a frontend crate."""
    inside = False
    members: list[str] = []
    for line in (REPO / "Cargo.toml").read_text(encoding="utf-8").splitlines():
        line = line.strip()
        if inside and line == "]":
            break
        if inside:
            members.append(line.strip(",").strip().strip('"'))
        elif line == "members = [":
            inside = True
    sources: dict[str, str] = {}
    for member in members:
        if member.removeprefix("crates/") in FRONTEND_CRATES:
            continue
        for path in sorted((REPO / member / "src").rglob("*.rs")):
            sources[path.relative_to(REPO).as_posix()] = path.read_text(encoding="utf-8")
    return sources


class Registration(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        _, cls.cut, cls.final = render_cut()

    def tables(self) -> tuple[dict[str, int], dict[str, int]]:
        """(functions, trait impls) the layout test registers: path -> line cap."""
        functions, _, trait_impls = OVERSIZE_TEST.read_text(encoding="utf-8").partition("const OVERSIZE_TRAIT_IMPLS")
        listed = [{path: int(cap) for path, cap in ENTRY.findall(part)} for part in (functions, trait_impls)]
        self.assertFalse(listed[0].keys() & listed[1].keys(), "a path is registered twice")
        return listed[0], listed[1]

    def holds_one_trait_impl(self, path: str) -> bool:
        source = lx.Source(self.final[path])
        items = [item for item in lx.top_level_items(source) if item.kind != "use"]
        self.assertEqual(len(items), 1, path)
        return items[0].kind == "impl" and files._trait_impl(lx.impl_parts(source, items[0])[0])

    def test_the_layout_test_registers_those_files_and_no_other(self) -> None:
        registered = {note.split(": ", 1)[0] for rendered in self.cut for note in rendered.notes.exempt}
        functions, trait_impls = self.tables()
        self.assertEqual(len(registered), 45)
        decomposed = set(DECOMPOSED_FUNCTIONS) | set(DECOMPOSED_TRAIT_IMPLS)
        self.assertFalse(decomposed - registered, "a decomposed file was not rendered as exempt")
        self.assertFalse(decomposed & (set(functions) | set(trait_impls)), "a decomposed file is still registered")
        self.assertEqual(
            sorted(set(functions) | set(DECOMPOSED_FUNCTIONS)),
            sorted(path for path in registered if not self.holds_one_trait_impl(path)),
        )
        self.assertEqual(
            sorted(set(trait_impls) | set(DECOMPOSED_TRAIT_IMPLS)),
            [path for path in registered if self.holds_one_trait_impl(path)],
        )

    def test_a_decomposed_file_fits_now(self) -> None:
        for path in DECOMPOSED_FUNCTIONS + DECOMPOSED_TRAIT_IMPLS:
            source = (REPO / path).read_text(encoding="utf-8")
            self.assertLessEqual(rust_lines(source), files.LIMIT, f"{path}: a decomposed file is over the limit")

    def test_a_registered_cap_is_the_line_count_of_the_file(self) -> None:
        functions, trait_impls = self.tables()
        listed = {**functions, **trait_impls}
        self.assertTrue(all(cap > files.LIMIT for cap in listed.values()), "a registered file is over the limit")
        # `apply` formats what it writes, as `plan` does, so the test reads the tree rustfmt left.
        paths = sorted(listed)
        with tempfile.TemporaryDirectory() as scratch:
            engine.write_ops(Path(scratch), {path: self.final[path] for path in paths})
            formatted = engine.rustfmt(Path(scratch), paths)
        self.assertEqual(
            {path: text.count("\n") for path, text in formatted.items()},
            listed,
            "a registered cap is the line count of the file",
        )


class CrateRegistration(unittest.TestCase):
    """The table `tests/crate_file_oversize/mod.rs` keeps for the other crates (TEST-LAYOUT-07/08)."""

    @classmethod
    def setUpClass(cls) -> None:
        cls.sources = other_crate_sources()

    def table_text(self) -> str:
        """The table as written: what follows its `pub const` line's name."""
        return CRATE_OVERSIZE_TEST.read_text(encoding="utf-8").partition("pub const OVERSIZE_FILES")[2]

    def table(self) -> dict[str, tuple[int, str]]:
        """path -> (line cap, reason), in the order the table lists them."""
        return {path: (int(cap), reason) for path, cap, reason in CRATE_ENTRY.findall(self.table_text())}

    def test_the_table_names_every_oversize_file_of_the_other_crates(self) -> None:
        entries = CRATE_ENTRY.findall(self.table_text())
        table = self.table()
        over = {path for path, source in self.sources.items() if rust_lines(source) > files.LIMIT}
        self.assertEqual(len(table), len(entries), "a path is registered twice")
        self.assertEqual(list(table), sorted(table), "the table is not sorted by path")
        self.assertEqual(
            sorted(table),
            sorted(over),
            "the table names exactly the files of the other crates that are over the limit",
        )

    def test_a_registration_is_the_line_count_of_a_file_over_the_limit(self) -> None:
        for path, (cap, _) in sorted(self.table().items()):
            self.assertIn(path, self.sources, f"{path}: not a source file of the other crates")
            lines = rust_lines(self.sources[path])
            self.assertGreater(cap, files.LIMIT, f"{path}: registered within the limit")
            self.assertEqual(cap, lines, f"{path}: registered for {cap} lines, the file has {lines}")

    def test_every_registration_has_a_reason(self) -> None:
        for path, (_, reason) in sorted(self.table().items()):
            self.assertTrue(reason.strip(), f"{path}: registered without a reason")


if __name__ == "__main__":
    unittest.main()
