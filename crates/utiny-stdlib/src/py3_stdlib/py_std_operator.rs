pub(super) const PY_STD_OPERATOR: &str = r##"def add(a, b):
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
