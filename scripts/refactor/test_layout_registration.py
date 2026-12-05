"""The registration `TEST-LAYOUT-05` keeps for the files phase B leaves over the limit (`ADR-019`).

The layout test (`tests/frontend_oversize/mod.rs`) registers every file the cut
cannot bring within 300 lines with the line count it had when it was
registered. This checks that table against the render: the same files, no
other, a trait impl only in the table of trait impls, and each with the line
count `apply` leaves.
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
        self.assertEqual(sorted(functions), sorted(path for path in registered if not self.holds_one_trait_impl(path)))
        self.assertEqual(sorted(trait_impls), [path for path in registered if self.holds_one_trait_impl(path)])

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


if __name__ == "__main__":
    unittest.main()
