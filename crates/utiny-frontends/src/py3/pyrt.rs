//! Core Python-level runtime layer (`__py_rt`) for `py3/0.1` (`SPEC-PY-001`, `ADR-017 §2.2`).
//!
//! This module holds the *source text* of the deterministic dynamic-semantics layer that is
//! compiled by the `py3` lowering pipeline into the synthesized `builtins` module ahead of
//! [`PY_BUILTINS_RUNTIME`](crate::stdlib::py3_stdlib::PY_BUILTINS_RUNTIME). It implements the
//! full object protocol — attribute resolution with C3 MRO, descriptors (`property`,
//! `staticmethod`, `classmethod`), bound methods, `super()`, classes, `isinstance`/
//! `issubclass`, iterators/generators, dunder-based operator dispatch, exception raising,
//! argument binding, and unpacking — on top of the low-level `__utiny_*` IR intrinsics.
//!
//! Everything here is plain deterministic Python 3.12; zero host IO, zero wall clock.

/// Source of the `__py_rt` prelude compiled into every `py3/0.1` program.
pub const PY_CORE_RT: &str = r#"# ============================================================================
# py3/0.1 core dynamic runtime (__py_rt) - deterministic object protocol layer
# ============================================================================
_MISSING = __utiny_sentinel()
_NO_DEFAULT = __utiny_sentinel()
_NO_KWDEF = __utiny_sentinel()
_BYTE_TABLE = __utiny_byte_table()
_PRIM_METHODS = {}
_next_uid = 1000


def __utiny_reg_methods(tag, mapping):
    _PRIM_METHODS[tag] = mapping
    return None


def __utiny_set_ctor(name, fn):
    __utiny_obj_set_raw(_name2cls[name], "__ctor__", fn)
    return None


def __utiny_byte_from_int(i):
    return _BYTE_TABLE[i]


def __utiny_str_to_bytes(s):
    out = b""
    for ch in s:
        out = __utiny_raw_add(out, _BYTE_TABLE[__utiny_ord(ch)])
    return out


# ----------------------------------------------------------------------------
# Class-of / attribute protocol
# ----------------------------------------------------------------------------
def _class_of(obj):
    tag = __utiny_type_tag(obj)
    if __utiny_raw_eq(tag, 11):
        cid = __utiny_obj_class_id(obj)
        if __utiny_raw_eq(cid, 1):
            return _name2cls["type"]
        return _class_registry[cid]
    if __utiny_raw_eq(tag, 0):
        return _name2cls["NoneType"]
    if __utiny_raw_eq(tag, 1):
        return _name2cls["bool"]
    if __utiny_raw_eq(tag, 2):
        return _name2cls["int"]
    if __utiny_raw_eq(tag, 3):
        return _name2cls["float"]
    if __utiny_raw_eq(tag, 4):
        return _name2cls["complex"]
    if __utiny_raw_eq(tag, 5):
        return _name2cls["str"]
    if __utiny_raw_eq(tag, 6):
        return _name2cls["bytes"]
    if __utiny_raw_eq(tag, 7):
        return _name2cls["tuple"]
    if __utiny_raw_eq(tag, 8):
        return _name2cls["list"]
    if __utiny_raw_eq(tag, 9):
        return _name2cls["dict"]
    if __utiny_raw_eq(tag, 10):
        return _name2cls["set"]
    return _name2cls["object"]


def __utiny_type_of(obj):
    return _class_of(obj)


def _class_lookup(cls, name):
    # Index-based MRO walk: avoids StopIteration raise/catch on miss (~1.5K per miss).
    mro = __utiny_obj_getattr(cls, "__mro__")
    i = 0
    n = __utiny_raw_len(mro)
    while __utiny_raw_lt(i, n):
        c = __utiny_raw_getitem(mro, i)
        if __utiny_obj_hasattr(c, name):
            return __utiny_obj_getattr(c, name)
        i += 1
    return _MISSING


def _descriptor_get(v, obj, cls):
    tv = __utiny_type_tag(v)
    if __utiny_raw_eq(tv, 12):
        if obj is None:
            return v
        return __utiny_make_bound_method(v, obj)
    if __utiny_raw_eq(tv, 11):
        cv = __utiny_obj_class_id(v)
        if __utiny_raw_eq(cv, 26):
            return __utiny_obj_getattr(v, "sm_func")
        if __utiny_raw_eq(cv, 27):
            return __utiny_make_bound_method(__utiny_obj_getattr(v, "cm_func"), cls)
        return v
    return v


def _super_getattr(sobj, name):
    thisclass = __utiny_obj_getattr(sobj, "__thisclass__")
    self_obj = __utiny_obj_getattr(sobj, "__self__")
    cls = _class_of(self_obj)
    mro = __utiny_obj_getattr(cls, "__mro__")
    n = __utiny_len(mro)
    i = 0
    start = -1
    while __utiny_raw_lt(i, n):
        if __utiny_raw_is(mro[i], thisclass):
            start = i
            break
        i += 1
    if __utiny_raw_lt(start, 0):
        raise AttributeError("super(): __thisclass__ not found in MRO")
    j = start + 1
    while __utiny_raw_lt(j, n):
        c = mro[j]
        if __utiny_obj_hasattr(c, name):
            return _descriptor_get(__utiny_obj_getattr(c, name), self_obj, cls)
        j += 1
    raise AttributeError("'super' object has no attribute '" + name + "'")


def _prop_accessor(pobj, which):
    if __utiny_raw_eq(which, "setter"):
        def set_fn(f):
            return __utiny_make_property(__utiny_obj_getattr(pobj, "fget"), f, __utiny_obj_getattr(pobj, "fdel"))
        return set_fn
    if __utiny_raw_eq(which, "getter"):
        def get_fn(f):
            return __utiny_make_property(f, __utiny_obj_getattr(pobj, "fset"), __utiny_obj_getattr(pobj, "fdel"))
        return get_fn

    def del_fn(f):
        return __utiny_make_property(__utiny_obj_getattr(pobj, "fget"), __utiny_obj_getattr(pobj, "fset"), f)
    return del_fn


