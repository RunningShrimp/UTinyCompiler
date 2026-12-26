//! Deterministic offline virtual Python 3.12+ standard library (`SPEC-PY-001 AC-PY-08`).
//!
//! Provides pure-compute implementations of `math`, `itertools`, `functools`, `collections`,
//! `collections.abc`, `json`, `re`, `dataclasses`, `typing`, `operator`, `heapq`, `bisect`,
//! `string`, `copy`, `sys`, `types`, `warnings`, `abc`, `datetime`, and `__future__`.
//! Zero host IO, zero wall clock, zero network, zero C extensions.

use utiny_base::source::digest_bytes;

// --- py_std_codecs ---
// Deterministic virtual `py3/0.1` standard library source for the `codecs` module (FIX-10, SPEC-PY-001 AC-PY-08).
const PY_STD_CODECS: &str = r##"class CodecInfo:
    def __init__(self, name):
        self.name = name

def lookup(encoding):
    return CodecInfo(encoding)

def register(codec):
    return None

def encode(obj, encoding="utf-8", errors="strict"):
    return obj.encode(encoding, errors)

def decode(obj, encoding="utf-8", errors="strict"):
    return obj.decode(encoding, errors)

BOM_UTF8 = b"\xef\xbb\xbf"
BOM_UTF16_LE = b"\xff\xfe"
BOM_UTF16_BE = b"\xfe\xff"
"##;

// --- py_std_contextlib ---
// Deterministic virtual `py3/0.1` standard library source for the `contextlib` module (FIX-10, SPEC-PY-001 AC-PY-08).
const PY_STD_CONTEXTLIB: &str = r##"class AbstractContextManager:
    def __enter__(self):
        return self

    def __exit__(self, exc_type, exc_value, traceback):
        return False

class contextmanager(AbstractContextManager):
    def __init__(self, func):
        self.func = func

    def __call__(self, *args, **kwargs):
        return self.func(*args, **kwargs)

class closing(AbstractContextManager):
    def __init__(self, thing):
        self.thing = thing

    def __enter__(self):
        return self.thing

class suppress(AbstractContextManager):
    def __init__(self, *exceptions):
        self.exceptions = exceptions

class ExitStack(AbstractContextManager):
    def __init__(self):
        self._stack = []

    def enter_context(self, cm):
        value = cm.__enter__()
        self._stack.append(cm)
        return value

    def callback(self, func, *args, **kwargs):
        self._stack.append(func)
        return func

    def pop_all(self):
        items = self._stack
        self._stack = []
        return items

    def close(self):
        self._stack = []

    def __exit__(self, exc_type, exc_value, traceback):
        self.close()
        return False
"##;

// --- py_std_dataclasses ---
const PY_STD_DATACLASSES: &str = r##"class FrozenInstanceError(AttributeError):
    pass

class _MissingType:
    pass

MISSING = _MissingType()

class Field:
    def __init__(self, default=MISSING, default_factory=MISSING, init=True, repr=True, compare=True):
        self.name = ""
        self.default = default
        self.default_factory = default_factory
        self.init = init
        self.repr = repr
        self.compare = compare

def field(*, default=MISSING, default_factory=MISSING, init=True, repr=True, compare=True):
    return Field(default=default, default_factory=default_factory, init=init, repr=repr, compare=compare)

def dataclass(cls=None, *, init=True, repr=True, eq=True, order=False, frozen=False):
    def wrap(target_cls):
        anns = getattr(target_cls, "__annotations__", {})
        dc_fields = []
        for fname in anns.keys():
            if hasattr(target_cls, fname):
                raw = getattr(target_cls, fname)
                if isinstance(raw, Field):
                    fobj = raw
                    fobj.name = fname
                else:
                    fobj = Field(default=raw)
                    fobj.name = fname
            else:
                fobj = Field()
                fobj.name = fname
            dc_fields.append(fobj)

        setattr(target_cls, "__dataclass_fields__", dc_fields)
        if frozen:
            setattr(target_cls, "__frozen__", True)

        if init:
            def __init__(self, *args, **kwargs):
                if frozen:
                    __utiny_obj_set_raw(self, "__dc_initing__", True)
                i = 0
                for fobj in dc_fields:
                    if not fobj.init:
                        continue
                    fname = fobj.name
                    if i < len(args):
                        val = args[i]
                        i += 1
                    elif fname in kwargs:
                        val = kwargs[fname]
                    elif fobj.default is not MISSING:
                        val = fobj.default
                    elif fobj.default_factory is not MISSING:
                        val = fobj.default_factory()
                    else:
                        raise TypeError(f"missing required dataclass field {fname!r}")
                    __utiny_obj_set_raw(self, fname, val)
                if frozen:
                    __utiny_obj_set_raw(self, "__dc_initing__", False)
            setattr(target_cls, "__init__", __init__)

        if repr:
            def __repr__(self):
                cname = getattr(target_cls, "__name__", "DataClass")
                parts = []
                for fobj in dc_fields:
                    if fobj.repr:
                        parts.append(f"{fobj.name}={getattr(self, fobj.name)!r}")
                return f"{cname}(" + ", ".join(parts) + ")"
            setattr(target_cls, "__repr__", __repr__)

        def _cmp_tuple(inst):
            return tuple([getattr(inst, f.name) for f in dc_fields if f.compare])

        if eq:
            def __eq__(self, other):
                if not isinstance(other, target_cls):
                    return False
                return _cmp_tuple(self) == _cmp_tuple(other)
            setattr(target_cls, "__eq__", __eq__)

        if order:
            def __lt__(self, other):
                return _cmp_tuple(self) < _cmp_tuple(other)
            def __le__(self, other):
                return _cmp_tuple(self) <= _cmp_tuple(other)
            def __gt__(self, other):
                return _cmp_tuple(self) > _cmp_tuple(other)
            def __ge__(self, other):
                return _cmp_tuple(self) >= _cmp_tuple(other)
            setattr(target_cls, "__lt__", __lt__)
            setattr(target_cls, "__le__", __le__)
            setattr(target_cls, "__gt__", __gt__)
            setattr(target_cls, "__ge__", __ge__)

        return target_cls

    if cls is None:
        return wrap
    return wrap(cls)

