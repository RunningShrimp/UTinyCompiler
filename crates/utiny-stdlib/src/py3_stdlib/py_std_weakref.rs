// Deterministic virtual `py3/0.1` standard library source for the `weakref` module (FIX-10, SPEC-PY-001 AC-PY-08).
pub(super) const PY_STD_WEAKREF: &str = r##"class WeakKeyDictionary:
    def __init__(self):
        self._data = {}

    def __getitem__(self, key):
        return self._data[key]

    def __setitem__(self, key, value):
        self._data[key] = value

    def __len__(self):
        return len(self._data)

    def get(self, key, default=None):
        if key in self._data:
            return self._data[key]
        return default

    def pop(self, key, *args):
        return self._data.pop(key)

    def clear(self):
        self._data = {}

class WeakValueDictionary(WeakKeyDictionary):
    pass

def ref(ob, callback=None):
    return ob

def proxy(ob, callback=None):
    return ob
"##;