def __utiny_getattr(obj, name):
    tag = __utiny_type_tag(obj)
    if __utiny_raw_eq(tag, 11):
        cid = __utiny_obj_class_id(obj)
        if __utiny_raw_eq(cid, 29):
            return _super_getattr(obj, name)
        if __utiny_raw_eq(cid, 28):
            if __utiny_raw_eq(name, "setter") or __utiny_raw_eq(name, "getter") or __utiny_raw_eq(name, "deleter"):
                return _prop_accessor(obj, name)
        if __utiny_raw_eq(cid, 1):
            v = _class_lookup(obj, name)
            if v is not _MISSING:
                return _descriptor_get(v, None, obj)
            if __utiny_obj_hasattr(obj, name):
                return __utiny_obj_getattr(obj, name)
            raise AttributeError("type object has no attribute '" + name + "'")
        # Instance path: one dict probe + one MRO lookup, descriptor logic inlined.
        cls = __utiny_raw_getitem(_class_registry, cid)
        av = __utiny_dict_get(__utiny_obj_attrs(obj), name, _MISSING)
        v = _class_lookup(cls, name)
        if v is not _MISSING and __utiny_raw_eq(__utiny_type_tag(v), 11) and __utiny_obj_class_id(v) == 28:
            fget = __utiny_obj_getattr(v, "fget")
            if __utiny_raw_eq(__utiny_type_tag(fget), 0):
                raise AttributeError("unreadable attribute '" + name + "'")
            return __utiny_call(fget, [obj], {})
        if av is not _MISSING:
            return av
        if v is _MISSING:
            cname = "object"
            if __utiny_obj_hasattr(cls, "__name__"):
                cname = __utiny_obj_getattr(cls, "__name__")
            raise AttributeError("'" + cname + "' object has no attribute '" + name + "'")
        tv = __utiny_type_tag(v)
        if __utiny_raw_eq(tv, 12):
            return __utiny_make_bound_method(v, obj)
        if __utiny_raw_eq(tv, 11):
            cv = __utiny_obj_class_id(v)
            if __utiny_raw_eq(cv, 26):
                return __utiny_obj_getattr(v, "sm_func")
            if __utiny_raw_eq(cv, 27):
                return __utiny_make_bound_method(__utiny_obj_getattr(v, "cm_func"), cls)
        return v
    if __utiny_raw_eq(tag, 4):
        if __utiny_raw_eq(name, "real"):
            return __utiny_complex_real(obj)
        if __utiny_raw_eq(name, "imag"):
            return __utiny_complex_imag(obj)
    if __utiny_raw_eq(tag, 1) or __utiny_raw_eq(tag, 2) or __utiny_raw_eq(tag, 3):
        if __utiny_raw_eq(name, "real"):
            return obj
        if __utiny_raw_eq(name, "imag"):
            if __utiny_raw_eq(tag, 3):
                return 0.0
            return 0
        if __utiny_raw_eq(tag, 2):
            if __utiny_raw_eq(name, "numerator"):
                return obj
            if __utiny_raw_eq(name, "denominator"):
                return 1
    tbl = __utiny_dict_get(_PRIM_METHODS, tag, None)
    if __utiny_raw_eq(__utiny_type_tag(tbl), 9):
        fn = __utiny_dict_get(tbl, name, None)
        if __utiny_raw_eq(__utiny_type_tag(fn), 12):
            return __utiny_make_bound_method(fn, obj)
    raise AttributeError("object has no attribute '" + name + "'")


def __utiny_call_method_slow(obj, name, args, kwargs):
    # Full descriptor-aware method call fallback for `__ut_fast_call_method`.
    return __utiny_call(__utiny_getattr(obj, name), args, kwargs)


def __utiny_setattr(obj, name, val):
    if __utiny_raw_eq(__utiny_type_tag(obj), 11):
        cid = __utiny_obj_class_id(obj)
        if __utiny_raw_ne(cid, 1):
            v = _class_lookup(_class_of(obj), name)
            if v is not _MISSING and __utiny_raw_eq(__utiny_type_tag(v), 11) and __utiny_obj_class_id(v) == 28:
                fset = __utiny_obj_getattr(v, "fset")
                if __utiny_raw_eq(__utiny_type_tag(fset), 0):
                    raise AttributeError("can't set attribute '" + name + "'")
                __utiny_call(fset, [obj, val], {})
                return None
        __utiny_obj_setattr(obj, name, val)
        return None
    raise AttributeError("cannot set attribute '" + name + "' on this value")


def __utiny_hasattr(obj, name):
    try:
        __utiny_getattr(obj, name)
        return True
    except AttributeError:
        return False


def __utiny_delattr(obj, name):
    if __utiny_raw_eq(__utiny_type_tag(obj), 11) and __utiny_obj_hasattr(obj, name):
        __utiny_obj_delattr(obj, name)
        return None
    raise AttributeError(name)


# ----------------------------------------------------------------------------
# Call protocol
# ----------------------------------------------------------------------------
def __utiny_call(fn, args, kwargs):
    tag = __utiny_type_tag(fn)
    if __utiny_raw_eq(tag, 12):
        return __utiny_call_dyn(fn, args, kwargs)
    if __utiny_raw_eq(tag, 11):
        cid = __utiny_obj_class_id(fn)
        if __utiny_raw_eq(cid, 1):
            if __utiny_obj_hasattr(fn, "__ctor__"):
                return __utiny_call_dyn(__utiny_obj_getattr(fn, "__ctor__"), args, kwargs)
            inst = __utiny_call_dyn(__utiny_obj_getattr(fn, "__alloc__"), [], {})
            init = _class_lookup(fn, "__init__")
            if init is not _MISSING:
                __utiny_call_dyn(init, [inst] + args, kwargs)
            return inst
        if __utiny_raw_eq(cid, 25):
            f = __utiny_obj_getattr(fn, "im_func")
            s = __utiny_obj_getattr(fn, "im_self")
            return __utiny_call_dyn(f, [s] + args, kwargs)
        if __utiny_raw_eq(cid, 26):
            return __utiny_call_dyn(__utiny_obj_getattr(fn, "sm_func"), args, kwargs)
        if __utiny_raw_eq(cid, 27):
            f = __utiny_obj_getattr(fn, "cm_func")
            return __utiny_call_dyn(f, [_class_of(fn)] + args, kwargs)
        m = _class_lookup(_class_of(fn), "__call__")
        if m is not _MISSING:
            if __utiny_raw_eq(__utiny_type_tag(m), 12):
                return __utiny_call_dyn(m, [fn] + args, kwargs)
            return __utiny_call(m, [fn] + args, kwargs)
        raise TypeError("object is not callable")
    raise TypeError("object is not callable")


