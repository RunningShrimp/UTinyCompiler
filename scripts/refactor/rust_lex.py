"""Lexical analysis for rustfmt-formatted Rust source.

The splitter never builds a syntax tree. It needs three things and gets them
lexically:

* a code mask saying which characters are code (not a string, a char literal
  or a comment), so that rewrites never touch literal or comment text;
* a flat token list with offsets, so that paths such as ``crate::facts::X``
  can be rewritten token by token;
* item boundaries, derived from the rustfmt layout: every top-level item
  starts in column 0 at brace depth 0 and every member of an ``impl`` block
  starts in column 4 at depth 1.

``python3 rust_lex.py sweep <directory>…`` reports every file this layout
assumption does not describe completely.
"""

from __future__ import annotations

import bisect
import re
import sys
from dataclasses import dataclass
from pathlib import Path

# Keywords that declare a name right after them.
ITEM_KEYWORDS = (
    "fn",
    "struct",
    "enum",
    "union",
    "trait",
    "const",
    "static",
    "type",
    "mod",
    "use",
    "macro_rules",
)
# The same, minus `use`: what follows one of these is never a path.
_BINDING_KEYWORDS = frozenset(k for k in ITEM_KEYWORDS if k != "use")

_IDENT_RE = re.compile(r"[^\W\d]\w*")
_TOKEN_RE = re.compile(
    r"""(?P<lifetime>'[A-Za-z_]\w*|'_)
      |(?P<ident>[^\W\d]\w*)
      |(?P<num>\d\w*)
      |(?P<punct>::|->|=>|&&|\|\||<<|>>|==|!=|<=|>=|\.\.=|\.\.|[^\s])
    """,
    re.VERBOSE,
)
# Characters that can open a comment or a literal.
_INTERESTING_RE = re.compile(r"""["'/rb]""")
# First token of a line that starts a top-level item, and of one that starts a
# member of an `impl` block. rustfmt puts the `) -> Ret {` of a wrapped
# signature back in column 0 and a `where` clause in column 4, so column and
# depth alone do not decide.
HEAD_STARTS = frozenset(
    ("pub", "fn", "struct", "enum", "union", "trait", "impl", "const", "static", "type", "mod", "use",
     "macro_rules", "extern", "unsafe", "async", "default")
)
MEMBER_STARTS = frozenset(("pub", "fn", "const", "type", "unsafe", "extern", "macro_rules"))
# First token of a line that merely continues the previous item's signature
# or its wrapped array literal. A generic argument list rustfmt broke over
# several lines closes with a `>` of its own, right before the body's `{`.
CONTINUATION_STARTS = frozenset((")", "]", "where", ">"))


@dataclass
class StringLit:
    """A string literal (plain, byte or raw); the body excludes the quotes."""

    start: int
    end: int
    body_start: int
    body_end: int
    raw: bool
    hashes: int


@dataclass
class Token:
    kind: str  # ident | num | lifetime | str | punct
    text: str
    start: int
    end: int


@dataclass
class Item:
    kind: str  # use | mod | fn | struct | enum | union | trait | impl | const | static | type | macro | extern | other
    name: str | None  # for an impl: the self type's name
    vis: str  # pub | pub(crate) | pub(super) | pub(in …) | private
    start_line: int  # first line, including attached doc comments and attributes
    head_line: int  # first line of the item's own code
    end_line: int  # last line, without trailing blank lines
    prefix: str = ""  # modifiers before the keyword, e.g. "const unsafe"


# ---------------------------------------------------------------------------
# Lexing
# ---------------------------------------------------------------------------


def _is_ident_char_at(text: str, i: int) -> bool:
    return i < len(text) and (text[i] == "_" or text[i].isalnum())


def _scan_comment(text: str, start: int) -> int | None:
    """End offset of the comment at ``start`` (nested block comments count)."""
    n = len(text)
    if text.startswith("//", start):
        end = text.find("\n", start)
        return n if end < 0 else end
    if not text.startswith("/*", start):
        return None
    depth = 1
    j = start + 2
    while j < n and depth:
        if text.startswith("/*", j):
            depth += 1
            j += 2
        elif text.startswith("*/", j):
            depth -= 1
            j += 2
        else:
            j += 1
    return j


def _scan_quoted(text: str, quote: int) -> int:
    """Index just past the closing quote of the ``"…"`` opening at ``quote``."""
    n = len(text)
    j = quote + 1
    while j < n:
        ch = text[j]
        if ch == "\\":
            j += 2
            continue
        if ch == '"':
            return j + 1
        j += 1
    return n


