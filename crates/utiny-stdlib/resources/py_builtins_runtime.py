_NO_DEFAULT = __utiny_sentinel()

def _merge_sort(items, key_fn, rev):
    n = len(items)
    if n <= 1:
        return items[:]
    mid = n // 2
    left = _merge_sort(items[:mid], key_fn, rev)
    right = _merge_sort(items[mid:], key_fn, rev)
    out = []
    i = 0
    j = 0
    nl = len(left)
    nr = len(right)
    while i < nl and j < nr:
        kl = left[i] if key_fn is None else key_fn(left[i])
        kr = right[j] if key_fn is None else key_fn(right[j])
        take_right = (kl < kr) if rev else (kr < kl)
        if take_right:
            out.append(right[j])
            j += 1
        else:
            out.append(left[i])
            i += 1
    while i < nl:
        out.append(left[i])
        i += 1
    while j < nr:
        out.append(right[j])
        j += 1
    return out

def print(*args, sep=" ", end="\n", file=None):
    parts = []
    for a in args:
        parts.append(__utiny_to_str(a))
    text = _str_join(sep, parts) + end
    if file is None:
        __utiny_write_stdout(text)
    else:
        file.write(text)
    return None

def len(x):
    return __utiny_len(x)

def _ctor_bool(x=False):
    return __utiny_truthy(x)

def _ctor_str(x=""):
    return __utiny_to_str(x)

def repr(x):
    return __utiny_repr(x)

def ascii(x):
    return __utiny_repr(x)

def iter(obj):
    return __utiny_iter(obj)

def next(it, default=_NO_DEFAULT):
    if default is _NO_DEFAULT:
        return __utiny_next(it)
    try:
        return __utiny_next(it)
    except StopIteration:
        return default

def abs(x):
    tag = __utiny_type_tag(x)
    if tag == 11 and hasattr(x, "__abs__"):
        return x.__abs__()
    if tag == 4:
        r = x.real
        im = x.imag
        return __utiny_math_sqrt(r * r + im * im)
    return -x if x < 0 else +x

def _ctor_int(x=0, base=_NO_DEFAULT):
    tag = __utiny_type_tag(x)
    if base is _NO_DEFAULT:
        if tag == 2:
            return x
        if tag == 1:
            return 1 if x else 0
        if tag == 3:
            return __utiny_float_to_int(x)
        if tag == 5:
            return _parse_int_str(x, 10)
        if tag == 6:
            return _parse_int_str(_bytes_decode(x), 10)
        raise TypeError("int() argument must be a string, bytes, or real number")
    b = _ctor_int(base)
    if b != 0 and (b < 2 or b > 36):
        raise ValueError("int() base must be >= 2 and <= 36, or 0")
    s = x if tag == 5 else (_bytes_decode(x) if tag == 6 else None)
    if s is None:
        raise TypeError("int() can't convert non-string with explicit base")
    return _parse_int_str(s, b)

def _parse_int_str(raw, base):
    s = _str_strip(raw)
    if len(s) == 0:
        raise ValueError("invalid literal for int()")
    neg = False
    pos = 0
    if s[0] == "-":
        neg = True
        pos = 1
    elif s[0] == "+":
        pos = 1
    rest = s[pos:]
    if base == 0:
        if len(rest) >= 2 and rest[0] == "0" and (rest[1] == "x" or rest[1] == "X"):
            base = 16
            rest = rest[2:]
        elif len(rest) >= 2 and rest[0] == "0" and (rest[1] == "b" or rest[1] == "B"):
            base = 2
            rest = rest[2:]
        elif len(rest) >= 2 and rest[0] == "0" and (rest[1] == "o" or rest[1] == "O"):
            base = 8
            rest = rest[2:]
        else:
            base = 10
    elif base == 16 and len(rest) >= 2 and rest[0] == "0" and (rest[1] == "x" or rest[1] == "X"):
        rest = rest[2:]
    elif base == 2 and len(rest) >= 2 and rest[0] == "0" and (rest[1] == "b" or rest[1] == "B"):
        rest = rest[2:]
    elif base == 8 and len(rest) >= 2 and rest[0] == "0" and (rest[1] == "o" or rest[1] == "O"):
        rest = rest[2:]
    digits_seen = 0
    acc = 0
    i = 0
    n = len(rest)
    while i < n:
        ch = rest[i]
        i += 1
        if ch == "_":
            continue
        cp = __utiny_ord(ch)
        if 48 <= cp <= 57:
            d = cp - 48
        elif 97 <= cp <= 122:
            d = cp - 87
        elif 65 <= cp <= 90:
            d = cp - 55
        else:
            raise ValueError("invalid literal for int()")
        if d >= base:
            raise ValueError("invalid literal for int()")
        acc = acc * base + d
        digits_seen += 1
    if digits_seen == 0:
        raise ValueError("invalid literal for int()")
    return -acc if neg else acc