# ----------------------------------------------------------------------------
# Iteration protocol
# ----------------------------------------------------------------------------
def __utiny_iter(obj):
    tag = __utiny_type_tag(obj)
    if __utiny_raw_eq(tag, 5) or __utiny_raw_eq(tag, 6) or __utiny_raw_eq(tag, 7) or __utiny_raw_eq(tag, 8):
        return __utiny_make_seq_iter(obj)
    if __utiny_raw_eq(tag, 9):
        return __utiny_make_seq_iter(__utiny_dict_keys(obj))
    if __utiny_raw_eq(tag, 10):
        items = []
        __utiny_list_extend(items, obj)
        return __utiny_make_seq_iter(items)
    if __utiny_raw_eq(tag, 11):
        cid = __utiny_obj_class_id(obj)
        if __utiny_raw_eq(cid, 24) or __utiny_raw_eq(cid, 31):
            return obj
        it = __utiny_getattr(obj, "__iter__")
        return __utiny_call(it, [], {})
    raise TypeError("object is not iterable")


_SI_CLS = None


def __py_seq_next(it):
    # Exception-free step for materialized sequence iterators (cid 31): returns the
    # `_MISSING` sentinel on exhaustion so `for` loops over lists/tuples/strings/bytes/
    # dicts/sets never pay StopIteration raise+catch costs.
    seq = __utiny_obj_getattr(it, "seq")
    idx = __utiny_obj_getattr(it, "idx")
    if __utiny_raw_ge(idx, __utiny_raw_len(seq)):
        return _MISSING
    __utiny_obj_set_raw(it, "idx", idx + 1)
    return __utiny_raw_getitem(seq, idx)


def __py_next_or_missing(it):
    # Exception-free next() for materialized sequence iterators (cid 31); generators
    # and custom iterators still go through StopIteration and are caught here once.
    if __utiny_raw_eq(__utiny_obj_class_id(it), 31):
        return __py_seq_next(it)
    try:
        return __utiny_next(it)
    except StopIteration:
        return _MISSING


def _raise_stop_iteration():
    # Fast, non-iterating StopIteration raise: direct allocator + packet, so iterator
    # exhaustion NEVER routes through class instantiation / __py_bind_args / for-loops
    # (which would otherwise recursively re-enter the exhaustion path).
    global _SI_CLS
    if _SI_CLS is None:
        _SI_CLS = _name2cls["StopIteration"]
    inst = __utiny_call_dyn(__utiny_obj_getattr(_SI_CLS, "__alloc__"), [], {})
    __utiny_obj_set_raw(inst, "args", ())
    __utiny_raise_packet(inst, "StopIteration")


def __utiny_next(it):
    if __utiny_raw_eq(__utiny_type_tag(it), 11):
        cid = __utiny_obj_class_id(it)
        if __utiny_raw_eq(cid, 31):
            seq = __utiny_obj_getattr(it, "seq")
            idx = __utiny_obj_getattr(it, "idx")
            if __utiny_raw_ge(idx, __utiny_raw_len(seq)):
                _raise_stop_iteration()
            __utiny_obj_set_raw(it, "idx", idx + 1)
            return __utiny_raw_getitem(seq, idx)
        if __utiny_raw_eq(cid, 24):
            step = __utiny_obj_getattr(it, "__step__")
            return __utiny_call_dyn(step, [it, None], {})
        nx = __utiny_getattr(it, "__next__")
        return __utiny_call(nx, [], {})
    raise TypeError("object is not an iterator")


# ----------------------------------------------------------------------------
# isinstance / issubclass
# ----------------------------------------------------------------------------
def __utiny_isinstance(obj, cls):
    if __utiny_raw_eq(__utiny_type_tag(cls), 7):
        i = 0
        n = __utiny_raw_len(cls)
        while __utiny_raw_lt(i, n):
            if __utiny_isinstance(obj, __utiny_raw_getitem(cls, i)):
                return True
            i += 1
        return False
    target = __utiny_obj_getattr(cls, "__cid__")
    mro = __utiny_obj_getattr(_class_of(obj), "__mro__")
    i = 0
    n = __utiny_raw_len(mro)
    while __utiny_raw_lt(i, n):
        if __utiny_raw_eq(__utiny_obj_getattr(__utiny_raw_getitem(mro, i), "__cid__"), target):
            return True
        i += 1
    return False


def __utiny_issubclass(sub, base):
    if __utiny_raw_eq(__utiny_type_tag(base), 7):
        i = 0
        n = __utiny_raw_len(base)
        while __utiny_raw_lt(i, n):
            if __utiny_issubclass(sub, __utiny_raw_getitem(base, i)):
                return True
            i += 1
        return False
    target = __utiny_obj_getattr(base, "__cid__")
    mro = __utiny_obj_getattr(sub, "__mro__")
    i = 0
    n = __utiny_raw_len(mro)
    while __utiny_raw_lt(i, n):
        if __utiny_raw_eq(__utiny_obj_getattr(__utiny_raw_getitem(mro, i), "__cid__"), target):
            return True
        i += 1
    return False