def is_dataclass(obj):
    return hasattr(obj, "__dataclass_fields__") or hasattr(type(obj), "__dataclass_fields__")

def fields(cls_or_inst):
    if hasattr(cls_or_inst, "__dataclass_fields__"):
        return tuple(getattr(cls_or_inst, "__dataclass_fields__"))
    return tuple(getattr(type(cls_or_inst), "__dataclass_fields__"))

def _asdict_inner(obj):
    if is_dataclass(obj):
        res = {}
        for fobj in fields(obj):
            res[fobj.name] = _asdict_inner(getattr(obj, fobj.name))
        return res
    if isinstance(obj, list):
        return [_asdict_inner(v) for v in obj]
    if isinstance(obj, tuple):
        return tuple([_asdict_inner(v) for v in obj])
    if isinstance(obj, dict):
        return {_asdict_inner(k): _asdict_inner(v) for k, v in obj.items()}
    return obj

def asdict(obj):
    return _asdict_inner(obj)

def _astuple_inner(obj):
    if is_dataclass(obj):
        return tuple([_astuple_inner(getattr(obj, fobj.name)) for fobj in fields(obj)])
    if isinstance(obj, list):
        return [_astuple_inner(v) for v in obj]
    if isinstance(obj, tuple):
        return tuple([_astuple_inner(v) for v in obj])
    if isinstance(obj, dict):
        return {_astuple_inner(k): _astuple_inner(v) for k, v in obj.items()}
    return obj

def astuple(obj):
    return _astuple_inner(obj)

def replace(obj, **changes):
    d = {}
    for fobj in fields(obj):
        d[fobj.name] = changes[fobj.name] if fobj.name in changes else getattr(obj, fobj.name)
    return type(obj)(**d)
"##;

const PY_STD_TYPING: &str = r##"class _TypingForm:
    def __init__(self, name):
        self._name = name
    def __getitem__(self, item):
        return self
    def __or__(self, other):
        return self
    def __repr__(self):
        return f"typing.{self._name}"

class Generic:
    def __getitem__(self, item):
        return self

class Protocol:
    def __getitem__(self, item):
        return self

Any = _TypingForm("Any")
Optional = _TypingForm("Optional")
Union = _TypingForm("Union")
List = _TypingForm("List")
Dict = _TypingForm("Dict")
Tuple = _TypingForm("Tuple")
Set = _TypingForm("Set")
FrozenSet = _TypingForm("FrozenSet")
Sequence = _TypingForm("Sequence")
Mapping = _TypingForm("Mapping")
MutableMapping = _TypingForm("MutableMapping")
MutableSequence = _TypingForm("MutableSequence")
Iterable = _TypingForm("Iterable")
Iterator = _TypingForm("Iterator")
Generator = _TypingForm("Generator")
Callable = _TypingForm("Callable")
Final = _TypingForm("Final")
Literal = _TypingForm("Literal")
ClassVar = _TypingForm("ClassVar")
Annotated = _TypingForm("Annotated")
IO = _TypingForm("IO")
TextIO = _TypingForm("TextIO")
BinaryIO = _TypingForm("BinaryIO")
Type = _TypingForm("Type")
Self = _TypingForm("Self")
Never = _TypingForm("Never")
NoReturn = _TypingForm("NoReturn")
NamedTuple = _TypingForm("NamedTuple")

def TypeVar(name, *constraints, bound=None):
    return _TypingForm(name)

def cast(typ, val):
    return val

def overload(fn):
    return fn

TYPE_CHECKING = False
"##;

// --- py_std_functools ---
const PY_STD_FUNCTOOLS: &str = r##"_SENTINEL = object()

