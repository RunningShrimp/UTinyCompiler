//! Comprehensive Strict TDD Acceptance Suite for Python 3.12+ (`py3/0.1`) Frontend (`SPEC-PY-001`).

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::Value;
use utiny_compiler::driver::cache::CacheMode;
use utiny_compiler::{ProjectInput, Session};
use utiny_ir::v2::RunLimitsV2;

const ALL_PY3_SPEC_CODES: &[&str] = &[
    "E-PY-LEX",
    "E-PY-INDENT",
    "E-PY-SYNTAX",
    "E-PY-BIND",
    "E-PY-NONLOCAL",
    "E-PY-TYPE",
    "E-PY-CALL-ARGS",
    "E-PY-RETURN-TYPE",
    "E-PY-MISSING-RETURN",
    "E-PY-IMPORT-NOT-FOUND",
    "E-PY-IMPORT-CYCLE",
    "E-PY-MRO-INCONSISTENT",
    "E-PY-CONST-DIV-ZERO",
    "E-PY-CONST-BOUNDS",
    "E-PY-UNSUPPORTED",
    "W-PY-UNUSED-LOCAL",
    "W-PY-UNUSED-PARAM",
    "W-PY-UNUSED-IMPORT",
    "W-PY-UNREACHABLE",
    "W-PY-CONST-CONDITION",
    "W-PY-DEFAULT-MUTABLE",
];

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let path = std::env::temp_dir().join(format!(
            "utiny-py3-tdd-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).expect("create temp project dir");
        Self(path)
    }

    fn write(&self, rel: &str, contents: &str) -> PathBuf {
        let full = self.0.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).expect("create parent");
        }
        fs::write(&full, contents).expect("write fixture");
        full
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.0.join(rel)
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn write_single_manifest(p: &TempProject, main_src: &str) -> PathBuf {
    p.write("main.py", main_src);
    p.write(
        "project.json",
        r#"{
  "language_profile": "py3/0.1",
  "target": "utiny-vm64-v2",
  "files": ["main.py"],
  "stdlib": true
}"#,
    )
}

fn build_and_run_single(tag: &str, src: &str) -> String {
    build_and_run_single_with_steps(tag, src, RunLimitsV2::default().max_steps)
}

/// Runs a single-file project with an explicit VM step budget. The heavy
/// acceptance programs (full stdlib sweep, real-world idioms) legitimately
/// need more than the 1M-step default on the DynValue tree-walking VM: every
/// Python local is a heap cell and every attribute resolves dynamically.
/// The budget here is a runaway-guard only (well under `MAX_STEP_BUDGET` =
/// 10M); determinism is enforced by the exact-stdout assertions and the `re`
/// engine's own fixed backtracking budget, not by the step ceiling.
fn build_and_run_single_with_steps(tag: &str, src: &str, max_steps: u64) -> String {
    let p = TempProject::new(tag);
    let manifest = write_single_manifest(&p, src);
    let sess = Session::new();
    let input = ProjectInput::from_manifest_file(&manifest).expect("load manifest");
    let built = sess.build(&input).unwrap_or_else(|e| {
        panic!("build failed for {tag}:\n{e:#?}");
    });
    let limits = RunLimitsV2 {
        max_steps,
        ..RunLimitsV2::default()
    };
    let out = built
        .program
        .execute_entry(limits)
        .unwrap_or_else(|e| panic!("runtime fault for {tag}: {e:#?}"));
    match out {
        utiny_compiler::driver::artifact_io::RunOutput::V2(res) => {
            String::from_utf8(res.stdout).expect("UTF-8 stdout")
        }
        _ => panic!("expected IR v2 output"),
    }
}

fn check_single(tag: &str, src: &str, deny_warnings: bool) -> utiny_compiler::driver::CheckOutcome {
    let p = TempProject::new(tag);
    let manifest = write_single_manifest(&p, src);
    let sess = Session::new().with_deny_warnings(deny_warnings);
    let input = ProjectInput::from_manifest_file(&manifest).expect("load manifest");
    sess.check(&input)
}

fn utiny_bin() -> &'static Path {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        if let Some(p) = option_env!("CARGO_BIN_EXE_utiny") {
            return PathBuf::from(p);
        }
        let exe = std::env::current_exe().expect("current_exe");
        let profile_dir = exe
            .parent()
            .and_then(Path::parent)
            .expect("target profile dir");
        let bin_name = if cfg!(windows) { "utiny.exe" } else { "utiny" };
        let candidate = profile_dir.join(bin_name);
        let status = Command::new("cargo")
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .args(["build", "--locked", "-p", "utiny-cli", "--bin", "utiny"])
            .status()
            .expect("build utiny");
        assert!(status.success(), "cargo build --bin utiny failed");
        candidate
    })
}

fn run_cli(cwd: &Path, args: &[&str]) -> Output {
    Command::new(utiny_bin())
        .current_dir(cwd)
        .args(args)
        .output()
        .expect("spawn utiny")
}

// ============================================================================
// TEST-PY-LEX-01: Indentation, Continuation, f-strings, raw/bytes, underscores
// ============================================================================
#[test]
fn test_py_lex_01_indentation_strings_fstrings_and_numbers() {
    let src = r#"# Leading comment
def demo():
    x = (
        1_000
        + 0xff_00
        + 0b1010_0101
        + 0o7_7
    )
    y = 1 + \
        2 + \
        3
    pi_approx = 3.14_159
    raw = r"line1\nline2"
    raw_f = rf"val={y}\t{{ok}}"
    tri = """alpha
beta"""
    adj = "hello" " " "world"
    bs = b"ABC\x44"
    f_basic = f"{adj}: {pi_approx:.2f} {raw!r}"
    print(x)
    print(y)
    print(raw)
    print(raw_f)
    print(tri)
    print(bs[0], bs[3], len(bs))
    print(f_basic)

demo()
"#;
    let stdout = build_and_run_single("lex01", src);
    let expected = concat!(
        "66508\n",
        "6\n",
        "line1\\nline2\n",
        "val=6\\t{ok}\n",
        "alpha\nbeta\n",
        "65 68 4\n",
        "hello world: 3.14 'line1\\\\nline2'\n",
    );
    assert_eq!(stdout, expected);

    // Mixed tabs and spaces must report E-PY-INDENT
    let bad_indent = "def f():\n    x = 1\n\ty = 2\n    return x + y\n";
    let res = check_single("lex-indent", bad_indent, false);
    assert!(!res.ok);
    assert!(
        res.diagnostics.iter().any(|d| d.code == "E-PY-INDENT"),
        "expected E-PY-INDENT, got: {:#?}",
        res.diagnostics
    );

    // Unterminated string literal must report E-PY-LEX
    let bad_lex = "x = \"unterminated\n";
    let res2 = check_single("lex-unterm", bad_lex, false);
    assert!(!res2.ok);
    assert!(
        res2.diagnostics.iter().any(|d| d.code == "E-PY-LEX"),
        "expected E-PY-LEX, got: {:#?}",
        res2.diagnostics
    );
}

