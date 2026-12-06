"""The frontend split (`ADR-019`) as rules.

Each step is a pure function of the managed files as they are before it and
returns the files to write (their text) or to delete (``None``). Nothing here
reads or writes the repository: ``split_engine.py`` renders the steps from a
baseline commit, formats them with rustfmt and materialises them.

Phase A moves code between crates without changing a statement. The only
edits inside existing items are visibility keywords and ``use`` paths.
"""

from __future__ import annotations

import re
from collections.abc import Callable, Sequence
from dataclasses import dataclass, field

import rust_lex as lx

ROOT_MANIFEST = "Cargo.toml"
FRONTENDS = "crates/utiny-frontends"
SRC = FRONTENDS + "/src"
DRIVER_FILES = ("crates/utiny-driver/src/graph.rs", "crates/utiny-driver/src/parallel.rs")

SPI = "crates/utiny-frontend-spi"
STDLIB = "crates/utiny-stdlib"
CPREPROC = "crates/utiny-frontend-cpreproc"
C = "crates/utiny-frontend-c"
CPP = "crates/utiny-frontend-cpp"
GO = "crates/utiny-frontend-go"
MINILANG = "crates/utiny-frontend-minilang"
PYTHON = "crates/utiny-frontend-python"
RUST = "crates/utiny-frontend-rust"
# In dependency order: every crate lists only crates that come before it.
NEW_CRATES = (SPI, STDLIB, CPREPROC, C, CPP, GO, MINILANG, PYTHON, RUST)

_LANGUAGE_DEPS = ("utiny-core", "utiny-frontend-spi", "utiny-ir", "utiny-stdlib")
_C_FAMILY_DEPS = ("utiny-core", "utiny-frontend-cpreproc", "utiny-frontend-spi", "utiny-ir", "utiny-stdlib")
# Directory -> dependencies. `serde` is the only third-party crate among them.
DEPENDENCIES: dict[str, tuple[str, ...]] = {
    SPI: ("serde", "utiny-core", "utiny-ir"),
    STDLIB: ("utiny-core", "utiny-ir"),
    CPREPROC: ("utiny-core", "utiny-frontend-spi", "utiny-stdlib"),
    C: _C_FAMILY_DEPS,
    CPP: _C_FAMILY_DEPS,
    GO: _LANGUAGE_DEPS,
    MINILANG: _LANGUAGE_DEPS,
    PYTHON: _LANGUAGE_DEPS,
    RUST: _LANGUAGE_DEPS,
}


def package_name(crate_dir: str) -> str:
    return crate_dir.rsplit("/", 1)[1]


# ---------------------------------------------------------------------------
# Path rules: (old prefix segments, new prefix segments); the longest prefix wins.
# ---------------------------------------------------------------------------

_SPI_ROOT_NAMES = (
    "BodyCache",
    "BodyCacheV2",
    "CachedBody",
    "CachedBodyV2",
    "LexCache",
    "TokenSpans",
    "unsupported_feature",
    "local_slot_limit",
)
SPI_RULES: list[lx.Rule] = [
    (("crate", "facts"), ("utiny_frontend_spi", "facts")),
    (("crate", "spi"), ("utiny_frontend_spi", "spi")),
    *((("crate", name), ("utiny_frontend_spi", name)) for name in _SPI_ROOT_NAMES),
]
SPI_ROOT_ALLOWS: tuple[str, ...] = tuple(f"crate::{name}" for name in _SPI_ROOT_NAMES)
# Valid from step A2 on, when `utiny-stdlib` exists.
STDLIB_RULE: lx.Rule = (("crate", "stdlib"), ("utiny_stdlib",))
# `c11_stdlib_archive` needs the C compiler, so it stays with `c11`.
ARCHIVE_RULE: lx.Rule = (
    ("crate", "stdlib", "c11_stdlib_archive"),
    ("crate", "c11", "stdlib_archive", "c11_stdlib_archive"),
)
CPREPROC_RULES: list[lx.Rule] = [*SPI_RULES, STDLIB_RULE, (("super", "c11_error"), ("c11_error",))]
# The cpp20 frontend reaches the preprocessor through its `use crate::c11;` alias.
CPREPROC_ALIAS_RULES: list[lx.Rule] = [
    (("c11", "preproc"), ("utiny_frontend_cpreproc",)),
    (("c11", "CStandardMode"), ("utiny_frontend_cpreproc", "CStandardMode")),
]
LANGUAGE_RULES: list[lx.Rule] = [
    (("crate", "minilang"), ("utiny_frontend_minilang",)),
    (("crate", "py3"), ("utiny_frontend_python",)),
    (("crate", "cpp20"), ("utiny_frontend_cpp",)),
    (("crate", "rust2024"), ("utiny_frontend_rust",)),
]
_LANGUAGE_RULES: list[lx.Rule] = [*SPI_RULES, STDLIB_RULE]
LANGUAGE_CRATE_RULES: dict[str, list[lx.Rule]] = {
    MINILANG: _LANGUAGE_RULES,
    PYTHON: _LANGUAGE_RULES,
    CPP: [*_LANGUAGE_RULES, *CPREPROC_ALIAS_RULES],
    RUST: _LANGUAGE_RULES,
    C: [*_LANGUAGE_RULES, *ARCHIVE_RULE, *CPREPROC_ALIAS_RULES],
    GO: _LANGUAGE_RULES,
}

