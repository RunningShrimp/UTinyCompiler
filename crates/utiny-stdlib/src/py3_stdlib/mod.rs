//! Deterministic offline virtual Python 3.12+ standard library (`SPEC-PY-001 AC-PY-08`).
//!
//! Provides pure-compute implementations of `math`, `itertools`, `functools`, `collections`,
//! `collections.abc`, `json`, `re`, `dataclasses`, `typing`, `operator`, `heapq`, `bisect`,
//! `string`, `copy`, `sys`, `types`, `warnings`, `abc`, `datetime`, and `__future__`.
//! Zero host IO, zero wall clock, zero network, zero C extensions.

use utiny_core::source::digest_bytes;

mod py_std_codecs;
mod py_std_contextlib;
mod py_std_dataclasses;
mod py_std_functools;
mod py_std_hashlib;
mod py_std_heapq;
mod py_std_itertools;
mod py_std_json;
mod py_std_math;
mod py_std_operator;
mod py_std_queue;
mod py_std_weakref;
mod virtual_py3_stdlib_modules;

use py_std_codecs::PY_STD_CODECS;
use py_std_contextlib::PY_STD_CONTEXTLIB;
use py_std_dataclasses::{PY_STD_DATACLASSES, PY_STD_TYPING};
use py_std_functools::{PY_STD_COLLECTIONS, PY_STD_COLLECTIONS_ABC, PY_STD_FUNCTOOLS};
use py_std_hashlib::PY_STD_HASHLIB;
pub use py_std_heapq::PY_BUILTINS_RUNTIME;
use py_std_heapq::{PY_STD_BISECT, PY_STD_COPY, PY_STD_DATETIME, PY_STD_HEAPQ, PY_STD_STRING};
use py_std_itertools::PY_STD_ITERTOOLS;
use py_std_json::{PY_STD_JSON, PY_STD_RE};
use py_std_math::PY_STD_MATH;
use py_std_operator::PY_STD_OPERATOR;
use py_std_queue::PY_STD_QUEUE;
use py_std_weakref::PY_STD_WEAKREF;
pub use virtual_py3_stdlib_modules::{
    VIRTUAL_PY3_STDLIB_MODULES, is_unsupported_host_py3_module, is_virtual_py3_stdlib,
    py3_stdlib_digest, virtual_py3_stdlib_source,
};