# ----------------------------------------------------------------------------
# Truthiness / str / repr / len / hash / id
# ----------------------------------------------------------------------------
def __utiny_truthy(x):
    if __utiny_raw_eq(__utiny_type_tag(x), 11):
        cls = _class_of(x)
        m = _class_lookup(cls, "__bool__")
        if m is not _MISSING:
            return __utiny_raw_truthy(__utiny_call(m, [x], {}))
        m = _class_lookup(cls, "__len__")
        if m is not _MISSING:
            return __utiny_raw_ne(__utiny_call(m, [x], {}), 0)
    return __utiny_raw_truthy(x)


def _class_display_name(x):
    cls = _class_of(x)
    if __utiny_obj_hasattr(cls, "__name__"):
        return __utiny_obj_getattr(cls, "__name__")
    return "object"


def __utiny_to_str(x):
    if __utiny_raw_eq(__utiny_type_tag(x), 11):
        cls = _class_of(x)
        m = _class_lookup(cls, "__str__")
        if m is not _MISSING:
            return __utiny_call(m, [x], {})
        m = _class_lookup(cls, "__repr__")
        if m is not _MISSING:
            return __utiny_call(m, [x], {})
    return __utiny_raw_tostr(x)


def __utiny_repr(x):
    if __utiny_raw_eq(__utiny_type_tag(x), 11):
        m = _class_lookup(_class_of(x), "__repr__")
        if m is not _MISSING:
            return __utiny_call(m, [x], {})
        return "<" + _class_display_name(x) + " object>"
    return __utiny_raw_repr(x)


def __utiny_len(x):
    if __utiny_raw_eq(__utiny_type_tag(x), 11):
        m = _class_lookup(_class_of(x), "__len__")
        if m is not _MISSING:
            return __utiny_call(m, [x], {})
        raise TypeError("object of type '" + _class_display_name(x) + "' has no len()")
    return __utiny_raw_len(x)


def __utiny_id(x):
    global _next_uid
    if __utiny_raw_eq(__utiny_type_tag(x), 11):
        if __utiny_obj_hasattr(x, "__uid__"):
            return __utiny_obj_getattr(x, "__uid__")
        _next_uid = _next_uid + 1
        __utiny_obj_set_raw(x, "__uid__", _next_uid)
        return _next_uid
    return __utiny_hash(x)


def __utiny_hash(x):
    tag = __utiny_type_tag(x)
    if __utiny_raw_eq(tag, 2):
        if __utiny_raw_eq(x, -1):
            return -2
        return x
    if __utiny_raw_eq(tag, 1):
        if x:
            return 1
        return 0
    if __utiny_raw_eq(tag, 0):
        return 0
    if __utiny_raw_eq(tag, 5) or __utiny_raw_eq(tag, 6):
        bs = x
        if __utiny_raw_eq(tag, 5):
            bs = __utiny_str_to_bytes(x)
        h = 1469598103934665603
        i = 0
        n = __utiny_len(bs)
        while __utiny_raw_lt(i, n):
            h = ((h ^ bs[i]) * 1099511628211) % 18446744073709551616
            i += 1
        return h
    if __utiny_raw_eq(tag, 7):
        h = 0
        for item in x:
            h = (h * 31 + __utiny_hash(item)) % 18446744073709551616
        return h
    if __utiny_raw_eq(tag, 11):
        m = _class_lookup(_class_of(x), "__hash__")
        if m is not _MISSING:
            return __utiny_call(m, [x], {})
        return __utiny_id(x)
    return __utiny_hash(__utiny_raw_repr(x))


# ----------------------------------------------------------------------------
# Binary / unary operator dispatch with dunder lookup
# ----------------------------------------------------------------------------
def _try_dunder(obj, other, name):
    m = _class_lookup(_class_of(obj), name)
    if m is _MISSING:
        return _MISSING
    if __utiny_raw_eq(__utiny_type_tag(m), 12):
        v = __utiny_call_dyn(m, [obj, other], {})
    else:
        v = __utiny_call(m, [obj, other], {})
    if __utiny_raw_eq(__utiny_type_tag(v), 11) and __utiny_obj_class_id(v) == 46:
        return _MISSING
    return v


def _binop_dunder(a, b, name, rname):
    r = _try_dunder(a, b, name)
    if r is not _MISSING:
        return r
    r = _try_dunder(b, a, rname)
    if r is not _MISSING:
        return r
    raise TypeError("unsupported operand type(s) for binary operator")


def _unop_dunder(a, name):
    m = _class_lookup(_class_of(a), name)
    if m is _MISSING:
        raise TypeError("bad operand type for unary operator")
    return __utiny_call(m, [a], {})


def __utiny_add(a, b):
    if __utiny_raw_ne(__utiny_type_tag(a), 11) and __utiny_raw_ne(__utiny_type_tag(b), 11):
        return __utiny_raw_add(a, b)
    return _binop_dunder(a, b, "__add__", "__radd__")


def __utiny_sub(a, b):
    if __utiny_raw_ne(__utiny_type_tag(a), 11) and __utiny_raw_ne(__utiny_type_tag(b), 11):
        return __utiny_raw_sub(a, b)
    return _binop_dunder(a, b, "__sub__", "__rsub__")


def __utiny_mul(a, b):
    if __utiny_raw_ne(__utiny_type_tag(a), 11) and __utiny_raw_ne(__utiny_type_tag(b), 11):
        return __utiny_raw_mul(a, b)
    return _binop_dunder(a, b, "__mul__", "__rmul__")


def __utiny_truediv(a, b):
    if __utiny_raw_ne(__utiny_type_tag(a), 11) and __utiny_raw_ne(__utiny_type_tag(b), 11):
        if __utiny_raw_eq(b, 0):
            __utiny_raise(__utiny_call(_name2cls["ZeroDivisionError"], ["division by zero"], {}))
        return __utiny_raw_truediv(a, b)
    return _binop_dunder(a, b, "__truediv__", "__rtruediv__")


