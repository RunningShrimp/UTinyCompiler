NOFLAG = 0
IGNORECASE = 2
I = 2
MULTILINE = 8
M = 8
DOTALL = 16
S = 16
UNICODE = 32
U = 32
VERBOSE = 64
X = 64
ASCII = 256
A = 256

class error(Exception):
    pass

PatternError = error

_DIGITS = "0123456789"
_SPACES = " \t\n\r\f\v"

def _is_word(ch):
    return ("a" <= ch <= "z") or ("A" <= ch <= "Z") or ("0" <= ch <= "9") or ch == "_"

def _strip_verbose(pattern):
    out = []
    i = 0
    n = len(pattern)
    in_class = False
    while i < n:
        ch = pattern[i]
        if ch == "\\":
            __utiny_list_push(out, ch)
            if i + 1 < n:
                __utiny_list_push(out, pattern[i + 1])
                i += 2
            else:
                i += 1
        elif in_class:
            __utiny_list_push(out, ch)
            if ch == "]":
                in_class = False
            i += 1
        elif ch == "[":
            in_class = True
            __utiny_list_push(out, ch)
            i += 1
        elif ch == "#":
            while i < n and pattern[i] != "\n":
                i += 1
        elif __utiny_raw_contains(ch, " \t\n\r\f\v"):
            i += 1
        else:
            __utiny_list_push(out, ch)
            i += 1
    return "".join(out)

