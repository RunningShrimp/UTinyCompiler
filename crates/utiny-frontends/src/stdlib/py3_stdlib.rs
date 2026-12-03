//! Deterministic offline virtual Python 3.12+ standard library (`SPEC-PY-001 AC-PY-08`).
//!
//! Provides pure-compute implementations of `math`, `itertools`, `functools`, `collections`,
//! `collections.abc`, `json`, `re`, `dataclasses`, `typing`, `operator`, `heapq`, `bisect`,
//! `string`, `copy`, `sys`, `types`, `warnings`, `abc`, `datetime`, and `__future__`.
//! Zero host IO, zero wall clock, zero network, zero C extensions.

use utiny_core::source::digest_bytes;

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

const PY_STD_COLLECTIONS: &str = r##"class deque:
    def __init__(self, iterable=(), maxlen=None):
        self._data = list(iterable)
        self.maxlen = maxlen
        if maxlen is not None and len(self._data) > maxlen:
            self._data = self._data[len(self._data) - maxlen:]

    def append(self, x):
        self._data.append(x)
        if self.maxlen is not None and len(self._data) > self.maxlen:
            self._data.pop(0)

    def appendleft(self, x):
        self._data.insert(0, x)
        if self.maxlen is not None and len(self._data) > self.maxlen:
            self._data.pop()

    def pop(self):
        if len(self._data) == 0:
            raise IndexError("pop from an empty deque")
        return self._data.pop()

    def popleft(self):
        if len(self._data) == 0:
            raise IndexError("pop from an empty deque")
        return self._data.pop(0)

    def extend(self, iterable):
        for x in iterable:
            self.append(x)

    def extendleft(self, iterable):
        for x in iterable:
            self.appendleft(x)

    def rotate(self, n=1):
        length = len(self._data)
        if length == 0:
            return
        k = n % length
        if k != 0:
            self._data = self._data[length - k:] + self._data[:length - k]

    def clear(self):
        self._data.clear()

    def copy(self):
        return deque(self._data, maxlen=self.maxlen)

    def count(self, x):
        c = 0
        for item in self._data:
            if item == x:
                c += 1
        return c

    def reverse(self):
        self._data.reverse()

    def __len__(self):
        return len(self._data)

    def __bool__(self):
        return len(self._data) > 0

    def __iter__(self):
        return iter(self._data)

    def __getitem__(self, idx):
        return self._data[idx]

    def __setitem__(self, idx, val):
        self._data[idx] = val

    def __contains__(self, x):
        return x in self._data

    def __eq__(self, other):
        if isinstance(other, deque):
            return self._data == other._data
        return False

    def __repr__(self):
        return f"deque({self._data!r})"


class defaultdict:
    def __init__(self, default_factory=None, *args, **kwargs):
        self.default_factory = default_factory
        self._dict = {}
        if len(args) == 1:
            src = args[0]
            if isinstance(src, dict):
                self._dict.update(src)
            else:
                for k, v in src:
                    self._dict[k] = v
        if kwargs:
            self._dict.update(kwargs)

    def __getitem__(self, key):
        if key in self._dict:
            return self._dict[key]
        if self.default_factory is None:
            raise KeyError(key)
        val = self.default_factory()
        self._dict[key] = val
        return val

    def __setitem__(self, key, val):
        self._dict[key] = val

    def __delitem__(self, key):
        del self._dict[key]

    def __contains__(self, key):
        return key in self._dict

    def __len__(self):
        return len(self._dict)

    def __bool__(self):
        return len(self._dict) > 0

    def __iter__(self):
        return iter(self._dict)

    def get(self, key, default=None):
        return self._dict.get(key, default)

    def keys(self):
        return self._dict.keys()

    def values(self):
        return self._dict.values()

    def items(self):
        return self._dict.items()

    def pop(self, key, *args):
        return self._dict.pop(key, *args)

    def update(self, other):
        if isinstance(other, defaultdict):
            self._dict.update(other._dict)
        else:
            self._dict.update(other)

    def __eq__(self, other):
        if isinstance(other, defaultdict):
            return self._dict == other._dict
        if isinstance(other, dict):
            return self._dict == other
        return False

    def __repr__(self):
        return f"defaultdict({self._dict!r})"