def __utiny_floordiv(a, b):
    if __utiny_raw_ne(__utiny_type_tag(a), 11) and __utiny_raw_ne(__utiny_type_tag(b), 11):
        if __utiny_raw_eq(b, 0):
            __utiny_raise(__utiny_call(_name2cls["ZeroDivisionError"], ["integer division or modulo by zero"], {}))
        return __utiny_raw_floordiv(a, b)
    return _binop_dunder(a, b, "__floordiv__", "__rfloordiv__")


def __utiny_mod(a, b):
    if __utiny_raw_eq(__utiny_type_tag(a), 5):
        return _str_percent_format(a, b)
    if __utiny_raw_ne(__utiny_type_tag(a), 11) and __utiny_raw_ne(__utiny_type_tag(b), 11):
        if __utiny_raw_eq(b, 0):
            __utiny_raise(__utiny_call(_name2cls["ZeroDivisionError"], ["integer division or modulo by zero"], {}))
        return __utiny_raw_mod(a, b)
    return _binop_dunder(a, b, "__mod__", "__rmod__")


def __utiny_pow(a, b):
    if __utiny_raw_ne(__utiny_type_tag(a), 11) and __utiny_raw_ne(__utiny_type_tag(b), 11):
        if __utiny_raw_eq(a, 0) and __utiny_raw_lt(b, 0):
            __utiny_raise(__utiny_call(_name2cls["ZeroDivisionError"], ["0.0 cannot be raised to a negative power"], {}))
        return __utiny_raw_pow(a, b)
    return _binop_dunder(a, b, "__pow__", "__rpow__")


def __utiny_bitand(a, b):
    if __utiny_raw_ne(__utiny_type_tag(a), 11) and __utiny_raw_ne(__utiny_type_tag(b), 11):
        return __utiny_raw_bitand(a, b)
    return _binop_dunder(a, b, "__and__", "__rand__")


def __utiny_bitor(a, b):
    if __utiny_raw_ne(__utiny_type_tag(a), 11) and __utiny_raw_ne(__utiny_type_tag(b), 11):
        return __utiny_raw_bitor(a, b)
    return _binop_dunder(a, b, "__or__", "__ror__")


def __utiny_bitxor(a, b):
    if __utiny_raw_ne(__utiny_type_tag(a), 11) and __utiny_raw_ne(__utiny_type_tag(b), 11):
        return __utiny_raw_bitxor(a, b)
    return _binop_dunder(a, b, "__xor__", "__rxor__")


def __utiny_shl(a, b):
    if __utiny_raw_ne(__utiny_type_tag(a), 11) and __utiny_raw_ne(__utiny_type_tag(b), 11):
        return __utiny_raw_shl(a, b)
    return _binop_dunder(a, b, "__lshift__", "__rlshift__")


def __utiny_shr(a, b):
    if __utiny_raw_ne(__utiny_type_tag(a), 11) and __utiny_raw_ne(__utiny_type_tag(b), 11):
        return __utiny_raw_shr(a, b)
    return _binop_dunder(a, b, "__rshift__", "__rrshift__")


def __utiny_matmul(a, b):
    return _binop_dunder(a, b, "__matmul__", "__rmatmul__")


def __utiny_iadd(a, b):
    if __utiny_raw_eq(__utiny_type_tag(a), 8):
        __utiny_list_extend(a, b)
        return a
    return __utiny_add(a, b)


def __utiny_neg(a):
    if __utiny_raw_ne(__utiny_type_tag(a), 11):
        return __utiny_raw_neg(a)
    return _unop_dunder(a, "__neg__")


def __utiny_pos(a):
    if __utiny_raw_ne(__utiny_type_tag(a), 11):
        return __utiny_raw_pos(a)
    return _unop_dunder(a, "__pos__")


def __utiny_bitnot(a):
    if __utiny_raw_ne(__utiny_type_tag(a), 11):
        return __utiny_raw_bitnot(a)
    return _unop_dunder(a, "__invert__")


# ----------------------------------------------------------------------------
# Comparisons & containment
# ----------------------------------------------------------------------------
def __utiny_eq(a, b):
    if __utiny_raw_ne(__utiny_type_tag(a), 11) and __utiny_raw_ne(__utiny_type_tag(b), 11):
        return __utiny_raw_eq(a, b)
    r = _try_dunder(a, b, "__eq__")
    if r is not _MISSING:
        return r
    r = _try_dunder(b, a, "__eq__")
    if r is not _MISSING:
        return r
    return __utiny_raw_eq(a, b)


def __utiny_ne(a, b):
    return not __utiny_truthy(__utiny_eq(a, b))


def __utiny_lt(a, b):
    if __utiny_raw_ne(__utiny_type_tag(a), 11) and __utiny_raw_ne(__utiny_type_tag(b), 11):
        return __utiny_raw_lt(a, b)
    r = _try_dunder(a, b, "__lt__")
    if r is not _MISSING:
        return r
    r = _try_dunder(b, a, "__gt__")
    if r is not _MISSING:
        return r
    raise TypeError("'<' not supported between instances")


def __utiny_le(a, b):
    if __utiny_raw_ne(__utiny_type_tag(a), 11) and __utiny_raw_ne(__utiny_type_tag(b), 11):
        return __utiny_raw_le(a, b)
    r = _try_dunder(a, b, "__le__")
    if r is not _MISSING:
        return r
    r = _try_dunder(b, a, "__ge__")
    if r is not _MISSING:
        return r
    raise TypeError("'<=' not supported between instances")


def __utiny_gt(a, b):
    if __utiny_raw_ne(__utiny_type_tag(a), 11) and __utiny_raw_ne(__utiny_type_tag(b), 11):
        return __utiny_raw_gt(a, b)
    r = _try_dunder(a, b, "__gt__")
    if r is not _MISSING:
        return r
    r = _try_dunder(b, a, "__lt__")
    if r is not _MISSING:
        return r
    raise TypeError("'>' not supported between instances")


def __utiny_ge(a, b):
    if __utiny_raw_ne(__utiny_type_tag(a), 11) and __utiny_raw_ne(__utiny_type_tag(b), 11):
        return __utiny_raw_ge(a, b)
    r = _try_dunder(a, b, "__ge__")
    if r is not _MISSING:
        return r
    r = _try_dunder(b, a, "__le__")
    if r is not _MISSING:
        return r
    raise TypeError("'>=' not supported between instances")