// ============================================================================
// TEST-PY-TYPES-01: BigInt, Containers, Insertion-Ordered Dict, Slicing, Unpacking, Comprehensions
// ============================================================================
#[test]
fn test_py_types_01_bigint_containers_slicing_unpacking_and_comprehensions() {
    let src = r#"# Arbitrary precision integers & Python floor division/mod
big = 2 ** 100
print(big)
print(-7 // 2, -7 % 2)
print(True + True, isinstance(True, int))

# Complex & UTF-8 str indexing/slicing
c = (3 + 4j) + (1 - 2j)
print(c)
u = "héllo世界"
print(len(u), u[1], u[-2:], u[::-1])

# List slicing & slice assignment
xs = [0, 1, 2, 3, 4, 5]
print(xs[-1], xs[1:5:2], xs[::-2])
xs[1:3] = [10, 20, 30]
print(xs)

# Insertion-ordered dict & dict merge `|`
d1 = {"b": 1, "a": 2, "c": 3}
d2 = {"a": 20, "d": 4}
dm = d1 | d2
print(list(dm.keys()), list(dm.values()))

# Tuple & Set operations
t = (1, "x", (2, 3))
print(t[2][1])
s1 = {1, 2, 3}
s2 = {2, 3, 4}
print(sorted(list(s1 | s2)), sorted(list(s1 & s2)), sorted(list(s1 - s2)), sorted(list(s1 ^ s2)))

# Starred unpacking, chained comparisons, conditional expr, walrus
first, *mid, last = [10, 20, 30, 40, 50]
print(first, mid, last)
n = 7
print(0 <= n < 10, 0 <= n < 5)
msg = "big" if (k := n * 2) > 10 else "small"
print(msg, k)

# List/Dict/Set comprehensions & generator expression
sq = [x * x for x in range(6) if x % 2 == 0]
mp = {x: x + 1 for x in range(3)}
st = sorted(list({x % 3 for x in range(7)}))
gsum = sum(x * 3 for x in range(5) if x > 0)
print(sq)
print(mp)
print(st)
print(gsum)
"#;
    let stdout = build_and_run_single("types01", src);
    let expected = concat!(
        "1267650600228229401496703205376\n",
        "-4 1\n",
        "2 True\n",
        "(4+2j)\n",
        "7 é 世界 界世olléh\n",
        "5 [1, 3] [5, 3, 1]\n",
        "[0, 10, 20, 30, 3, 4, 5]\n",
        "['b', 'a', 'c', 'd'] [1, 20, 3, 4]\n",
        "3\n",
        "[1, 2, 3, 4] [2, 3] [1] [1, 4]\n",
        "10 [20, 30, 40] 50\n",
        "True False\n",
        "big 14\n",
        "[0, 4, 16]\n",
        "{0: 1, 1: 2, 2: 3}\n",
        "[0, 1, 2]\n",
        "30\n",
    );
    assert_eq!(stdout, expected);
}

// ============================================================================
// TEST-PY-GEN-DECOR-01: Closures, nonlocal, *args/**kwargs, Decorators, Generators
// ============================================================================
#[test]
fn test_py_gen_decor_01_closures_params_decorators_and_generators() {
    let src = r#"total_calls = 0

def make_counter(start: int):
    count = start
    def inc(step: int = 1) -> int:
        nonlocal count
        global total_calls
        count += step
        total_calls += 1
        return count
    return inc

c = make_counter(10)
print(c(), c(5), total_calls)

def flexible(a, /, b=2, *args, scale=1, **kwargs):
    s = a + b + sum(args)
    for v in kwargs.values():
        s += v
    return s * scale

print(flexible(1, 3, 4, 5, scale=2, x=6, y=7))

def add_tag(prefix: str):
    def deco(fn):
        def wrapper(*args, **kwargs):
            return f"{prefix}:{fn(*args, **kwargs)}"
        return wrapper
    return deco

@add_tag("OK")
def greet(name: str) -> str:
    return f"hi {name}"

print(greet("utiny"))

# Generators with yield, yield from, next(), StopIteration, try/finally
def sub_gen(n: int):
    try:
        for i in range(n):
            yield i * 10
    finally:
        print("sub-done")

def pipeline(n: int):
    yield -1
    yield from sub_gen(n)
    yield 99

g = pipeline(3)
print(next(g), next(g), list(g))

# Exhausted generator raises StopIteration
try:
    next(g)
except StopIteration:
    print("stopped")
"#;
    let stdout = build_and_run_single("gen_decor01", src);
    let expected = concat!(
        "11 16 2\n",
        "52\n",
        "OK:hi utiny\n",
        "sub-done\n",
        "-1 0 [10, 20, 99]\n",
        "stopped\n",
    );
    assert_eq!(stdout, expected);
}

// ============================================================================
// TEST-PY-MRO-EXC-01: Classes, Diamond C3 MRO, super(), Magic Methods, @dataclass, with, Exceptions
// ============================================================================
#[test]
fn test_py_mro_exc_01_classes_c3_mro_magic_dataclass_with_and_exceptions() {
    let src = r#"from dataclasses import dataclass, field, asdict, astuple

class A:
    def trace(self):
        return ["A"]

class B(A):
    def trace(self):
        return ["B"] + super().trace()

class C(A):
    def trace(self):
        return ["C"] + super().trace()

class D(B, C):
    def trace(self):
        return ["D"] + super().trace()

d = D()
print(d.trace(), isinstance(d, A), issubclass(D, C))

class Vec:
    def __init__(self, x: int, y: int):
        self._x = x
        self._y = y

    @property
    def x(self) -> int:
        return self._x

    @x.setter
    def x(self, val: int) -> None:
        self._x = val

    @staticmethod
    def origin():
        return Vec(0, 0)

    @classmethod
    def unit(cls):
        return cls(1, 1)

    def __add__(self, other):
        return Vec(self._x + other._x, self._y + other._y)

    def __neg__(self):
        return Vec(-self._x, -self._y)

    def __eq__(self, other):
        return self._x == other._x and self._y == other._y

    def __lt__(self, other):
        return (self._x, self._y) < (other._x, other._y)

    def __len__(self):
        return 2

    def __getitem__(self, idx):
        return self._x if idx == 0 else self._y

    def __call__(self, scale):
        return Vec(self._x * scale, self._y * scale)

    def __repr__(self):
        return f"Vec({self._x}, {self._y})"

v1 = Vec(2, 3)
v1.x = 4
v2 = Vec.unit()
v3 = (v1 + v2)(2)
print(repr(v3), repr(-v2), v2 < v1, len(v3), v3[0], v3 == Vec(10, 8))

@dataclass(order=True)
class Point:
    x: int
    y: int = 0
    tags: list[str] = field(default_factory=list)

p1 = Point(1, 2)
p2 = Point(1, 3)
p1.tags.append("ok")
print(p1 < p2, asdict(p1), astuple(p2))

class Guard:
    def __init__(self, label: str):
        self.label = label
    def __enter__(self):
        print(f"enter:{self.label}")
        return self.label
    def __exit__(self, exc_type, exc_val, tb):
        print(f"exit:{self.label}")
        return False

class DomainError(Exception):
    pass

def risky(denom: int):
    try:
        with Guard("g1") as lbl:
            print(f"in:{lbl}")
            res = 10 // denom
            return res
    except ZeroDivisionError as e:
        print("caught-zdiv")
        raise DomainError("wrapped") from e
    else:
        print("no-error")
    finally:
        print("finally-ran")

try:
    risky(0)
except DomainError as e:
    print("outer-domain")
"#;
    let stdout = build_and_run_single("mro_exc01", src);
    let expected = concat!(
        "['D', 'B', 'C', 'A'] True True\n",
        "Vec(10, 8) Vec(-1, -1) True 2 10 True\n",
        "True {'x': 1, 'y': 2, 'tags': ['ok']} (1, 3, [])\n",
        "enter:g1\n",
        "in:g1\n",
        "exit:g1\n",
        "caught-zdiv\n",
        "finally-ran\n",
        "outer-domain\n",
    );
    assert_eq!(stdout, expected);

    // Inconsistent C3 MRO must be statically rejected with E-PY-MRO-INCONSISTENT
    let bad_mro = r#"class X:
    pass
class Y:
    pass
class A(X, Y):
    pass
class B(Y, X):
    pass
class Bad(A, B):
    pass
"#;
    let res = check_single("bad-mro", bad_mro, false);
    assert!(!res.ok);
    assert!(
        res.diagnostics
            .iter()
            .any(|d| d.code == "E-PY-MRO-INCONSISTENT"),
        "expected E-PY-MRO-INCONSISTENT, got: {:#?}",
        res.diagnostics
    );

    // Uncaught exception -> E-VM-UNCAUGHT-EXCEPTION with source span & exception type name
    let p = TempProject::new("uncaught");
    let manifest = write_single_manifest(&p, "raise ValueError(\"bad-boom\")\n");
    let built = {
        let _sess = Session::new();
        let input = ProjectInput::from_manifest_file(&manifest).expect("load");
        _sess.build(&input).expect("build")
    };
    let err = built
        .program
        .execute_entry(RunLimitsV2::default())
        .expect_err("expected uncaught exception");
    assert_eq!(err.code, "E-VM-UNCAUGHT-EXCEPTION");
    assert!(
        err.message.contains("ValueError"),
        "expected exception type name in message, got: {}",
        err.message
    );
    assert!(err.primary.is_some(), "expected source span on uncaught");
}

// ============================================================================
// TEST-PY-STDLIB-01: All 8 Virtual Stdlib Modules + Core Helpers
// ============================================================================
#[test]
fn test_py_stdlib_01_eight_virtual_stdlib_modules_and_helpers() {
    let src = r#"import math
import itertools
import functools
import collections
import json
import re
from dataclasses import dataclass
from typing import Optional, Union, Callable, List, Dict, Any, TYPE_CHECKING, cast
import operator
import heapq
import bisect
import string
import copy
import sys

# 1. math
print(math.isqrt(26), math.gcd(24, 36), math.lcm(4, 6), math.factorial(5), math.comb(5, 2), math.perm(5, 2))
print(math.floor(3.7), math.ceil(3.2), math.trunc(-3.9), math.isclose(0.1 + 0.2, 0.3))
print(math.prod([2, 3, 4]))

# 2. itertools
print(list(itertools.chain([1, 2], [3, 4])))
print(list(itertools.islice(itertools.count(10, 2), 4)))
print(list(itertools.accumulate([1, 2, 3, 4])))
print(list(itertools.pairwise([10, 20, 30, 40])))
print(list(itertools.combinations([1, 2, 3], 2)))
print(list(itertools.permutations([1, 2], 2)))
print(list(itertools.product([1, 2], ["a", "b"])))
print(list(itertools.batched([1, 2, 3, 4, 5], 2)))
print(list(itertools.zip_longest([1, 2], [10], fillvalue=0)))

# 3. functools
print(functools.reduce(operator.mul, [1, 2, 3, 4, 5]))
add10 = functools.partial(operator.add, 10)
print(add10(32))

@functools.lru_cache(maxsize=64)
def fib(n: int) -> int:
    if n <= 1:
        return n
    return fib(n - 1) + fib(n - 2)

print(fib(15))

# 4. collections
dq = collections.deque([1, 2, 3])
dq.appendleft(0)
dq.append(4)
print(dq.popleft(), dq.pop(), list(dq))
cnt = collections.Counter("abracadabra")
print(cnt["a"], cnt["z"], cnt.most_common(2))
dd = collections.defaultdict(list)
dd["k"].append(7)
print(dd["k"])
Pair = collections.namedtuple("Pair", ["a", "b"])
pr = Pair(3, 4)
print(pr.a, pr.b, pr[0])

# 5. json
obj = json.loads('{"b": [1, true, null, "hi"], "a": 42}')
print(json.dumps(obj, sort_keys=True))

# 6. re
pat = re.compile(r"(?P<word>[a-z]+)-(\d+)", re.IGNORECASE)
m = pat.search("ID: Foo-123!")
print(m.group(0), m.group("word"), m.group(2))
print(re.findall(r"\d+", "a1b22c333"))
print(re.sub(r"\s+", "_", "hello   world\t!"))
print(re.split(r"[,;]+", "a,b;;c"))

# 7. typing & helpers
val: Optional[int] = cast(int, 99)
print(val, TYPE_CHECKING)
h = [5, 1, 3, 2]
heapq.heapify(h)
heapq.heappush(h, 0)
print(heapq.heappop(h), heapq.heappop(h))
print(bisect.bisect_left([10, 20, 30, 40], 25))
print("0" in string.digits, "a" in string.ascii_lowercase)
orig = [[1, 2], [3]]
deep = copy.deepcopy(orig)
deep[0].append(99)
print(orig[0], deep[0])
sys.stdout.write("sys-ok\n")
"#;
    // See `build_and_run_single_with_steps`: bounded runaway-guard budget.
    let stdout = build_and_run_single_with_steps("stdlib01", src, 8_000_000);
    let expected = concat!(
        "5 12 12 120 10 20\n",
        "3 4 -3 True\n",
        "24\n",
        "[1, 2, 3, 4]\n",
        "[10, 12, 14, 16]\n",
        "[1, 3, 6, 10]\n",
        "[(10, 20), (20, 30), (30, 40)]\n",
        "[(1, 2), (1, 3), (2, 3)]\n",
        "[(1, 2), (2, 1)]\n",
        "[(1, 'a'), (1, 'b'), (2, 'a'), (2, 'b')]\n",
        "[(1, 2), (3, 4), (5,)]\n",
        "[(1, 10), (2, 0)]\n",
        "120\n",
        "42\n",
        "610\n",
        "0 4 [1, 2, 3]\n",
        "5 0 [('a', 5), ('b', 2)]\n",
        "[7]\n",
        "3 4 3\n",
        "{\"a\": 42, \"b\": [1, true, null, \"hi\"]}\n",
        "Foo-123 Foo 123\n",
        "['1', '22', '333']\n",
        "hello_world_!\n",
        "['a', 'b', 'c']\n",
        "99 False\n",
        "0 1\n",
        "2\n",
        "True True\n",
        "[1, 2] [1, 2, 99]\n",
        "sys-ok\n",
    );
    assert_eq!(stdout, expected);
}

// ============================================================================
// TEST-PY-CHECK-01: PEP 484/604 Strict Checks, Typo Help, Warnings, --deny-warnings,
//                   recognized_unsupported, 100% --explain
// ============================================================================
#[test]
fn test_py_check_01_static_checks_warnings_unsupported_and_explain() {
    // 1. Strict annotated type errors, call arg errors, missing return, typo help, const div0/bounds
    let bad_src = r#"def add(a: int, b: int) -> int:
    return a + b

def bad_ret(x: int) -> int:
    if x > 0:
        return "wrong"

def bad_nonlocal():
    nonlocal ghost
    ghost = 1

def check_all():
    total = 42
    x: int = "str"
    y = add(1, "two")
    z = 10 // 0
    arr = [1, 2]
    oob = arr[5]
    return totla + x + y + z + oob
"#;
    let res = check_single("check-errors", bad_src, false);
    assert!(!res.ok);
    let codes: BTreeSet<&str> = res.diagnostics.iter().map(|d| d.code.as_str()).collect();
    for expected_code in [
        "E-PY-RETURN-TYPE",
        "E-PY-MISSING-RETURN",
        "E-PY-NONLOCAL",
        "E-PY-TYPE",
        "E-PY-CALL-ARGS",
        "E-PY-CONST-DIV-ZERO",
        "E-PY-CONST-BOUNDS",
        "E-PY-BIND",
    ] {
        assert!(
            codes.contains(expected_code),
            "expected {expected_code} in diagnostics, got {codes:?}\n{:#?}",
            res.diagnostics
        );
    }
    let bind_diag = res
        .diagnostics
        .iter()
        .find(|d| d.code == "E-PY-BIND")
        .expect("E-PY-BIND");
    assert!(
        bind_diag
            .help
            .iter()
            .any(|h| h.contains("similar name") && h.contains("total")),
        "expected typo suggestion for 'totla' -> 'total', got help: {:?}",
        bind_diag.help
    );

    // 2. Warnings & --deny-warnings
    let warn_src = r#"import math

def f(a: int, unused_p: int, bad_def=[]) -> int:
    tmp = 99
    if True:
        return a + len(bad_def)
    dead = 1
    return dead
"#;
    let w_ok = check_single("check-warn-allow", warn_src, false);
    assert!(w_ok.ok, "warnings should not fail without --deny-warnings");
    let w_codes: BTreeSet<&str> = w_ok.diagnostics.iter().map(|d| d.code.as_str()).collect();
    for wc in [
        "W-PY-UNUSED-IMPORT",
        "W-PY-UNUSED-PARAM",
        "W-PY-DEFAULT-MUTABLE",
        "W-PY-UNUSED-LOCAL",
        "W-PY-CONST-CONDITION",
        "W-PY-UNREACHABLE",
    ] {
        assert!(
            w_codes.contains(wc),
            "expected warning {wc}, got {w_codes:?}"
        );
    }
    let w_deny = check_single("check-warn-deny", warn_src, true);
    assert!(
        !w_deny.ok,
        "warnings MUST fail under --deny-warnings and block artifact emission"
    );

    // 3. recognized_unsupported: eval, exec, compile, open, metaclass, host IO imports (os/socket)
    for (tag, bad_feat) in [
        ("eval", "x = eval('1 + 1')\n"),
        ("exec", "exec('x = 1')\n"),
        ("compile", "c = compile('1', 'a.py', 'eval')\n"),
        ("open", "f = open('a.txt')\n"),
        (
            "metaclass",
            "class M(type):\n    pass\nclass C(metaclass=M):\n    pass\n",
        ),
        ("os", "import os\n"),
        ("socket", "import socket\n"),
    ] {
        let u_res = check_single(&format!("unsup-{tag}"), bad_feat, false);
        assert!(!u_res.ok, "expected {tag} to be rejected");
        assert!(
            u_res
                .diagnostics
                .iter()
                .any(|d| d.code == "E-PY-UNSUPPORTED"),
            "expected E-PY-UNSUPPORTED for {tag}, got: {:#?}",
            u_res.diagnostics
        );
    }

    // 4. Untyped dynamic code MUST NOT produce false positive type errors
    let dyn_src = r#"def poly(x):
    if isinstance(x, int):
        return x + 1
    return x + "!"

print(poly(5), poly("hi"))
"#;
    assert_eq!(build_and_run_single("untyped-ok", dyn_src), "6 hi!\n");

    // 5. 100% --explain coverage for every E-PY-* / W-PY-* code with non-empty bad, good, note
    let session = Session::new();
    for code in ALL_PY3_SPEC_CODES {
        let rule = session
            .explain(code, Some("py3/0.1"))
            .unwrap_or_else(|| panic!("missing --explain entry for {code}"));
        assert!(!rule.summary.trim().is_empty(), "empty summary for {code}");
        assert!(!rule.rule.trim().is_empty(), "empty rule for {code}");
        assert!(!rule.examples.is_empty(), "missing examples for {code}");
        let ex = &rule.examples[0];
        assert!(!ex.bad.trim().is_empty(), "empty bad example for {code}");
        assert!(!ex.good.trim().is_empty(), "empty good example for {code}");
        assert!(
            ex.note.as_deref().is_some_and(|n| !n.trim().is_empty()),
            "empty note in ExplainExample for {code}"
        );
    }
}

// ============================================================================
// TEST-PY-MOD-GRAPH-01: Multi-module pyproject.toml, imports, utiny graph, cycle recovery
// ============================================================================
#[test]
fn test_py_mod_graph_01_multi_module_pyproject_graph_and_cycles() {
    // PY-01: Multi-module pyproject.toml with src/ layout, decorators, C3 MRO, generators
    let p = TempProject::new("mod-py01");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"demo\"\nversion = \"0.1.0\"\n",
    );
    p.write("src/pkg/__init__.py", "from .memo import memoize\n");
    p.write(
        "src/pkg/memo.py",
        r#"def memoize(fn):
    cache = {}
    def wrapped(n):
        if n not in cache:
            cache[n] = fn(n)
        return cache[n]
    return wrapped
"#,
    );
    p.write(
        "src/pkg/hierarchy.py",
        r#"class Base:
    def tag(self):
        return ["Base"]

class Left(Base):
    def tag(self):
        return ["Left"] + super().tag()

class Right(Base):
    def tag(self):
        return ["Right"] + super().tag()

class Diamond(Left, Right):
    def tag(self):
        return ["Diamond"] + super().tag()
"#,
    );
    p.write(
        "src/pkg/stream.py",
        r#"import math

def squares(n: int):
    for i in range(1, n + 1):
        yield i * i

def pipe(n: int):
    yield math.isqrt(16)
    yield from squares(n)
"#,
    );
    p.write(
        "src/main.py",
        r#"from pkg import memoize
from pkg.hierarchy import Diamond
from pkg.stream import pipe

@memoize
def fact(n: int) -> int:
    return 1 if n <= 1 else n * fact(n - 1)

print(fact(6))
print(Diamond().tag())
print(list(pipe(4)))
"#,
    );

    let input = ProjectInput::from_auto_root(p.0.clone()).expect("discover pyproject");
    let sess = Session::new();
    let graph = sess.graph(&input).expect("build dependency graph");
    assert!(
        graph
            .edges
            .iter()
            .any(|e| e.kind == "imports" && e.from == "main" && e.to == "pkg.hierarchy"),
        "expected imports edge main -> pkg.hierarchy, got: {:#?}",
        graph.edges
    );
    assert!(
        graph
            .edges
            .iter()
            .any(|e| e.kind == "links_stdlib" && e.from == "pkg.stream" && e.to == "stdlib:math"),
        "expected links_stdlib edge pkg.stream -> stdlib:math, got: {:#?}",
        graph.edges
    );

    let built = sess.build(&input).expect("build multi-module py3");
    let out = built
        .program
        .execute_entry(RunLimitsV2::default())
        .expect("run multi-module py3");
    let stdout = match out {
        utiny_compiler::driver::artifact_io::RunOutput::V2(r) => {
            String::from_utf8(r.stdout).unwrap()
        }
        _ => panic!("expected v2"),
    };
    assert_eq!(
        stdout,
        "720\n['Diamond', 'Left', 'Right', 'Base']\n[4, 1, 4, 9, 16]\n"
    );

    // PY-02: Circular import + PEP 484 return type mismatch recovered in ONE pass
    let cyc = TempProject::new("mod-cycle");
    cyc.write(
        "a.py",
        "import b\n\ndef scale(x: int) -> int:\n    return \"bad\"\n",
    );
    cyc.write("b.py", "import a\n\nVAL = 1\n");
    let cyc_manifest = cyc.write(
        "project.json",
        r#"{
  "language_profile": "py3/0.1",
  "target": "utiny-vm64-v2",
  "modules": [
    {"id": "a", "files": ["a.py"]},
    {"id": "b", "files": ["b.py"]}
  ],
  "stdlib": true
}"#,
    );
    let cyc_input = ProjectInput::from_manifest_file(&cyc_manifest).expect("load");
    let cyc_check = sess.check(&cyc_input);
    assert!(!cyc_check.ok);
    let cyc_codes: BTreeSet<&str> = cyc_check
        .diagnostics
        .iter()
        .map(|d| d.code.as_str())
        .collect();
    assert!(
        cyc_codes.contains("E-PY-IMPORT-CYCLE"),
        "expected E-PY-IMPORT-CYCLE, got {cyc_codes:?}"
    );
    assert!(
        cyc_codes.contains("E-PY-RETURN-TYPE"),
        "expected E-PY-RETURN-TYPE recovered alongside cycle, got {cyc_codes:?}"
    );

    // Missing module import -> E-PY-IMPORT-NOT-FOUND
    let miss = check_single("missing-import", "import nonexistent_mod_xyz\n", false);
    assert!(!miss.ok);
    assert!(
        miss.diagnostics
            .iter()
            .any(|d| d.code == "E-PY-IMPORT-NOT-FOUND"),
        "expected E-PY-IMPORT-NOT-FOUND, got: {:#?}",
        miss.diagnostics
    );
}