def _scan_char(text: str, quote: int) -> int | None:
    """Index just past a char literal opening at ``quote``; None for a lifetime."""
    n = len(text)
    j = quote + 1
    if j < n and text[j] == "\\":
        j += 2
        if text[j - 1] == "u" and j < n and text[j] == "{":
            close = text.find("}", j)
            j = close + 1 if close >= 0 else n
    else:
        j += 1
    if j < n and text[j] == "'":
        return j + 1
    return None


def _scan_literal(text: str, i: int) -> tuple[int, StringLit | None] | None:
    """(end, literal) for the string or char literal opening at ``i``, else None.

    ``i`` is one of ``"`` ``'`` ``r`` ``b``. A prefix letter that belongs to a
    longer identifier, and the ``r#`` of a raw identifier, are not literals.
    """
    n = len(text)
    ch = text[i]
    if ch == '"':
        end = _scan_quoted(text, i)
        return end, StringLit(i, end, i + 1, end - 1, False, 0)
    if ch == "'":
        end = _scan_char(text, i)
        return None if end is None else (end, None)
    if i > 0 and _is_ident_char_at(text, i - 1):
        return None
    j = i + (1 if ch == "b" else 0)
    if j < n and text[j] == "r":
        k = j + 1
        hashes = 0
        while k < n and text[k] == "#":
            hashes += 1
            k += 1
        if k < n and text[k] == '"':
            terminator = '"' + "#" * hashes
            close = text.find(terminator, k + 1)
            end = close + len(terminator) if close >= 0 else n
            body_end = close if close >= 0 else n
            return end, StringLit(i, end, k + 1, body_end, True, hashes)
        return None
    if j < n and text[j] == '"':
        end = _scan_quoted(text, j)
        return end, StringLit(i, end, j + 1, end - 1, False, 0)
    if j < n and text[j] == "'":
        end = _scan_char(text, j)
        return None if end is None else (end, None)
    return None


def _tokenize(text: str, code: list[bool], strings: list[StringLit]) -> list[Token]:
    tokens: list[Token] = []
    skip_until = 0
    for m in _TOKEN_RE.finditer(text):
        start = m.start()
        if start < skip_until or not code[start]:
            continue
        group = m.group()
        if m.lastgroup == "ident" and group == "r" and text.startswith("r#", start) and _is_ident_char_at(text, start + 2):
            end = start + 2
            while _is_ident_char_at(text, end):
                end += 1
            tokens.append(Token("ident", text[start:end], start, end))
            skip_until = end
            continue
        tokens.append(Token(m.lastgroup, group, start, m.end()))
    for lit in strings:
        tokens.append(Token("str", text[lit.start : lit.end], lit.start, lit.end))
    tokens.sort(key=lambda t: t.start)
    return tokens


class Source:
    """A Rust file with its code mask, tokens and line table."""

    def __init__(self, text: str) -> None:
        self.text = text
        starts = [0] + [m.end() for m in re.finditer(r"\n", text)]
        if starts[-1] == len(text):
            starts.pop()
        self.line_starts = starts
        self.code = [True] * len(text)
        self.comments: list[tuple[int, int]] = []
        self.strings: list[StringLit] = []
        i = 0
        while True:
            m = _INTERESTING_RE.search(text, i)
            if m is None:
                break
            i = m.start()
            if text[i] == "/":
                end = _scan_comment(text, i)
                if end is None:
                    i += 1
                    continue
                self.comments.append((i, end))
            else:
                scanned = _scan_literal(text, i)
                if scanned is None:
                    i += 1
                    continue
                end, lit = scanned
                if lit is not None:
                    self.strings.append(lit)
            self.code[i:end] = [False] * (end - i)
            i = end
        self.tokens = _tokenize(text, self.code, self.strings)
        self._token_lines = [self.line_of(t.start) for t in self.tokens]
        self._layout: Layout | None = None
        self._preamble: int | None = None
        # Column-0 lines at depth 0, and column-4 lines inside an `impl`, whose
        # first token starts no item (filled by `top_level_items`/`impl_parts`).
        self.odd_lines: list[int] = []
        self.odd_member_lines: list[int] = []

    @property
    def line_count(self) -> int:
        return len(self.line_starts)

    def line_of(self, offset: int) -> int:
        return bisect.bisect_right(self.line_starts, offset) - 1

    def line(self, index: int) -> str:
        return self.lines(index, index)

    def lines(self, first: int, last: int) -> str:
        """Text of the lines ``first..=last`` (0-based, inclusive, with newlines)."""
        return self.text[self.line_starts[first] : self.line_end(last)]

    def line_end(self, index: int) -> int:
        return self.line_starts[index + 1] if index + 1 < len(self.line_starts) else len(self.text)

    def first_token_on(self, line: int) -> Token | None:
        """The first token starting on ``line`` (a string literal counts once)."""
        i = bisect.bisect_left(self._token_lines, line)
        if i < len(self.tokens) and self._token_lines[i] == line:
            return self.tokens[i]
        return None

    def preamble_end(self) -> int:
        """Line index just past the ``//!`` docs and ``#![…]`` at the top."""
        if self._preamble is None:
            line = 0
            end = 0
            while line < self.line_count:
                stripped = self.line(line).strip()
                if stripped == "":
                    line += 1
                elif stripped.startswith("//!"):
                    end = line + 1
                    line += 1
                elif stripped.startswith("#!["):
                    depth = 0
                    while line < self.line_count:
                        depth += self.line(line).count("[") - self.line(line).count("]")
                        end = line + 1
                        line += 1
                        if depth <= 0:
                            break
                else:
                    break
            self._preamble = end
        return self._preamble

    def layout(self) -> Layout:
        if self._layout is None:
            self._layout = _layout(self)
        return self._layout