def _ctor_float(x=0.0):
    tag = __utiny_type_tag(x)
    if tag == 3:
        return x
    if tag == 2:
        return __utiny_int_to_float(x)
    if tag == 1:
        return 1.0 if x else 0.0
    if tag == 5:
        s = _str_strip(x)
        low = _str_lower(s)
        if low == "inf" or low == "+inf" or low == "infinity" or low == "+infinity":
            return 1e308 * 10.0
        if low == "-inf" or low == "-infinity":
            return -1e308 * 10.0
        if low == "nan" or low == "+nan" or low == "-nan":
            big = 1e308 * 10.0
            return big - big
        cleaned = _str_replace(s, "_", "")
        parsed = __utiny_parse_f64(cleaned)
        if not parsed[1]:
            raise ValueError("could not convert string to float: " + repr(s))
        return parsed[0]
    raise TypeError("float() argument must be a string or a real number")

def _ctor_complex(real=0, imag=0):
    if __utiny_type_tag(real) == 4 and imag == 0:
        return real
    return _ctor_float(real) + _ctor_float(imag) * 1j

def _ctor_bytes(x=b"", encoding=None):
    tag = __utiny_type_tag(x)
    if tag == 6:
        return x
    if tag == 5:
        return __utiny_str_to_bytes(x)
    if tag == 2:
        out = b""
        i = 0
        while i < x:
            out = out + b"\x00"
            i += 1
        return out
    out = b""
    for b in x:
        out = out + __utiny_byte_from_int(_ctor_int(b))
    return out

def _ctor_list(iterable=()):
    out = []
    for item in iterable:
        __utiny_list_push(out, item)
    return out

def _ctor_tuple(iterable=()):
    if __utiny_type_tag(iterable) == 7:
        return iterable
    return __utiny_list_to_tuple(_ctor_list(iterable))

def _ctor_dict(*args, **kwargs):
    out = {}
    if len(args) > 1:
        raise TypeError("dict expected at most 1 argument")
    if len(args) == 1:
        src = args[0]
        if __utiny_type_tag(src) == 9:
            __utiny_dict_update(out, src)
        else:
            for pair in src:
                out[pair[0]] = pair[1]
    if len(kwargs) > 0:
        __utiny_dict_update(out, kwargs)
    return out

def _ctor_set(iterable=()):
    out = __utiny_make_empty_set()
    for item in iterable:
        __utiny_set_add(out, item)
    return out

def _ctor_type(x):
    return __utiny_type_of(x)

def _ctor_object():
    return __utiny_make_plain_object()

__utiny_set_ctor("bool", _ctor_bool)
__utiny_set_ctor("int", _ctor_int)
__utiny_set_ctor("float", _ctor_float)
__utiny_set_ctor("complex", _ctor_complex)
__utiny_set_ctor("str", _ctor_str)
__utiny_set_ctor("bytes", _ctor_bytes)
__utiny_set_ctor("list", _ctor_list)
__utiny_set_ctor("tuple", _ctor_tuple)
__utiny_set_ctor("dict", _ctor_dict)
__utiny_set_ctor("set", _ctor_set)
__utiny_set_ctor("type", _ctor_type)
__utiny_set_ctor("object", _ctor_object)

class frozenset:
    def __init__(self, iterable=()):
        s = __utiny_make_empty_set()
        for item in iterable:
            __utiny_set_add(s, item)
        self._set = s

    def __len__(self):
        return __utiny_len(self._set)

    def __bool__(self):
        return __utiny_len(self._set) > 0

    def __contains__(self, item):
        return item in self._set

    def __iter__(self):
        return __utiny_iter(self._set)

    def __or__(self, other):
        o = other._set if isinstance(other, frozenset) else other
        return frozenset(__utiny_set_union(self._set, o))

    def __and__(self, other):
        o = other._set if isinstance(other, frozenset) else other
        return frozenset(__utiny_set_inter(self._set, o))

    def __sub__(self, other):
        o = other._set if isinstance(other, frozenset) else other
        return frozenset(__utiny_set_diff(self._set, o))

    def __xor__(self, other):
        o = other._set if isinstance(other, frozenset) else other
        return frozenset(self._set ^ o)

    def __eq__(self, other):
        if isinstance(other, frozenset):
            return self._set == other._set
        if __utiny_type_tag(other) == 10:
            return self._set == other
        return False

    def isdisjoint(self, other):
        for item in other:
            if item in self._set:
                return False
        return True

    def issubset(self, other):
        for item in self._set:
            if item not in other:
                return False
        return True

    def issuperset(self, other):
        for item in other:
            if item not in self._set:
                return False
        return True

    def union(self, *others):
        res = set(self._set)
        for o in others:
            for x in o:
                __utiny_set_add(res, x)
        return frozenset(res)

    def intersection(self, *others):
        res = set(self._set)
        for o in others:
            res = __utiny_set_inter(res, set(o))
        return frozenset(res)

    def difference(self, *others):
        res = set(self._set)
        for o in others:
            res = __utiny_set_diff(res, set(o))
        return frozenset(res)

    def __repr__(self):
        if len(self._set) == 0:
            return "frozenset()"
        return "frozenset(" + __utiny_repr(self._set) + ")"

