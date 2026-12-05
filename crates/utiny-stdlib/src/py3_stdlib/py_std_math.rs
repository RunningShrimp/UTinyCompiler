pub(super) const PY_STD_MATH: &str = r##"pi = 3.141592653589793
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