// ============================================================================
// TEST-PY-PARITY-01: Parallel (--jobs 1 == 4), Warm Incremental, Early Cutoff, 3 CLI Formats
// ============================================================================
#[test]
fn test_py_parity_01_parallel_jobs_incremental_and_early_cutoff() {
    let p = TempProject::new("parity01");
    let cache_dir = p.path(".utiny-cache");
    p.write(
        "leaf.py",
        r#"def _secret(x: int) -> int:
    return x + 10

def compute(x: int) -> int:
    return _secret(x)
"#,
    );
    p.write(
        "mid.py",
        r#"from leaf import compute

def double_compute(x: int) -> int:
    return compute(x) * 2
"#,
    );
    p.write(
        "main.py",
        r#"from mid import double_compute
print(double_compute(5))
"#,
    );
    let manifest = p.write(
        "project.json",
        r#"{
  "language_profile": "py3/0.1",
  "target": "utiny-vm64-v2",
  "modules": [
    {"id": "leaf", "files": ["leaf.py"]},
    {"id": "mid", "files": ["mid.py"]},
    {"id": "main", "files": ["main.py"]}
  ],
  "stdlib": true,
  "entry_module": "main"
}"#,
    );

    // 1. --full --jobs 1 vs --jobs 4 produce byte-identical artifacts
    let art1 = p.path("out1.utir");
    let art4 = p.path("out4.utir");
    Session::new()
        .with_cache_mode(CacheMode::Full)
        .with_jobs(1)
        .build_manifest(&manifest, &art1)
        .expect("build j1");
    Session::new()
        .with_cache_mode(CacheMode::Full)
        .with_jobs(4)
        .build_manifest(&manifest, &art4)
        .expect("build j4");
    assert_eq!(fs::read(&art1).unwrap(), fs::read(&art4).unwrap());

    // 2. Cold -> Warm incremental build parity + Early Cutoff on private body change
    let inp1 = ProjectInput::from_manifest_file(&manifest).expect("load1");
    let cold = Session::with_cache_dir(cache_dir.clone())
        .with_jobs(4)
        .build(&inp1)
        .expect("cold");
    let warm = Session::with_cache_dir(cache_dir.clone())
        .with_jobs(4)
        .build(&inp1)
        .expect("warm");
    assert!(
        warm.reuse.modules.hits >= 3,
        "expected warm module hits, got: {:#?}",
        warm.reuse
    );

    // Modify private `_secret` body without changing public `compute(x: int) -> int` interface
    p.write(
        "leaf.py",
        r#"def _secret(x: int) -> int:
    return x + 20

def compute(x: int) -> int:
    return _secret(x)
"#,
    );
    let inp2 = ProjectInput::from_manifest_file(&manifest).expect("load2");
    let ec = Session::with_cache_dir(cache_dir.clone())
        .with_jobs(4)
        .build(&inp2)
        .expect("early cutoff");
    assert!(
        ec.reuse.modules.early_cutoffs >= 1,
        "expected early cutoff after private edit: {:#?}",
        ec.reuse
    );
    let art_inc = p.path("out_inc.utir");
    let art_full = p.path("out_full.utir");
    Session::with_cache_dir(cache_dir)
        .with_jobs(4)
        .build_manifest(&manifest, &art_inc)
        .expect("inc build");
    Session::new()
        .with_cache_mode(CacheMode::Full)
        .with_jobs(1)
        .build_manifest(&manifest, &art_full)
        .expect("full build");
    assert_eq!(fs::read(&art_inc).unwrap(), fs::read(&art_full).unwrap());
    let _ = cold;

    // 3. CLI short/human/json check parity & zero Agent keys
    let cli_p = TempProject::new("cli-formats");
    let cli_manifest = write_single_manifest(&cli_p, "x: int = \"oops\"\n");
    for fmt in ["short", "human", "json"] {
        let o1 = run_cli(
            &cli_p.0,
            &[
                "check",
                "--manifest",
                cli_manifest.to_str().unwrap(),
                "--full",
                "--jobs",
                "1",
                "--error-format",
                fmt,
            ],
        );
        let o4 = run_cli(
            &cli_p.0,
            &[
                "check",
                "--manifest",
                cli_manifest.to_str().unwrap(),
                "--full",
                "--jobs",
                "4",
                "--error-format",
                fmt,
            ],
        );
        assert_eq!(o1.status.code(), Some(1));
        assert_eq!(o1.stderr, o4.stderr, "jobs parity mismatch for fmt={fmt}");
        if fmt == "json" {
            let txt = String::from_utf8(o1.stderr).unwrap();
            let v: Value = serde_json::from_str(txt.lines().next().unwrap()).unwrap();
            assert_eq!(v["code"], "E-PY-TYPE");
            assert!(v.get("action_plan").is_none());
        }
    }
}