class _Parser:
    def __init__(self, pat, flags):
        self.pat = _strip_verbose(pat) if (flags & VERBOSE) else pat
        self.pos = 0
        self.n = len(self.pat)
        self.group_count = 0
        self.group_names = {}

    def parse(self):
        node = self._parse_alt()
        return node

    def _parse_alt(self):
        branches = [self._parse_seq()]
        while self.pos < self.n and self.pat[self.pos] == "|":
            self.pos += 1
            __utiny_list_push(branches, self._parse_seq())
        if len(branches) == 1:
            return branches[0]
        return ("alt", branches)

    def _parse_seq(self):
        items = []
        pat = self.pat
        while self.pos < self.n and not __utiny_raw_contains(pat[self.pos], "|)"):
            atom = self._parse_atom()
            if self.pos >= self.n:
                __utiny_list_push(items, atom)
                break
            ch = pat[self.pos]
            lo = 0
            hi = -1
            has_q = False
            if ch == "*":
                self.pos += 1
                lo = 0
                hi = -1
                has_q = True
            elif ch == "+":
                self.pos += 1
                lo = 1
                hi = -1
                has_q = True
            elif ch == "?":
                self.pos += 1
                lo = 0
                hi = 1
                has_q = True
            elif ch == "{":
                save = self.pos
                self.pos += 1
                d1 = ""
                while self.pos < self.n and __utiny_raw_contains(pat[self.pos], _DIGITS):
                    d1 += pat[self.pos]
                    self.pos += 1
                if d1 and self.pos < self.n and pat[self.pos] == "}":
                    self.pos += 1
                    lo = int(d1)
                    hi = lo
                    has_q = True
                elif d1 and self.pos < self.n and pat[self.pos] == ",":
                    self.pos += 1
                    d2 = ""
                    while self.pos < self.n and __utiny_raw_contains(pat[self.pos], _DIGITS):
                        d2 += pat[self.pos]
                        self.pos += 1
                    if self.pos < self.n and pat[self.pos] == "}":
                        self.pos += 1
                        lo = int(d1)
                        hi = int(d2) if d2 else -1
                        has_q = True
                    else:
                        self.pos = save
                else:
                    self.pos = save
            if has_q:
                greedy = True
                if self.pos < self.n and pat[self.pos] == "?":
                    self.pos += 1
                    greedy = False
                __utiny_list_push(items, ("rep", atom, lo, hi, greedy))
            else:
                __utiny_list_push(items, atom)
        if len(items) == 1:
            return items[0]
        return ("seq", items)

    def _parse_quant(self):
        atom = self._parse_atom()
        if self.pos >= self.n:
            return atom
        ch = self.pat[self.pos]
        lo = 0
        hi = -1
        has_q = False
        if ch == "*":
            self.pos += 1
            lo = 0
            hi = -1
            has_q = True
        elif ch == "+":
            self.pos += 1
            lo = 1
            hi = -1
            has_q = True
        elif ch == "?":
            self.pos += 1
            lo = 0
            hi = 1
            has_q = True
        elif ch == "{":
            save = self.pos
            self.pos += 1
            d1 = ""
            while self.pos < self.n and __utiny_raw_contains(self.pat[self.pos], _DIGITS):
                d1 += self.pat[self.pos]
                self.pos += 1
            if d1 and self.pos < self.n and self.pat[self.pos] == "}":
                self.pos += 1
                lo = int(d1)
                hi = lo
                has_q = True
            elif d1 and self.pos < self.n and self.pat[self.pos] == ",":
                self.pos += 1
                d2 = ""
                while self.pos < self.n and __utiny_raw_contains(self.pat[self.pos], _DIGITS):
                    d2 += self.pat[self.pos]
                    self.pos += 1
                if self.pos < self.n and self.pat[self.pos] == "}":
                    self.pos += 1
                    lo = int(d1)
                    hi = int(d2) if d2 else -1
                    has_q = True
                else:
                    self.pos = save
            else:
                self.pos = save
        if not has_q:
            return atom
        greedy = True
        if self.pos < self.n and self.pat[self.pos] == "?":
            self.pos += 1
            greedy = False
        return ("rep", atom, lo, hi, greedy)

    def _parse_atom(self):
        ch = self.pat[self.pos]
        if ch == ".":
            self.pos += 1
            return ("dot",)
        if ch == "^":
            self.pos += 1
            return ("anchor", "^")
        if ch == "$":
            self.pos += 1
            return ("anchor", "$")
        if ch == "\\":
            self.pos += 1
            if self.pos >= self.n:
                raise error("bad escape at end of pattern")
            esc = self.pat[self.pos]
            self.pos += 1
            if __utiny_raw_contains(esc, "dDwWsS"):
                return ("shorthand", esc)
            if __utiny_raw_contains(esc, "bBAZ"):
                return ("anchor", "\\" + esc)
            if esc == "n":
                return ("lit", "\n")
            if esc == "t":
                return ("lit", "\t")
            if esc == "r":
                return ("lit", "\r")
            return ("lit", esc)
        if ch == "[":
            return self._parse_class()
        if ch == "(":
            self.pos += 1
            gid = 0
            if self.pos + 1 < self.n and self.pat[self.pos] == "?":
                nxt = self.pat[self.pos + 1]
                if nxt == ":":
                    self.pos += 2
                    inner = self._parse_alt()
                    if self.pos < self.n and self.pat[self.pos] == ")":
                        self.pos += 1
                    return inner
                if nxt == "P" and self.pos + 2 < self.n and self.pat[self.pos + 2] == "<":
                    self.pos += 3
                    gname = ""
                    while self.pos < self.n and self.pat[self.pos] != ">":
                        gname += self.pat[self.pos]
                        self.pos += 1
                    if self.pos < self.n and self.pat[self.pos] == ">":
                        self.pos += 1
                    self.group_count += 1
                    gid = self.group_count
                    self.group_names[gname] = gid
                    inner = self._parse_alt()
                    if self.pos < self.n and self.pat[self.pos] == ")":
                        self.pos += 1
                    return ("group", gid, inner)
                if nxt == "=" or nxt == "!":
                    self.pos += 2
                    inner = self._parse_alt()
                    if self.pos < self.n and self.pat[self.pos] == ")":
                        self.pos += 1
                    return ("look", nxt == "=", inner)
            self.group_count += 1
            gid = self.group_count
            inner = self._parse_alt()
            if self.pos < self.n and self.pat[self.pos] == ")":
                self.pos += 1
            return ("group", gid, inner)
        self.pos += 1
        return ("lit", ch)

    def _parse_class(self):
        self.pos += 1  # skip '['
        neg = False
        if self.pos < self.n and self.pat[self.pos] == "^":
            neg = True
            self.pos += 1
        items = []
        first = True
        while self.pos < self.n:
            ch = self.pat[self.pos]
            if ch == "]" and not first:
                self.pos += 1
                break
            first = False
            if ch == "\\" and self.pos + 1 < self.n:
                esc = self.pat[self.pos + 1]
                self.pos += 2
                if __utiny_raw_contains(esc, "dDwWsS"):
                    __utiny_list_push(items, ("short", esc))
                    continue
                elif esc == "n":
                    c1 = "\n"
                elif esc == "t":
                    c1 = "\t"
                elif esc == "r":
                    c1 = "\r"
                else:
                    c1 = esc
            else:
                c1 = ch
                self.pos += 1
            if self.pos + 1 < self.n and self.pat[self.pos] == "-" and self.pat[self.pos + 1] != "]":
                self.pos += 1
                c2 = self.pat[self.pos]
                if c2 == "\\" and self.pos + 1 < self.n:
                    c2 = self.pat[self.pos + 1]
                    self.pos += 2
                else:
                    self.pos += 1
                __utiny_list_push(items, ("range", c1, c2))
            else:
                __utiny_list_push(items, ("char", c1))
        return ("class", neg, items)

