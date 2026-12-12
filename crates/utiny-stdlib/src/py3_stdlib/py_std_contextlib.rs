// Deterministic virtual `py3/0.1` standard library source for the `contextlib` module (FIX-10, SPEC-PY-001 AC-PY-08).
pub(super) const PY_STD_CONTEXTLIB: &str = r##"class AbstractContextManager:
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