# ---------------------------------------------------------------------------
# Items of `registry.rs`, which splits by language family.
# ---------------------------------------------------------------------------

EMPTY_MODULE_DEPS = "empty_module_deps"
C_FAMILY = (
    "c11_header_map",
    "extract_c11_dependencies",
    "extract_c_dependencies_with_mode",
    "build_c_semicolon_suggestion",
    "prepare_c_unit_key",
    "compile_c_unit",
    "c11_explain_rules",
    "C0Frontend",
    "C11V2Frontend",
    "C11V3Frontend",
    "C23V4Frontend",
)
GO_FAMILY = (
    "extract_go1_dependencies",
    "is_go_convertible_numeric",
    "build_go1_v3_suggestion",
    "compile_go_workspace_project",
    "go1_explain_rules",
    "Go0Frontend",
    "Go1V2Frontend",
    "Go1V3Frontend",
    "Go127V4Frontend",
)
C_ADAPTERS_EXPORT = (
    "pub use utiny_frontend_c::adapters::{C0Frontend, C11V2Frontend, C11V3Frontend, C23V4Frontend};"
)
GO_ADAPTERS_EXPORT = (
    "pub use utiny_frontend_go::adapters::{Go0Frontend, Go1V2Frontend, Go1V3Frontend, Go127V4Frontend};"
)
REGISTRY_DOC_OLD = (
    "//! Thread-safe `FrontendRegistry` and built-in C/Go frontend adapters (`SPEC-SPI-001`, `ADR-014`)."
)
REGISTRY_DOC_NEW = (
    "//! Thread-safe `FrontendRegistry`: the built-in frontends registered by profile (`SPEC-SPI-001`, `ADR-014`)."
)
C_ADAPTERS_DOC = (
    "//! Built-in C frontend adapters (`c0-safe/0.1`, `c11/0.2`, `c11/0.3`, `c23/0.4`) "
    "and their unit helpers (`SPEC-SPI-001`, `ADR-014`)."
)
GO_ADAPTERS_DOC = (
    "//! Built-in Go frontend adapters (`go0/0.1`, `go1/0.2`, `go1/0.3`, `go1.27/0.4`) "
    "and their workspace helpers (`SPEC-SPI-001`, `ADR-014`)."
)

# Source module directories of each language crate and the file their `mod.rs`
# becomes: a single-language crate keeps the items at its root.
LANGUAGE_SOURCES: dict[str, tuple[tuple[str, ...], str]] = {
    MINILANG: (("minilang",), "lib.rs"),
    PYTHON: (("py3",), "lib.rs"),
    CPP: (("cpp20",), "lib.rs"),
    RUST: (("rust2024",), "lib.rs"),
    C: (("c0", "c11"), "mod.rs"),
    GO: (("go0", "go1"), "mod.rs"),
}

# ---------------------------------------------------------------------------
# Hand-written files
# ---------------------------------------------------------------------------

