"""Phase B of the frontend split: files of at most 300 lines (`ADR-019`).

A file over the limit becomes a directory of modules. ``foo.rs`` turns into
``foo/mod.rs`` (a crate root keeps its name) holding the file's header, one
``mod`` line per piece and, for every item other modules may still name, a
``use`` with the item's own visibility; the items themselves move, in source
order, into ``foo/<piece>.rs``.

A piece is ``use super::*;`` plus items of at most ``PIECE`` lines together,
so every import and item of the original module stays in reach. An item that
does not fit sits alone, and nothing more is done about its piece while that
is within the limit. A piece is named after its first item (``FnLowerer`` ->
``fn_lowerer``); as a module of the parent it cannot share a name with a
keyword, a module or a name its parent binds (an import, an item of the
file), the module it sits in, the crate or a file beside it, and a function
piece then reads ``<name>_fn`` (a member piece ``<name>_method``, a struct,
enum, union or trait ``<name>_def``), anything else ``<name>_2``, ``_3``…
Only what changes no
statement is cut: an inherent ``impl`` block longer than a piece continues in
the next piece under its copied header (a trait impl cannot: rustc rejects a
second block for the same type, E0119), and a giant raw string literal becomes
an ``include_str!`` of a file holding the very same bytes. Everything else
that is longer than the limit sits alone in a file named after it, and the
layout test registers that file in ``OVERSIZE_EXEMPT``. An item the table
names in ``stays`` is not moved at all: too long for a piece and not to be
cut, it stays in the module file as it is, and the layout test registers
that file.

In a piece the text sits one module deeper, so it is adapted the way a move
demands: a private top-level item becomes ``pub(super)`` (its module was the
only user before, and the parent imports it now), ``pub(super)`` becomes
``pub(in super::super)`` and a ``super::`` path gets one more ``super``.
What that cannot see — a private field or method another piece calls, a name
nothing references — the compiler reports; ``FIXES`` holds those answers, each
one obtained from a diagnostic and from nothing else. An entry that names what
the file does not hold is refused, so the table cannot go stale in silence.
"""

from __future__ import annotations

import re
from collections.abc import Callable, Mapping, Sequence
from dataclasses import dataclass, field
from pathlib import PurePosixPath

import rust_lex as lx
import split_fixes as fixes
import split_spec as spec

LIMIT = 300  # docs/coding/style-and-naming.md, rule L6
PIECE = 288  # lines a piece holds besides `use super::*;` and the blank line after it
GLOB_LINES = 2
SUPER_RULE: list[lx.Rule] = [(("super",), ("super", "super"))]
# No piece is ever named after one of these, whatever its first item is called.
RESERVED = frozenset(
    "as async await break const continue crate dyn else enum extern false fn for if impl in let loop match mod move "
    "mut pub ref return self Self static struct super trait true type unsafe use where while union lib main".split()
)
# What the table may call a piece: lower snake case, as the names the cut gives are.
MODULE_NAME = re.compile(r"[a-z_][a-z0-9_]*\Z")
# The directory a header table keeps the headers it lists in.
HEADER_TABLES = {"virtual_c11_headers": "c11_headers", "virtual_cpp20_headers": "cpp20_headers"}
# The file each giant constant's text becomes.
CONSTANT_RESOURCES = {
    "LIBC_STDLIB_CORE_SRC": "libc_stdlib_core_src.c",
    "PY_BUILTINS_RUNTIME": "py_builtins_runtime.py",
    "PY_CORE_RT": "py_core_rt.py",
    "PY_STD_COLLECTIONS": "py_std_collections.py",
    "PY_STD_RE": "py_std_re.py",
}
ITEM_KINDS = frozenset(("fn", "struct", "enum", "union", "trait", "const", "static", "type", "impl"))
# What a piece named after an item of this kind calls itself when the item's
# own name is bound in the parent module.
KIND_SUFFIX = {"fn": "fn", "member": "method", "struct": "def", "enum": "def", "union": "def", "trait": "def"}
# The eight steps, in dependency order: what a language crate includes first.
CRATES = (
    spec.STDLIB,
    spec.CPREPROC,
    spec.MINILANG,
    spec.PYTHON,
    spec.CPP,
    spec.RUST,
    spec.C,
    spec.GO,
)
TITLES = {
    spec.STDLIB: "utiny-stdlib: the standard-library data files",
    spec.CPREPROC: "utiny-frontend-cpreproc: the C preprocessor",
    spec.MINILANG: "utiny-frontend-minilang",
    spec.PYTHON: "utiny-frontend-python",
    spec.CPP: "utiny-frontend-cpp",
    spec.RUST: "utiny-frontend-rust",
    spec.C: "utiny-frontend-c: c0 and c11/c23",
    spec.GO: "utiny-frontend-go: go0 and go1",
}