class range:
    def __init__(self, *args):
        n = len(args)
        if n == 1:
            self.start = 0
            self.stop = int(args[0])
            self.step = 1
        elif n == 2:
            self.start = int(args[0])
            self.stop = int(args[1])
            self.step = 1
        elif n == 3:
            self.start = int(args[0])
            self.stop = int(args[1])
            self.step = int(args[2])
            if self.step == 0:
                raise ValueError("range() arg 3 must not be zero")
        else:
            raise TypeError("range expected 1 to 3 arguments")

    def __len__(self):
        if self.step > 0:
            if self.start >= self.stop:
                return 0
            return (self.stop - self.start - 1) // self.step + 1
        else:
            if self.start <= self.stop:
                return 0
            return (self.start - self.stop - 1) // (-self.step) + 1

    def __bool__(self):
        return self.__len__() > 0

    def __iter__(self):
        cur = self.start
        step = self.step
        stop = self.stop
        if step > 0:
            while cur < stop:
                yield cur
                cur += step
        else:
            while cur > stop:
                yield cur
                cur += step

    def __getitem__(self, idx):
        length = self.__len__()
        if idx < 0:
            idx += length
        if idx < 0 or idx >= length:
            raise IndexError("range object index out of range")
        return self.start + idx * self.step

    def __contains__(self, val):
        if not isinstance(val, int):
            return False
        if self.step > 0:
            return self.start <= val < self.stop and (val - self.start) % self.step == 0
        return self.stop < val <= self.start and (self.start - val) % (-self.step) == 0

    def __repr__(self):
        if self.step == 1:
            return f"range({self.start}, {self.stop})"
        return f"range({self.start}, {self.stop}, {self.step})"

class slice:
    def __init__(self, *args):
        n = len(args)
        if n == 1:
            self.start = None
            self.stop = args[0]
            self.step = None
        elif n == 2:
            self.start = args[0]
            self.stop = args[1]
            self.step = None
        elif n == 3:
            self.start = args[0]
            self.stop = args[1]
            self.step = args[2]
        else:
            raise TypeError("slice expected 1 to 3 arguments")

def enumerate(iterable, start=0):
    i = start
    for item in iterable:
        yield (i, item)
        i += 1

def zip(*iterables, strict=False):
    if len(iterables) == 0:
        return
    iters = [__utiny_iter(it) for it in iterables]
    while True:
        row = []
        done_count = 0
        for it in iters:
            v = __py_next_or_missing(it)
            if v is _MISSING:
                done_count += 1
            else:
                row.append(v)
        if done_count > 0:
            if strict and done_count != len(iters):
                raise ValueError("zip() argument lengths differ")
            break
        yield __utiny_list_to_tuple(row)

def map(func, *iterables):
    if len(iterables) == 1:
        for item in iterables[0]:
            yield func(item)
    else:
        for args in zip(*iterables):
            yield func(*args)

def filter(func, iterable):
    for item in iterable:
        if func is None:
            if item:
                yield item
        else:
            if func(item):
                yield item

def reversed(seq):
    if hasattr(seq, "__reversed__"):
        for x in seq.__reversed__():
            yield x
        return
    items = list(seq)
    i = len(items) - 1
    while i >= 0:
        yield items[i]
        i -= 1

def sorted(iterable, *, key=None, reverse=False):
    return _merge_sort(list(iterable), key, reverse)

def min(*args, key=None, default=_NO_DEFAULT):
    items = args[0] if len(args) == 1 else args
    it = __utiny_iter(items)
    try:
        best = __utiny_next(it)
    except StopIteration:
        if default is not _NO_DEFAULT:
            return default
        raise ValueError("min() iterable argument is empty")
    best_k = best if key is None else key(best)
    for x in it:
        xk = x if key is None else key(x)
        if xk < best_k:
            best = x
            best_k = xk
    return best

