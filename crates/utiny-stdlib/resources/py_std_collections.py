class deque:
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