// ============================================================================
// TEST-PY-FUZZ-01: Adversarial Malformed Input Fuzzing (Zero Panic, Zero Infinite Loop)
// ============================================================================
#[test]
fn test_py_fuzz_01_adversarial_malformed_inputs_never_panic_or_hang() {
    let deep_defs = "def f():\n".repeat(32);
    let cases = [
        "",
        "   \n\t\n  ",
        "def (",
        "class :\n    pass\n",
        "if True\n    x = 1\nelse\n",
        "f\"unclosed {1 + (2 * [3\"\n",
        "\"\"\"unclosed triple",
        "b\"\\xZZ\"",
        "x = (((((((((((((((((((((",
        "    indented_first_line = 1\n  bad_dedent = 2\n",
        "try:\n    pass\nexcept:\n    pass\nexcept ValueError:\n    pass\n",
        "def f(a, /, *, **kw, *args):\n    yield from\n",
        "a = 1 + * / - ** // % @ := == != <= >=\n",
        "@\n@\ndef ():\n    ...\n",
        "for in range(10):\n    break\n    continue\n",
        "from .... import\nimport ..a..b\n",
        "lambda a, b= : \n",
        "[x for x in for y in]\n",
        "0x_g 0b2 0o9 1e+ 1..2..3\n",
        deep_defs.as_str(),
    ];
    for (idx, src) in cases.iter().enumerate() {
        let res = check_single(&format!("fuzz-{idx}"), src, false);
        let _ = res.diagnostics.len();
    }
}

