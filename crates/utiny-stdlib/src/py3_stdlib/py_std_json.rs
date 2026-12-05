pub(super) const PY_STD_JSON: &str = r##"class JSONDecodeError(ValueError):
    def __init__(self, msg, doc, pos):
        lineno = doc.count("\n", 0, pos) + 1
        colno = pos + 1 if lineno == 1 else pos - doc.rindex("\n", 0, pos)
        self.msg = msg
        self.doc = doc
        self.pos = pos
        self.lineno = lineno
        self.colno = colno
        super().__init__(f"{msg}: line {lineno} column {colno} (char {pos})")

_WS = " \t\n\r"
_HEX = "0123456789abcdefABCDEF"

def _skip_ws(s, pos):
    n = len(s)
    while pos < n and __utiny_raw_contains(s[pos], _WS):
        pos += 1
    return pos

def _parse_str(s, pos):
    n = len(s)
    pos += 1  # skip opening '"'
    out = []
    while pos < n:
        ch = s[pos]
        if ch == '"':
            return "".join(out), pos + 1
        if ch == "\\":
            pos += 1
            if pos >= n:
                raise JSONDecodeError("Unterminated string escape", s, pos)
            esc = s[pos]
            if esc == '"':
                __utiny_list_push(out, '"')
                pos += 1
            elif esc == "\\":
                __utiny_list_push(out, "\\")
                pos += 1
            elif esc == "/":
                __utiny_list_push(out, "/")
                pos += 1
            elif esc == "b":
                __utiny_list_push(out, "\b")
                pos += 1
            elif esc == "f":
                __utiny_list_push(out, "\f")
                pos += 1
            elif esc == "n":
                __utiny_list_push(out, "\n")
                pos += 1
            elif esc == "r":
                __utiny_list_push(out, "\r")
                pos += 1
            elif esc == "t":
                __utiny_list_push(out, "\t")
                pos += 1
            elif esc == "u":
                hex4 = s[pos + 1:pos + 5]
                if len(hex4) != 4:
                    raise JSONDecodeError("Invalid \\uXXXX escape", s, pos)
                for hch in hex4:
                    if not __utiny_raw_contains(hch, _HEX):
                        raise JSONDecodeError("Invalid \\uXXXX escape", s, pos)
                cp = int(hex4, 16)
                pos += 5
                __utiny_list_push(out, chr(cp))
            else:
                raise JSONDecodeError("Invalid escape character", s, pos)
        else:
            __utiny_list_push(out, ch)
            pos += 1
    raise JSONDecodeError("Unterminated string", s, pos)

def _parse_val(s, pos):
    pos = _skip_ws(s, pos)
    n = len(s)
    if pos >= n:
        raise JSONDecodeError("Expecting value", s, pos)
    ch = s[pos]
    if ch == '"':
        return _parse_str(s, pos)
    if ch == "{":
        pos = _skip_ws(s, pos + 1)
        obj = {}
        if pos < n and s[pos] == "}":
            return obj, pos + 1
        while True:
            pos = _skip_ws(s, pos)
            if pos >= n or s[pos] != '"':
                raise JSONDecodeError("Expecting property name enclosed in double quotes", s, pos)
            k, pos = _parse_str(s, pos)
            pos = _skip_ws(s, pos)
            if pos >= n or s[pos] != ":":
                raise JSONDecodeError("Expecting ':' delimiter", s, pos)
            v, pos = _parse_val(s, pos + 1)
            obj[k] = v
            pos = _skip_ws(s, pos)
            if pos >= n:
                raise JSONDecodeError("Unterminated object", s, pos)
            if s[pos] == "}":
                return obj, pos + 1
            if s[pos] != ",":
                raise JSONDecodeError("Expecting ',' delimiter", s, pos)
            pos += 1
    if ch == "[":
        pos = _skip_ws(s, pos + 1)
        arr = []
        if pos < n and s[pos] == "]":
            return arr, pos + 1
        while True:
            v, pos = _parse_val(s, pos)
            arr.append(v)
            pos = _skip_ws(s, pos)
            if pos >= n:
                raise JSONDecodeError("Unterminated array", s, pos)
            if s[pos] == "]":
                return arr, pos + 1
            if s[pos] != ",":
                raise JSONDecodeError("Expecting ',' delimiter", s, pos)
            pos += 1
    if s.startswith("true", pos):
        return True, pos + 4
    if s.startswith("false", pos):
        return False, pos + 5
    if s.startswith("null", pos):
        return None, pos + 4
    if ch == "-" or ("0" <= ch <= "9"):
        start = pos
        if s[pos] == "-":
            pos += 1
        if pos >= n or not ("0" <= s[pos] <= "9"):
            raise JSONDecodeError("Invalid number", s, start)
        while pos < n and "0" <= s[pos] <= "9":
            pos += 1
        is_flt = False
        if pos < n and s[pos] == ".":
            is_flt = True
            pos += 1
            if pos >= n or not ("0" <= s[pos] <= "9"):
                raise JSONDecodeError("Invalid float fraction", s, pos)
            while pos < n and "0" <= s[pos] <= "9":
                pos += 1
        if pos < n and (s[pos] == "e" or s[pos] == "E"):
            is_flt = True
            pos += 1
            if pos < n and (s[pos] == "+" or s[pos] == "-"):
                pos += 1
            if pos >= n or not ("0" <= s[pos] <= "9"):
                raise JSONDecodeError("Invalid float exponent", s, pos)
            while pos < n and "0" <= s[pos] <= "9":
                pos += 1
        tok = s[start:pos]
        if is_flt:
            return float(tok), pos
        return int(tok), pos
    raise JSONDecodeError("Expecting value", s, pos)