# ---------------------------------------------------------------------------
# Layout: per-line depth and first non-blank column
# ---------------------------------------------------------------------------


@dataclass
class LineStart:
    col: int
    kind: str  # code | comment | string


@dataclass
class Layout:
    depth_before: list[int]
    first: list[LineStart | None]


def _layout(src: Source) -> Layout:
    depth = 0
    depth_before = [0] * src.line_count
    first: list[LineStart | None] = [None] * src.line_count
    last_line = 0
    for tok in src.tokens:
        line = src.line_of(tok.start)
        while last_line < line:
            last_line += 1
            depth_before[last_line] = depth
        if first[line] is None:
            kind = "string" if tok.kind == "str" else "code"
            first[line] = LineStart(tok.start - src.line_starts[line], kind)
        if tok.kind == "punct":
            if tok.text == "{":
                depth += 1
            elif tok.text == "}":
                depth -= 1
    for start, _ in src.comments:
        line = src.line_of(start)
        if src.text[src.line_starts[line] : start].strip():
            continue  # trailing comment
        info = first[line]
        col = start - src.line_starts[line]
        if info is None or col < info.col:
            first[line] = LineStart(col, "comment")
    return Layout(depth_before, first)


# ---------------------------------------------------------------------------
# Items
# ---------------------------------------------------------------------------


def _is_ident(text: str) -> bool:
    return _IDENT_RE.fullmatch(text) is not None


def _skip_fn_modifiers(tokens: list[str], i: int, prefix: list[str]) -> int:
    """Skip ``const``, ``unsafe``, ``async``, ``default`` and ``extern "…"`` before ``fn``."""
    while i < len(tokens):
        tok = tokens[i]
        if tok == "const":
            if i + 1 < len(tokens) and tokens[i + 1] in ("fn", "unsafe", "async", "extern"):
                prefix.append(tok)
                i += 1
            else:
                break
        elif tok in ("unsafe", "async", "default"):
            prefix.append(tok)
            i += 1
        elif tok == "extern":
            j = i + 1
            if j < len(tokens) and tokens[j].startswith('"'):
                j += 1
            if j < len(tokens) and tokens[j] in ("fn", "unsafe", "async", "const"):
                prefix.extend(tokens[i:j])
                i = j
            else:
                break
        else:
            break
    return i


def _impl_self_name(tokens: list[str]) -> str | None:
    """Name of the self type in ``impl<T> Trait for Type<T>`` tokens."""
    depth = 0
    flat: list[str] = []
    for tok in tokens:
        if tok in ("<", "("):
            depth += 1
        elif tok in (">", ")"):
            depth -= 1
        elif depth == 0:
            flat.append(tok)
    if "for" in flat:
        flat = flat[flat.index("for") + 1 :]
    skip = False
    for tok in flat:
        if skip:
            skip = False
        elif tok == "::":
            skip = True
        elif tok != "dyn" and _is_ident(tok):
            return tok
    return None


def _classify(tokens: list[str]) -> tuple[str, str | None, str, str]:
    """(kind, name, modifiers, visibility) from the first tokens of an item."""
    vis = "private"
    i = 0
    if tokens and tokens[0] == "pub":
        if len(tokens) > 1 and tokens[1] == "(":
            parts = []
            i = 2
            while i < len(tokens) and tokens[i] != ")":
                parts.append(tokens[i])
                i += 1
            vis = "pub(in " + "".join(parts[1:]) + ")" if parts[:1] == ["in"] else "pub(" + "".join(parts) + ")"
            i += 1
        else:
            vis = "pub"
            i = 1
    prefix: list[str] = []
    i = _skip_fn_modifiers(tokens, i, prefix)
    modifiers = " ".join(prefix)
    if i >= len(tokens):
        return "other", None, modifiers, vis
    keyword = tokens[i]
    if keyword == "macro_rules":
        name = tokens[i + 2] if tokens[i + 1 : i + 2] == ["!"] and i + 2 < len(tokens) else None
        return "macro", name, modifiers, vis
    if keyword == "impl":
        return "impl", _impl_self_name(tokens[i + 1 :]), modifiers, vis
    if keyword == "extern":
        return "extern", None, modifiers, vis
    if keyword == "static" and tokens[i + 1 : i + 2] == ["mut"]:
        return "static", tokens[i + 2] if i + 2 < len(tokens) else None, modifiers, vis
    if keyword in ITEM_KEYWORDS:
        name = tokens[i + 1] if i + 1 < len(tokens) and keyword != "use" else None
        return keyword, name, modifiers, vis
    return "other", None, modifiers, vis