Fix = spec.Fix  # what the compiler asked for one file
FIXES = fixes.FIXES  # the table, one entry per diagnostic; see split_fixes.py


@dataclass
class Atom:
    """Source text that moves as a whole: a top-level item, or one member of a long ``impl``."""

    text: str
    name: str
    kind: str
    index: int  # position among the file's atoms
    exports: tuple[tuple[str, str], ...] = ()  # (name, visibility before the move)
    header: str = ""  # the `impl … {` lines repeated in front of the member
    block: int = -1  # the long `impl` the member continues
    needs: frozenset[str] = frozenset()  # names the `impl` header refers to (the trait and the type)

    @property
    def lines(self) -> int:
        return self.text.count("\n")

    @property
    def header_lines(self) -> int:
        return self.header.count("\n")


@dataclass
class Piece:
    """One new file: the atoms it holds and the text they make."""

    name: str
    atoms: list[Atom]
    text: str
    exempt: str = ""  # why the file is over the limit


@dataclass
class Cut:
    """What one file becomes, before rustfmt."""

    path: str
    module_path: str
    module: str
    pieces: list[Piece]
    resources: list[tuple[str, str]]  # (path, text) of the files `include_str!` reads
    edits: list[str]  # what was changed in the moved text and why
    stays: list[tuple[str, int]] = field(default_factory=list)  # (name, lines) of the items the table keeps in the module file


def snake(name: str) -> str:
    """`FnLowerer` -> `fn_lowerer`, `Ck` -> `ck`, `PY_STD_RE` -> `py_std_re`."""
    spaced = re.sub(r"(?<=[a-z0-9])(?=[A-Z])|(?<=[A-Z])(?=[A-Z][a-z])", "_", name)
    return spaced.lower()


# ---------------------------------------------------------------------------
# Text edits a move one module deeper needs
# ---------------------------------------------------------------------------


def _splice(text: str, edits: list[tuple[int, int, str]]) -> str:
    out: list[str] = []
    pos = 0
    for start, end, replacement in sorted(edits):
        out.append(text[pos:start])
        out.append(replacement)
        pos = end
    out.append(text[pos:])
    return "".join(out)


def shift_pub_super(text: str) -> str:
    """``pub(super)`` -> ``pub(in super::super)``: the text moves down one module."""
    if "pub(super)" not in text:
        return text
    tokens = lx.Source(text).tokens
    edits = [
        (tokens[i].start, tokens[i + 3].end, "pub(in super::super)")
        for i in range(len(tokens) - 3)
        if [tok.text for tok in tokens[i : i + 4]] == ["pub", "(", "super", ")"]
    ]
    return _splice(text, edits)


def shift_super(text: str) -> str:
    """One more ``super`` in front of every ``super::`` path (code and doc links)."""
    return lx.rewrite_paths(text, SUPER_RULE)[0]


def widen_field(text: str, member: str, wider: str) -> tuple[str, int]:
    """``member: T,`` at field depth -> ``<wider> member: T,``."""
    pattern = re.compile(rf"^( {{4}})({re.escape(member)})(\s*):(?!:)", re.M)
    return pattern.subn(rf"\1{wider} \2\3:", text)


def widen_tuple_field(text: str, index: int, wider: str) -> tuple[str, int]:
    """``struct S(A, B);`` -> ``struct S(A, <wider> B);``: the field at ``index``,
    when there is one and it is private.

    A comma separates two fields only outside the angle brackets of a type;
    ``->`` and ``>>`` are tokens of their own, so a ``>`` only closes generics.
    """
    tokens = lx.Source(text).tokens
    keyword = next((i for i, tok in enumerate(tokens) if tok.kind == "ident" and tok.text == "struct"), None)
    if keyword is None:
        return text, 0
    i = keyword + 2  # past the name
    generics = 0
    if i < len(tokens) and tokens[i].text == "<":
        generics = 1
        i += 1
        while i < len(tokens) and generics:
            generics += {"<": 1, ">": -1, ">>": -2, ">>>": -3}.get(tokens[i].text, 0)
            i += 1
    if i >= len(tokens) or tokens[i].text != "(":
        return text, 0
    fields = [] if tokens[i + 1].text == ")" else [i + 1]
    depth = 1
    angles = 0
    for i in range(i + 1, len(tokens)):
        spelled = tokens[i].text
        if spelled in ("(", "[", "{"):
            depth += 1
        elif spelled in (")", "]", "}"):
            depth -= 1
            if depth == 0:
                break
        elif depth == 1:
            if spelled == "<":
                angles += 1
            elif spelled in (">", ">>", ">>>"):
                angles = max(0, angles - len(spelled))
            elif spelled == "," and angles == 0 and tokens[i + 1].text != ")":
                fields.append(i + 1)
    if index >= len(fields) or tokens[fields[index]].text == "pub":
        return text, 0
    start = tokens[fields[index]].start
    return text[:start] + f"{wider} " + text[start:], 1