def _match_short(code, ch):
    if code == "d":
        return __utiny_raw_contains(ch, _DIGITS)
    if code == "D":
        return not __utiny_raw_contains(ch, _DIGITS)
    if code == "w":
        return _is_word(ch)
    if code == "W":
        return not _is_word(ch)
    if code == "s":
        return __utiny_raw_contains(ch, _SPACES)
    if code == "S":
        return not __utiny_raw_contains(ch, _SPACES)
    return False


def _lower_node(node):
    kind = node[0]
    if kind == "lit":
        return ("lit", node[1].lower())
    if kind == "class":
        items = []
        for it in node[2]:
            if it[0] == "char":
                __utiny_list_push(items, ("char", it[1].lower()))
            elif it[0] == "range":
                __utiny_list_push(items, ("range", it[1].lower(), it[2].lower()))
            else:
                __utiny_list_push(items, it)
        return ("class", node[1], items)
    if kind == "seq":
        return ("seq", [_lower_node(x) for x in node[1]])
    if kind == "alt":
        return ("alt", [_lower_node(x) for x in node[1]])
    if kind == "group":
        return ("group", node[1], _lower_node(node[2]))
    if kind == "look":
        return ("look", node[1], _lower_node(node[2]))
    if kind == "rep":
        return ("rep", _lower_node(node[1]), node[2], node[3], node[4])
    return node

def _match_class(neg, items, ch, icase):
    # AST class items are pre-lowered at compile time for IGNORECASE patterns,
    # so only the input char needs folding here.
    c = ch.lower() if icase else ch
    hit = False
    for it in items:
        k = it[0]
        if k == "char":
            if c == it[1]:
                hit = True
                break
        elif k == "range":
            if it[1] <= c <= it[2]:
                hit = True
                break
        elif k == "short":
            if _match_short(it[1], ch):
                hit = True
                break
    return (not hit) if neg else hit

def _id_cont(np, ng):
    return (np, ng)