def _head_tokens(src: Source, line: int, limit: int = 60) -> list[str]:
    """Token texts from the start of ``line`` up to the item's body."""
    out: list[str] = []
    angles = 0
    for tok in src.tokens[bisect.bisect_left(src._token_lines, line) :]:
        if src.line_of(tok.start) > line + 3 or len(out) >= limit:
            break
        out.append(tok.text)
        if tok.kind != "punct":
            continue
        if tok.text in ("{", ";"):
            break
        if tok.text == "<":
            angles += 1
        elif tok.text in (">", ">>"):
            angles -= 1 if tok.text == ">" else 2
        elif tok.text == "(" and angles == 0 and (len(out) < 2 or out[-2] != "pub"):
            break
    return out


def _make_item(src: Source, pending: list[int], line: int, pre: int) -> Item:
    kind, name, prefix, vis = _classify(_head_tokens(src, line))
    start = pending[0] if pending else line
    if start < pre:
        start = pre
    while start < line and src.line(start).strip() == "":
        start += 1
    return Item(kind, name, vis, start, line, line, prefix)


def _settle_ends(src: Source, items: list[Item], stop: int) -> None:
    for k, item in enumerate(items):
        nxt = items[k + 1].start_line if k + 1 < len(items) else stop
        end = nxt - 1
        while end > item.head_line and src.line(end).strip() == "":
            end -= 1
        item.end_line = end


def top_level_items(src: Source) -> list[Item]:
    """Top-level items of a file, in order, including its ``use`` lines.

    Doc comments, plain comments and attributes in column 0 attach to the item
    that follows them; the ``//!`` preamble does not.
    """
    lay = src.layout()
    pre = src.preamble_end()
    items: list[Item] = []
    pending: list[int] = []
    for line in range(pre, src.line_count):
        if lay.depth_before[line] != 0:
            continue
        info = lay.first[line]
        if info is None or info.col != 0:
            continue
        tok = src.first_token_on(line)
        if info.kind == "comment" or (tok is not None and tok.text == "#"):
            pending.append(line)
            continue
        if tok is None or tok.text not in HEAD_STARTS:
            if tok is None or tok.text not in CONTINUATION_STARTS:
                src.odd_lines.append(line)
            continue
        items.append(_make_item(src, pending, line, pre))
        pending = []
    _settle_ends(src, items, src.line_count)
    return items


def item_text(src: Source, item: Item) -> str:
    return src.lines(item.start_line, item.end_line)


def impl_parts(src: Source, item: Item) -> tuple[str, list[Item], int]:
    """The ``impl … {`` header of an ``impl`` item, its direct members and the
    header's last line (0-based)."""
    open_line = None
    for tok in src.tokens[bisect.bisect_left(src._token_lines, item.head_line) :]:
        if src.line_of(tok.start) > item.end_line:
            break
        if tok.kind == "punct" and tok.text == "{":
            open_line = src.line_of(tok.start)
            break
    if open_line is None:
        return item_text(src, item), [], item.head_line
    lay = src.layout()
    inner = lay.depth_before[open_line] + 1
    members: list[Item] = []
    pending: list[int] = []
    for line in range(open_line + 1, item.end_line):
        if lay.depth_before[line] != inner:
            continue
        info = lay.first[line]
        if info is None or info.col != 4:
            continue
        tok = src.first_token_on(line)
        if info.kind == "comment" or (tok is not None and tok.text == "#"):
            pending.append(line)
            continue
        if tok is None or tok.text not in MEMBER_STARTS:
            if tok is None or tok.text not in CONTINUATION_STARTS:
                src.odd_member_lines.append(line)
            continue
        members.append(_make_item(src, pending, line, 0))
        pending = []
    _settle_ends(src, members, item.end_line)
    return src.lines(item.start_line, open_line), members, open_line