def _ident_names(text: str) -> set[str]:
    return {tok.text for tok in lx.Source(text).tokens if tok.kind == "ident"}


# ---------------------------------------------------------------------------
# Cutting a file
# ---------------------------------------------------------------------------


def _trait_impl(header: str) -> bool:
    """Whether an ``impl`` header has a ``for`` outside its generic arguments."""
    depth = 0
    for tok in lx.Source(header).tokens:
        if tok.text == "<":
            depth += 1
        elif tok.text == ">":
            depth -= 1
        elif tok.text == ">>":
            depth -= 2
        elif tok.text == "for" and depth == 0:
            return True
    return False


def header_names(header: str) -> set[str]:
    """What an ``impl`` header refers to: the trait and the type, which follow
    ``impl`` and so are not a reference for ``reference_names``."""
    keyword = next((tok for tok in lx.Source(header).tokens if tok.text == "impl"), None)
    return set() if keyword is None else lx.reference_names(lx.Source(header[keyword.end :]))


def _literal_lines(src: lx.Source, lit: lx.StringLit) -> int:
    first = src.line_of(lit.body_start)
    return src.line_of(max(lit.body_end - 1, lit.body_start)) - first + 1


def externalize(
    text: str, kind: str, name: str, span: int, include_prefix: str, resources: str
) -> tuple[str, list[tuple[str, str]]]:
    """The giant raw literals of an item become ``include_str!`` of resource files.

    Only items longer than a piece are candidates, so a constant that fits is
    never touched. The bytes between the quotes become the file; nothing in
    them is interpreted.
    """
    if span <= PIECE:
        return text, []
    table: str | None
    if kind in ("const", "static"):
        if name not in CONSTANT_RESOURCES:
            raise spec.SplitError(f"`{name}` is {span} lines and CONSTANT_RESOURCES names no file for it")
        table = ""
    elif kind == "fn" and name in HEADER_TABLES:
        table = HEADER_TABLES[name]
    else:
        return text, []
    src = lx.Source(text)
    strings = src.strings
    edits: list[tuple[int, int, str]] = []
    written: list[tuple[str, str]] = []
    for index, lit in enumerate(strings):
        if not lit.raw or _literal_lines(src, lit) < 2:
            continue
        if not table:
            file = CONSTANT_RESOURCES[name]
        else:
            if index == 0:
                raise spec.SplitError(f"`{name}`: a header body does not follow its header name")
            header = src.text[strings[index - 1].body_start : strings[index - 1].body_end]
            if not (header.startswith("<") and header.endswith(">")):
                raise spec.SplitError(f"`{name}`: the literal before a header body is {header!r}, not a header name")
            bare = header[1:-1]
            file = f"{table}/{bare if bare.endswith('.h') else bare + '.h'}"
        target = f"{resources}{file}"
        if any(target == path for path, _ in written):
            raise spec.SplitError(f"`{name}`: two literals would become {target}")
        written.append((target, src.text[lit.body_start : lit.body_end]))
        edits.append((lit.start, lit.end, f'include_str!("{include_prefix}{file}")'))
    cut = _splice(text, edits)
    if written and kind in ("const", "static") and cut.count("\n") > PIECE:
        raise spec.SplitError(f"`{name}` is still over {PIECE} lines without its literals")
    return cut, written


