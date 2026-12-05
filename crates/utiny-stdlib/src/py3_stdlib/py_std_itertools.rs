pub(super) const PY_STD_ITERTOOLS: &str = r##"class _ChainType:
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