SPI_DOC = """//! The frontend SPI: the `LanguageFrontend` contract, the analysis facts,
//! the caches and the dependency-graph helpers every frontend shares
//! (`SPEC-SPI-001`, `ADR-014`, `ADR-015`, `ADR-019`).
"""
SPI_HELPERS_DOC = {
    "unsupported_feature": (
        "/// Builds the `E-UNSUPPORTED-FEATURE` diagnostic that names `feature`"
        " at `range` of `file`."
    ),
    "local_slot_limit": "/// Returns `Err` with `E-LOCAL-SLOT-LIMIT` when `slot` is at or beyond `MAX_LOCAL_SLOTS`.",
}
EMPTY_MODULE_DEPS_DOC = (
    "/// The dependency graph of a workspace in which no module depends on another:"
    " one node per module and no edges."
)
GRAPH_HEADER = """//! Dependency-graph helpers shared by the frontends and the driver (`SPEC-GRAPH-001`).

use std::collections::{BTreeMap, BTreeSet};

use utiny_core::workspace::WorkspaceSnapshot;

use crate::spi::FrontendDependencyGraph;
"""
STDLIB_DOC = """//! Virtual standard libraries of the built-in frontends (`SPEC-STD-001`):
//! header tables, library sources and the IR modules they compile to.
"""
STDLIB_EXPORT_OLD = "pub use c11_stdlib::{c11_stdlib_archive, is_unsupported_host_c_header, virtual_c11_headers};"
STDLIB_EXPORT_NEW = "pub use c11_stdlib::{is_unsupported_host_c_header, virtual_c11_headers};"
ARCHIVE_HEADER = """//! The self-compiled `libc-utiny` archive. It lives with the C frontend
//! because building it runs the C compiler; `utiny-stdlib` holds the sources.

use std::sync::OnceLock;

use utiny_core::project::TARGET_VM64_V2;
use utiny_ir::v2::module::{LibraryArchive, VerifiedLibraryArchive, verify_module_ir_v2};

use crate::c11::compile_single_tu_module;
use utiny_stdlib::c11_stdlib::{
    LIBC_CTYPE_SRC, LIBC_STDLIB_CORE_SRC, LIBC_STRING_SRC, build_libc_builtins_module,
};
"""
CPREPROC_DOC = """//! The C preprocessor of the C-family frontends: includes, macros,
//! conditional compilation and `CStandardMode` (`ADR-019`).
"""
C11_ERROR_DOC = "/// A `user_source` diagnostic with `code` and `stage` at `span` of `file`."
C_ROOT = """//! C-family frontends: `c0-safe/0.1` ([`c0`]) and the `c11/0.2`, `c11/0.3` and
//! `c23/0.4` compilers ([`c11`]); [`adapters`] holds their `LanguageFrontend`
//! implementations (`SPEC-SPI-001`, `ADR-019`).

pub mod adapters;
pub mod c0;
pub mod c11;
"""
GO_ROOT = """//! Go frontends: `go0/0.1` ([`go0`]) and the `go1/0.2`, `go1/0.3` and
//! `go1.27/0.4` compilers ([`go1`]); [`adapters`] holds their
//! `LanguageFrontend` implementations (`SPEC-SPI-001`, `ADR-019`).

pub mod adapters;
pub mod go0;
pub mod go1;
"""
FACADE_WHILE_SPLITTING = """//! Composition root of the built-in frontends (`SPEC-SPI-001`, `ADR-019`).
//!
//! Every path this crate has always exported resolves here: the language
//! modules and the registry are declared below, the SPI, the analysis facts,
//! the caches and the dependency-graph helpers are re-exported from
//! `utiny-frontend-spi`.

pub mod c0;
pub mod c11;
pub mod cpp20;
pub mod go0;
pub mod go1;
pub mod minilang;
pub mod py3;
pub mod registry;
pub mod rust2024;
pub mod stdlib;

pub use utiny_frontend_spi::{
    BodyCache, BodyCacheV2, CachedBody, CachedBodyV2, LexCache, TokenSpans, facts, graph, spi,
};
use utiny_frontend_spi::{local_slot_limit, unsupported_feature};
"""
FACADE_FINAL = """//! Composition root of the built-in frontends (`SPEC-SPI-001`, `ADR-019`).
//!
//! Every path this crate has always exported resolves here: the language
//! frontends, the virtual standard library and the SPI live in their own
//! crates and are re-exported unchanged; [`registry`] and [`stdlib`] stay.

pub use utiny_frontend_c::{c0, c11};
pub use utiny_frontend_cpp as cpp20;
pub use utiny_frontend_go::{go0, go1};
pub use utiny_frontend_minilang as minilang;
pub use utiny_frontend_python as py3;
pub use utiny_frontend_rust as rust2024;
pub use utiny_frontend_spi::{
    BodyCache, BodyCacheV2, CachedBody, CachedBodyV2, LexCache, TokenSpans, facts, graph, spi,
};

pub mod registry;
pub mod stdlib;
"""
STDLIB_FACADE_WHILE_SPLITTING = """//! Virtual standard library facade: the data lives in `utiny-stdlib`, the
//! self-compiled C archive in [`crate::c11::stdlib_archive`].

pub use crate::c11::stdlib_archive::c11_stdlib_archive;
pub use utiny_stdlib::*;
"""
STDLIB_FACADE_FINAL = """//! Virtual standard library facade: the data lives in `utiny-stdlib`, the
//! self-compiled C archive with the C frontend.

pub use utiny_frontend_c::c11::stdlib_archive::c11_stdlib_archive;
pub use utiny_stdlib::*;
"""
DRIVER_IMPORT_OLD = "use utiny_frontends::go1::packages::{find_cycles, topo_layers_deps_first};"
DRIVER_IMPORT_NEW = "use utiny_frontends::graph::{find_cycles, topo_layers_deps_first};"


# ---------------------------------------------------------------------------
# Record of what a step changed, for the plan summary
# ---------------------------------------------------------------------------


class SplitError(Exception):
    """A refusal. Nothing has been written when it is raised."""


class Notes:
    def __init__(self) -> None:
        self.moves: list[str] = []
        self.visibility: list[str] = []
        self.dropped: list[str] = []
        self.kept: list[str] = []
        # Phase B: cut file -> the module file it becomes, piece file -> the file
        # it was cut out of, and why some pieces are over the limit
        self.cuts: dict[str, str] = {}
        self.pieces: dict[str, str] = {}
        self.exempt: list[str] = []
        self.resources: list[str] = []

    def move(self, old: str, new: str) -> None:
        self.moves.append(f"{old} -> {new}")

    def part(self, old: str, new: str, names: Sequence[str]) -> None:
        self.moves.append(f"{old}: {', '.join(names)} -> {new}")

    def widen(self, path: str, item: str, old: str, new: str) -> None:
        self.visibility.append(f"{path}: `{item}` {old} -> {new}")

    def drop_imports(self, path: str, names: Sequence[str]) -> None:
        if names:
            self.dropped.append(f"{path}: {', '.join(names)}")

    def keep(self, path: str, paths: Sequence[str]) -> None:
        self.kept.extend(f"{path}: {kept}" for kept in sorted(set(paths)))