def _piece_text(atoms: list[Atom], glob: bool) -> str:
    """The file of one piece: its atoms, a long ``impl`` closed where the piece ends."""
    units: list[str] = []
    chunk: list[str] | None = None
    block = -1
    for atom in atoms:
        lines = atom.text.rstrip("\n").split("\n")
        if chunk is not None and atom.block == block:
            chunk.extend(["", *lines])
            continue
        if chunk is not None:
            units.append("\n".join([*chunk, "}"]))
            chunk = None
        if atom.block >= 0:
            chunk = [*atom.header.rstrip("\n").split("\n"), *lines]
            block = atom.block
        else:
            units.append("\n".join(lines))
    if chunk is not None:
        units.append("\n".join([*chunk, "}"]))
    return ("use super::*;\n\n" if glob else "") + "\n\n".join(units) + "\n"


def cut_file(
    path: str,
    text: str,
    fix: Fix | None = None,
    idents: Mapping[str, set[str]] | None = None,
    notes: spec.Notes | None = None,
    *,
    keep: bool = False,
) -> Cut:
    """Cut the file ``path`` (``crates/<crate>/src/…``) into a module file and pieces.

    ``idents`` holds, per ``.rs`` file of the crate, the identifiers its code
    names; it decides which non-public items the parent still has to import.
    An inline module stays in the module file as it is, and so does the ``fn
    main`` of a binary crate root and an item the table names in ``stays``;
    what they name from a piece is imported for them. ``keep`` leaves the
    module file under the file's own name, the pieces beside it; without it a
    file that is not a crate root gives way to a ``mod.rs``.
    """
    fix = fix or Fix()
    notes = notes if notes is not None else spec.Notes()
    idents = dict(idents or {})
    widened: dict[str, list[str]] = {}  # wider visibility -> the items that got it
    compiler_driven: list[str] = []  # what `FIXES` asked for
    widened_pairs: set[tuple[str, str]] = set()  # (owner, member) the table named and this file holds
    src = lx.Source(text)
    odd = lx.anomalies(src)
    if odd:
        raise spec.SplitError(f"{path}: {odd[0]}")
    items = lx.top_level_items(src)
    head_items = [it for it in items if it.kind in ("use", "mod")]
    inline = [it for it in head_items if it.kind == "mod" and it.end_line != it.head_line]

    crate_src = f"{path.split('/src/', 1)[0]}/src/"
    rel = path[len(crate_src) :]
    root = rel in ("lib.rs", "main.rs")
    # What the table keeps in the module file: an item that would move, by name.
    # An `impl` is named after its type, so it does not count for that name.
    held_back = [it for it in items if it.kind not in ("use", "mod", "impl") and it.name in fix.stays]
    for name in sorted(fix.stays - {it.name for it in held_back}):
        raise spec.SplitError(f"{path}: the table names what this file does not hold: stays={name}")
    # What cannot leave the module file: an inline module, the entry point of a
    # binary crate, and what the table keeps here. All stay as they are, in
    # their order, after the declarations and the re-exports.
    kept = sorted(
        [
            *inline,
            *(it for it in items if rel == "main.rs" and it.kind == "fn" and it.name == "main"),
            *held_back,
        ],
        key=lambda it: it.start_line,
    )
    body = [it for it in items if it.kind not in ("use", "mod") and it not in kept]
    module_dir = rel[: -len("mod.rs")] if rel.endswith("/mod.rs") else "" if root else rel[: -len(".rs")] + "/"
    module_path = path if root or keep or rel.endswith("/mod.rs") else f"{crate_src}{module_dir}mod.rs"
    resources = f"{path.split('/src/', 1)[0]}/resources/"
    include_prefix = "../" * (len(PurePosixPath(module_dir).parts) + 1) + "resources/"
    # A private item keeps its reach: the whole crate from a crate root, the
    # parent module (which is where its users were) from anywhere else.
    wider = "pub(crate)" if root else "pub(super)"

    def moved(part: str, vis: str | None, head_line: int, start_line: int, label: str) -> str:
        """The text of one item as it has to read from one module deeper.

        The paths go first, so that the ``super`` a ``pub(super)`` is widened
        to is not widened again; the private item's new ``pub(super)`` is
        written last for the same reason.
        """
        if not root:
            part = shift_super(part)
            part = shift_pub_super(part)
        if vis == "private":
            part = lx.replace_visibility(part, head_line - start_line, wider)
            widened.setdefault(wider, []).append(label)
        return part

    def widen_method(part: str, owner: str, member: lx.Item, holder: lx.Item, label: str) -> str:
        """``holder`` is the item ``part`` is the text of: the ``impl``, or the
        member alone when a long ``impl`` is cut into members."""
        if member.vis != "private":
            raise spec.SplitError(f"{path}: `{label}` is {member.vis}, not private")
        compiler_driven.append(f"`{label}` private -> {wider} (private method)")
        widened_pairs.add((owner, member.name))
        return lx.replace_visibility(part, member.head_line - holder.start_line, wider)

    atoms: list[Atom] = []
    block_headers: dict[int, int] = {}
    files: list[tuple[str, str]] = []
    for it in body:
        if it.kind not in ITEM_KINDS or it.name is None:
            raise spec.SplitError(f"{path}:{it.head_line + 1}: cannot move a {it.kind} item")
        span = it.end_line - it.start_line + 1
        trait = False
        needs: frozenset[str] = frozenset()
        if it.kind == "impl":
            header, members, _ = lx.impl_parts(src, it)
            trait = _trait_impl(header)
            needs = frozenset(header_names(header))
            # A trait impl stays whole (E0119), so its members are never widened.
            wanted = set() if trait else {name for owner, name in fix.methods if owner == it.name}
        if it.kind == "impl" and span > PIECE and not trait:
            block = len(atoms)
            block_headers[block] = header.count("\n")
            head = shift_super(header) if not root else header
            for member in members:
                if member.name is None:
                    raise spec.SplitError(f"{path}:{member.head_line + 1}: an `impl` member without a name")
                part = moved(lx.item_text(src, member), None, member.head_line, member.start_line, member.name)
                if member.name in wanted:
                    part = widen_method(part, it.name, member, member, f"{it.name}::{member.name}")
                atoms.append(Atom(part, member.name, "member", len(atoms), (), head, block, needs))
            continue
        unit, written = externalize(lx.item_text(src, it), it.kind, it.name, span, include_prefix, resources)
        files.extend(written)
        unit = moved(unit, None if it.kind == "impl" else it.vis, it.head_line, it.start_line, it.name)
        if it.kind == "impl":
            for member in members:
                if member.name in wanted:
                    unit = widen_method(unit, it.name, member, it, f"{it.name}::{member.name}")
        if it.kind in ("struct", "union"):
            for owner, member in sorted(fix.fields):
                if owner == it.name:
                    # A number names the position of a field of a tuple struct.
                    if member.isdigit():
                        unit, count = widen_tuple_field(unit, int(member), wider)
                        missing = f"`{owner}` has {count} private tuple fields at position {member}"
                    else:
                        unit, count = widen_field(unit, member, wider)
                        missing = f"`{owner}` has {count} private fields called `{member}` at depth one"
                    if count != 1:
                        raise spec.SplitError(f"{path}: {missing}")
                    compiler_driven.append(f"`{owner}.{member}` private -> {wider} (private field)")
                    widened_pairs.add((owner, member))
        atoms.append(
            Atom(unit, it.name, it.kind, len(atoms), () if it.kind == "impl" else ((it.name, it.vis),), needs=needs)
        )
    for spelled, pairs in ((".", fix.fields), ("::", fix.methods)):
        for owner, member in pairs:
            if (owner, member) not in widened_pairs:
                raise spec.SplitError(f"{path}: the table names what this file does not hold: `{owner}{spelled}{member}`")

    # Pack greedily in source order. An item that cannot share a piece gets one
    # of its own; a long `impl` pays for its header again in every piece it reaches.
    def extra(atom: Atom) -> int:
        return 1 + block_headers[atom.block] if atom.block >= 0 else 0

    def size(group: list[Atom]) -> int:
        lines = GLOB_LINES + sum(atom.lines for atom in group) + len(group) - 1
        blocks = {atom.block for atom in group if atom.block >= 0}
        return lines + sum(1 + block_headers[block] for block in blocks)

    def cost(group: list[Atom], atom: Atom) -> int:
        return atom.lines + 1 + (extra(atom) if atom.block not in {other.block for other in group} else 0)

    groups: list[list[Atom]] = []
    current: list[Atom] = []
    for atom in atoms:
        if GLOB_LINES + atom.lines + extra(atom) > PIECE:
            groups.extend((current, [atom]) if current else ([atom],))
            current = []
        elif current and size(current) + cost(current, atom) > PIECE:
            groups.append(current)
            current = [atom]
        else:
            current.append(atom)
    if current:
        groups.append(current)

    # What a piece may reach through the parent: the header's imports and
    # modules, and every item that was defined in the file. A glob import of
    # the header contributes every identifier of the module it names, which is
    # more than that module holds; a glob of another crate contributes nothing
    # known, so then every piece gets the import and the compiler sorts out the
    # unused ones.
    here = list(PurePosixPath(module_dir).parts)

    def module_file(segments: Sequence[str]) -> str | None:
        base = crate_src + "/".join(segments)
        return next((found for found in (f"{base}.rs", f"{base}/mod.rs") if found in idents), None)

    def glob_names(use_path: str) -> set[str] | None:
        segments = use_path[:-2].split("::")
        if segments[0] == "crate":
            segments = segments[1:]
        elif segments[0] in ("super", "self"):
            depth = 0
            while segments[depth] == "super":
                depth += 1
            segments = here[: len(here) - depth] + segments[depth:]
        else:
            return None
        found = module_file(segments)
        return None if found is None else idents[found]

    provided = {it.name for it in head_items if it.kind == "mod" and it.name}
    # An item the table keeps is defined in the parent as before, so a piece
    # that names it needs the glob, as for any other name the parent binds.
    provided.update(it.name for it in held_back)
    unknown_glob = False
    for it in head_items:
        if it.kind != "use":
            continue
        first, last = src.line_starts[it.head_line], src.line_end(it.end_line)
        tree = lx.parse_use([tok.text for tok in src.tokens if first <= tok.start < last])
        if tree is None:
            continue
        for use_path, bound in lx.use_leaves(tree):
            if bound != "*":
                provided.add(bound)
                continue
            found = glob_names(use_path)
            if found is None:
                unknown_glob = True
            else:
                provided |= found
    provided.update(atom.name for atom in atoms if atom.exports)
    references = [lx.reference_names(lx.Source(atom.text)) for atom in atoms]
    names = [_ident_names(atom.text) for atom in atoms]
    # The identifiers a piece uses that it does not define itself (the `impl`
    # header's type included): those are what it may need the parent for.
    held = [
        set().union(*(names[atom.index] for atom in group), *(atom.needs for atom in group))
        - {atom.name for atom in group if atom.exports}
        for group in groups
    ]
    used = [
        set().union(*(references[atom.index] for atom in group), *(atom.needs for atom in group))
        for group in groups
    ]

    def module_scope(other: str) -> bool:
        """Whether a private item of this module was visible in ``other`` before the cut."""
        return root or other.startswith(crate_src + module_dir)

    kept_names = set().union(*(lx.reference_names(lx.Source(lx.item_text(src, it))) for it in kept), set())

    def named_outside(index: int, item: str, private: bool) -> bool:
        """Whether a piece other than ``groups[index]``, or the module file, names ``item``."""
        if item in kept_names or any(item in used[other] for other in range(len(groups)) if other != index):
            return True
        return any(
            item in seen
            for other, seen in idents.items()
            if other != path and (not private or module_scope(other))
        )

    exports: list[dict[str, set[str]]] = []
    for index, group in enumerate(groups):
        by_visibility: dict[str, set[str]] = {}
        for atom in group:
            for item, vis in atom.exports:
                if vis != "pub" and item not in fix.uses:
                    if item in fix.no_uses or not named_outside(index, item, vis == "private"):
                        continue
                by_visibility.setdefault(vis, set()).add(item)
        exports.append(by_visibility)
    # What the table gates on the tests: an item only the inline tests of the
    # module file name is imported for them alone, under `#[cfg(test)]`; in a
    # build without tests the compiler calls a plain import of it unused.
    for name in sorted(fix.test_uses - {atom.name for atom in atoms if atom.exports}):
        raise spec.SplitError(f"{path}: the table names what this file does not hold: test_uses={name}")
    gated = [{item for names in by_visibility.values() for item in names & fix.test_uses} for by_visibility in exports]
    ungated = fix.test_uses - set().union(*gated, set())
    if ungated:
        raise spec.SplitError(f"{path}: the table gates an import the cut does not make: test_uses={min(ungated)}")

    # A piece's name is a binding of the parent module, like the items it
    # re-exports and the names its header imports: none of them may collide.
    taken = set(RESERVED) | provided
    taken.update(item for by_visibility in exports for items in by_visibility.values() for item in items)
    # clippy::module_inception (a warning, so an error under -D warnings): a
    # piece does not take the name of the module it sits in, nor of the crate.
    taken.update(PurePosixPath(module_dir).parts[-1:])
    taken.add(crate_src.split("/")[1].replace("-", "_"))
    for other in idents:
        if other.startswith(crate_src + module_dir):
            first = other[len(crate_src + module_dir) :].split("/", 1)[0]
            taken.add(first[:-3] if first.endswith(".rs") else first)

    # `mod x;` and `use x::x;` cannot share a name, and a piece does not take
    # the name of its module. A piece named after an item the parent binds says
    # what it holds instead of getting a number; anything else that is taken
    # gets one.
    def default_name(group: list[Atom]) -> str:
        base = snake(group[0].name)
        if group[0].kind in ("const", "static") and (fix is None or base not in fix.names):
            raise spec.SplitError(
                f"`{group[0].name}` is a {group[0].kind}; a piece is not named after a constant: name the piece in `names`"
            )
        name = base
        if name in taken and group[0].kind in KIND_SUFFIX:
            spelled = f"{base}_{KIND_SUFFIX[group[0].kind]}"
            if spelled not in taken:
                name = spelled
        serial = 1
        while name in taken:
            serial += 1
            name = f"{base}_{serial}"
        taken.add(name)
        return name

    called = [default_name(group) for group in groups]
    # The table may call a piece after what it holds, by the name the cut gave
    # it (the plan shows those). The new name binds the piece in the parent
    # module as the old one did, so it has to be a module name and free there;
    # a name a piece gives up is not handed on to another piece of the cut.
    for default, name in sorted(fix.names.items()):
        if default not in called:
            raise spec.SplitError(f"{path}: the table would rename a piece this cut does not make: names={default}")
        if name == default:
            continue
        if not MODULE_NAME.fullmatch(name):
            raise spec.SplitError(f"{path}: the table would call piece `{default}` `{name}`, which is not a module name")
        if name in taken:
            raise spec.SplitError(f"{path}: the table would call piece `{default}` `{name}`, which is taken")
        taken.add(name)

    pieces: list[Piece] = []
    reexports: list[str] = []
    for index, (group, by_visibility, names_here) in enumerate(zip(groups, exports, held)):
        name = fix.names.get(called[index], called[index])
        if name in fix.globs:
            glob = True
        elif name in fix.no_globs:
            glob = False
        else:
            glob = unknown_glob or bool(names_here & provided)
        lines = size(group) - (0 if glob else GLOB_LINES)
        exempt = ""
        if lines > LIMIT:
            only = group[0]
            if only.kind not in ("fn", "impl", "member"):
                raise spec.SplitError(
                    f"{path}: `{only.name}` is a {only.kind} of {lines} lines; only a function or an impl may sit alone over the limit"
                )
            reason = (
                "a trait impl, which rustc does not let continue in a second block (E0119)"
                if only.kind == "impl"
                else "its function body"
            )
            exempt = f"{lines} lines, all {reason}"
        pieces.append(Piece(name, group, _piece_text(group, glob), exempt))

        # `pub(in …)` sorts after the three spellings rustfmt knows and before
        # the plain `use` of a private item.
        rank = {"pub": 0, "pub(crate)": 1, "pub(super)": 2, "private": 4}
        for vis in sorted(by_visibility, key=lambda spelled: (rank.get(spelled, 3), spelled)):
            exported = sorted(by_visibility[vis] - gated[index])
            if not exported:
                continue
            keyword = "use" if vis == "private" else f"{vis} use"
            listing = exported[0] if len(exported) == 1 else "{" + ", ".join(exported) + "}"
            reexports.append(f"{keyword} {name}::{listing};")
        if gated[index]:
            for item in sorted(gated[index]):
                compiler_driven.append(f"`{item}` imported under `#[cfg(test)]` (unused import)")
            exported = sorted(gated[index])
            listing = exported[0] if len(exported) == 1 else "{" + ", ".join(exported) + "}"
            reexports.append(f"#[cfg(test)]\nuse {name}::{listing};")

    # The table says what the compiler asked of this file and of no other:
    # a name the file does not hold is a stale entry, refused here.
    defined = {atom.name for atom in atoms if atom.exports}
    for kind, asked in (("uses", fix.uses), ("no_uses", fix.no_uses)):
        for name in sorted(asked):
            if name not in defined:
                raise spec.SplitError(f"{path}: the table names what this file does not hold: {kind}={name}")
    for kind, asked in (("globs", fix.globs), ("no_globs", fix.no_globs)):
        for name in sorted(asked):
            if name not in {piece.name for piece in pieces}:
                raise spec.SplitError(f"{path}: the table names what this file does not hold: {kind}={name}")

    mods = "".join(lx.item_text(src, it) for it in head_items if it.kind == "mod" and it not in inline)
    uses = "".join(lx.item_text(src, it) for it in head_items if it.kind == "use")
    declares = "".join(f"mod {piece.name};\n" for piece in pieces)
    exports = "".join(f"{line}\n" for line in reexports)
    staying = "".join(lx.item_text(src, it) for it in kept)
    sections = (
        src.lines(0, src.preamble_end() - 1) if src.preamble_end() else "",
        mods,
        uses,
        declares,
        exports,
        staying,
    )
    module = "\n\n".join(part.rstrip("\n") for part in sections if part) + "\n"
    for visibility, labels in widened.items():
        listing = ", ".join(f"`{label}`" for label in labels)
        notes.visibility.append(f"{path}: {len(labels)} private items -> {visibility}: {listing}")
    notes.visibility.extend(f"{path}: {edit}" for edit in dict.fromkeys(compiler_driven))
    return Cut(
        path,
        module_path,
        module,
        pieces,
        files,
        list(dict.fromkeys(compiler_driven)),
        [(it.name, it.end_line - it.start_line + 1) for it in held_back],
    )