def _exec_node(root, text, start_pos, endpos, flags, start_groups, cont, budget):
    # Explicit-stack backtracking matcher: no closures, no per-node allocation.
    # Work frames: (kind, node, pos, groups, k) where k is the continuation stack
    # (a Python list of continuation frames, replaced wholesale on push).
    # Tight loop: raw intrinsic subscripts, local budget counter, marker-first
    # dispatch. The budget list is the shared mutable cell across nested calls;
    # it is synced on entry/exit and around nested `_exec_node` calls.
    icase = (flags & IGNORECASE) != 0
    ml = (flags & MULTILINE) != 0
    dotall = (flags & DOTALL) != 0
    b = __utiny_raw_getitem(budget, 0)
    work = [(root, start_pos, start_groups, [("end",)])]
    while __utiny_raw_len(work) > 0:
        if b <= 0:
            __utiny_raw_setitem(budget, 0, b)
            return None
        b -= 1
        frame = __utiny_list_pop(work)
        node = __utiny_raw_getitem(frame, 0)
        pos = __utiny_raw_getitem(frame, 1)
        groups = __utiny_raw_getitem(frame, 2)
        k = __utiny_raw_getitem(frame, 3)
        if __utiny_raw_eq(__utiny_type_tag(node), 5):
            # "__ok__" resume marker (a plain string): pop the continuation stack.
            top = __utiny_raw_getitem(k, 0)
            rest = k[1:]
            tk = __utiny_raw_getitem(top, 0)
            if tk == "end":
                __utiny_raw_setitem(budget, 0, b)
                return cont(pos, groups)
            if tk == "seq":
                items = __utiny_raw_getitem(top, 1)
                idx = __utiny_raw_getitem(top, 2)
                if idx >= __utiny_raw_len(items):
                    __utiny_list_push(work, ("__ok__", pos, groups, rest))
                else:
                    __utiny_list_push(work, (__utiny_raw_getitem(items, idx), pos, groups, [("seq", items, idx + 1)] + rest))
            elif tk == "group":
                ng = {}
                __utiny_dict_update(ng, groups)
                ng[__utiny_raw_getitem(top, 1)] = (__utiny_raw_getitem(top, 2), pos)
                __utiny_list_push(work, ("__ok__", pos, ng, rest))
            elif tk == "rep_cont":
                if __utiny_raw_eq(pos, __utiny_raw_getitem(top, 6)):
                    # Empty match: stop repeating to avoid an infinite loop.
                    __utiny_list_push(work, ("__ok__", pos, groups, rest))
                else:
                    _rep_step(work, __utiny_raw_getitem(top, 1), __utiny_raw_getitem(top, 2), __utiny_raw_getitem(top, 3), __utiny_raw_getitem(top, 4), __utiny_raw_getitem(top, 5), pos, groups, rest)
            continue
        # AST node frame: dispatch on the node kind tag.
        kind = __utiny_raw_getitem(node, 0)
        if kind == "lit":
            if pos < endpos:
                a = __utiny_raw_getitem(text, pos)
                if __utiny_raw_eq(a, __utiny_raw_getitem(node, 1)) or (icase and __utiny_raw_eq(a.lower(), __utiny_raw_getitem(node, 1).lower())):
                    __utiny_list_push(work, ("__ok__", pos + 1, groups, k))
        elif kind == "dot":
            if pos < endpos and (dotall or (not __utiny_raw_eq(__utiny_raw_getitem(text, pos), "\n"))):
                __utiny_list_push(work, ("__ok__", pos + 1, groups, k))
        elif kind == "shorthand":
            if pos < endpos:
                # Inlined `_match_short` (a call here would dominate the frame).
                code = __utiny_raw_getitem(node, 1)
                ch = __utiny_raw_getitem(text, pos)
                sh_hit = False
                if __utiny_raw_eq(code, "d"):
                    sh_hit = __utiny_raw_contains(ch, _DIGITS)
                elif __utiny_raw_eq(code, "w"):
                    sh_hit = __utiny_raw_contains(ch, _WORD)
                elif __utiny_raw_eq(code, "s"):
                    sh_hit = __utiny_raw_contains(ch, _SPACES)
                elif __utiny_raw_eq(code, "D"):
                    sh_hit = not __utiny_raw_contains(ch, _DIGITS)
                elif __utiny_raw_eq(code, "W"):
                    sh_hit = not __utiny_raw_contains(ch, _WORD)
                elif __utiny_raw_eq(code, "S"):
                    sh_hit = not __utiny_raw_contains(ch, _SPACES)
                if sh_hit:
                    __utiny_list_push(work, ("__ok__", pos + 1, groups, k))
        elif kind == "class":
            if pos < endpos:
                # Inlined `_match_class`: indexed item walk with raw subscripts.
                ch = __utiny_raw_getitem(text, pos)
                if icase:
                    ch = ch.lower()
                items = __utiny_raw_getitem(node, 2)
                neg = __utiny_raw_getitem(node, 1)
                hit = False
                ii = 0
                nn = __utiny_raw_len(items)
                while ii < nn:
                    it = __utiny_raw_getitem(items, ii)
                    ik = __utiny_raw_getitem(it, 0)
                    if __utiny_raw_eq(ik, "char"):
                        if __utiny_raw_eq(ch, __utiny_raw_getitem(it, 1)):
                            hit = True
                            break
                    elif __utiny_raw_eq(ik, "range"):
                        if __utiny_raw_getitem(it, 1) <= ch <= __utiny_raw_getitem(it, 2):
                            hit = True
                            break
                    elif __utiny_raw_eq(ik, "short"):
                        if _match_short(__utiny_raw_getitem(it, 1), ch):
                            hit = True
                            break
                    ii += 1
                if neg:
                    hit = not hit
                if hit:
                    __utiny_list_push(work, ("__ok__", pos + 1, groups, k))
        elif kind == "anchor":
            anc = __utiny_raw_getitem(node, 1)
            ok = False
            if anc == "^":
                ok = (pos == 0) or (ml and pos > 0 and __utiny_raw_eq(__utiny_raw_getitem(text, pos - 1), "\n"))
            elif anc == "$":
                ok = (pos == endpos) or (ml and pos < endpos and __utiny_raw_eq(__utiny_raw_getitem(text, pos), "\n"))
            elif anc == "\\A":
                ok = (pos == 0)
            elif anc == "\\Z":
                ok = (pos == endpos)
            elif anc == "\\b":
                left_w = pos > 0 and _is_word(__utiny_raw_getitem(text, pos - 1))
                right_w = pos < endpos and _is_word(__utiny_raw_getitem(text, pos))
                ok = left_w != right_w
            elif anc == "\\B":
                left_w = pos > 0 and _is_word(__utiny_raw_getitem(text, pos - 1))
                right_w = pos < endpos and _is_word(__utiny_raw_getitem(text, pos))
                ok = left_w == right_w
            if ok:
                __utiny_list_push(work, ("__ok__", pos, groups, k))
        elif kind == "seq":
            items = __utiny_raw_getitem(node, 1)
            if __utiny_raw_len(items) == 0:
                __utiny_list_push(work, ("__ok__", pos, groups, k))
            else:
                __utiny_list_push(work, (__utiny_raw_getitem(items, 0), pos, groups, [("seq", items, 1)] + k))
        elif kind == "alt":
            branches = __utiny_raw_getitem(node, 1)
            bi = __utiny_raw_len(branches) - 1
            while bi >= 0:
                # Group captures copy-on-write in the "group" continuation, so
                # sibling branches can safely share the incoming groups dict.
                __utiny_list_push(work, (__utiny_raw_getitem(branches, bi), pos, groups, k))
                bi -= 1
        elif kind == "group":
            __utiny_list_push(work, (__utiny_raw_getitem(node, 2), pos, groups, [("group", __utiny_raw_getitem(node, 1), pos)] + k))
        elif kind == "look":
            ng0 = {}
            __utiny_dict_update(ng0, groups)
            __utiny_raw_setitem(budget, 0, b)
            sub = _exec_node(__utiny_raw_getitem(node, 2), text, pos, endpos, flags, ng0, _id_cont, budget)
            b = __utiny_raw_getitem(budget, 0)
            if (sub is not None) == __utiny_raw_getitem(node, 1):
                __utiny_list_push(work, ("__ok__", pos, groups, k))
        elif kind == "rep":
            _rep_step(work, __utiny_raw_getitem(node, 1), 0, __utiny_raw_getitem(node, 2), __utiny_raw_getitem(node, 3), __utiny_raw_getitem(node, 4), pos, groups, k)
    __utiny_raw_setitem(budget, 0, b)
    return None