@dataclass
class Fix:
    """What the compiler asked for one file; see ``split_fixes.FIXES``."""

    fields: set[tuple[str, str]] = field(default_factory=set)  # (type, field) made visible to the pieces
    methods: set[tuple[str, str]] = field(default_factory=set)  # (type, inherent method) made visible to the pieces
    uses: set[str] = field(default_factory=set)  # items the parent imports although nothing else names them
    no_uses: set[str] = field(default_factory=set)  # items the parent does not import although a name matches
    globs: set[str] = field(default_factory=set)  # pieces that need `use super::*;` although they seem not to
    no_globs: set[str] = field(default_factory=set)  # pieces without `use super::*;` although they seem to need it
    test_uses: set[str] = field(default_factory=set)  # items the parent imports under `#[cfg(test)]`: only its tests name them
    stays: set[str] = field(default_factory=set)  # items that are not moved: too long for a piece and not to be cut, they stay in the module file
    names: dict[str, str] = field(default_factory=dict)  # the name the cut gives a piece -> the name the table calls it, after what it holds


def members(**types: str) -> set[tuple[str, str]]:
    """``members(Lexer="pos src tokens")``: the (type, member) pairs a ``Fix`` lists, written shortly."""

    return {(owner, member) for owner, names in types.items() for member in names.split()}


@dataclass
class Step:
    name: str
    title: str
    commit: str
    crates: tuple[str, ...]
    render: Callable[[dict[str, str], Notes], dict[str, str | None]]


# ---------------------------------------------------------------------------
# Text helpers on top of the lexer
# ---------------------------------------------------------------------------


def _lines(text: str) -> list[str]:
    return text.splitlines(keepends=True)


def _item(src: lx.Source, name: str, kinds: Sequence[str] | None = None) -> lx.Item:
    hits = [it for it in lx.top_level_items(src) if it.name == name and (kinds is None or it.kind in kinds)]
    if len(hits) != 1:
        raise LookupError(f"{name}: expected exactly one item, found {len(hits)}")
    return hits[0]


def item_of(text: str, name: str, kinds: Sequence[str] | None = None) -> str:
    """Text of the item called ``name``, its doc comments included."""
    src = lx.Source(text)
    return lx.item_text(src, _item(src, name, kinds))


def remove_items(text: str, names: Sequence[str]) -> str:
    """Delete the top-level items called ``names`` (a struct and its ``impl``
    blocks share a name) together with the blank line after each."""
    wanted = set(names)
    src = lx.Source(text)
    drop: set[int] = set()
    for item in lx.top_level_items(src):
        if item.name not in wanted:
            continue
        drop.update(range(item.start_line, item.end_line + 1))
        if item.end_line + 1 < src.line_count and src.line(item.end_line + 1).strip() == "":
            drop.add(item.end_line + 1)
    if not drop:
        raise LookupError(f"none of {tuple(names)} found")
    kept = [line for n, line in enumerate(_lines(text)) if n not in drop]
    return "".join(kept).rstrip("\n") + "\n"


def set_visibility(text: str, name: str, new: str, kinds: Sequence[str] | None = None) -> str:
    src = lx.Source(text)
    return lx.replace_visibility(text, _item(src, name, kinds).head_line, new)


def set_member_visibility(text: str, owner: str, member: str, new: str) -> str:
    src = lx.Source(text)
    for item in lx.top_level_items(src):
        if item.kind == "impl" and item.name == owner:
            for part in lx.impl_parts(src, item)[1]:
                if part.name == member:
                    return lx.replace_visibility(text, part.head_line, new)
    raise LookupError(f"{owner}::{member}")


def add_doc(text: str, name: str, doc: str, kinds: Sequence[str] | None = None) -> str:
    """Put ``doc`` in front of the item unless it already has a doc comment."""
    src = lx.Source(text)
    item = _item(src, name, kinds)
    if item.start_line < item.head_line and src.line(item.start_line).lstrip().startswith("///"):
        return text
    at = src.line_starts[item.start_line]
    return f"{text[:at]}{doc}\n{text[at:]}"


def insert_after(text: str, anchor: str, lines: Sequence[str]) -> str:
    """Insert ``lines`` after the unique line equal to ``anchor``."""
    rows = _lines(text)
    hits = [n for n, row in enumerate(rows) if row.rstrip("\n") == anchor]
    if len(hits) != 1:
        raise LookupError(f"{anchor!r}: expected exactly one line, found {len(hits)}")
    at = hits[0] + 1
    return "".join(rows[:at]) + "".join(f"{line}\n" for line in lines) + "".join(rows[at:])


def replace_line(text: str, old: str, new: str) -> str:
    """Replace the unique line equal to ``old`` with ``new``."""
    rows = _lines(text)
    hits = [n for n, row in enumerate(rows) if row.rstrip("\n") == old]
    if len(hits) != 1:
        raise LookupError(f"{old!r}: expected exactly one line, found {len(hits)}")
    rows[hits[0]] = f"{new}\n"
    return "".join(rows)


