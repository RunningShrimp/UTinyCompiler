// Deterministic virtual `py3/0.1` standard library source for the `hashlib` module (FIX-10, SPEC-PY-001 AC-PY-08).
pub(super) const PY_STD_HASHLIB: &str = r##"# Deterministic py3/0.1 has no hashing primitives, so hashlib exposes its
# real API surface while every algorithm invocation fails honestly.
class _Hash:
    def __init__(self, name):
        self.name = name

    def update(self, data):
        raise ValueError("hashlib algorithms are unavailable in the deterministic py3/0.1 profile")

    def digest(self):
        raise ValueError("hashlib algorithms are unavailable in the deterministic py3/0.1 profile")

    def hexdigest(self):
        raise ValueError("hashlib algorithms are unavailable in the deterministic py3/0.1 profile")

def _new_hash(name, data):
    return _Hash(name)

def new(name, data=b""):
    return _new_hash(name, data)

def md5(data=b""):
    return _new_hash("md5", data)

def sha1(data=b""):
    return _new_hash("sha1", data)

def sha224(data=b""):
    return _new_hash("sha224", data)

def sha256(data=b""):
    return _new_hash("sha256", data)

def sha384(data=b""):
    return _new_hash("sha384", data)

def sha512(data=b""):
    return _new_hash("sha512", data)
"##;