def body_open_line(src: Source, item: Item) -> int | None:
    """Line holding the ``{`` that opens the body of a ``fn`` item."""
    depth = 0
    for tok in src.tokens[bisect.bisect_left(src._token_lines, item.head_line) :]:
        if src.line_of(tok.start) > item.end_line:
            return None
        if tok.kind == "punct" and tok.text == "{":
            if depth == 0:
                return src.line_of(tok.start)
            depth += 1
        elif tok.kind == "punct" and tok.text == "}":
            depth -= 1
    return None


def replace_visibility(text: str, line: int, new_vis: str) -> str:
    """Set the visibility of the item whose own code starts on ``line``.

    ``line`` is relative to ``text`` and must start with ``pub`` or with the
    item's keyword or modifiers.
    """
    src = Source(text)
    tok = src.first_token_on(line)
    if tok is None:
        raise ValueError(f"no token on line {line}")
    start = tok.start
    end = start
    if tok.text == "pub":
        idx = src.tokens.index(tok)
        end = tok.end
        if src.tokens[idx + 1].text == "(":
            depth = 0
            for cand in src.tokens[idx + 1 :]:
                if cand.text == "(":
                    depth += 1
                elif cand.text == ")":
                    depth -= 1
                    if depth == 0:
                        end = cand.end
                        break
    current = src.text[start:end]
    if current == new_vis:
        return text
    if new_vis == "private":
        end += 1 if src.text[end : end + 1] == " " else 0
        return src.text[:start] + src.text[end:]
    return src.text[:start] + (new_vis if current else new_vis + " ") + src.text[end:]


# ---------------------------------------------------------------------------
# use declarations
# ---------------------------------------------------------------------------


@dataclass
class UseNode:
    """A node of a ``use`` tree: a name (with optional alias) or a group."""

    name: str
    alias: str | None = None
    children: list["UseNode"] | None = None


def _parse_use_tree(tokens: list[str], pos: int) -> tuple[UseNode | None, int]:
    if pos >= len(tokens):
        return None, pos
    tok = tokens[pos]
    if tok == "{":
        pos += 1
        children: list[UseNode] = []
        while pos < len(tokens) and tokens[pos] != "}":
            child, pos = _parse_use_tree(tokens, pos)
            if child is not None:
                children.append(child)
            if pos < len(tokens) and tokens[pos] == ",":
                pos += 1
        return UseNode("{", children=children), min(pos + 1, len(tokens))
    node = UseNode(tok)
    pos += 1
    if pos + 1 < len(tokens) and tokens[pos] == "as":
        node.alias = tokens[pos + 1]
        pos += 2
    if pos + 1 < len(tokens) and tokens[pos] == "::":
        child, pos = _parse_use_tree(tokens, pos + 1)
        if child is not None:
            node.children = [child]
    return node, pos


def parse_use(tokens: list[str]) -> UseNode | None:
    """Parse the token texts of ``use …;`` into a tree."""
    toks = [t for t in tokens if t != ";"]
    if not toks or toks[0] != "use":
        return None
    tree, _ = _parse_use_tree(toks, 1)
    return tree


def use_leaves(tree: UseNode) -> list[tuple[str, str]]:
    """(path, bound name) for every leaf of a ``use`` tree."""
    out: list[tuple[str, str]] = []

    def walk(node: UseNode, prefix: str) -> None:
        if node.name == "{":
            for child in node.children or []:
                walk(child, prefix)
            return
        path = f"{prefix}::{node.name}" if prefix else node.name
        if node.children:
            for child in node.children:
                walk(child, path)
            return
        if node.name == "self" and prefix:
            out.append((path, prefix.rsplit("::", 1)[-1]))
        else:
            out.append((path, node.alias or node.name))

    walk(tree, "")
    return out


def render_use(tree: UseNode) -> str:
    def ser(node: UseNode) -> str:
        if node.name == "{":
            return "{" + ", ".join(ser(c) for c in node.children or []) + "}"
        text = node.name
        if node.alias:
            text += f" as {node.alias}"
        if node.children:
            text += "::" + ser(node.children[0])
        return text

    return "use " + ser(tree) + ";"


def filter_use(tree: UseNode, keep: set[str], parent: str | None = None) -> UseNode | None:
    """Copy of ``tree`` keeping only the leaves whose bound name is in ``keep``.

    ``a::b::{self}`` collapses to ``a::b`` and a group with one member left
    collapses to that member.
    """
    if not tree.children:
        if tree.name == "*":
            return UseNode(tree.name, tree.alias)
        bound = parent if tree.name == "self" else (tree.alias or tree.name)
        return UseNode(tree.name, tree.alias) if bound in keep else None
    owner = tree.name if tree.name != "{" else parent
    kept = [c for c in (filter_use(child, keep, owner) for child in tree.children) if c is not None]
    if not kept:
        return None
    only_self = len(kept) == 1 and kept[0].name == "self" and kept[0].children is None
    if tree.name == "{":
        return UseNode("self") if only_self else kept[0] if len(kept) == 1 else UseNode("{", children=kept)
    if only_self:
        return UseNode(tree.name, tree.alias)
    return UseNode(tree.name, tree.alias, kept)