def add_imports(text: str, imports: Sequence[str]) -> str:
    """Append the ``use`` lines that are not there yet to the import header:
    the ``use`` items before the first item that is neither a ``use`` nor a ``mod``."""
    src = lx.Source(text)
    last = None
    for item in lx.top_level_items(src):
        if item.kind not in ("use", "mod"):
            break
        if item.kind == "use":
            last = item
    if last is None:
        raise LookupError("no import header")
    present = set(text.splitlines())
    missing = [line for line in imports if line not in present]
    if not missing:
        return text
    return insert_after(text, src.line(last.end_line).rstrip("\n"), missing)


def _allowed(path: str, allows: Sequence[str]) -> bool:
    """Whether the ``crate::`` path ``path`` starts with one of ``allows``
    (a brace group is allowed once every leaf in it is)."""
    if path.startswith("crate::{") and path.endswith("}"):
        return all(_allowed(f"crate::{leaf.strip()}", allows) for leaf in path[len("crate::{") : -1].split(","))
    return path.startswith(tuple(allows))


def rewrite(
    text: str,
    path: str,
    rules: Sequence[lx.Rule] = (),
    notes: Notes | None = None,
    prune: bool = False,
    allows: Sequence[str] = (),
    check: bool = False,
) -> str:
    """Apply the path rules, then drop the imports nothing uses any more.

    A ``crate::`` path no rule rewrites is an error unless it starts with one
    of ``allows``: the modules it names moved along with the file. The check
    runs when there are rules and whenever ``check`` is set; ``check`` also
    refuses every ``super::`` path, for a file that leaves its module.
    """
    if rules:
        text, _ = lx.rewrite_paths(text, list(rules))
    if prune:
        text, dropped = lx.prune_unused_imports(text)
        if notes is not None:
            notes.drop_imports(path, dropped)
    if check and (relative := lx.super_paths(text)):
        raise LookupError(f"{path}: `super::` paths in a file that leaves its module: {relative}")
    if rules or check:
        left = lx.crate_paths(text)
        if notes is not None:
            notes.keep(path, [kept for kept in left if _allowed(kept, allows)])
        unexpected = [kept for kept in left if not _allowed(kept, allows)]
        if unexpected:
            raise LookupError(f"{path}: crate paths without a rule: {unexpected}")
    return text


def manifest(name: str, deps: Sequence[str]) -> str:
    lines = [
        "[package]",
        f'name = "{name}"',
        "version.workspace = true",
        "edition.workspace = true",
        "rust-version.workspace = true",
        "",
        "[dependencies]",
        *(f"{dep}.workspace = true" for dep in sorted(deps)),
    ]
    return "\n".join(lines) + "\n"


_MEMBER_LINE = '    "crates/utiny-frontends",'
_DEPENDENCY_LINE = 'utiny-frontends = { path = "crates/utiny-frontends" }'
# Lines a previous run of this function inserted (the facade itself is never one of them).
_SPLIT_MEMBER = re.compile(r'^    "crates/utiny-(?:frontend-|stdlib)[a-z-]*",\n$')
_SPLIT_DEPENDENCY = re.compile(r'^utiny-(?:frontend-|stdlib)[a-z-]* = \{ path = "crates/utiny-[^"]+" \}\n$')


def root_manifest(text: str, crates: Sequence[str]) -> str:
    """The workspace manifest with ``crates`` as members and workspace dependencies,
    listed right before `utiny-frontends` in both tables."""
    members = "".join(f'    "{crate}",\n' for crate in crates)
    dependencies = "".join(f'{package_name(crate)} = {{ path = "{crate}" }}\n' for crate in crates)
    rows: list[str] = []
    seen = set()
    for row in _lines(text):
        if _SPLIT_MEMBER.match(row) or _SPLIT_DEPENDENCY.match(row):
            continue
        if row == f"{_MEMBER_LINE}\n":
            rows.append(members)
            seen.add("members")
        elif row == f"{_DEPENDENCY_LINE}\n":
            rows.append(dependencies)
            seen.add("dependencies")
        rows.append(row)
    if seen != {"members", "dependencies"}:
        raise LookupError(f"workspace manifest anchors not found: {sorted(seen)}")
    return "".join(rows)


# ---------------------------------------------------------------------------
# Phase A
# ---------------------------------------------------------------------------


def _move(
    ops: dict[str, str | None],
    notes: Notes,
    tree: dict[str, str],
    old: str,
    new: str,
    rules: Sequence[lx.Rule] = (),
    prune: bool = True,
    allows: Sequence[str] = (),
    check: bool = False,
    text: str | None = None,
) -> None:
    """``old`` goes away, ``new`` gets its text (``text`` when it is edited on the way)."""
    ops[old] = None
    ops[new] = rewrite(tree[old] if text is None else text, new, rules, notes, prune, allows, check)
    notes.move(old, new)


