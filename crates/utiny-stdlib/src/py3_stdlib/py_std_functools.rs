pub(super) const PY_STD_FUNCTOOLS: &str = r##"_SENTINEL = object()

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

pub(super) const PY_STD_COLLECTIONS_ABC: &str = r##"class Iterable:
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

pub(super) const PY_STD_COLLECTIONS: &str = include_str!("../../resources/py_std_collections.py");