def loads(s):
    val, pos = _parse_val(s, 0)
    pos = _skip_ws(s, pos)
    if pos != len(s):
        raise JSONDecodeError("Extra data", s, pos)
    return val

def _escape_json_str(s, ensure_ascii):
    out = ['"']
    for ch in s:
        if ch == '"':
            out.append('\\"')
        elif ch == "\\":
            out.append("\\\\")
        elif ch == "\b":
            out.append("\\b")
        elif ch == "\f":
            out.append("\\f")
        elif ch == "\n":
            out.append("\\n")
        elif ch == "\r":
            out.append("\\r")
        elif ch == "\t":
            out.append("\\t")
        else:
            cp = ord(ch)
            if cp < 0x20 or (ensure_ascii and cp > 0x7F):
                hx = hex(cp)[2:]
                while len(hx) < 4:
                    hx = "0" + hx
                out.append("\\u" + hx)
            else:
                out.append(ch)
    __utiny_list_push(out, '"')
    return "".join(out)

def _dump_val(obj, sort_keys, indent, item_sep, key_sep, ensure_ascii, level):
    if obj is None:
        return "null"
    if isinstance(obj, bool):
        return "true" if obj else "false"
    if isinstance(obj, int):
        return str(obj)
    if isinstance(obj, float):
        return str(obj)
    if isinstance(obj, str):
        return _escape_json_str(obj, ensure_ascii)
    if isinstance(obj, (list, tuple)):
        if len(obj) == 0:
            return "[]"
        if indent is None:
            parts = [_dump_val(x, sort_keys, indent, item_sep, key_sep, ensure_ascii, level + 1) for x in obj]
            return "[" + item_sep.join(parts) + "]"
        pad = " " * (indent * (level + 1))
        close_pad = " " * (indent * level)
        parts = [pad + _dump_val(x, sort_keys, indent, item_sep, key_sep, ensure_ascii, level + 1) for x in obj]
        return "[\n" + (item_sep.rstrip() + "\n").join(parts) + "\n" + close_pad + "]"
    if isinstance(obj, dict):
        if len(obj) == 0:
            return "{}"
        ks = list(obj.keys())
        if sort_keys:
            ks.sort()
        if indent is None:
            parts = [_escape_json_str(str(k), ensure_ascii) + key_sep + _dump_val(obj[k], sort_keys, indent, item_sep, key_sep, ensure_ascii, level + 1) for k in ks]
            return "{" + item_sep.join(parts) + "}"
        pad = " " * (indent * (level + 1))
        close_pad = " " * (indent * level)
        parts = [pad + _escape_json_str(str(k), ensure_ascii) + key_sep + _dump_val(obj[k], sort_keys, indent, item_sep, key_sep, ensure_ascii, level + 1) for k in ks]
        return "{\n" + (item_sep.rstrip() + "\n").join(parts) + "\n" + close_pad + "}"
    raise TypeError("Object is not JSON serializable")

def dumps(obj, *, ensure_ascii=True, indent=None, separators=None, sort_keys=False):
    if separators is not None:
        item_sep, key_sep = separators
    elif indent is not None:
        item_sep, key_sep = (",", ": ")
    else:
        item_sep, key_sep = (", ", ": ")
    return _dump_val(obj, sort_keys, indent, item_sep, key_sep, ensure_ascii, 0)
"##;

pub(super) const PY_STD_RE: &str = include_str!("../../resources/py_std_re.py");