def piece_dir(path: str) -> str:
    """The directory the pieces of the file ``path`` live in."""
    crate_src = f"{path.split('/src/', 1)[0]}/src/"
    rel = path[len(crate_src) :]
    if rel.endswith("/mod.rs"):
        return f"{crate_src}{rel[: -len('mod.rs')]}"
    return crate_src if rel in ("lib.rs", "main.rs") else f"{crate_src}{rel[: -len('.rs')]}/"


def split_file(
    path: str,
    text: str,
    fix: Fix | None = None,
    idents: Mapping[str, set[str]] | None = None,
    notes: spec.Notes | None = None,
    *,
    keep: bool = False,
) -> dict[str, str | None]:
    """The operations that cut ``path``: what it becomes, and what it no longer is."""
    notes = notes if notes is not None else spec.Notes()
    cut = cut_file(path, text, fix, idents, notes, keep=keep)
    notes.cuts[path] = cut.module_path
    # A module file the table keeps an item in may be over the limit: the plan
    # says why, as for a piece that sits alone over the limit. How long the
    # file ends up is not known before rustfmt; the plan says that separately.
    if cut.stays and cut.module.count("\n") > LIMIT:
        holds = ", ".join(f"`{name}` ({lines} lines)" for name, lines in cut.stays)
        notes.exempt.append(f"{cut.module_path}: over the limit; it keeps {holds}")
    ops: dict[str, str | None] = {}
    if cut.module_path != path:
        ops[path] = None
    ops[cut.module_path] = cut.module
    for piece in cut.pieces:
        target = f"{piece_dir(path)}{piece.name}.rs"
        ops[target] = piece.text
        notes.pieces[target] = path
        if piece.exempt:
            notes.exempt.append(f"{target}: {piece.exempt}")
    ops.update(cut.resources)
    notes.resources.extend(target for target, _ in cut.resources)
    return ops