def reduce(func, iterable, initializer=_SENTINEL):
    it = iter(iterable)
    if initializer is _SENTINEL:
        try:
            value = next(it)
        except StopIteration:
            raise TypeError("reduce() of empty iterable with no initial value")
    else:
        value = initializer
    for elem in it:
        value = func(value, elem)
    return value

class partial:
    def __init__(self, func, *args, **keywords):
        self.func = func
        self.args = args
        self.keywords = keywords

    def __call__(self, *args, **keywords):
        merged = dict(self.keywords)
        merged.update(keywords)
        return self.func(*self.args, *args, **merged)

def lru_cache(maxsize=128, typed=False):
    def decorating(user_fn):
        cache_dict = {}
        order = []
        limit = maxsize if not callable(maxsize) else 128

        def wrapper(*args, **kwargs):
            if kwargs:
                kw_items = tuple(sorted(list(kwargs.items())))
                key = (args, kw_items)
            else:
                key = args
            if __utiny_raw_contains(key, cache_dict):
                return __utiny_raw_getitem(cache_dict, key)
            res = user_fn(*args, **kwargs)
            if limit is None or limit > 0:
                if limit is not None and len(order) >= limit:
                    oldest = order.pop(0)
                    if __utiny_raw_contains(oldest, cache_dict):
                        __utiny_raw_delitem(cache_dict, oldest)
                __utiny_raw_setitem(cache_dict, key, res)
                order.append(key)
            return res

        return wrapper

    if callable(maxsize):
        return decorating(maxsize)
    return decorating

def cache(user_function):
    return lru_cache(maxsize=None)(user_function)

def wraps(wrapped):
    def deco(wrapper):
        return wrapper
    return deco

def cmp_to_key(mycmp):
    class K:
        def __init__(self, obj):
            self.obj = obj
        def __lt__(self, other):
            return mycmp(self.obj, other.obj) < 0
        def __gt__(self, other):
            return mycmp(self.obj, other.obj) > 0
        def __eq__(self, other):
            return mycmp(self.obj, other.obj) == 0
        def __le__(self, other):
            return mycmp(self.obj, other.obj) <= 0
        def __ge__(self, other):
            return mycmp(self.obj, other.obj) >= 0
    return K

def total_ordering(cls):
    return cls
"##;

const PY_STD_COLLECTIONS_ABC: &str = r##"class Iterable:
    pass
class Iterator(Iterable):
    pass
class Sequence(Iterable):
    pass
class MutableSequence(Sequence):
    pass
class Mapping(Iterable):
    pass
class MutableMapping(Mapping):
    pass
class Set(Iterable):
    pass
class MutableSet(Set):
    pass
class Callable:
    pass
class Collection(Iterable):
    pass
class Container:
    pass
class Hashable:
    pass
class Sized:
    pass
"##;

const PY_STD_COLLECTIONS: &str = include_str!("../resources/py_std_collections.py");

// --- py_std_hashlib ---
// Deterministic virtual `py3/0.1` standard library source for the `hashlib` module (FIX-10, SPEC-PY-001 AC-PY-08).
const PY_STD_HASHLIB: &str = r##"# Deterministic py3/0.1 has no hashing primitives, so hashlib exposes its
# real API surface while every algorithm invocation fails honestly.
class _Hash:
    def __init__(self, name):
        self.name = name

    def update(self, data):
        raise ValueError("hashlib algorithms are unavailable in the deterministic py3/0.1 profile")

    def digest(self):
        raise ValueError("hashlib algorithms are unavailable in the deterministic py3/0.1 profile")

    def hexdigest(self):
        raise ValueError("hashlib algorithms are unavailable in the deterministic py3/0.1 profile")

def _new_hash(name, data):
    return _Hash(name)

def new(name, data=b""):
    return _new_hash(name, data)

def md5(data=b""):
    return _new_hash("md5", data)

def sha1(data=b""):
    return _new_hash("sha1", data)

def sha224(data=b""):
    return _new_hash("sha224", data)

def sha256(data=b""):
    return _new_hash("sha256", data)

def sha384(data=b""):
    return _new_hash("sha384", data)

def sha512(data=b""):
    return _new_hash("sha512", data)
"##;

// --- py_std_heapq ---
const PY_STD_HEAPQ: &str = r##"def _siftdown(heap, startpos, pos):
    newitem = heap[pos]
    while pos > startpos:
        parentpos = (pos - 1) >> 1
        parent = heap[parentpos]
        if newitem < parent:
            heap[pos] = parent
            pos = parentpos
            continue
        break
    heap[pos] = newitem

def _siftup(heap, pos):
    endpos = len(heap)
    startpos = pos
    newitem = heap[pos]
    childpos = 2 * pos + 1
    while childpos < endpos:
        rightpos = childpos + 1
        if rightpos < endpos and not heap[childpos] < heap[rightpos]:
            childpos = rightpos
        heap[pos] = heap[childpos]
        pos = childpos
        childpos = 2 * pos + 1
    heap[pos] = newitem
    _siftdown(heap, startpos, pos)