def _in_ranges(offset: int, bounds: list[int]) -> bool:
    """Whether ``offset`` lies in one of the half-open ranges ``[a0, b0), [a1, b1), …``
    given as a sorted flat list."""
    i = bisect.bisect_right(bounds, offset) - 1
    return i >= 0 and i % 2 == 0


def reference_names(src: Source, exclude: list[tuple[int, int]] = ()) -> set[str]:
    """Identifiers that a reference position in ``src`` may name.

    Not counted: path continuations after ``::``, field and method names after
    ``.``, field names (an identifier glued to ``:``), the name declared after
    an item keyword, and ranges given in ``exclude`` (e.g. ``use`` items).
    """
    names: set[str] = set()
    tokens = src.tokens
    bounds = sorted(v for pair in exclude for v in pair)
    for i, tok in enumerate(tokens):
        if tok.kind != "ident" or _in_ranges(tok.start, bounds):
            continue
        prev = tokens[i - 1] if i else None
        if prev is not None and prev.kind == "punct" and prev.text in (".", "::"):
            continue
        if prev is not None and prev.text in ITEM_KEYWORDS:
            continue
        nxt = tokens[i + 1] if i + 1 < len(tokens) else None
        if nxt is not None and nxt.kind == "punct" and nxt.text == ":" and not src.text[tok.end : nxt.start].strip():
            continue
        names.add(tok.text)
    return names


# ---------------------------------------------------------------------------
# Path rewriting
# ---------------------------------------------------------------------------

Rule = tuple[tuple[str, ...], tuple[str, ...]]


def apply_rules(segs: tuple[str, ...], rules: list[Rule]) -> tuple[str, ...] | None:
    """Rewrite a path by its longest matching prefix rule."""
    best: Rule | None = None
    for rule in rules:
        prefix = rule[0]
        if len(prefix) <= len(segs) and segs[: len(prefix)] == prefix:
            if best is None or len(prefix) > len(best[0]):
                best = rule
    return None if best is None else best[1] + segs[len(best[0]) :]


def _matching_brace(tokens: list[Token], j: int) -> int:
    depth = 0
    for k in range(j, len(tokens)):
        if tokens[k].text == "{":
            depth += 1
        elif tokens[k].text == "}":
            depth -= 1
            if depth == 0:
                return k
    return len(tokens) - 1


def _path_segments(tokens: list[Token], j: int) -> tuple[list[str], int]:
    """Identifier segments of a path starting at token ``j`` and the index after it."""
    segs: list[str] = []
    while j < len(tokens) and tokens[j].kind == "ident":
        segs.append(tokens[j].text)
        if j + 2 < len(tokens) and tokens[j + 1].text == "::" and tokens[j + 2].kind == "ident":
            j += 2
        else:
            j += 1
            break
    return segs, j


def _common_prefix(paths: list[tuple[str, ...]]) -> list[str]:
    prefix = list(paths[0])
    for path in paths[1:]:
        while prefix and path[: len(prefix)] != tuple(prefix):
            prefix.pop()
    return prefix


def _parse_group(braces: str) -> list[tuple[list[str], str | None]] | None:
    """Leaves of ``{a::b, c as d}``: segment lists with their alias."""
    leaves: list[tuple[list[str], str | None]] = []
    segs: list[str] = []
    alias: str | None = None
    for tok in Source(braces).tokens[1:-1]:
        if tok.text == ",":
            if segs:
                leaves.append((segs, alias))
            segs, alias = [], None
        elif tok.text == "::":
            continue
        elif tok.text == "as":
            alias = ""
        elif alias == "":
            alias = tok.text
        elif tok.kind == "ident":
            segs.append(tok.text)
        else:
            return None
    if segs:
        leaves.append((segs, alias))
    return leaves or None


def _rewrite_group(base: tuple[str, ...], braces: str, rules: list[Rule]) -> str | None:
    """Rewrite the brace group ``braces`` that follows the path ``base``.

    The common prefix of the rewritten leaves moves in front of the braces; a
    leaf that equals the prefix becomes ``self``. None leaves the group alone.
    """
    leaves = _parse_group(braces)
    if leaves is None:
        return None
    rewritten: list[tuple[str, ...]] = []
    for segs, _ in leaves:
        rep = apply_rules(base if segs == ["self"] else base + tuple(segs), rules)
        if rep is None:
            return None
        rewritten.append(rep)
    if len(rewritten) == 1:
        alias = leaves[0][1]
        return "::".join(rewritten[0]) + (f" as {alias}" if alias else "")
    prefix = _common_prefix(rewritten)
    if not prefix:
        return None
    parts = []
    for rep, (_, alias) in zip(rewritten, leaves):
        rest = "::".join(rep[len(prefix) :]) or "self"
        parts.append(rest + (f" as {alias}" if alias else ""))
    return "::".join(prefix) + "::{" + ", ".join(parts) + "}"