// ============================================================================
// TEST-PY-REAL-IDIOMS-01: Real-World Idioms from TheAlgorithms, keon/algorithms, tomli
// ============================================================================
#[test]
fn test_py_real_idioms_01_pep695_protocol_dijkstra_and_tomli_patterns() {
    let src = r#"from __future__ import annotations

import re
import sys
from typing import Any, Final, Protocol

TYPE_CHECKING = False
if TYPE_CHECKING:
    from typing import IO

class Comparable(Protocol):
    def __lt__(self, other: object, /) -> bool: ...

def merge_sort[T: Comparable](collection: list[T]) -> list[T]:
    def merge(left: list[T], right: list[T]) -> list[T]:
        result: list[T] = []
        while left and right:
            if right[0] < left[0]:
                result.append(right.pop(0))
            else:
                result.append(left.pop(0))
        result.extend(left)
        result.extend(right)
        return result

    if len(collection) <= 1:
        return collection
    mid = len(collection) // 2
    return merge(merge_sort(collection[:mid]), merge_sort(collection[mid:]))

# Dijkstra idiom (list[float] with int assignment + float("inf"))
dist: list[float] = [float("inf")] * 3
dist[0] = 0
print(merge_sort([5, 1, 4, 2, 3]), dist[0], dist[1] > 1e100)

# tomli idioms: VERBOSE regex with named group, frozenset, int(s, 0), IndexError loop, raise from None
RE_NUM: Final = re.compile(
    r"""
    0(?:x[0-9A-Fa-f](?:_?[0-9A-Fa-f])*|b[01](?:_?[01])*)
    |
    [+-]?(?:0|[1-9](?:_?[0-9])*)(?P<floatpart>(?:\.[0-9]+)?(?:[eE][+-]?[0-9]+)?)
    """,
    flags=re.VERBOSE,
)
m1 = RE_NUM.match("0x1_a", 0)
m2 = RE_NUM.match("3.25", 0)
print(int(m1.group(), 0), m2.group("floatpart"), float(m2.group()))

ws = frozenset(" \t")
s = "  abc"
pos = 0
try:
    while s[pos] in ws:
        pos += 1
except IndexError:
    pass
print(pos, s[pos:], sys.version_info[0])
"#;
    // Bounded runaway-guard budget (see `build_and_run_single_with_steps`).
    let stdout = build_and_run_single_with_steps("real-idioms", src, 8_000_000);
    let expected = concat!("[1, 2, 3, 4, 5] 0 True\n", "26 .25 3.25\n", "2 abc 3\n",);
    assert_eq!(stdout, expected);
}