class Counter:
    def __init__(self, iterable=None, **kwargs):
        self._counts = {}
        if iterable is not None:
            self.update(iterable)
        if kwargs:
            self.update(kwargs)

    def update(self, iterable):
        if isinstance(iterable, Counter):
            for k, v in iterable._counts.items():
                self._counts[k] = self._counts.get(k, 0) + v
        elif isinstance(iterable, dict):
            for k, v in iterable.items():
                self._counts[k] = self._counts.get(k, 0) + v
        else:
            for item in iterable:
                self._counts[item] = self._counts.get(item, 0) + 1

    def subtract(self, iterable):
        if isinstance(iterable, Counter):
            for k, v in iterable._counts.items():
                self._counts[k] = self._counts.get(k, 0) - v
        elif isinstance(iterable, dict):
            for k, v in iterable.items():
                self._counts[k] = self._counts.get(k, 0) - v
        else:
            for item in iterable:
                self._counts[item] = self._counts.get(item, 0) - 1

    def __getitem__(self, key):
        return self._counts.get(key, 0)

    def __setitem__(self, key, val):
        self._counts[key] = val

    def __delitem__(self, key):
        if key in self._counts:
            del self._counts[key]

    def __contains__(self, key):
        return key in self._counts

    def __len__(self):
        return len(self._counts)

    def __iter__(self):
        return iter(self._counts)

    def keys(self):
        return self._counts.keys()

    def values(self):
        return self._counts.values()

    def items(self):
        return self._counts.items()

    def get(self, key, default=None):
        return self._counts.get(key, default)

    def total(self):
        s = 0
        for v in self._counts.values():
            s += v
        return s

    def most_common(self, n=None):
        pairs = list(self._counts.items())
        pairs.sort(key=lambda kv: -kv[1])
        if n is None:
            return pairs
        return pairs[:n]

    def elements(self):
        for k, v in self._counts.items():
            i = 0
            while i < v:
                yield k
                i += 1

    def __add__(self, other):
        res = Counter()
        keys = list(self._counts.keys())
        for k in other._counts.keys():
            if k not in self._counts:
                keys.append(k)
        for k in keys:
            val = self[k] + other[k]
            if val > 0:
                res[k] = val
        return res

    def __sub__(self, other):
        res = Counter()
        for k in self._counts.keys():
            val = self[k] - other[k]
            if val > 0:
                res[k] = val
        return res

    def __eq__(self, other):
        if isinstance(other, Counter):
            return self._counts == other._counts
        if isinstance(other, dict):
            return self._counts == other
        return False

    def __repr__(self):
        return f"Counter({self._counts!r})"


class OrderedDict:
    def __init__(self, items=None, **kwargs):
        self._dict = {}
        if items is not None:
            if isinstance(items, dict):
                self._dict.update(items)
            elif isinstance(items, OrderedDict):
                self._dict.update(items._dict)
            else:
                for k, v in items:
                    self._dict[k] = v
        if kwargs:
            self._dict.update(kwargs)

    def __getitem__(self, k):
        return self._dict[k]

    def __setitem__(self, k, v):
        self._dict[k] = v

    def __delitem__(self, k):
        del self._dict[k]

    def __contains__(self, k):
        return k in self._dict

    def __len__(self):
        return len(self._dict)

    def __iter__(self):
        return iter(self._dict)

    def keys(self):
        return self._dict.keys()

    def values(self):
        return self._dict.values()

    def items(self):
        return self._dict.items()

    def get(self, k, default=None):
        return self._dict.get(k, default)

    def move_to_end(self, key, last=True):
        val = self._dict[key]
        del self._dict[key]
        if last:
            self._dict[key] = val
        else:
            new_d = {key: val}
            new_d.update(self._dict)
            self._dict = new_d

    def popitem(self, last=True):
        ks = list(self._dict.keys())
        if len(ks) == 0:
            raise KeyError("dictionary is empty")
        k = ks[-1] if last else ks[0]
        v = self._dict.pop(k)
        return (k, v)

    def __eq__(self, other):
        if isinstance(other, OrderedDict):
            return list(self._dict.items()) == list(other._dict.items())
        if isinstance(other, dict):
            return self._dict == other
        return False

    def __repr__(self):
        return f"OrderedDict({list(self._dict.items())!r})"


def namedtuple(typename, field_names):
    if isinstance(field_names, str):
        fields = [f.strip() for f in field_names.replace(",", " ").split() if f.strip()]
    else:
        fields = list(field_names)
    field_tuple = tuple(fields)

    class _NamedTupleInst:
        _fields = field_tuple

        def __init__(self, *args, **kwargs):
            vals = []
            i = 0
            while i < len(fields):
                fname = fields[i]
                if i < len(args):
                    v = args[i]
                elif fname in kwargs:
                    v = kwargs[fname]
                else:
                    raise TypeError(f"{typename}() missing required argument: {fname!r}")
                vals.append(v)
                setattr(self, fname, v)
                i += 1
            self._values = tuple(vals)

        def _asdict(self):
            d = {}
            i = 0
            while i < len(fields):
                d[fields[i]] = self._values[i]
                i += 1
            return d

        def _replace(self, **kwargs):
            d = self._asdict()
            d.update(kwargs)
            return _NamedTupleInst(*[d[f] for f in fields])

        def __len__(self):
            return len(self._values)

        def __getitem__(self, idx):
            return self._values[idx]

        def __iter__(self):
            return iter(self._values)

        def __eq__(self, other):
            if isinstance(other, _NamedTupleInst):
                return self._values == other._values
            if isinstance(other, tuple):
                return self._values == other
            return False

        def __lt__(self, other):
            if isinstance(other, _NamedTupleInst):
                return self._values < other._values
            if isinstance(other, tuple):
                return self._values < other
            raise TypeError("cannot compare")

        def __repr__(self):
            parts = []
            i = 0
            while i < len(fields):
                parts.append(f"{fields[i]}={self._values[i]!r}")
                i += 1
            joined = ", ".join(parts)
            return f"{typename}({joined})"

    return _NamedTupleInst
"##;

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

const PY_STD_RE: &str = r##"NOFLAG = 0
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
"##;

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

pub const PY_BUILTINS_RUNTIME: &str = r##"_NO_DEFAULT = __utiny_sentinel()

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
"##;