def _splice(text: str, edits: list[tuple[int, int, str]]) -> str:
    out: list[str] = []
    pos = 0
    for a, b, replacement in sorted(edits):
        out.append(text[pos:a])
        out.append(replacement)
        pos = b
    out.append(text[pos:])
    return "".join(out)


def _starts_path(tokens: list[Token], i: int) -> bool:
    """Whether the identifier token ``i`` is the first segment of a path."""
    if i + 1 >= len(tokens) or tokens[i + 1].text != "::":
        return False
    if i and tokens[i - 1].text in (".", "::"):
        return False
    # `type Alias = a::B;` and `impl a::B` are paths; `fn a::B` cannot be.
    # After `use` a path always follows.
    return not (i and tokens[i - 1].kind == "ident" and tokens[i - 1].text in _BINDING_KEYWORDS)


def rewrite_paths(
    text: str, rules: list[Rule], docs: bool = True, report: tuple[str, ...] = ("crate",)
) -> tuple[str, list[str]]:
    """Rewrite paths by prefix rule (longest prefix wins).

    A rule's prefix starts with the first segment of the paths it addresses, so
    rules can name ``crate::facts::X`` as well as a path through a module
    alias such as ``c11::preproc::X`` or a relative one such as
    ``super::helper()``. Only code positions are rewritten, plus intra-doc
    links in ``///`` and ``//!`` comments when ``docs`` is set; strings and
    other comments keep their text. Returns the new text and every path whose
    first segment is in ``report`` and that no rule matched, so callers can
    report leftovers; any other unmatched path is left alone silently.
    """
    src = Source(text)
    tokens = src.tokens
    heads = {rule[0][0] for rule in rules} | set(report)
    edits: list[tuple[int, int, str]] = []
    leftovers: list[str] = []
    i = 0
    while i < len(tokens):
        tok = tokens[i]
        if not (tok.kind == "ident" and tok.text in heads and _starts_path(tokens, i)):
            i += 1
            continue
        j = i + 2
        full = (tok.text,)
        if j < len(tokens) and tokens[j].text == "{":
            k = _matching_brace(tokens, j)
            original = src.text[tok.start : tokens[k].end]
            group = _rewrite_group(full, original[len(tok.text) + 2 :], rules)
            if group is None:
                if tok.text in report:
                    leftovers.append(original)
            else:
                edits.append((tok.start, tokens[k].end, group))
            i = k + 1
            continue
        segs, j = _path_segments(tokens, j)
        end = tokens[j - 1].end if segs else tok.end
        replacement = apply_rules(full + tuple(segs), rules) if segs else None
        if replacement is None:
            if tok.text in report:
                leftovers.append(src.text[tok.start:end])
        else:
            edits.append((tok.start, end, "::".join(replacement)))
        i = j
    if docs:
        for a, b in src.comments:
            marker = src.text[a : a + 3]
            if marker in ("///", "//!"):
                # The text after the marker is plain prose: re-lex it so the
                # paths in intra-doc links become tokens.
                inner, missed = rewrite_paths(src.text[a + 3 : b], rules, docs=False, report=report)
                if inner != src.text[a + 3 : b]:
                    edits.append((a, b, marker + inner))
                leftovers.extend(missed)
    return _splice(src.text, edits), leftovers


def crate_paths(text: str) -> list[str]:
    """Every ``crate::`` path in code position and in intra-doc links."""
    return rewrite_paths(text, [])[1]


def super_paths(text: str) -> list[str]:
    """Every ``super::`` path in code position and in intra-doc links."""
    return rewrite_paths(text, [], report=("super",))[1]


def _allows(src: Source, text: str) -> bool:
    """Whether ``text`` (attributes only) allows the ``unused_imports`` lint."""
    return "unused_imports" in text or re.search(r"allow\(\s*unused\s*[,)]", text) is not None