// ---------------------------------------------------------------------
// FIX-08: relative imports of ancestor packages and deferred
// (function-body) imports must not be reported as circular imports.
// ---------------------------------------------------------------------

#[test]
fn test_py_fix08_rel_parent_import_not_a_cycle() {
    let proj = TempProject::new("fix08-parent");
    proj.write("pkg/__init__.py", "from .core import Core as Core\n");
    proj.write(
        "pkg/core.py",
        "from . import util\n\n\nclass Core:\n    def v(self) -> int:\n        return util.helper()\n",
    );
    proj.write("pkg/util.py", "def helper() -> int:\n    return 7\n");
    let manifest = proj.write(
        "project.json",
        r#"{
  "language_profile": "py3/0.1",
  "target": "utiny-vm64-v2",
  "modules": [
    {"id": "pkg", "files": ["pkg/__init__.py", "pkg/core.py", "pkg/util.py"]}
  ],
  "stdlib": true
}"#,
    );
    let sess = Session::new();
    let input = ProjectInput::from_manifest_file(&manifest).expect("load");
    let check = sess.check(&input);
    let codes: BTreeSet<&str> = check.diagnostics.iter().map(|d| d.code.as_str()).collect();
    assert!(
        !codes.contains("E-PY-IMPORT-CYCLE"),
        "a child importing its own ancestor package is not a cycle: {codes:?}"
    );
}