def max(*args, key=None, default=_NO_DEFAULT):
    items = args[0] if len(args) == 1 else args
    it = __utiny_iter(items)
    try:
        best = __utiny_next(it)
    except StopIteration:
        if default is not _NO_DEFAULT:
            return default
        raise ValueError("max() iterable argument is empty")
    best_k = best if key is None else key(best)
    for x in it:
        xk = x if key is None else key(x)
        if xk > best_k:
            best = x
            best_k = xk
    return best

def sum(iterable, start=0):
    total = start
    for x in iterable:
        total = total + x
    return total

def any(iterable):
    for x in iterable:
        if x:
            return True
    return False

def all(iterable):
    for x in iterable:
        if not x:
            return False
    return True

def chr(i):
    v = int(i)
    if v < 0 or v > 0x10FFFF:
        raise ValueError("chr() arg not in range(0x110000)")
    return __utiny_chr(v)

def ord(c):
    if __utiny_type_tag(c) == 6:
        if __utiny_len(c) != 1:
            raise TypeError("ord() expected a character")
        return c[0]
    if __utiny_type_tag(c) != 5 or __utiny_len(c) != 1:
        raise TypeError("ord() expected a character")
    return __utiny_ord(c)

def _int_to_base(n, base, prefix, upper):
    n = int(n)
    neg = n < 0
    if neg:
        n = -n
    if n == 0:
        digits = "0"
    else:
        alpha = "0123456789ABCDEF" if upper else "0123456789abcdef"
        chars = []
        while n > 0:
            chars.append(alpha[n % base])
            n = n // base
        chars.reverse()
        digits = _str_join("", chars)
    return ("-" if neg else "") + prefix + digits

def hex(n):
    return _int_to_base(n, 16, "0x", False)

def bin(n):
    return _int_to_base(n, 2, "0b", False)

def oct(n):
    return _int_to_base(n, 8, "0o", False)

def pow(base, exp, mod=None):
    if mod is None:
        return base ** exp
    m = int(mod)
    if m == 0:
        raise ValueError("pow() 3rd argument cannot be 0")
    b = int(base) % m
    e = int(exp)
    if e < 0:
        raise ValueError("negative exponent not supported with modulus")
    res = 1 % m
    while e > 0:
        if e % 2 == 1:
            res = (res * b) % m
        e = e // 2
        b = (b * b) % m
    return res

