"""The split rules rendered in memory from the baseline commit (`ADR-019`)."""

from __future__ import annotations

import unittest
from collections import Counter
from pathlib import Path

import rust_lex as lx
import split_engine as engine
import split_spec as spec

REPO = Path(__file__).resolve().parents[2]
FORBIDDEN = ("utiny-frontends", "utiny-driver", "utiny-cli", "utiny-backend", "utiny-lir")
THIRD_PARTY = {"serde"}
BUILT_INS = {"utiny-core", "utiny-ir"}
LANGUAGE_CRATES = (spec.C, spec.CPP, spec.GO, spec.MINILANG, spec.PYTHON, spec.RUST)


def dependency_names(manifest: str) -> set[str]:
    """Names in the `[dependencies]` table of a manifest."""
    table = manifest.partition("[dependencies]\n")[2]
    names = set()
    for line in table.splitlines():
        if line.startswith("["):
            break
        if "=" in line:
            names.add(line.split("=")[0].split(".")[0].strip())
    return names


def strings(text: str) -> list[str]:
    return [text[lit.start : lit.end] for lit in lx.Source(text).strings]


def comments(text: str) -> list[str]:
    return [text[first:last] for first, last in lx.Source(text).comments]


def items(text: str, names: list[str]) -> str:
    """Every top-level item called one of ``names`` (a struct and its ``impl``
    blocks alike), with their doc comments."""
    src = lx.Source(text)
    return "".join(lx.item_text(src, item) for item in lx.top_level_items(src) if item.name in names)


class SplitRules(unittest.TestCase):
    """What the four steps produce from the baseline."""

    @classmethod
    def setUpClass(cls) -> None:
        cls.base = engine.tree_at(REPO, engine.DEFAULT_BASELINE)
        cls.rendered = engine.render_steps(cls.base)
        cls.final = cls.rendered[-1].tree

    def test_every_step_touches_only_its_own_crates(self) -> None:
        before = self.base
        for rendered in self.rendered:
            roots = (*engine.MANAGED_FILES, *(f"{crate}/" for crate in rendered.step.crates))
            self.assertTrue(rendered.ops, rendered.step.name)
            for path in rendered.ops:
                self.assertTrue(path.startswith(roots) or path in roots, (rendered.step.name, path))
            self.assertEqual(engine.apply_ops(before, rendered.ops), rendered.tree)
            before = rendered.tree

    def test_facade_ends_as_the_composition_root(self) -> None:
        src = spec.SRC + "/"
        files = sorted(path for path in self.final if path.startswith(src))
        self.assertEqual(files, [src + "lib.rs", src + "registry.rs", src + "stdlib.rs"])
        self.assertNotIn(spec.SRC + "/facts.rs", self.final)

    def test_crate_dependencies_follow_the_table(self) -> None:
        split = {spec.package_name(crate) for crate in spec.NEW_CRATES}
        for crate in spec.NEW_CRATES:
            manifest = self.final[f"{crate}/Cargo.toml"]
            names = dependency_names(manifest)
            self.assertEqual(names, set(spec.DEPENDENCIES[crate]), crate)
            self.assertFalse(names & set(FORBIDDEN), crate)
            self.assertLessEqual(names - split - BUILT_INS, THIRD_PARTY, crate)
            self.assertEqual(names & THIRD_PARTY, set(spec.DEPENDENCIES[crate]) & THIRD_PARTY, crate)
            self.assertEqual(manifest.splitlines()[:2], ["[package]", f'name = "{spec.package_name(crate)}"'])
            self.assertIn(f"{crate}/src/lib.rs", self.final)
        facade = dependency_names(self.final[f"{spec.FRONTENDS}/Cargo.toml"])
        self.assertEqual(facade, split | BUILT_INS)

    def test_no_language_crate_depends_on_another(self) -> None:
        languages = {spec.package_name(crate) for crate in LANGUAGE_CRATES}
        for crate in LANGUAGE_CRATES:
            names = dependency_names(self.final[f"{crate}/Cargo.toml"])
            self.assertFalse(names & languages, crate)
            self.assertEqual("utiny-frontend-cpreproc" in names, crate in (spec.C, spec.CPP), crate)

    def test_workspace_manifest_lists_every_crate(self) -> None:
        manifest = self.final["Cargo.toml"]
        for crate in spec.NEW_CRATES:
            self.assertEqual(manifest.count(f'    "{crate}",'), 2, crate)
            self.assertIn(f'{spec.package_name(crate)} = {{ path = "{crate}" }}', manifest)
        self.assertEqual(manifest.count('    "crates/utiny-frontends",'), 2)
        self.assertEqual(manifest.count("utiny-frontends = { path ="), 1)

    def test_root_manifest_is_idempotent(self) -> None:
        original = self.base["Cargo.toml"]
        once = spec.root_manifest(original, spec.NEW_CRATES)
        self.assertEqual(spec.root_manifest(once, spec.NEW_CRATES), once)
        self.assertEqual(spec.root_manifest(once, spec.NEW_CRATES[:2]), spec.root_manifest(original, spec.NEW_CRATES[:2]))

    def test_root_manifest_refuses_a_manifest_without_the_facade(self) -> None:
        with self.assertRaises(LookupError):
            spec.root_manifest("[workspace]\nmembers = []\n", spec.NEW_CRATES)

    def test_moved_files_keep_their_strings_and_comments(self) -> None:
        """A move rewrites paths only. Every string literal travels with the
        file, except those of the items the step records as parted out of it
        or into it; the comments it gains or loses are doc comments: the ones
        added to newly public items, the crate docs of a new root and those
        whose paths were rewritten."""
        before = self.base
        moves = 0
        for rendered in self.rendered:
            out: dict[str, list[str]] = {}
            into: dict[tuple[str, str], list[str]] = {}
            for entry in rendered.notes.moves:
                if ": " in entry:  # old.rs: item, item -> new.rs
                    old, rest = entry.split(": ", 1)
                    names, _, new = rest.partition(" -> ")
                    out.setdefault(old, []).extend(names.split(", "))
                    into[(old, new)] = names.split(", ")
            for old, new in engine.move_pairs(rendered.ops, rendered.notes.moves):
                old_text, new_text = before[old], rendered.ops[new]
                moved_out = items(old_text, out.get(old, []))
                moved_in = "".join(items(before[src], names) for (src, dest), names in into.items() if dest == new)
                moves += 1
                kept = Counter(strings(old_text)) - Counter(strings(moved_out))
                self.assertEqual(Counter(strings(new_text)), kept + Counter(strings(moved_in)), new)
                lost = Counter(comments(old_text)) - Counter(comments(new_text)) - Counter(comments(moved_out))
                gained = Counter(comments(new_text)) - Counter(comments(old_text)) - Counter(comments(moved_in))
                self.assertTrue(all(c.startswith(("///", "//!")) for c in lost), (new, lost))
                self.assertTrue(all(c.startswith(("///", "//!")) for c in gained), (new, gained))
            before = rendered.tree
        self.assertGreaterEqual(moves, 50)