#[test]
fn test_py_fix08_deferred_function_import_not_a_cycle() {
    // Top-level down-edge (decorators -> core) plus a deferred up-edge
    // (core -> decorators inside a function body) is NOT a cycle in CPython.
    let proj = TempProject::new("fix08-deferred");
    proj.write(
        "core.py",
        "import leaf\n\n\ndef register(fn):\n    from decorators import command\n    return command(fn)\n\n\ndef use(x: int) -> int:\n    return x\n",
    );
    proj.write(
        "decorators.py",
        "from core import use\n\n\ndef command(fn):\n    return fn\n",
    );
    proj.write("leaf.py", "VAL = 1\n");
    let manifest = proj.write(
        "project.json",
        r#"{
  "language_profile": "py3/0.1",
  "target": "utiny-vm64-v2",
  "modules": [
    {"id": "core", "files": ["core.py"]},
    {"id": "decorators", "files": ["decorators.py"]},
    {"id": "leaf", "files": ["leaf.py"]}
  ],
  "stdlib": true
}"#,
    );
    let sess = Session::new();
    let input = ProjectInput::from_manifest_file(&manifest).expect("load");
    let check = sess.check(&input);
    let codes: BTreeSet<&str> = check.diagnostics.iter().map(|d| d.code.as_str()).collect();
    assert!(
        !codes.contains("E-PY-IMPORT-CYCLE"),
        "function-body imports never execute at import time: {codes:?}"
    );

    // Guard: a REAL top-level cycle must still be detected.
    let real = TempProject::new("fix08-real-cycle");
    real.write("x.py", "import y\n\n\ndef fx() -> int:\n    return 1\n");
    real.write(
        "y.py",
        "import x\n\n\ndef fy() -> int:\n    return x.fx()\n",
    );
    let real_manifest = real.write(
        "project.json",
        r#"{
  "language_profile": "py3/0.1",
  "target": "utiny-vm64-v2",
  "modules": [
    {"id": "x", "files": ["x.py"]},
    {"id": "y", "files": ["y.py"]}
  ],
  "stdlib": true
}"#,
    );
    let real_input = ProjectInput::from_manifest_file(&real_manifest).expect("load");
    let real_check = sess.check(&real_input);
    assert!(!real_check.ok, "a real top-level cycle must fail check");
    let real_codes: BTreeSet<&str> = real_check
        .diagnostics
        .iter()
        .map(|d| d.code.as_str())
        .collect();
    assert!(
        real_codes.contains("E-PY-IMPORT-CYCLE"),
        "real cycle must still be reported: {real_codes:?}"
    );
}