def prune_unused_imports(text: str, keep: frozenset[str] = frozenset()) -> tuple[str, list[str]]:
    """Drop the top-level ``use`` leaves that no reference position names.

    Glob imports are always kept, and so are re-exports (`pub use`) and
    everything in a file (or under an attribute) that allows ``unused_imports``:
    rustc would not warn there.
    Returns the new text and the dropped names.
    """
    src = Source(text)
    uses = [it for it in top_level_items(src) if it.kind == "use"]
    if not uses or _allows(src, src.lines(0, src.preamble_end() - 1) if src.preamble_end() else ""):
        return text, []
    bounds = sorted(v for it in uses for v in (src.line_starts[it.head_line], src.line_end(it.end_line)))
    used = reference_names(src, [tuple(bounds[k : k + 2]) for k in range(0, len(bounds), 2)]) | set(keep)
    edits: list[tuple[int, int, str]] = []
    dropped: list[str] = []
    for it in uses:
        if _allows(src, src.lines(it.start_line, it.head_line - 1) if it.head_line > it.start_line else ""):
            continue
        first = src.line_starts[it.head_line]
        last = src.line_end(it.end_line)
        toks = [t.text for t in src.tokens if first <= t.start < last]
        if toks[:1] == ["pub"]:
            continue
        tree = parse_use(toks)
        if tree is None:
            continue
        kept = filter_use(tree, used)
        before = sorted(name for _, name in use_leaves(tree))
        after = [] if kept is None else sorted(name for _, name in use_leaves(kept))
        if before == after:
            continue
        dropped.extend(sorted(set(before) - set(after)))
        edits.append((first, last, "" if kept is None else render_use(kept) + "\n"))
    return _splice(text, edits), dropped


# ---------------------------------------------------------------------------
# Reporting
# ---------------------------------------------------------------------------


def anomalies(src: Source) -> list[str]:
    """What the column/depth layout does not account for in ``src``."""
    out: list[str] = []
    items = top_level_items(src)
    lay = src.layout()
    covered = [line < src.preamble_end() for line in range(src.line_count)]
    for item in items:
        for line in range(item.start_line, item.end_line + 1):
            covered[line] = True
        if item.kind == "other":
            out.append(f"{item.head_line + 1}: unrecognised top-level item: {src.line(item.head_line).strip()[:60]}")
        if item.kind != "impl":
            continue
        _, members, open_line = impl_parts(src, item)
        inner = [line <= open_line or line >= item.end_line for line in range(src.line_count)]
        for member in members:
            for line in range(member.start_line, member.end_line + 1):
                inner[line] = True
        for line in range(item.start_line, item.end_line + 1):
            if not inner[line] and src.line(line).strip():
                out.append(f"{line + 1}: impl line outside every member: {src.line(line).strip()[:60]}")
    for line in range(src.line_count):
        if not covered[line] and src.line(line).strip():
            out.append(f"{line + 1}: outside every top-level item: {src.line(line).strip()[:60]}")
    for line in src.odd_lines:
        out.append(f"{line + 1}: top-level line that starts no item: {src.line(line).strip()[:60]}")
    for line in src.odd_member_lines:
        out.append(f"{line + 1}: impl line in column 4 that starts no member: {src.line(line).strip()[:60]}")
    for start, end in src.comments:
        line = src.line_of(start)
        if lay.depth_before[line] != 0 or src.text[src.line_starts[line] : start].strip():
            continue
        trailing = [t.text for t in src.tokens if start < t.start < src.line_end(line) and t.start >= end]
        if trailing:
            out.append(f"{line + 1}: code after a leading comment: {trailing[:6]}")
    return out


def outline(src: Source) -> str:
    items = top_level_items(src)
    lines = [f"{src.line_count} lines, {len(items)} items"]
    for item in items:
        lines.append(
            f"{item.start_line + 1:6d}-{item.end_line + 1:6d} {item.kind:7s} "
            f"{(item.name or '-')[:48]:48s} {item.vis}{(' ' + item.prefix) if item.prefix else ''}"
        )
    return "\n".join(lines)


def _main(argv: list[str]) -> int:
    if len(argv) >= 2 and argv[0] == "outline":
        for path in argv[1:]:
            src = Source(Path(path).read_text(encoding="utf-8"))
            print(f"== {path}")
            print(outline(src))
        return 0
    if len(argv) >= 2 and argv[0] == "sweep":
        files = sorted(p for root in argv[1:] for p in Path(root).rglob("*.rs"))
        problems = 0
        for path in files:
            src = Source(path.read_text(encoding="utf-8"))
            found = anomalies(src)
            kinds: dict[str, int] = {}
            for item in top_level_items(src):
                kinds[item.kind] = kinds.get(item.kind, 0) + 1
            summary = " ".join(f"{k}={v}" for k, v in sorted(kinds.items()))
            print(f"{path}: {src.line_count} lines; {summary}")
            for problem in found:
                problems += 1
                print(f"    {problem}")
        print(f"{len(files)} files, {problems} anomalies")
        return 1 if problems else 0
    print("usage: rust_lex.py outline <file.rs>… | sweep <directory>…", file=sys.stderr)
    return 2


if __name__ == "__main__":
    raise SystemExit(_main(sys.argv[1:]))