def heappush(heap, item):
    heap.append(item)
    _siftdown(heap, 0, len(heap) - 1)

def heappop(heap):
    lastelt = heap.pop()
    if heap:
        returnitem = heap[0]
        heap[0] = lastelt
        _siftup(heap, 0)
        return returnitem
    return lastelt

def heapify(x):
    n = len(x)
    i = n // 2 - 1
    while i >= 0:
        _siftup(x, i)
        i -= 1

def heappushpop(heap, item):
    if heap and heap[0] < item:
        item, heap[0] = heap[0], item
        _siftup(heap, 0)
    return item

def heapreplace(heap, item):
    returnitem = heap[0]
    heap[0] = item
    _siftup(heap, 0)
    return returnitem

def nlargest(n, iterable, key=None):
    items = sorted(list(iterable), key=key, reverse=True)
    return items[:n]

def nsmallest(n, iterable, key=None):
    items = sorted(list(iterable), key=key)
    return items[:n]

def merge(*iterables, key=None, reverse=False):
    all_items = []
    for it in iterables:
        for item in it:
            all_items.append(item)
    all_items.sort(key=key, reverse=reverse)
    for item in all_items:
        yield item
"##;

const PY_STD_BISECT: &str = r##"def bisect_left(a, x, lo=0, hi=None, *, key=None):
    if lo < 0:
        raise ValueError("lo must be non-negative")
    if hi is None:
        hi = len(a)
    while lo < hi:
        mid = (lo + hi) // 2
        val = a[mid] if key is None else key(a[mid])
        if val < x:
            lo = mid + 1
        else:
            hi = mid
    return lo

def bisect_right(a, x, lo=0, hi=None, *, key=None):
    if lo < 0:
        raise ValueError("lo must be non-negative")
    if hi is None:
        hi = len(a)
    while lo < hi:
        mid = (lo + hi) // 2
        val = a[mid] if key is None else key(a[mid])
        if x < val:
            hi = mid
        else:
            lo = mid + 1
    return lo

bisect = bisect_right

def insort_left(a, x, lo=0, hi=None, *, key=None):
    kx = x if key is None else key(x)
    pos = bisect_left(a, kx, lo, hi, key=key)
    a.insert(pos, x)

def insort_right(a, x, lo=0, hi=None, *, key=None):
    kx = x if key is None else key(x)
    pos = bisect_right(a, kx, lo, hi, key=key)
    a.insert(pos, x)

insort = insort_right
"##;

const PY_STD_STRING: &str = r##"ascii_lowercase = "abcdefghijklmnopqrstuvwxyz"
ascii_uppercase = "ABCDEFGHIJKLMNOPQRSTUVWXYZ"
ascii_letters = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ"
digits = "0123456789"
hexdigits = "0123456789abcdefABCDEF"
octdigits = "01234567"
punctuation = "!\"#$%&'()*+,-./:;<=>?@[\\]^_`{|}~"
whitespace = " \t\n\r\x0b\x0c"
printable = digits + ascii_letters + punctuation + whitespace

def capwords(s, sep=None):
    parts = s.split(sep)
    out = []
    for p in parts:
        if len(p) == 0:
            out.append("")
        else:
            out.append(p[0].upper() + p[1:].lower())
    return (" " if sep is None else sep).join(out)
"##;

const PY_STD_COPY: &str = r##"def copy(x):
    if isinstance(x, list):
        return list(x)
    if isinstance(x, dict):
        return dict(x)
    if isinstance(x, set):
        return set(x)
    return x

def deepcopy(x):
    if isinstance(x, list):
        return [deepcopy(v) for v in x]
    if isinstance(x, tuple):
        return tuple([deepcopy(v) for v in x])
    if isinstance(x, dict):
        return {deepcopy(k): deepcopy(v) for k, v in x.items()}
    if isinstance(x, set):
        return {deepcopy(v) for v in x}
    return x
"##;

const PY_STD_DATETIME: &str = r##"class tzinfo:
    pass

class timedelta:
    def __init__(self, days=0, seconds=0, microseconds=0, milliseconds=0, minutes=0, hours=0, weeks=0):
        self.days = days + weeks * 7
        self.seconds = seconds + minutes * 60 + hours * 3600
        self.microseconds = microseconds + milliseconds * 1000

    def __eq__(self, other):
        if isinstance(other, timedelta):
            return (self.days, self.seconds, self.microseconds) == (other.days, other.seconds, other.microseconds)
        return False

class timezone(tzinfo):
    def __init__(self, offset):
        self._offset = offset

timezone.utc = timezone(timedelta(0))