def _move_language(ops: dict[str, str | None], notes: Notes, tree: dict[str, str], crate: str) -> None:
    """Move the source directories of ``crate``; a single-language crate keeps
    the module's items at its root, C and Go keep `c0.rs`/`c11/` and `go0.rs`/`go1/`."""
    modules, root = LANGUAGE_SOURCES[crate]
    allows = tuple(f"crate::{module}" for module in modules)
    for module in modules:
        prefix = f"{SRC}/{module}"
        for path in sorted(tree):
            becomes_root = False
            if path == f"{prefix}.rs":
                target = f"{crate}/src/{module}.rs"
            elif path.startswith(f"{prefix}/"):
                relative = path[len(prefix) + 1 :]
                # A module root that becomes the crate root loses `super::`.
                becomes_root = relative == "mod.rs" and root == "lib.rs"
                if relative == "mod.rs":
                    relative = root
                target = f"{crate}/src/{relative}" if root == "lib.rs" else f"{crate}/src/{module}/{relative}"
            else:
                continue
            _move(
                ops,
                notes,
                tree,
                path,
                target,
                LANGUAGE_CRATE_RULES[crate],
                allows=allows,
                check=becomes_root,
            )


def _family_file(
    tree: dict[str, str],
    notes: Notes,
    crate: str,
    names: Sequence[str],
    doc: str,
    allows: Sequence[str],
) -> str:
    """One language family of `registry.rs` (its adapters and helpers) with the
    registry's import header."""
    path = f"{crate}/src/adapters.rs"
    src = lx.Source(tree[SRC + "/registry.rs"])
    items = lx.top_level_items(src)
    uses = [item for item in items if item.kind == "use"]
    family = [item for item in items if item.kind != "use" and item.name in names]
    if {item.name for item in family} != set(names):
        raise LookupError(f"{names} vs {sorted(item.name for item in family)}")
    text = f"{doc}\n{src.lines(uses[0].start_line, uses[-1].end_line)}\n"
    text += "\n".join(lx.item_text(src, item) for item in family)
    text = add_imports(text, ["use utiny_frontend_spi::graph::empty_module_deps;"])
    rules = [*SPI_RULES, STDLIB_RULE, *ARCHIVE_RULE, *CPREPROC_ALIAS_RULES]
    return rewrite(text, path, rules, notes, prune=True, allows=allows)


# `crate::` paths that stay valid because the module they name moves along.
REGISTRY_ALLOWS = ("crate::c0", "crate::c11", "crate::go0", "crate::go1", *("crate::" + m for m in ("minilang", "py3", "cpp20", "rust2024")))


def step_a1(tree: dict[str, str], notes: Notes) -> dict[str, str | None]:
    """`utiny-frontend-spi`: the SPI, the facts, the caches, the two diagnostic
    helpers and the dependency-graph algorithms."""
    ops: dict[str, str | None] = {}
    facade_cargo = f"{FRONTENDS}/Cargo.toml"
    spi_lib = f"{SPI}/src/lib.rs"

    facts = tree[SRC + "/facts.rs"]
    for member in ("declare", "call", "local"):
        facts = set_member_visibility(facts, "AnalysisFacts", member, "pub")
        notes.widen(f"{SPI}/src/facts.rs", f"AnalysisFacts::{member}", "pub(crate)", "pub")

    root = remove_items(
        tree[SRC + "/lib.rs"],
        ("c0", "c11", "cpp20", "go0", "go1", "minilang", "py3", "registry", "rust2024", "spi", "stdlib"),
    )
    root = insert_after(root, "pub mod facts;", ["pub mod graph;", "pub mod spi;"])
    for helper, doc in SPI_HELPERS_DOC.items():
        root = add_doc(root, helper, doc)
        root = set_visibility(root, helper, "pub")
        notes.widen(spi_lib, helper, "private", "pub")

    ops[f"{SPI}/Cargo.toml"] = manifest(package_name(SPI), DEPENDENCIES[SPI])
    ops[spi_lib] = SPI_DOC + "\n" + rewrite(root, spi_lib, notes=notes, prune=True)
    # The caches and the helpers stay at the crate root, so `crate::` still finds them.
    same_root = SPI_ROOT_ALLOWS + ("crate::facts", "crate::spi")
    _move(ops, notes, tree, SRC + "/spi.rs", f"{SPI}/src/spi.rs", prune=False, check=True, allows=same_root)
    _move(ops, notes, tree, SRC + "/facts.rs", f"{SPI}/src/facts.rs", prune=False, check=True, allows=same_root, text=facts)

    registry = tree[SRC + "/registry.rs"]
    packages = tree[SRC + "/go1/packages.rs"]
    graph = "".join(
        (
            GRAPH_HEADER,
            "\n",
            add_doc(
                set_visibility(item_of(registry, EMPTY_MODULE_DEPS, ("fn",)), EMPTY_MODULE_DEPS, "pub"),
                EMPTY_MODULE_DEPS,
                EMPTY_MODULE_DEPS_DOC,
            ),
            "\n",
            item_of(packages, "find_cycles", ("fn",)),
            "\n",
            item_of(packages, "topo_layers_deps_first", ("fn",)),
        )
    )
    graph_path = f"{SPI}/src/graph.rs"
    notes.widen(graph_path, EMPTY_MODULE_DEPS, "private", "pub")
    ops[graph_path] = rewrite(graph, graph_path, notes=notes, prune=True)
    notes.part(SRC + "/registry.rs", graph_path, (EMPTY_MODULE_DEPS,))
    notes.part(SRC + "/go1/packages.rs", graph_path, ("find_cycles", "topo_layers_deps_first"))

    # The stdlib data is still a module of this crate until step A2.
    registry = add_imports(remove_items(registry, (EMPTY_MODULE_DEPS,)), ["use utiny_frontend_spi::graph::empty_module_deps;"])
    ops[SRC + "/registry.rs"] = rewrite(
        registry, SRC + "/registry.rs", SPI_RULES, notes, prune=True, allows=("crate::stdlib", *REGISTRY_ALLOWS)
    )

    packages_path = SRC + "/go1/packages.rs"
    packages = remove_items(packages, ("find_cycles", "topo_layers_deps_first"))
    packages = add_imports(packages, ["use utiny_frontend_spi::graph::{find_cycles, topo_layers_deps_first};"])
    ops[packages_path] = rewrite(packages, packages_path, SPI_RULES, notes, prune=True, allows=("crate::stdlib",))

    ops[SRC + "/lib.rs"] = FACADE_WHILE_SPLITTING
    ops[facade_cargo] = manifest("utiny-frontends", ("utiny-core", "utiny-frontend-spi", "utiny-ir"))
    ops[ROOT_MANIFEST] = root_manifest(tree[ROOT_MANIFEST], [SPI])
    for path in DRIVER_FILES:
        ops[path] = replace_line(tree[path], DRIVER_IMPORT_OLD, DRIVER_IMPORT_NEW)
    return ops