// ---------------------------------------------------------------------
// FIX-10: builtin exception table + virtual stdlib coverage.
// ---------------------------------------------------------------------

#[test]
fn test_py_fix10_builtin_exception_table() {
    let proj = TempProject::new("fix10-exc");
    proj.write(
        "m.py",
        "def loader() -> int:\n    try:\n        return 1\n    except ImportError:\n        return 0\n    except OSError:\n        return 2\n    except FileNotFoundError:\n        return 3\n    except KeyError:\n        return 4\n",
    );
    let manifest = proj.write(
        "project.json",
        r#"{
  "language_profile": "py3/0.1",
  "target": "utiny-vm64-v2",
  "modules": [
    {"id": "m", "files": ["m.py"]}
  ],
  "stdlib": true
}"#,
    );
    let sess = Session::new();
    let input = ProjectInput::from_manifest_file(&manifest).expect("load");
    let check = sess.check(&input);
    let codes: BTreeSet<&str> = check.diagnostics.iter().map(|d| d.code.as_str()).collect();
    assert!(
        !codes.contains("E-PY-BIND"),
        "ImportError/OSError/FileNotFoundError must be known builtins: {codes:?}"
    );
    assert!(
        check.ok,
        "deterministic exception handling must check clean"
    );
}

#[test]
fn test_py_fix10_virtual_stdlib_pure_modules() {
    let proj = TempProject::new("fix10-stdlib");
    proj.write(
        "m.py",
        "import contextlib\nimport queue\nimport weakref\nimport codecs\nimport hashlib\n\n\ndef run() -> int:\n    q = queue.Queue()\n    q.put(3)\n    v = q.get()\n    ref = weakref.ref(v)\n    wd = weakref.WeakKeyDictionary()\n    info = codecs.lookup(\"utf-8\")\n    name = info.name\n    h = hashlib.sha1()\n    h.update(\"x\")\n    with contextlib.closing(q):\n        pass\n    return v\n",
    );
    let manifest = proj.write(
        "project.json",
        r#"{
  "language_profile": "py3/0.1",
  "target": "utiny-vm64-v2",
  "modules": [
    {"id": "m", "files": ["m.py"]}
  ],
  "stdlib": true
}"#,
    );
    let sess = Session::new();
    let input = ProjectInput::from_manifest_file(&manifest).expect("load");
    let check = sess.check(&input);
    let codes: BTreeSet<&str> = check.diagnostics.iter().map(|d| d.code.as_str()).collect();
    assert!(
        !codes.contains("E-PY-IMPORT-NOT-FOUND"),
        "contextlib/queue/weakref/codecs/hashlib are pure-computation modules: {codes:?}"
    );
}

#[test]
fn test_py_fix10_closure_and_conditional_def_binding() {
    let proj = TempProject::new("fix10-bind");
    proj.write(
        "m.py",
        "FLAG = 1\n\nif FLAG:\n    def early_use(x: int) -> int:\n        return helper(x)\n\n\ndef helper(x: int) -> int:\n    return x * 2\n\n\ndef outer(items):\n    def _inner(i):\n        return size * i\n\n    size = len(items)\n    return _inner(1)\n",
    );
    let manifest = proj.write(
        "project.json",
        r#"{
  "language_profile": "py3/0.1",
  "target": "utiny-vm64-v2",
  "modules": [
    {"id": "m", "files": ["m.py"]}
  ],
  "stdlib": true
}"#,
    );
    let sess = Session::new();
    let input = ProjectInput::from_manifest_file(&manifest).expect("load");
    let check = sess.check(&input);
    let codes: BTreeSet<&str> = check.diagnostics.iter().map(|d| d.code.as_str()).collect();
    assert!(
        !codes.contains("E-PY-BIND"),
        "closure over later assignment and forward refs to conditionally-defined functions are valid Python: {codes:?}"
    );
    assert!(
        check.ok,
        "valid closure/conditional-def module must check clean"
    );
}