class date:
    def __init__(self, year, month, day):
        if month < 1 or month > 12 or day < 1 or day > 31:
            raise ValueError("invalid date")
        self.year = year
        self.month = month
        self.day = day

    def __eq__(self, other):
        if isinstance(other, date):
            return (self.year, self.month, self.day) == (other.year, other.month, other.day)
        return False

    def __repr__(self):
        return f"datetime.date({self.year}, {self.month}, {self.day})"

class time:
    def __init__(self, hour=0, minute=0, second=0, microsecond=0, tzinfo=None):
        self.hour = hour
        self.minute = minute
        self.second = second
        self.microsecond = microsecond
        self.tzinfo = tzinfo

    def __eq__(self, other):
        if isinstance(other, time):
            return (self.hour, self.minute, self.second, self.microsecond) == (other.hour, other.minute, other.second, other.microsecond)
        return False

class datetime(date):
    def __init__(self, year, month, day, hour=0, minute=0, second=0, microsecond=0, tzinfo=None):
        super().__init__(year, month, day)
        self.hour = hour
        self.minute = minute
        self.second = second
        self.microsecond = microsecond
        self.tzinfo = tzinfo

    def __eq__(self, other):
        if isinstance(other, datetime):
            return (self.year, self.month, self.day, self.hour, self.minute, self.second, self.microsecond) == (other.year, other.month, other.day, other.hour, other.minute, other.second, other.microsecond)
        return False
"##;

pub const PY_BUILTINS_RUNTIME: &str = include_str!("../resources/py_builtins_runtime.py");

// --- py_std_itertools ---
const PY_STD_ITERTOOLS: &str = r##"class _ChainType:
    def __call__(self, *iterables):
        for it in iterables:
            for item in it:
                yield item

    def from_iterable(self, iterables):
        for it in iterables:
            for item in it:
                yield item

chain = _ChainType()

def islice(iterable, *args):
    nargs = len(args)
    if nargs == 1:
        start = 0
        stop = args[0]
        step = 1
    elif nargs == 2:
        start = args[0]
        stop = args[1]
        step = 1
    elif nargs == 3:
        start = args[0]
        stop = args[1]
        step = args[2]
    else:
        raise TypeError("islice expected 2 to 4 arguments")
    if start is None:
        start = 0
    if step is None:
        step = 1
    if step <= 0:
        raise ValueError("Step for islice() must be a positive integer or None.")
    nexti = start
    i = 0
    for elem in iterable:
        if stop is not None and i >= stop:
            break
        if i == nexti:
            yield elem
            nexti += step
        i += 1

def count(start=0, step=1):
    n = start
    while True:
        yield n
        n += step

def cycle(iterable):
    saved = []
    for elem in iterable:
        yield elem
        saved.append(elem)
    while saved:
        for elem in saved:
            yield elem

def repeat(elem, times=None):
    if times is None:
        while True:
            yield elem
    else:
        i = 0
        while i < times:
            yield elem
            i += 1

def accumulate(iterable, func=None, *, initial=None):
    it = iter(iterable)
    total = initial
    if initial is None:
        total = __py_next_or_missing(it)
        if total is _MISSING:
            return
    yield total
    for elem in it:
        if func is None:
            total = total + elem
        else:
            total = func(total, elem)
        yield total

def compress(data, selectors):
    for d, s in zip(data, selectors):
        if s:
            yield d

def dropwhile(predicate, iterable):
    it = iter(iterable)
    for x in it:
        if not predicate(x):
            yield x
            break
    for x in it:
        yield x

def takewhile(predicate, iterable):
    for x in iterable:
        if predicate(x):
            yield x
        else:
            break

def filterfalse(predicate, iterable):
    for x in iterable:
        if predicate is None:
            if not x:
                yield x
        else:
            if not predicate(x):
                yield x

def groupby(iterable, key=None):
    groups = []
    cur_has = False
    cur_key = None
    cur_vals = []
    for x in iterable:
        k = x if key is None else key(x)
        if not cur_has:
            cur_has = True
            cur_key = k
            cur_vals = [x]
        elif k == cur_key:
            cur_vals.append(x)
        else:
            groups.append((cur_key, cur_vals))
            cur_key = k
            cur_vals = [x]
    if cur_has:
        groups.append((cur_key, cur_vals))
    for g in groups:
        yield g

def zip_longest(*iterables, fillvalue=None):
    iters = [iter(it) for it in iterables]
    num_active = len(iters)
    if num_active == 0:
        return
    while True:
        values = []
        active = 0
        for it in iters:
            v = __py_next_or_missing(it)
            if v is _MISSING:
                values.append(fillvalue)
            else:
                active += 1
                values.append(v)
        if active == 0:
            break
        yield tuple(values)

def product(*iterables, repeat=1):
    pools = [tuple(pool) for pool in iterables] * repeat
    result = [[]]
    for pool in pools:
        result = [x + [y] for x in result for y in pool]
    for prod in result:
        yield tuple(prod)