def step_a2(tree: dict[str, str], notes: Notes) -> dict[str, str | None]:
    """`utiny-stdlib`: the virtual standard library data and the built-in IR
    modules. `c11_stdlib_archive` waits for the C crate in `c11/stdlib_archive.rs`."""
    ops: dict[str, str | None] = {}
    stdlib = SRC + "/stdlib"
    stdlib_lib = f"{STDLIB}/src/lib.rs"

    for module in ("cpp20_stdlib", "go1_stdlib", "py3_stdlib", "rust2024_stdlib"):
        _move(ops, notes, tree, f"{stdlib}/{module}.rs", f"{STDLIB}/src/{module}.rs", prune=False, check=True)
    ops[f"{stdlib}/mod.rs"] = None
    ops[f"{STDLIB}/Cargo.toml"] = manifest(package_name(STDLIB), DEPENDENCIES[STDLIB])
    ops[stdlib_lib] = STDLIB_DOC + "\n" + replace_line(tree[f"{stdlib}/mod.rs"], STDLIB_EXPORT_OLD, STDLIB_EXPORT_NEW)

    c11_stdlib_path = f"{STDLIB}/src/c11_stdlib.rs"
    c11_stdlib = remove_items(tree[f"{stdlib}/c11_stdlib.rs"], ("c11_stdlib_archive",))
    for item in ("LIBC_STRING_SRC", "LIBC_CTYPE_SRC", "LIBC_STDLIB_CORE_SRC", "build_libc_builtins_module"):
        c11_stdlib = set_visibility(c11_stdlib, item, "pub")
        notes.widen(c11_stdlib_path, item, "private", "pub")
    ops[c11_stdlib_path] = rewrite(c11_stdlib, c11_stdlib_path, notes=notes, prune=True)
    ops[f"{stdlib}/c11_stdlib.rs"] = None
    notes.move(f"{stdlib}/c11_stdlib.rs", c11_stdlib_path)

    archive_path = SRC + "/c11/stdlib_archive.rs"
    archive = f"{ARCHIVE_HEADER}\n{item_of(tree[f'{stdlib}/c11_stdlib.rs'], 'c11_stdlib_archive', ('fn',))}"
    ops[archive_path] = rewrite(archive, archive_path, notes=notes, prune=True)
    notes.part(f"{stdlib}/c11_stdlib.rs", archive_path, ("c11_stdlib_archive",))
    ops[SRC + "/c11/mod.rs"] = insert_after(tree[SRC + "/c11/mod.rs"], "mod body;", ["pub mod stdlib_archive;"])
    notes.visibility.append(f"{SRC}/c11/mod.rs: `pub mod stdlib_archive` (new)")

    ops[SRC + "/stdlib.rs"] = STDLIB_FACADE_WHILE_SPLITTING
    registry_path = SRC + "/registry.rs"
    ops[registry_path] = rewrite(
        tree[registry_path], registry_path, [*SPI_RULES, STDLIB_RULE, ARCHIVE_RULE], notes, prune=True, allows=REGISTRY_ALLOWS
    )

    ops[f"{FRONTENDS}/Cargo.toml"] = manifest(
        "utiny-frontends", ("utiny-core", "utiny-frontend-spi", "utiny-ir", "utiny-stdlib")
    )
    ops[ROOT_MANIFEST] = root_manifest(tree[ROOT_MANIFEST], [SPI, STDLIB])
    return ops