def __utiny_contains(container, item):
    if __utiny_raw_eq(__utiny_type_tag(container), 11):
        m = _class_lookup(_class_of(container), "__contains__")
        if m is not _MISSING:
            return __utiny_call(m, [container, item], {})
        it = __utiny_iter(container)
        while True:
            try:
                v = __utiny_next(it)
            except StopIteration:
                return False
            if __utiny_truthy(__utiny_eq(v, item)):
                return True
    return __utiny_raw_contains(item, container)


# ----------------------------------------------------------------------------
# Subscript protocol (with slice objects)
# ----------------------------------------------------------------------------
def _is_slice_like(i):
    if __utiny_raw_ne(__utiny_type_tag(i), 11):
        return False
    if __utiny_raw_eq(__utiny_obj_class_id(i), 33):
        return True
    if __utiny_obj_hasattr(i, "start") and __utiny_obj_hasattr(i, "stop") and __utiny_obj_hasattr(i, "step"):
        return True
    return False


def _check_seq_index(a, i):
    if __utiny_raw_ne(__utiny_type_tag(i), 2) and __utiny_raw_ne(__utiny_type_tag(i), 1):
        __utiny_raise(__utiny_call(_name2cls["TypeError"], ["indices must be integers or slices"], {}))
    n = __utiny_raw_len(a)
    j = i
    if __utiny_raw_lt(j, 0):
        j = j + n
    if __utiny_raw_lt(j, 0) or __utiny_raw_ge(j, n):
        __utiny_raise(__utiny_call(_name2cls["IndexError"], ["index out of range"], {}))
    return j


def __utiny_getitem(a, i):
    if __utiny_raw_eq(__utiny_type_tag(a), 11):
        if __utiny_raw_eq(__utiny_obj_class_id(a), 1):
            return a
        m = _class_lookup(_class_of(a), "__getitem__")
        if m is not _MISSING:
            return __utiny_call(m, [a, i], {})
        raise TypeError("object is not subscriptable")
    if _is_slice_like(i):
        return __utiny_raw_slice_get(a, __utiny_obj_getattr(i, "start"), __utiny_obj_getattr(i, "stop"), __utiny_obj_getattr(i, "step"))
    tag = __utiny_type_tag(a)
    if __utiny_raw_eq(tag, 9):
        if not __utiny_raw_contains(i, a):
            __utiny_raise(__utiny_call(_name2cls["KeyError"], [i], {}))
        return __utiny_raw_getitem(a, i)
    if __utiny_raw_eq(tag, 5) or __utiny_raw_eq(tag, 6) or __utiny_raw_eq(tag, 7) or __utiny_raw_eq(tag, 8):
        return __utiny_raw_getitem(a, _check_seq_index(a, i))
    return __utiny_raw_getitem(a, i)


def __utiny_setitem(a, i, v):
    if __utiny_raw_eq(__utiny_type_tag(a), 11):
        m = _class_lookup(_class_of(a), "__setitem__")
        if m is not _MISSING:
            __utiny_call(m, [a, i, v], {})
            return None
        raise TypeError("object does not support item assignment")
    if _is_slice_like(i):
        __utiny_raw_slice_set(a, __utiny_obj_getattr(i, "start"), __utiny_obj_getattr(i, "stop"), __utiny_obj_getattr(i, "step"), v)
        return None
    if __utiny_raw_eq(__utiny_type_tag(a), 8):
        __utiny_raw_setitem(a, _check_seq_index(a, i), v)
        return None
    __utiny_raw_setitem(a, i, v)
    return None


def __utiny_delitem(a, i):
    if __utiny_raw_eq(__utiny_type_tag(a), 11):
        m = _class_lookup(_class_of(a), "__delitem__")
        if m is not _MISSING:
            __utiny_call(m, [a, i], {})
            return None
        raise TypeError("object does not support item deletion")
    if _is_slice_like(i):
        __utiny_raw_slice_set(a, __utiny_obj_getattr(i, "start"), __utiny_obj_getattr(i, "stop"), __utiny_obj_getattr(i, "step"), [])
        return None
    if __utiny_raw_eq(__utiny_type_tag(a), 8):
        __utiny_raw_delitem(a, _check_seq_index(a, i))
        return None
    if __utiny_type_tag(a) == 9 and not __utiny_raw_contains(i, a):
        __utiny_raise(__utiny_call(_name2cls["KeyError"], [i], {}))
    __utiny_raw_delitem(a, i)
    return None