def oversize_files(tree: Mapping[str, str]) -> list[tuple[str, int]]:
    """(path, lines) of every ``.rs`` file of the frontend crates over the limit."""
    roots = tuple(f"{crate}/src/" for crate in (*spec.NEW_CRATES, spec.FRONTENDS))
    return [
        (path, text.count("\n"))
        for path, text in sorted(tree.items())
        if path.endswith(".rs") and path.startswith(roots) and text.count("\n") > LIMIT
    ]


def _render(crate: str) -> Callable[[dict[str, str], spec.Notes], dict[str, str | None]]:
    def render(tree: dict[str, str], notes: spec.Notes) -> dict[str, str | None]:
        prefix = f"{crate}/src/"
        files = {path: text for path, text in tree.items() if path.startswith(prefix) and path.endswith(".rs")}
        idents = {path: _ident_names(text) for path, text in files.items()}
        ops: dict[str, str | None] = {}
        for path, text in sorted(files.items()):
            if text.count("\n") > LIMIT:
                ops.update(split_file(path, text, FIXES.get(path), idents, notes))
        return ops

    return render


STEPS = tuple(
    spec.Step(
        f"B{number}",
        TITLES[crate],
        f"refactor(frontends): modularize {spec.package_name(crate)} into ≤300-line modules",
        (crate,),
        _render(crate),
    )
    for number, crate in enumerate(CRATES, start=1)
)