def divmod(a, b):
    return (a // b, a % b)

def round(x, ndigits=None):
    if ndigits is None:
        if __utiny_type_tag(x) == 2 or __utiny_type_tag(x) == 1:
            return int(x)
        fx = float(x)
        fl = __utiny_math_floor(fx)
        diff = fx - fl
        if diff > 0.5:
            return int(fl) + 1
        if diff < 0.5:
            return int(fl)
        ifl = int(fl)
        return ifl if ifl % 2 == 0 else ifl + 1
    scale = 10.0 ** float(ndigits)
    return round(float(x) * scale) / scale

def hash(x):
    return __utiny_hash(x)

def id(x):
    return __utiny_id(x)

def callable(x):
    tag = __utiny_type_tag(x)
    if tag == 12:
        return True
    if tag == 11:
        cid = __utiny_obj_class_id(x)
        if cid == 1 or cid == 25 or cid == 26 or cid == 27:
            return True
        return hasattr(x, "__call__")
    return False

def isinstance(obj, cls):
    return __utiny_isinstance(obj, cls)

def issubclass(sub, base):
    return __utiny_issubclass(sub, base)

def getattr(obj, name, default=_NO_DEFAULT):
    if default is _NO_DEFAULT:
        return __utiny_getattr(obj, name)
    try:
        return __utiny_getattr(obj, name)
    except AttributeError:
        return default

def setattr(obj, name, val):
    __utiny_setattr(obj, name, val)
    return None

def hasattr(obj, name):
    return __utiny_hasattr(obj, name)

def delattr(obj, name):
    __utiny_delattr(obj, name)
    return None

def vars(obj):
    return __utiny_obj_attrs(obj)

def dir(obj):
    if __utiny_type_tag(obj) == 11:
        return sorted(list(__utiny_obj_attrs(obj).keys()))
    return []

def format(val, spec=""):
    if len(spec) == 0:
        return __utiny_to_str(val)
    n = len(spec)
    i = 0
    fill = " "
    align = ""
    if n >= 2 and spec[1] in "<>^=":
        fill = spec[0]
        align = spec[1]
        i = 2
    elif n >= 1 and spec[0] in "<>^=":
        align = spec[0]
        i = 1
    sign = ""
    if i < n and spec[i] in "+- ":
        sign = spec[i]
        i += 1
    zero_pad = False
    if i < n and spec[i] == "0":
        zero_pad = True
        if align == "":
            fill = "0"
            align = ">"
        i += 1
    width_str = ""
    while i < n and "0" <= spec[i] <= "9":
        width_str += spec[i]
        i += 1
    width = int(width_str) if len(width_str) > 0 else 0
    grouping = ""
    if i < n and (spec[i] == "," or spec[i] == "_"):
        grouping = spec[i]
        i += 1
    prec = -1
    if i < n and spec[i] == ".":
        i += 1
        pstr = ""
        while i < n and "0" <= spec[i] <= "9":
            pstr += spec[i]
            i += 1
        prec = int(pstr) if len(pstr) > 0 else 0
    ftype = spec[i] if i < n else ""
    if ftype == "f" or ftype == "F":
        p = 6 if prec < 0 else prec
        fv = float(val)
        neg = fv < 0.0
        body = __utiny_format_f64_prec(-fv if neg else fv, p)
        if neg:
            out = "-" + body
        elif sign == "+":
            out = "+" + body
        elif sign == " ":
            out = " " + body
        else:
            out = body
    elif ftype == "d":
        iv = int(val)
        neg = iv < 0
        body = __utiny_to_str(-iv if neg else iv)
        if grouping != "":
            body = _insert_grouping(body, grouping)
        if neg:
            out = "-" + body
        elif sign == "+":
            out = "+" + body
        elif sign == " ":
            out = " " + body
        else:
            out = body
    elif ftype == "x":
        out = _int_to_base(int(val), 16, "", False)
    elif ftype == "X":
        out = _int_to_base(int(val), 16, "", True)
    elif ftype == "b":
        out = _int_to_base(int(val), 2, "", False)
    elif ftype == "o":
        out = _int_to_base(int(val), 8, "", False)
    elif ftype == "s" or ftype == "":
        out = __utiny_to_str(val)
        if prec >= 0 and len(out) > prec:
            out = out[:prec]
    else:
        out = __utiny_to_str(val)
    if width > len(out):
        pad = fill * (width - len(out))
        if align == "<" or (align == "" and __utiny_type_tag(val) == 5):
            out = out + pad
        elif align == "^":
            lp = (width - len(out)) // 2
            rp = width - len(out) - lp
            out = (fill * lp) + out + (fill * rp)
        else:
            if zero_pad and len(out) > 0 and out[0] in "+- ":
                out = out[0] + pad + out[1:]
            else:
                out = pad + out
    return out

def _insert_grouping(digits, sep):
    out = []
    n = len(digits)
    i = 0
    while i < n:
        if i > 0 and (n - i) % 3 == 0:
            out.append(sep)
        out.append(digits[i])
        i += 1
    return _str_join("", out)

def property(fget=None, fset=None, fdel=None):
    return __utiny_make_property(fget, fset, fdel)

def staticmethod(fn):
    return __utiny_make_staticmethod(fn)

def classmethod(fn):
    return __utiny_make_classmethod(fn)

def super(cls, obj):
    return __utiny_make_super(cls, obj)

def _str_join(self, iterable):
    out = ""
    first = True
    if __utiny_type_tag(iterable) == 8 or __utiny_type_tag(iterable) == 7:
        # list/tuple fast path: indexed walk avoids the iterator protocol.
        n = __utiny_raw_len(iterable)
        i = 0
        while i < n:
            item = __utiny_raw_getitem(iterable, i)
            if __utiny_type_tag(item) != 5:
                raise TypeError("sequence item: expected str instance")
            if not first:
                out = out + self
            out = out + item
            first = False
            i += 1
        return out
    for item in iterable:
        if __utiny_type_tag(item) != 5:
            raise TypeError("sequence item: expected str instance")
        if not first:
            out = out + self
        out = out + item
        first = False
    return out

def _str_startswith(self, prefix, start=0, end=None):
    n = len(self)
    s = start if start >= 0 else max(0, n + start)
    e = n if end is None else (end if end >= 0 else max(0, n + end))
    if isinstance(prefix, tuple):
        for p in prefix:
            if _str_startswith(self, p, s, e):
                return True
        return False
    plen = len(prefix)
    if s + plen > e:
        return False
    return self[s:s + plen] == prefix

def _str_endswith(self, suffix, start=0, end=None):
    n = len(self)
    s = start if start >= 0 else max(0, n + start)
    e = n if end is None else (end if end >= 0 else max(0, n + end))
    if isinstance(suffix, tuple):
        for p in suffix:
            if _str_endswith(self, p, s, e):
                return True
        return False
    plen = len(suffix)
    if e - plen < s:
        return False
    return self[e - plen:e] == suffix

def _str_find(self, sub, start=0, end=None):
    n = len(self)
    s = start if start >= 0 else max(0, n + start)
    e = n if end is None else min(n, end if end >= 0 else max(0, n + end))
    slen = len(sub)
    if slen == 0:
        return s if s <= e else -1
    i = s
    limit = e - slen
    while i <= limit:
        if self[i:i + slen] == sub:
            return i
        i += 1
    return -1

def _str_rfind(self, sub, start=0, end=None):
    n = len(self)
    s = start if start >= 0 else max(0, n + start)
    e = n if end is None else min(n, end if end >= 0 else max(0, n + end))
    slen = len(sub)
    if slen == 0:
        return e if e >= s else -1
    i = e - slen
    while i >= s:
        if self[i:i + slen] == sub:
            return i
        i -= 1
    return -1

def _str_index(self, sub, start=0, end=None):
    pos = _str_find(self, sub, start, end)
    if pos < 0:
        raise ValueError("substring not found")
    return pos

def _str_rindex(self, sub, start=0, end=None):
    pos = _str_rfind(self, sub, start, end)
    if pos < 0:
        raise ValueError("substring not found")
    return pos

def _str_count(self, sub, start=0, end=None):
    n = len(self)
    s = start if start >= 0 else max(0, n + start)
    e = n if end is None else min(n, end if end >= 0 else max(0, n + end))
    slen = len(sub)
    if slen == 0:
        return max(0, e - s + 1)
    cnt = 0
    pos = s
    while pos <= e - slen:
        found = _str_find(self, sub, pos, e)
        if found < 0:
            break
        cnt += 1
        pos = found + slen
    return cnt

def _str_replace(self, old, new, count=-1):
    if len(old) == 0:
        out = [new]
        done = 0
        for ch in self:
            out.append(ch)
            if count < 0 or done < count:
                out.append(new)
                done += 1
        return _str_join("", out)
    out = []
    pos = 0
    n = len(self)
    olen = len(old)
    done = 0
    while pos <= n:
        if count >= 0 and done >= count:
            break
        found = _str_find(self, old, pos, n)
        if found < 0:
            break
        out.append(self[pos:found])
        out.append(new)
        pos = found + olen
        done += 1
    out.append(self[pos:])
    return _str_join("", out)

def _str_split(self, sep=None, maxsplit=-1):
    out = []
    n = len(self)
    if sep is None:
        ws = " \t\n\r\f\v"
        i = 0
        splits = 0
        while i < n:
            while i < n and self[i] in ws:
                i += 1
            if i >= n:
                break
            if maxsplit >= 0 and splits >= maxsplit:
                out.append(self[i:])
                break
            start = i
            while i < n and self[i] not in ws:
                i += 1
            out.append(self[start:i])
            splits += 1
        return out
    if len(sep) == 0:
        raise ValueError("empty separator")
    pos = 0
    slen = len(sep)
    splits = 0
    while True:
        if maxsplit >= 0 and splits >= maxsplit:
            out.append(self[pos:])
            break
        found = _str_find(self, sep, pos, n)
        if found < 0:
            out.append(self[pos:])
            break
        out.append(self[pos:found])
        pos = found + slen
        splits += 1
    return out

def _str_splitlines(self, keepends=False):
    out = []
    i = 0
    n = len(self)
    start = 0
    while i < n:
        ch = self[i]
        if ch == "\r" or ch == "\n":
            end_i = i + 2 if (ch == "\r" and i + 1 < n and self[i + 1] == "\n") else i + 1
            out.append(self[start:end_i] if keepends else self[start:i])
            i = end_i
            start = i
        else:
            i += 1
    if start < n:
        out.append(self[start:])
    return out

def _str_lstrip(self, chars=None):
    cs = " \t\n\r\f\v" if chars is None else chars
    i = 0
    n = len(self)
    while i < n and self[i] in cs:
        i += 1
    return self[i:]

def _str_rstrip(self, chars=None):
    cs = " \t\n\r\f\v" if chars is None else chars
    j = len(self)
    while j > 0 and self[j - 1] in cs:
        j -= 1
    return self[:j]

def _str_strip(self, chars=None):
    return _str_rstrip(_str_lstrip(self, chars), chars)

def _str_lower(self):
    out = []
    for ch in self:
        cp = __utiny_ord(ch)
        if 65 <= cp <= 90:
            __utiny_list_push(out, __utiny_chr(cp + 32))
        else:
            __utiny_list_push(out, ch)
    return _str_join("", out)

def _str_upper(self):
    out = []
    for ch in self:
        cp = __utiny_ord(ch)
        if 97 <= cp <= 122:
            __utiny_list_push(out, __utiny_chr(cp - 32))
        else:
            __utiny_list_push(out, ch)
    return _str_join("", out)

def _str_isdigit(self):
    if len(self) == 0:
        return False
    for ch in self:
        cp = __utiny_ord(ch)
        if not (48 <= cp <= 57):
            return False
    return True

def _str_isalpha(self):
    if len(self) == 0:
        return False
    for ch in self:
        cp = __utiny_ord(ch)
        if not ((65 <= cp <= 90) or (97 <= cp <= 122)):
            return False
    return True

def _str_isalnum(self):
    if len(self) == 0:
        return False
    for ch in self:
        cp = __utiny_ord(ch)
        if not ((48 <= cp <= 57) or (65 <= cp <= 90) or (97 <= cp <= 122)):
            return False
    return True

def _str_isspace(self):
    if len(self) == 0:
        return False
    for ch in self:
        if ch not in " \t\n\r\f\v":
            return False
    return True

def _str_ljust(self, width, fillchar=" "):
    if len(self) >= width:
        return self
    return self + fillchar * (width - len(self))

def _str_rjust(self, width, fillchar=" "):
    if len(self) >= width:
        return self
    return fillchar * (width - len(self)) + self

def _str_zfill(self, width):
    if len(self) >= width:
        return self
    if len(self) > 0 and (self[0] == "+" or self[0] == "-"):
        return self[0] + "0" * (width - len(self)) + self[1:]
    return "0" * (width - len(self)) + self

def _str_removeprefix(self, prefix):
    if _str_startswith(self, prefix):
        return self[len(prefix):]
    return self

def _str_removesuffix(self, suffix):
    if len(suffix) > 0 and _str_endswith(self, suffix):
        return self[:len(self) - len(suffix)]
    return self

def _str_encode(self, encoding="utf-8"):
    return __utiny_str_to_bytes(self)

def _bytes_decode(self, encoding="utf-8"):
    return __utiny_bytes_to_str(self)

def _list_append(self, x):
    __utiny_list_push(self, x)
    return None

def _list_extend(self, iterable):
    for item in iterable:
        __utiny_list_push(self, item)
    return None

def _list_pop(self, idx=-1):
    n = __utiny_raw_len(self)
    if n == 0:
        raise IndexError("pop from empty list")
    if idx < 0:
        idx += n
    if idx < 0 or idx >= n:
        raise IndexError("pop index out of range")
    if idx == n - 1:
        return __utiny_list_pop(self)
    val = self[idx]
    del self[idx]
    return val

def _list_insert(self, idx, x):
    __utiny_list_insert(self, int(idx), x)
    return None

def _list_remove(self, x):
    __utiny_list_remove(self, x)
    return None

def _list_reverse(self):
    __utiny_list_reverse(self)
    return None

def _list_sort(self, *, key=None, reverse=False):
    res = _merge_sort(self, key, reverse)
    self[:] = res
    return None

def _list_copy(self):
    return list(self)

def _list_clear(self):
    self[:] = []
    return None

def _list_index(self, x, start=0, end=None):
    n = len(self)
    s = start if start >= 0 else max(0, n + start)
    e = n if end is None else min(n, end if end >= 0 else max(0, n + end))
    i = s
    while i < e:
        if self[i] == x:
            return i
        i += 1
    raise ValueError("x is not in list")

def _list_count(self, x):
    c = 0
    for item in self:
        if item == x:
            c += 1
    return c

def _dict_keys(self):
    return __utiny_dict_keys(self)

def _dict_values(self):
    return __utiny_dict_values(self)

def _dict_items(self):
    return __utiny_dict_items(self)

def _dict_get(self, key, default=None):
    return __utiny_dict_get(self, key, default)

def _dict_pop(self, key, default=_NO_DEFAULT):
    if key in self:
        return __utiny_dict_pop(self, key, None)
    if default is _NO_DEFAULT:
        raise KeyError(key)
    return default

def _dict_setdefault(self, key, default=None):
    if key in self:
        return self[key]
    self[key] = default
    return default

def _dict_update(self, other=None, **kwargs):
    if other is not None:
        if __utiny_type_tag(other) == 9:
            __utiny_dict_update(self, other)
        else:
            for k, v in other:
                self[k] = v
    if len(kwargs) > 0:
        __utiny_dict_update(self, kwargs)
    return None

def _dict_copy(self):
    out = {}
    __utiny_dict_update(out, self)
    return out

def _dict_clear(self):
    for k in __utiny_dict_keys(self):
        del self[k]
    return None

def _set_add(self, x):
    __utiny_set_add(self, x)
    return None

def _set_discard(self, x):
    __utiny_set_discard(self, x)
    return None

def _set_remove(self, x):
    if x not in self:
        raise KeyError(x)
    __utiny_set_discard(self, x)
    return None

def _set_clear(self):
    for x in list(self):
        __utiny_set_discard(self, x)
    return None

def _set_copy(self):
    return set(self)

def _set_update(self, *others):
    for o in others:
        for x in o:
            __utiny_set_add(self, x)
    return None

def _set_union(self, *others):
    res = set(self)
    for o in others:
        for x in o:
            __utiny_set_add(res, x)
    return res

def _set_intersection(self, *others):
    res = set(self)
    for o in others:
        res = __utiny_set_inter(res, set(o))
    return res

def _set_difference(self, *others):
    res = set(self)
    for o in others:
        res = __utiny_set_diff(res, set(o))
    return res

def _set_isdisjoint(self, other):
    for item in other:
        if item in self:
            return False
    return True

def _set_issubset(self, other):
    for item in self:
        if item not in other:
            return False
    return True

def _set_issuperset(self, other):
    for item in other:
        if item not in self:
            return False
    return True

def _int_bit_length(self):
    n = -self if self < 0 else self
    bits = 0
    while n > 0:
        n = n >> 1
        bits += 1
    return bits

def _int_bit_count(self):
    n = -self if self < 0 else self
    c = 0
    while n > 0:
        c += n & 1
        n = n >> 1
    return c

def _tuple_index(self, x):
    i = 0
    n = len(self)
    while i < n:
        if self[i] == x:
            return i
        i += 1
    raise ValueError("tuple.index(x): x not in tuple")

def _tuple_count(self, x):
    c = 0
    for item in self:
        if item == x:
            c += 1
    return c

__utiny_reg_methods(2, {
    "bit_length": _int_bit_length,
    "bit_count": _int_bit_count,
})
__utiny_reg_methods(5, {
    "join": _str_join,
    "startswith": _str_startswith,
    "endswith": _str_endswith,
    "find": _str_find,
    "rfind": _str_rfind,
    "index": _str_index,
    "rindex": _str_rindex,
    "count": _str_count,
    "replace": _str_replace,
    "split": _str_split,
    "splitlines": _str_splitlines,
    "lstrip": _str_lstrip,
    "rstrip": _str_rstrip,
    "strip": _str_strip,
    "lower": _str_lower,
    "upper": _str_upper,
    "isdigit": _str_isdigit,
    "isalpha": _str_isalpha,
    "isalnum": _str_isalnum,
    "isspace": _str_isspace,
    "ljust": _str_ljust,
    "rjust": _str_rjust,
    "zfill": _str_zfill,
    "removeprefix": _str_removeprefix,
    "removesuffix": _str_removesuffix,
    "encode": _str_encode,
})
__utiny_reg_methods(6, {
    "decode": _bytes_decode,
})
__utiny_reg_methods(7, {
    "index": _tuple_index,
    "count": _tuple_count,
})
__utiny_reg_methods(8, {
    "append": _list_append,
    "extend": _list_extend,
    "pop": _list_pop,
    "insert": _list_insert,
    "remove": _list_remove,
    "reverse": _list_reverse,
    "sort": _list_sort,
    "copy": _list_copy,
    "clear": _list_clear,
    "index": _list_index,
    "count": _list_count,
})
__utiny_reg_methods(9, {
    "keys": _dict_keys,
    "values": _dict_values,
    "items": _dict_items,
    "get": _dict_get,
    "pop": _dict_pop,
    "setdefault": _dict_setdefault,
    "update": _dict_update,
    "copy": _dict_copy,
    "clear": _dict_clear,
})
__utiny_reg_methods(10, {
    "add": _set_add,
    "discard": _set_discard,
    "remove": _set_remove,
    "clear": _set_clear,
    "copy": _set_copy,
    "update": _set_update,
    "union": _set_union,
    "intersection": _set_intersection,
    "difference": _set_difference,
    "isdisjoint": _set_isdisjoint,
    "issubset": _set_issubset,
    "issuperset": _set_issuperset,
})