def permutations(iterable, r=None):
    pool = tuple(iterable)
    n = len(pool)
    r = n if r is None else r
    if r > n:
        return
    used = [False] * n
    cur = []
    out = []
    def backtrack():
        if len(cur) == r:
            out.append(tuple(cur))
            return
        i = 0
        while i < n:
            if not used[i]:
                used[i] = True
                cur.append(pool[i])
                backtrack()
                cur.pop()
                used[i] = False
            i += 1
    backtrack()
    for p in out:
        yield p

def combinations(iterable, r):
    pool = tuple(iterable)
    n = len(pool)
    if r > n or r < 0:
        return
    out = []
    cur = []
    def backtrack(start):
        if len(cur) == r:
            out.append(tuple(cur))
            return
        i = start
        while i < n:
            cur.append(pool[i])
            backtrack(i + 1)
            cur.pop()
            i += 1
    backtrack(0)
    for c in out:
        yield c

def combinations_with_replacement(iterable, r):
    pool = tuple(iterable)
    n = len(pool)
    if (n == 0 and r > 0) or r < 0:
        return
    out = []
    cur = []
    def backtrack(start):
        if len(cur) == r:
            out.append(tuple(cur))
            return
        i = start
        while i < n:
            cur.append(pool[i])
            backtrack(i)
            cur.pop()
            i += 1
    backtrack(0)
    for c in out:
        yield c

def batched(iterable, n):
    if n < 1:
        raise ValueError("n must be at least one")
    batch = []
    for item in iterable:
        batch.append(item)
        if len(batch) == n:
            yield tuple(batch)
            batch = []
    if batch:
        yield tuple(batch)

def pairwise(iterable):
    it = iter(iterable)
    try:
        prev = next(it)
    except StopIteration:
        return
    for cur in it:
        yield (prev, cur)
        prev = cur

def starmap(func, iterable):
    for args in iterable:
        yield func(*args)
"##;

// --- py_std_json ---
const PY_STD_JSON: &str = r##"class JSONDecodeError(ValueError):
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

const PY_STD_RE: &str = include_str!("../resources/py_std_re.py");

// --- py_std_math ---
const PY_STD_MATH: &str = r##"pi = 3.141592653589793
e = 2.718281828459045
tau = 6.283185307179586
inf = float("inf")
nan = float("nan")

def sqrt(x):
    if x < 0:
        raise ValueError("math domain error")
    return __utiny_math_sqrt(float(x))

def floor(x):
    if isinstance(x, int):
        return int(x)
    return int(__utiny_math_floor(float(x)))

def ceil(x):
    if isinstance(x, int):
        return int(x)
    return int(__utiny_math_ceil(float(x)))

def trunc(x):
    if isinstance(x, int):
        return int(x)
    return int(__utiny_math_trunc(float(x)))

def fabs(x):
    return __utiny_math_fabs(float(x))

def pow(x, y):
    return __utiny_math_pow(float(x), float(y))

def fmod(x, y):
    if float(y) == 0.0:
        raise ValueError("math domain error")
    return __utiny_math_fmod(float(x), float(y))

def sin(x):
    return __utiny_math_sin(float(x))

def cos(x):
    return __utiny_math_cos(float(x))

def tan(x):
    return __utiny_math_tan(float(x))

def atan2(y, x):
    return __utiny_math_atan2(float(y), float(x))

def log(x, base=None):
    fx = float(x)
    if fx <= 0.0:
        raise ValueError("math domain error")
    ln_x = __utiny_math_log(fx)
    if base is None:
        return ln_x
    fb = float(base)
    if fb <= 0.0 or fb == 1.0:
        raise ValueError("math domain error")
    return ln_x / __utiny_math_log(fb)

def log2(x):
    return log(x) / 0.6931471805599453

def log10(x):
    return log(x) / 2.302585092994046

def exp(x):
    return __utiny_math_exp(float(x))

def _gcd2(a, b):
    a = abs(a)
    b = abs(b)
    while b != 0:
        a, b = b, a % b
    return a

def gcd(*args):
    res = 0
    for v in args:
        res = _gcd2(res, v)
    return res

