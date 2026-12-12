use super::*;

pub const VIRTUAL_PY3_STDLIB_MODULES: &[&str] = &[
    "__future__",
    "abc",
    "bisect",
    "collections",
    "collections.abc",
    "copy",
    "dataclasses",
    "datetime",
    "functools",
    "heapq",
    "itertools",
    "json",
    "math",
    "operator",
    "re",
    "string",
    "sys",
    "types",
    "typing",
    "warnings",
    "contextlib",
    "queue",
    "weakref",
    "codecs",
    "hashlib",
];

pub(super) const UNSUPPORTED_HOST_ROOTS: &[&str] = &[
    "asyncio",
    "cffi",
    "concurrent",
    "ctypes",
    "fcntl",
    "ftplib",
    "glob",
    "http",
    "io",
    "mmap",
    "multiprocessing",
    "nt",
    "os",
    "pathlib",
    "posix",
    "random",
    "resource",
    "select",
    "selectors",
    "shutil",
    "signal",
    "smtplib",
    "socket",
    "sqlite3",
    "ssl",
    "subprocess",
    "telnetlib",
    "tempfile",
    "threading",
    "time",
    "urllib",
    "webbrowser",
    "winreg",
    "xmlrpc",
    "_thread",
];

pub fn is_virtual_py3_stdlib(module: &str) -> bool {
    VIRTUAL_PY3_STDLIB_MODULES.contains(&module)
}

pub fn is_unsupported_host_py3_module(module: &str) -> bool {
    let root = module.split('.').next().unwrap_or(module);
    UNSUPPORTED_HOST_ROOTS.contains(&root)
}

pub fn virtual_py3_stdlib_source(module: &str) -> Option<&'static str> {
    Some(match module {
        "__future__" => PY_STD_FUTURE,
        "abc" => PY_STD_ABC,
        "bisect" => PY_STD_BISECT,
        "collections" => PY_STD_COLLECTIONS,
        "collections.abc" => PY_STD_COLLECTIONS_ABC,
        "copy" => PY_STD_COPY,
        "dataclasses" => PY_STD_DATACLASSES,
        "datetime" => PY_STD_DATETIME,
        "functools" => PY_STD_FUNCTOOLS,
        "heapq" => PY_STD_HEAPQ,
        "itertools" => PY_STD_ITERTOOLS,
        "json" => PY_STD_JSON,
        "math" => PY_STD_MATH,
        "operator" => PY_STD_OPERATOR,
        "re" => PY_STD_RE,
        "string" => PY_STD_STRING,
        "sys" => PY_STD_SYS,
        "types" => PY_STD_TYPES,
        "typing" => PY_STD_TYPING,
        "warnings" => PY_STD_WARNINGS,
        "contextlib" => PY_STD_CONTEXTLIB,
        "queue" => PY_STD_QUEUE,
        "weakref" => PY_STD_WEAKREF,
        "codecs" => PY_STD_CODECS,
        "hashlib" => PY_STD_HASHLIB,
        _ => return None,
    })
}

pub fn py3_stdlib_digest() -> String {
    let mut buf = Vec::new();
    for m in VIRTUAL_PY3_STDLIB_MODULES {
        buf.extend_from_slice(m.as_bytes());
        buf.push(0);
        if let Some(src) = virtual_py3_stdlib_source(m) {
            buf.extend_from_slice(src.as_bytes());
        }
        buf.push(0);
    }
    digest_bytes(&buf)
}

pub(super) const PY_STD_FUTURE: &str = r##"annotations = True
"##;

pub(super) const PY_STD_ABC: &str = r##"class ABC:
    pass

def abstractmethod(fn):
    return fn
"##;

pub(super) const PY_STD_WARNINGS: &str = r##"def warn(message, category=None, stacklevel=1):
    return None
"##;

pub(super) const PY_STD_TYPES: &str = r##"def MappingProxyType(mapping):
    return dict(mapping)

class SimpleNamespace:
    def __init__(self, **kwargs):
        for k, v in kwargs.items():
            setattr(self, k, v)
"##;

pub(super) const PY_STD_SYS: &str = r##"class _StdoutStream:
    def write(self, s):
        return __utiny_write_stdout(s)
    def flush(self):
        return None

class _StderrStream:
    def write(self, s):
        return __utiny_write_stderr(s)
    def flush(self):
        return None

stdout = _StdoutStream()
stderr = _StderrStream()
maxsize = 9223372036854775807
version_info = (3, 12, 0, "final", 0)
recursionlimit = 1000

def getrecursionlimit():
    return recursionlimit

def setrecursionlimit(n):
    global recursionlimit
    recursionlimit = n
"##;
