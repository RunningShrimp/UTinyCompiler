pub(super) const PY_STD_DATACLASSES: &str = r##"class FrozenInstanceError(AttributeError):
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

pub(super) const PY_STD_TYPING: &str = r##"class _TypingForm:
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
