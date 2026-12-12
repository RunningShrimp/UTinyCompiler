// Deterministic virtual `py3/0.1` standard library source for the `codecs` module (FIX-10, SPEC-PY-001 AC-PY-08).
pub(super) const PY_STD_CODECS: &str = r##"class CodecInfo:
    def __init__(self, name):
        self.name = name

def lookup(encoding):
    return CodecInfo(encoding)

def register(codec):
    return None

def encode(obj, encoding="utf-8", errors="strict"):
    return obj.encode(encoding, errors)

def decode(obj, encoding="utf-8", errors="strict"):
    return obj.decode(encoding, errors)

BOM_UTF8 = b"\xef\xbb\xbf"
BOM_UTF16_LE = b"\xff\xfe"
BOM_UTF16_BE = b"\xfe\xff"
"##;