# ----------------------------------------------------------------------------
# str % formatting (minimal printf-style subset)
# ----------------------------------------------------------------------------
def _str_percent_format(fmt, args):
    if __utiny_raw_ne(__utiny_type_tag(args), 7):
        args = (args,)
    out = []
    ai = 0
    i = 0
    n = __utiny_len(fmt)
    while __utiny_raw_lt(i, n):
        ch = fmt[i]
        if __utiny_raw_ne(ch, "%"):
            __utiny_list_push(out, ch)
            i += 1
            continue
        if __utiny_raw_lt(i + 1, n) and __utiny_raw_eq(fmt[i + 1], "%"):
            __utiny_list_push(out, "%")
            i += 2
            continue
        j = i + 1
        spec = ""
        while __utiny_raw_lt(j, n) and __utiny_raw_contains(fmt[j], "-+ 0#0123456789.*"):
            spec = spec + fmt[j]
            j += 1
        conv = "s"
        if __utiny_raw_lt(j, n):
            conv = fmt[j]
        val = args[ai]
        ai += 1
        if __utiny_raw_eq(conv, "r"):
            body = __utiny_repr(val)
        elif __utiny_raw_eq(conv, "s"):
            body = __utiny_to_str(val)
        elif __utiny_raw_eq(conv, "d") or __utiny_raw_eq(conv, "i"):
            body = __utiny_to_str(__utiny_int_exact(val))
        elif __utiny_raw_eq(conv, "f") or __utiny_raw_eq(conv, "F"):
            body = __utiny_format_f64_prec(__utiny_int_to_float(val), 6)
        elif __utiny_raw_eq(conv, "x"):
            body = _int_to_base(__utiny_int_exact(val), 16, "", False)
        elif __utiny_raw_eq(conv, "X"):
            body = _int_to_base(__utiny_int_exact(val), 16, "", True)
        elif __utiny_raw_eq(conv, "o"):
            body = _int_to_base(__utiny_int_exact(val), 8, "", False)
        else:
            body = __utiny_to_str(val)
        spec_num = ""
        k = 0
        sn = __utiny_len(spec)
        while __utiny_raw_lt(k, sn):
            if __utiny_raw_le("0", spec[k]) and __utiny_raw_le(spec[k], "9"):
                spec_num = spec_num + spec[k]
            k += 1
        if __utiny_raw_gt(__utiny_raw_len(spec_num), 0):
            width = 0
            for dch in spec_num:
                width = width * 10 + (__utiny_ord(dch) - 48)
            if __utiny_raw_lt(__utiny_raw_len(body), width):
                padch = " "
                if __utiny_raw_gt(__utiny_raw_len(spec), 0) and __utiny_raw_eq(spec[0], "0"):
                    padch = "0"
                pad = padch * (width - __utiny_len(body))
                if __utiny_raw_contains("-", spec):
                    body = body + pad
                else:
                    body = pad + body
        __utiny_list_push(out, body)
        i = j + 1
    return _str_join("", out)


def __utiny_int_exact(v):
    tag = __utiny_type_tag(v)
    if __utiny_raw_eq(tag, 2):
        return v
    if __utiny_raw_eq(tag, 1):
        if v:
            return 1
        return 0
    if __utiny_raw_eq(tag, 3):
        return __utiny_float_to_int(v)
    raise TypeError("%d format: an integer is required")


# ----------------------------------------------------------------------------
# Exceptions
# ----------------------------------------------------------------------------
def _base_exc_init(self, *args):
    __utiny_obj_set_raw(self, "args", args)
    return None


def _base_exc_str(self):
    args = __utiny_obj_getattr(self, "args")
    if __utiny_raw_eq(__utiny_raw_len(args), 0):
        return ""
    if __utiny_raw_eq(__utiny_raw_len(args), 1):
        return __utiny_to_str(args[0])
    return __utiny_repr(args)


def _exc_display(x):
    name = _class_display_name(x)
    args = ()
    if __utiny_obj_hasattr(x, "args"):
        args = __utiny_obj_getattr(x, "args")
    if __utiny_raw_eq(__utiny_raw_len(args), 0):
        return name
    if __utiny_raw_eq(__utiny_raw_len(args), 1):
        return name + ": " + __utiny_to_str(args[0])
    return name + ": " + __utiny_repr(args)


def __utiny_raise(x):
    if __utiny_raw_eq(__utiny_type_tag(x), 11) and __utiny_raw_eq(__utiny_obj_class_id(x), 1):
        x = __utiny_call(x, [], {})
    if not __utiny_isinstance(x, _name2cls["BaseException"]):
        x = __utiny_call(_name2cls["TypeError"], ["exceptions must derive from BaseException"], {})
    __utiny_raise_packet(x, _exc_display(x))


def __py_name_error(name):
    x = __utiny_call(_name2cls["NameError"], ["name '" + name + "' is not defined"], {})
    __utiny_raise_packet(x, "NameError: name '" + name + "' is not defined")


def __py_missing_arg(name):
    __utiny_raise(__utiny_call(_name2cls["TypeError"], ["missing required argument: '" + name + "'"], {}))


__utiny_obj_set_raw(_name2cls["BaseException"], "__init__", _base_exc_init)
__utiny_obj_set_raw(_name2cls["BaseException"], "__str__", _base_exc_str)


# ----------------------------------------------------------------------------
# Argument binding & unpacking
# ----------------------------------------------------------------------------
def __py_bind_args(sig, args, kwargs):
    posonly = __utiny_raw_getitem(sig, 0)
    pnames = __utiny_raw_getitem(sig, 1)
    defs = __utiny_raw_getitem(sig, 2)
    kwnames = __utiny_raw_getitem(sig, 3)
    kwdefs = __utiny_raw_getitem(sig, 4)
    has_va = __utiny_raw_truthy(__utiny_raw_getitem(sig, 5))
    has_kw = __utiny_raw_truthy(__utiny_raw_getitem(sig, 6))
    npos = __utiny_raw_len(pnames)
    nargs = __utiny_raw_len(args)
    ndefs = __utiny_raw_len(defs)
    nkwargs = __utiny_raw_len(kwargs)
    out = []
    used = None
    if nkwargs > 0:
        used = __utiny_make_empty_set()
    i = 0
    while __utiny_raw_lt(i, npos):
        nm = __utiny_raw_getitem(pnames, i)
        have = False
        v = None
        if __utiny_raw_lt(i, nargs):
            v = __utiny_raw_getitem(args, i)
            have = True
            if nkwargs > 0 and __utiny_raw_ge(i, posonly) and __utiny_raw_contains(nm, kwargs):
                __utiny_raise(__utiny_call(_name2cls["TypeError"], ["got multiple values for argument '" + nm + "'"], {}))
        elif nkwargs > 0 and __utiny_raw_ge(i, posonly) and __utiny_raw_contains(nm, kwargs):
            v = __utiny_raw_getitem(kwargs, nm)
            __utiny_set_add(used, nm)
            have = True
        else:
            di = i - (npos - ndefs)
            if __utiny_raw_ge(di, 0):
                v = __utiny_raw_getitem(defs, di)
                have = True
        if not have:
            __utiny_raise(__utiny_call(_name2cls["TypeError"], ["missing required positional argument: '" + nm + "'"], {}))
        __utiny_list_push(out, v)
        i += 1
    if __utiny_raw_gt(nargs, npos) and not has_va:
        __utiny_raise(__utiny_call(_name2cls["TypeError"], ["too many positional arguments"], {}))
    if has_va:
        extra = []
        j = npos
        while __utiny_raw_lt(j, nargs):
            __utiny_list_push(extra, __utiny_raw_getitem(args, j))
            j += 1
        __utiny_list_push(out, __utiny_list_to_tuple(extra))
    ki = 0
    nkw = __utiny_raw_len(kwnames)
    while __utiny_raw_lt(ki, nkw):
        nm = __utiny_raw_getitem(kwnames, ki)
        if nkwargs > 0 and __utiny_raw_contains(nm, kwargs):
            __utiny_list_push(out, __utiny_raw_getitem(kwargs, nm))
            __utiny_set_add(used, nm)
        else:
            d = __utiny_raw_getitem(kwdefs, ki)
            if d is _NO_KWDEF:
                __utiny_raise(__utiny_call(_name2cls["TypeError"], ["missing required keyword-only argument: '" + nm + "'"], {}))
            __utiny_list_push(out, d)
        ki += 1
    if has_kw:
        rest = {}
        if nkwargs > 0:
            for k in __utiny_dict_keys(kwargs):
                if not __utiny_raw_contains(k, used):
                    __utiny_raw_setitem(rest, k, __utiny_raw_getitem(kwargs, k))
        __utiny_list_push(out, rest)
    elif nkwargs > 0:
        for k in __utiny_dict_keys(kwargs):
            if not __utiny_raw_contains(k, used):
                __utiny_raise(__utiny_call(_name2cls["TypeError"], ["got an unexpected keyword argument '" + k + "'"], {}))
    return out