def lcm(*args):
    if len(args) == 0:
        return 1
    res = abs(args[0])
    for v in args[1:]:
        v = abs(v)
        if res == 0 or v == 0:
            return 0
        res = (res // _gcd2(res, v)) * v
    return res

def isqrt(n):
    if n < 0:
        raise ValueError("isqrt() argument must be nonnegative")
    if n == 0:
        return 0
    x = n
    y = (x + 1) // 2
    while y < x:
        x = y
        y = (x + n // x) // 2
    return x

def factorial(n):
    if n < 0:
        raise ValueError("factorial() not defined for negative values")
    res = 1
    i = 2
    while i <= n:
        res *= i
        i += 1
    return res

def comb(n, k):
    if n < 0 or k < 0:
        raise ValueError("comb() arguments must be non-negative")
    if k > n:
        return 0
    if k > n - k:
        k = n - k
    num = 1
    den = 1
    i = 1
    while i <= k:
        num *= (n - k + i)
        den *= i
        i += 1
    return num // den

def perm(n, k=None):
    if n < 0:
        raise ValueError("perm() argument must be non-negative")
    if k is None:
        return factorial(n)
    if k < 0:
        raise ValueError("perm() argument must be non-negative")
    if k > n:
        return 0
    res = 1
    i = 0
    while i < k:
        res *= (n - i)
        i += 1
    return res

def isnan(x):
    fx = float(x)
    return fx != fx

def isinf(x):
    fx = float(x)
    return fx == inf or fx == -inf

def isfinite(x):
    return not isnan(x) and not isinf(x)

def isclose(a, b, *, rel_tol=1e-9, abs_tol=0.0):
    if a == b:
        return True
    if isinf(a) or isinf(b) or isnan(a) or isnan(b):
        return False
    diff = fabs(a - b)
    tol = max(rel_tol * max(fabs(a), fabs(b)), abs_tol)
    return diff <= tol

def prod(iterable, *, start=1):
    res = start
    for x in iterable:
        res = res * x
    return res

def hypot(x, y):
    return sqrt(float(x) * float(x) + float(y) * float(y))

def degrees(x):
    return float(x) * (180.0 / pi)

def radians(x):
    return float(x) * (pi / 180.0)

def copysign(x, y):
    ax = fabs(x)
    if float(y) < 0.0:
        return -ax
    return ax

def fsum(iterable):
    s = 0.0
    for x in iterable:
        s += float(x)
    return s
"##;

// --- py_std_operator ---
const PY_STD_OPERATOR: &str = r##"def add(a, b):
    return a + b

def sub(a, b):
    return a - b

def mul(a, b):
    return a * b

def truediv(a, b):
    return a / b

def floordiv(a, b):
    return a // b

def mod(a, b):
    return a % b

def pow(a, b):
    return a ** b

def neg(a):
    return -a

def pos(a):
    return +a

def abs(a):
    return -a if a < 0 else a

def inv(a):
    return ~a

invert = inv

def and_(a, b):
    return a & b

def or_(a, b):
    return a | b

def xor(a, b):
    return a ^ b

def lshift(a, b):
    return a << b

def rshift(a, b):
    return a >> b

def eq(a, b):
    return a == b

def ne(a, b):
    return a != b

def lt(a, b):
    return a < b

def le(a, b):
    return a <= b

def gt(a, b):
    return a > b

def ge(a, b):
    return a >= b

def not_(a):
    return not a

def truth(a):
    return bool(a)

def is_(a, b):
    return a is b

def is_not(a, b):
    return a is not b

def contains(a, b):
    return b in a

def concat(a, b):
    return a + b

def getitem(a, b):
    return a[b]

def setitem(a, b, c):
    a[b] = c

def delitem(a, b):
    del a[b]

def itemgetter(*items):
    if len(items) == 1:
        k = items[0]
        def g(obj):
            return obj[k]
        return g
    def g(obj):
        return tuple([obj[k] for k in items])
    return g

def attrgetter(*attrs):
    if len(attrs) == 1:
        name = attrs[0]
        def g(obj):
            cur = obj
            for part in name.split("."):
                cur = getattr(cur, part)
            return cur
        return g
    def g(obj):
        out = []
        for name in attrs:
            cur = obj
            for part in name.split("."):
                cur = getattr(cur, part)
            out.append(cur)
        return tuple(out)
    return g

def methodcaller(name, *args, **kwargs):
    def caller(obj):
        return getattr(obj, name)(*args, **kwargs)
    return caller
"##;

// --- py_std_queue ---
// Deterministic virtual `py3/0.1` standard library source for the `queue` module (FIX-10, SPEC-PY-001 AC-PY-08).
const PY_STD_QUEUE: &str = r##"class Empty(Exception):
    pass

class Full(Exception):
    pass

class Queue:
    def __init__(self, maxsize=0):
        self.maxsize = maxsize
        self._items = []

    def put(self, item, block=True, timeout=None):
        self._items.append(item)
        return None

    def get(self, block=True, timeout=None):
        if len(self._items) == 0:
            raise Empty()
        item = self._items[0]
        self._items = self._items[1:]
        return item

    def empty(self):
        return len(self._items) == 0

    def qsize(self):
        return len(self._items)

    def task_done(self):
        return None

    def join(self):
        return None

class LifoQueue(Queue):
    pass

class PriorityQueue(Queue):
    pass
"##;

// --- py_std_weakref ---
// Deterministic virtual `py3/0.1` standard library source for the `weakref` module (FIX-10, SPEC-PY-001 AC-PY-08).
const PY_STD_WEAKREF: &str = r##"class WeakKeyDictionary:
    def __init__(self):
        self._data = {}

    def __getitem__(self, key):
        return self._data[key]

    def __setitem__(self, key, value):
        self._data[key] = value

    def __len__(self):
        return len(self._data)

    def get(self, key, default=None):
        if key in self._data:
            return self._data[key]
        return default

    def pop(self, key, *args):
        return self._data.pop(key)

    def clear(self):
        self._data = {}

class WeakValueDictionary(WeakKeyDictionary):
    pass

def ref(ob, callback=None):
    return ob

def proxy(ob, callback=None):
    return ob
"##;

// --- virtual_py3_stdlib_modules ---
pub const VIRTUAL_PY3_STDLIB_MODULES: &[&str] = &[
    "__future__",
    "abc",
    "bisect",
    "collections",
    "collections.abc",
    "copy",
    "dataclasses",
    "datetime",
    "functools",
    "heapq",
    "itertools",
    "json",
    "math",
    "operator",
    "re",
    "string",
    "sys",
    "types",
    "typing",
    "warnings",
    "contextlib",
    "queue",
    "weakref",
    "codecs",
    "hashlib",
];

const UNSUPPORTED_HOST_ROOTS: &[&str] = &[
    "asyncio",
    "cffi",
    "concurrent",
    "ctypes",
    "fcntl",
    "ftplib",
    "glob",
    "http",
    "io",
    "mmap",
    "multiprocessing",
    "nt",
    "os",
    "pathlib",
    "posix",
    "random",
    "resource",
    "select",
    "selectors",
    "shutil",
    "signal",
    "smtplib",
    "socket",
    "sqlite3",
    "ssl",
    "subprocess",
    "telnetlib",
    "tempfile",
    "threading",
    "time",
    "urllib",
    "webbrowser",
    "winreg",
    "xmlrpc",
    "_thread",
];

pub fn is_virtual_py3_stdlib(module: &str) -> bool {
    VIRTUAL_PY3_STDLIB_MODULES.contains(&module)
}

pub fn is_unsupported_host_py3_module(module: &str) -> bool {
    let root = module.split('.').next().unwrap_or(module);
    UNSUPPORTED_HOST_ROOTS.contains(&root)
}

pub fn virtual_py3_stdlib_source(module: &str) -> Option<&'static str> {
    Some(match module {
        "__future__" => PY_STD_FUTURE,
        "abc" => PY_STD_ABC,
        "bisect" => PY_STD_BISECT,
        "collections" => PY_STD_COLLECTIONS,
        "collections.abc" => PY_STD_COLLECTIONS_ABC,
        "copy" => PY_STD_COPY,
        "dataclasses" => PY_STD_DATACLASSES,
        "datetime" => PY_STD_DATETIME,
        "functools" => PY_STD_FUNCTOOLS,
        "heapq" => PY_STD_HEAPQ,
        "itertools" => PY_STD_ITERTOOLS,
        "json" => PY_STD_JSON,
        "math" => PY_STD_MATH,
        "operator" => PY_STD_OPERATOR,
        "re" => PY_STD_RE,
        "string" => PY_STD_STRING,
        "sys" => PY_STD_SYS,
        "types" => PY_STD_TYPES,
        "typing" => PY_STD_TYPING,
        "warnings" => PY_STD_WARNINGS,
        "contextlib" => PY_STD_CONTEXTLIB,
        "queue" => PY_STD_QUEUE,
        "weakref" => PY_STD_WEAKREF,
        "codecs" => PY_STD_CODECS,
        "hashlib" => PY_STD_HASHLIB,
        _ => return None,
    })
}

pub fn py3_stdlib_digest() -> String {
    let mut buf = Vec::new();
    for m in VIRTUAL_PY3_STDLIB_MODULES {
        buf.extend_from_slice(m.as_bytes());
        buf.push(0);
        if let Some(src) = virtual_py3_stdlib_source(m) {
            buf.extend_from_slice(src.as_bytes());
        }
        buf.push(0);
    }
    digest_bytes(&buf)
}

const PY_STD_FUTURE: &str = r##"annotations = True
"##;

const PY_STD_ABC: &str = r##"class ABC:
    pass

def abstractmethod(fn):
    return fn
"##;

const PY_STD_WARNINGS: &str = r##"def warn(message, category=None, stacklevel=1):
    return None
"##;

const PY_STD_TYPES: &str = r##"def MappingProxyType(mapping):
    return dict(mapping)

class SimpleNamespace:
    def __init__(self, **kwargs):
        for k, v in kwargs.items():
            setattr(self, k, v)
"##;

const PY_STD_SYS: &str = r##"class _StdoutStream:
    def write(self, s):
        return __utiny_write_stdout(s)
    def flush(self):
        return None

class _StderrStream:
    def write(self, s):
        return __utiny_write_stderr(s)
    def flush(self):
        return None

stdout = _StdoutStream()
stderr = _StderrStream()
maxsize = 9223372036854775807
version_info = (3, 12, 0, "final", 0)
recursionlimit = 1000

def getrecursionlimit():
    return recursionlimit

def setrecursionlimit(n):
    global recursionlimit
    recursionlimit = n
"##;