def _rep_step(work, atom, count, lo, hi, greedy, p, groups, k):
    if count < lo:
        __utiny_list_push(work, (atom, p, groups, [("rep_cont", atom, count + 1, lo, hi, greedy, p)] + k))
        return
    if hi >= 0 and count >= hi:
        __utiny_list_push(work, ("__ok__", p, groups, k))
        return
    if greedy:
        # Try one more atom first; on backtrack, succeed with current count.
        __utiny_list_push(work, ("__ok__", p, groups, k))
        __utiny_list_push(work, (atom, p, groups, [("rep_cont", atom, count + 1, lo, hi, greedy, p)] + k))
    else:
        __utiny_list_push(work, (atom, p, groups, [("rep_cont", atom, count + 1, lo, hi, greedy, p)] + k))
        __utiny_list_push(work, ("__ok__", p, groups, k))

class Match:
    def __init__(self, text, groups, group_count, group_names):
        self.string = text
        self._groups = groups
        self._group_count = group_count
        self._group_names = group_names

    def _resolve_idx(self, g):
        if isinstance(g, str):
            if g not in self._group_names:
                raise IndexError("no such group")
            return self._group_names[g]
        return g

    def span(self, g=0):
        idx = self._resolve_idx(g)
        if idx in self._groups:
            return self._groups[idx]
        return (-1, -1)

    def start(self, g=0):
        return self.span(g)[0]

    def end(self, g=0):
        return self.span(g)[1]

    def group(self, *args):
        if len(args) == 0:
            s, e = self._groups[0]
            return self.string[s:e]
        if len(args) == 1:
            idx = self._resolve_idx(args[0])
            if idx not in self._groups:
                return None
            s, e = self._groups[idx]
            return self.string[s:e]
        out = []
        for a in args:
            out.append(self.group(a))
        return tuple(out)

    def groups(self, default=None):
        out = []
        i = 1
        while i <= self._group_count:
            if i in self._groups:
                s, e = self._groups[i]
                out.append(self.string[s:e])
            else:
                out.append(default)
            i += 1
        return tuple(out)

    def groupdict(self, default=None):
        out = {}
        for name, idx in self._group_names.items():
            if idx in self._groups:
                s, e = self._groups[idx]
                out[name] = self.string[s:e]
            else:
                out[name] = default
        return out

    def __getitem__(self, g):
        return self.group(g)

    def __bool__(self):
        return True