class TextHelpers(unittest.TestCase):
    SAMPLE = """//! Module doc.

use std::collections::BTreeMap;

use utiny_core::diagnostic::Diagnostic;

/// Builds the map.
pub(crate) fn build(ws: &WorkspaceSnapshot) -> BTreeMap<String, String> {
    let _ = ws;
    BTreeMap::new()
}

pub struct AnalysisFacts;

impl AnalysisFacts {
    pub(crate) fn declare(&mut self, name: String) {
        let _ = name;
    }
}

fn second(x: usize) -> usize {
    x + 1
}
"""

    def test_item_of_needs_exactly_one_item(self) -> None:
        self.assertTrue(spec.item_of(self.SAMPLE, "build", ("fn",)).startswith("/// Builds"))
        self.assertTrue(spec.item_of(self.SAMPLE, "AnalysisFacts", ("struct",)).startswith("pub struct AnalysisFacts;"))
        with self.assertRaises(LookupError):
            spec.item_of(self.SAMPLE, "missing")
        twice = self.SAMPLE + "fn build() {}\n"
        with self.assertRaises(LookupError):
            spec.item_of(twice, "build", ("fn",))

    def test_remove_items_takes_struct_and_impl_together(self) -> None:
        text = spec.remove_items(self.SAMPLE, ("AnalysisFacts",))
        self.assertNotIn("AnalysisFacts", text)
        self.assertIn("fn second", text)
        self.assertTrue(text.endswith("}\n"))
        with self.assertRaises(LookupError):
            spec.remove_items(self.SAMPLE, ("missing",))

    def test_set_visibility_and_set_member_visibility(self) -> None:
        text = spec.set_visibility(self.SAMPLE, "build", "pub", ("fn",))
        self.assertIn("/// Builds the map.\npub fn build(", text)
        text = spec.set_member_visibility(text, "AnalysisFacts", "declare", "pub")
        self.assertIn("    pub fn declare(", text)
        with self.assertRaises(LookupError):
            spec.set_member_visibility(text, "AnalysisFacts", "missing", "pub")

    def test_add_doc_only_when_the_item_has_none(self) -> None:
        text = spec.add_doc(self.SAMPLE, "second", "/// Adds one.", ("fn",))
        self.assertIn("/// Adds one.\nfn second(", text)
        self.assertEqual(spec.add_doc(text, "second", "/// Other.", ("fn",)), text)

    def test_add_imports_appends_to_the_header_once(self) -> None:
        text = spec.add_imports(self.SAMPLE, ["use utiny_stdlib::virtual_c11_headers;"])
        self.assertIn("use utiny_core::diagnostic::Diagnostic;\nuse utiny_stdlib::virtual_c11_headers;\n", text)
        self.assertEqual(spec.add_imports(text, ["use utiny_stdlib::virtual_c11_headers;"]), text)
        with self.assertRaises(LookupError):
            spec.add_imports("fn no_header() {}\n", ["use std::fmt;"])

    def test_insert_after_and_replace_line_need_a_unique_line(self) -> None:
        text = spec.insert_after(self.SAMPLE, "pub struct AnalysisFacts;", ["", "pub struct Other;"])
        self.assertIn("pub struct AnalysisFacts;\n\npub struct Other;\n", text)
        text = spec.replace_line(text, "pub struct Other;", "pub struct Third;")
        self.assertIn("pub struct Third;", text)
        for bad in ("no such line", "fn second"):
            with self.assertRaises(LookupError):
                spec.insert_after(self.SAMPLE, bad, ["x"])
                spec.replace_line(self.SAMPLE, bad, "x")

    def test_rewrite_rewrites_and_reports_paths_without_a_rule(self) -> None:
        text = (
            "use crate::facts::AnalysisFacts;\nuse crate::spi::LanguageFrontend;\n\n"
            "fn f(a: &AnalysisFacts, l: &dyn LanguageFrontend) {}\n"
        )
        self.assertEqual(
            spec.rewrite(text, "a.rs", spec.SPI_RULES),
            "use utiny_frontend_spi::facts::AnalysisFacts;\nuse utiny_frontend_spi::spi::LanguageFrontend;\n\n"
            "fn f(a: &AnalysisFacts, l: &dyn LanguageFrontend) {}\n",
        )
        with_c0 = text.replace("\n\nfn f", "\nuse crate::c0::C0Frontend;\n\nfn f")
        with self.assertRaises(LookupError):
            spec.rewrite(with_c0, "a.rs", spec.SPI_RULES)
        notes = spec.Notes()
        out = spec.rewrite(with_c0, "a.rs", spec.SPI_RULES, notes, allows=("crate::c0",))
        self.assertIn("use crate::c0::C0Frontend;\n", out)
        self.assertEqual(notes.kept, ["a.rs: crate::c0::C0Frontend"])
        with self.assertRaises(LookupError):
            spec.rewrite("use super::helper;\nfn f() { helper() }\n", "a.rs", notes=None, check=True)

    def test_rewrite_drops_the_imports_that_became_unused(self) -> None:
        text = "use std::fmt;\nuse std::path::Path;\n\nfn f() -> &Path {}\n"
        notes = spec.Notes()
        self.assertEqual(spec.rewrite(text, "a.rs", notes=notes, prune=True), "use std::path::Path;\n\nfn f() -> &Path {}\n")
        self.assertEqual(notes.dropped, ["a.rs: fmt"])

    def test_manifest_lists_the_dependencies_in_order(self) -> None:
        self.assertEqual(
            spec.manifest("utiny-stdlib", ("utiny-ir", "utiny-core")),
            "[package]\nname = \"utiny-stdlib\"\nversion.workspace = true\nedition.workspace = true\n"
            "rust-version.workspace = true\n\n[dependencies]\nutiny-core.workspace = true\nutiny-ir.workspace = true\n",
        )


if __name__ == "__main__":
    unittest.main()
