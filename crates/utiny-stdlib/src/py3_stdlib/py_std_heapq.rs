pub(super) const PY_STD_HEAPQ: &str = r##"def _siftdown(heap, startpos, pos):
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

pub(super) const PY_STD_BISECT: &str = r##"def bisect_left(a, x, lo=0, hi=None, *, key=None):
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

pub(super) const PY_STD_STRING: &str = r##"ascii_lowercase = "abcdefghijklmnopqrstuvwxyz"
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

pub(super) const PY_STD_COPY: &str = r##"def copy(x):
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

pub(super) const PY_STD_DATETIME: &str = r##"class tzinfo:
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

pub const PY_BUILTINS_RUNTIME: &str = include_str!("../../resources/py_builtins_runtime.py");