def __py_unpack(it, before, has_star, after):
    vals = []
    __utiny_list_extend(vals, it)
    n = __utiny_len(vals)
    if has_star:
        if __utiny_raw_lt(n, before + after):
            __utiny_raise(__utiny_call(_name2cls["ValueError"], ["not enough values to unpack"], {}))
        out = []
        i = 0
        while __utiny_raw_lt(i, before):
            __utiny_list_push(out, vals[i])
            i += 1
        __utiny_list_push(out, vals[before:n - after])
        i = n - after
        while __utiny_raw_lt(i, n):
            __utiny_list_push(out, vals[i])
            i += 1
        return out
    if __utiny_raw_ne(n, before):
        __utiny_raise(__utiny_call(_name2cls["ValueError"], ["too many or not enough values to unpack"], {}))
    return vals


def __py_import_star(src, dst):
    if __utiny_obj_hasattr(src, "__all__"):
        names = __utiny_obj_getattr(src, "__all__")
        for k in names:
            __utiny_obj_setattr(dst, k, __utiny_getattr(src, k))
        return None
    for k in __utiny_dict_keys(__utiny_obj_attrs(src)):
        if not k.startswith("_"):
            __utiny_obj_setattr(dst, k, __utiny_obj_getattr(src, k))
    return None


# ----------------------------------------------------------------------------
# Class construction with deterministic C3 linearization
# ----------------------------------------------------------------------------
def _c3_merge(seqs):
    out = []
    while True:
        nonempty = []
        si = 0
        ns = __utiny_raw_len(seqs)
        while __utiny_raw_lt(si, ns):
            s = __utiny_raw_getitem(seqs, si)
            if __utiny_raw_gt(__utiny_raw_len(s), 0):
                __utiny_list_push(nonempty, s)
            si += 1
        if __utiny_raw_eq(__utiny_raw_len(nonempty), 0):
            return out
        cand = None
        found = False
        i = 0
        nn = __utiny_raw_len(nonempty)
        while __utiny_raw_lt(i, nn):
            s = __utiny_raw_getitem(nonempty, i)
            head = __utiny_raw_getitem(s, 0)
            ok = True
            j = 0
            while __utiny_raw_lt(j, nn) and ok:
                s2 = __utiny_raw_getitem(nonempty, j)
                k = 1
                n2 = __utiny_raw_len(s2)
                while __utiny_raw_lt(k, n2):
                    if __utiny_raw_is(__utiny_raw_getitem(s2, k), head):
                        ok = False
                        break
                    k += 1
                j += 1
            if ok:
                cand = head
                found = True
                break
            i += 1
        if not found:
            __utiny_raise(__utiny_call(_name2cls["TypeError"], ["Cannot create a consistent method resolution order (MRO) for bases"], {}))
        __utiny_list_push(out, cand)
        j = 0
        while __utiny_raw_lt(j, nn):
            s3 = __utiny_raw_getitem(nonempty, j)
            if __utiny_raw_gt(__utiny_raw_len(s3), 0) and __utiny_raw_is(__utiny_raw_getitem(s3, 0), cand):
                __utiny_raw_delitem(s3, 0)
            j += 1


def __utiny_make_class(name, cid, alloc_fn, bases, ns):
    cls = __utiny_make_class_obj()
    __utiny_obj_set_raw(cls, "__name__", name)
    __utiny_obj_set_raw(cls, "__cid__", cid)
    __utiny_obj_set_raw(cls, "__alloc__", alloc_fn)
    if __utiny_raw_eq(__utiny_raw_len(bases), 0):
        bases = [_name2cls["object"]]
    __utiny_obj_set_raw(cls, "__bases__", __utiny_list_to_tuple(bases))
    seqs = []
    for b in bases:
        __utiny_list_push(seqs, __utiny_raw_slice_get(__utiny_obj_getattr(b, "__mro__"), None, None, None))
    __utiny_list_push(seqs, __utiny_raw_slice_get(bases, None, None, None))
    mro = [cls]
    for c in _c3_merge(seqs):
        __utiny_list_push(mro, c)
    __utiny_obj_set_raw(cls, "__mro__", mro)
    for k in __utiny_dict_keys(ns):
        __utiny_obj_set_raw(cls, k, __utiny_raw_getitem(ns, k))
    _class_registry[cid] = cls
    return cls
"#;