def step_a3(tree: dict[str, str], notes: Notes) -> dict[str, str | None]:
    """`utiny-frontend-cpreproc`: the C preprocessor. `c11::preproc` and
    `c11::CStandardMode` stay reachable through a module alias."""
    ops: dict[str, str | None] = {}
    cpreproc_lib = f"{CPREPROC}/src/lib.rs"

    error = item_of(tree[SRC + "/c11/mod.rs"], "c11_error", ("fn",))
    error = add_doc(set_visibility(error, "c11_error", "pub"), "c11_error", C11_ERROR_DOC)
    notes.widen(cpreproc_lib, "c11_error", "pub(crate)", "pub")
    notes.part(SRC + "/c11/mod.rs", cpreproc_lib, ("c11_error",))
    preproc = rewrite(tree[SRC + "/c11/preproc.rs"], cpreproc_lib, CPREPROC_RULES, notes, check=True)
    ops[f"{CPREPROC}/Cargo.toml"] = manifest(package_name(CPREPROC), DEPENDENCIES[CPREPROC])
    ops[cpreproc_lib] = rewrite(f"{CPREPROC_DOC}\n{preproc}\n{error}", cpreproc_lib, notes=notes, prune=True)
    ops[SRC + "/c11/preproc.rs"] = None
    notes.move(SRC + "/c11/preproc.rs", cpreproc_lib)

    c11_path = SRC + "/c11/mod.rs"
    c11 = replace_line(tree[c11_path], "pub mod preproc;", "pub use utiny_frontend_cpreproc as preproc;")
    c11 = remove_items(c11, ("c11_error",))
    ops[c11_path] = add_imports(c11, ["pub(crate) use utiny_frontend_cpreproc::c11_error;"])

    ops[f"{FRONTENDS}/Cargo.toml"] = manifest(
        "utiny-frontends", ("utiny-core", "utiny-frontend-cpreproc", "utiny-frontend-spi", "utiny-ir", "utiny-stdlib")
    )
    ops[ROOT_MANIFEST] = root_manifest(tree[ROOT_MANIFEST], [SPI, STDLIB, CPREPROC])
    return ops


def step_a4(tree: dict[str, str], notes: Notes) -> dict[str, str | None]:
    """The six language crates. The facade keeps `registry.rs` (the mechanism
    plus re-exports of the adapters) and `stdlib.rs`."""
    ops: dict[str, str | None] = {}

    for crate in (MINILANG, PYTHON, CPP, RUST, C, GO):
        ops[f"{crate}/Cargo.toml"] = manifest(package_name(crate), DEPENDENCIES[crate])
        _move_language(ops, notes, tree, crate)
    ops[f"{C}/src/lib.rs"] = C_ROOT
    ops[f"{GO}/src/lib.rs"] = GO_ROOT
    ops[f"{C}/src/adapters.rs"] = _family_file(tree, notes, C, C_FAMILY, C_ADAPTERS_DOC, ("crate::c0", "crate::c11"))
    ops[f"{GO}/src/adapters.rs"] = _family_file(tree, notes, GO, GO_FAMILY, GO_ADAPTERS_DOC, ("crate::go0", "crate::go1"))

    registry_path = SRC + "/registry.rs"
    registry = remove_items(tree[registry_path], (*C_FAMILY, *GO_FAMILY))
    registry = replace_line(registry, REGISTRY_DOC_OLD, REGISTRY_DOC_NEW)
    registry = add_imports(registry, (C_ADAPTERS_EXPORT, GO_ADAPTERS_EXPORT))
    ops[registry_path] = rewrite(
        registry,
        registry_path,
        [*SPI_RULES, STDLIB_RULE, *CPREPROC_ALIAS_RULES, *LANGUAGE_RULES],
        notes,
        prune=True,
        allows=REGISTRY_ALLOWS,
    )

    ops[SRC + "/lib.rs"] = FACADE_FINAL
    ops[SRC + "/stdlib.rs"] = STDLIB_FACADE_FINAL
    ops[f"{FRONTENDS}/Cargo.toml"] = manifest(
        "utiny-frontends", ("utiny-core", "utiny-ir", *(package_name(crate) for crate in NEW_CRATES))
    )
    ops[ROOT_MANIFEST] = root_manifest(tree[ROOT_MANIFEST], NEW_CRATES)
    return ops


STEPS: tuple[Step, ...] = (
    Step(
        "A1",
        "utiny-frontend-spi: SPI, facts, caches and the dependency-graph helpers",
        "refactor(frontends): extract utiny-frontend-spi",
        (SPI, FRONTENDS),
        step_a1,
    ),
    Step(
        "A2",
        "utiny-stdlib: the virtual standard library data and built-in IR modules",
        "refactor(frontends): extract utiny-stdlib",
        (STDLIB, FRONTENDS),
        step_a2,
    ),
    Step(
        "A3",
        "utiny-frontend-cpreproc: the C preprocessor",
        "refactor(frontends): extract utiny-frontend-cpreproc",
        (CPREPROC, FRONTENDS),
        step_a3,
    ),
    Step(
        "A4",
        "six language crates; the facade keeps the registry mechanism",
        "refactor(frontends): extract the six language crates",
        (C, CPP, GO, MINILANG, PYTHON, RUST, FRONTENDS),
        step_a4,
    ),
)