class Pattern:
    def __init__(self, pattern, flags=0):
        self.pattern = pattern
        self.flags = flags
        p = _Parser(pattern, flags)
        parsed = p.parse()
        if (flags & IGNORECASE) != 0:
            parsed = _lower_node(parsed)
        self._ast = parsed
        self._group_count = p.group_count
        self._group_names = p.group_names

    def _exec_setup(self, string):
        # Returns (exec_text, exec_flags): pre-lowered text for IGNORECASE so the
        # matching loop itself never folds case.
        exec_flags = self.flags
        exec_text = string
        if (exec_flags & IGNORECASE) != 0:
            exec_text = string.lower()
            exec_flags = exec_flags & ~IGNORECASE
        return (exec_text, exec_flags)

    def _match_at(self, exec_text, exec_flags, orig, pos, ep, budget):
        if pos > ep:
            return None
        res = _exec_node(self._ast, exec_text, pos, ep, exec_flags, {}, _id_cont, budget)
        if res is None:
            return None
        end_p = __utiny_raw_getitem(res, 0)
        grps = __utiny_raw_getitem(res, 1)
        grps[0] = (pos, end_p)
        return Match(orig, grps, self._group_count, self._group_names)

    def match(self, string, pos=0, endpos=None):
        n = len(string)
        ep = n if endpos is None else (endpos if endpos < n else n)
        if pos > ep:
            return None
        setup = self._exec_setup(string)
        return self._match_at(__utiny_raw_getitem(setup, 0), __utiny_raw_getitem(setup, 1), string, pos, ep, [50000])

    def fullmatch(self, string, pos=0, endpos=None):
        n = len(string)
        ep = n if endpos is None else (endpos if endpos < n else n)
        if pos > ep:
            return None
        setup = self._exec_setup(string)
        budget = [50000]
        res = _exec_node(self._ast, __utiny_raw_getitem(setup, 0), pos, ep, __utiny_raw_getitem(setup, 1), {}, lambda np, ng: (np, ng) if np == ep else None, budget)
        if res is None:
            return None
        end_p = __utiny_raw_getitem(res, 0)
        grps = __utiny_raw_getitem(res, 1)
        grps[0] = (pos, end_p)
        return Match(string, grps, self._group_count, self._group_names)

    def search(self, string, pos=0, endpos=None):
        n = len(string)
        ep = n if endpos is None else (endpos if endpos < n else n)
        setup = self._exec_setup(string)
        exec_text = __utiny_raw_getitem(setup, 0)
        exec_flags = __utiny_raw_getitem(setup, 1)
        budget = [50000]
        i = pos
        while i <= ep:
            m = self._match_at(exec_text, exec_flags, string, i, ep, budget)
            if m is not None:
                return m
            i += 1
        return None

    def finditer(self, string, pos=0, endpos=None):
        n = len(string)
        ep = n if endpos is None else (endpos if endpos < n else n)
        i = pos
        while i <= ep:
            m = self.search(string, i, ep)
            if m is None:
                break
            yield m
            nxt = m.end()
            i = nxt if nxt > m.start() else nxt + 1

    def findall(self, string, pos=0, endpos=None):
        out = []
        for m in self.finditer(string, pos, endpos):
            if self._group_count == 0:
                out.append(m.group(0))
            elif self._group_count == 1:
                g = m.group(1)
                out.append("" if g is None else g)
            else:
                out.append(m.groups(""))
        return out

    def subn(self, repl, string, count=0):
        out = []
        last = 0
        n_rep = 0
        for m in self.finditer(string):
            if count > 0 and n_rep >= count:
                break
            out.append(string[last:m.start()])
            if callable(repl):
                out.append(repl(m))
            else:
                out.append(repl)
            last = m.end()
            n_rep += 1
        out.append(string[last:])
        return ("".join(out), n_rep)

    def sub(self, repl, string, count=0):
        return self.subn(repl, string, count)[0]

    def split(self, string, maxsplit=0):
        out = []
        last = 0
        n_sp = 0
        for m in self.finditer(string):
            if maxsplit > 0 and n_sp >= maxsplit:
                break
            out.append(string[last:m.start()])
            if self._group_count > 0:
                for g in m.groups():
                    out.append(g)
            last = m.end()
            n_sp += 1
        out.append(string[last:])
        return out

def compile(pattern, flags=0):
    if isinstance(pattern, Pattern):
        return pattern
    return Pattern(pattern, flags)

def match(pattern, string, flags=0):
    return compile(pattern, flags).match(string)

def fullmatch(pattern, string, flags=0):
    return compile(pattern, flags).fullmatch(string)

def search(pattern, string, flags=0):
    return compile(pattern, flags).search(string)

def findall(pattern, string, flags=0):
    return compile(pattern, flags).findall(string)

def finditer(pattern, string, flags=0):
    return compile(pattern, flags).finditer(string)

def sub(pattern, repl, string, count=0, flags=0):
    return compile(pattern, flags).sub(repl, string, count)

def subn(pattern, repl, string, count=0, flags=0):
    return compile(pattern, flags).subn(repl, string, count)

def split(pattern, string, maxsplit=0, flags=0):
    return compile(pattern, flags).split(string, maxsplit)

_SPECIAL = ".^$*+?{}[]\\|()"

def escape(pattern):
    out = []
    for ch in pattern:
        if __utiny_raw_contains(ch, _SPECIAL):
            out.append("\\" + ch)
        else:
            out.append(ch)
    return "".join(out)
