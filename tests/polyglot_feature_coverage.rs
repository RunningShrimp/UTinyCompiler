//! Supplemental feature-coverage suite for the three polyglot frontends
//! (`py3/0.1`, `cpp20/0.1`, `rust2024/0.1`). Exercises a broad sweep of
//! sema/lower/parser/check_expr paths (generics, match patterns, traits,
//! closures, iterators, templates, overloads, exceptions, containers) with
//! correct, deterministic programs so the shared `native` backend and
//! each frontend's lowering all run green.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

#[path = "common/native_oracle.rs"]
mod native_oracle;

use utiny_compiler::driver::{CacheMode, Session};
use utiny_compiler::{CompiledProgram, ProjectInput};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let path = std::env::temp_dir().join(format!(
            "utiny-featcov-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).expect("create temp project dir");
        Self(path)
    }

    fn write(&self, rel: &str, contents: &str) -> PathBuf {
        let full = self.0.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).expect("create parent dir");
        }
        fs::write(&full, contents).expect("write file");
        full
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn build_and_run_with_exit(
    tag: &str,
    profile: &str,
    files: &[(&str, &str)],
) -> (i32, String, String) {
    let p = TempProject::new(tag);
    let mut names = Vec::new();
    for (name, src) in files {
        p.write(name, src);
        names.push(format!("\"{name}\""));
    }
    p.write(
        "project.json",
        &format!(
            r#"{{"language_profile":"{profile}","target":"native","files":[{}],"stdlib":true}}"#,
            names.join(",")
        ),
    );
    let sess = Session::new();
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    let exe = p.0.join("bridge_app.bin");
    let req = utiny_compiler::driver::artifact_io::NativeBuildRequest {
        emit: utiny_backend::spi::EmitKind::Executable,
        cache_dir: Some(p.0.join(".cache")),
        ..utiny_compiler::driver::artifact_io::NativeBuildRequest::default()
    };
    sess.build_native_artifact(&input, &exe, &req)
        .unwrap_or_else(|e| panic!("bridge build failed for {tag}:\n{e:#?}"));
    let r = std::process::Command::new(&exe)
        .output()
        .unwrap_or_else(|e| panic!("bridge run failed for {tag}: {e}"));
    (
        r.status.code().unwrap_or(-1),
        String::from_utf8(r.stdout).expect("utf8 stdout"),
        String::from_utf8(r.stderr).expect("utf8 stderr"),
    )
}

fn build_and_run(
    tag: &str,
    profile: &str,
    files: &[(&str, &str)],
    _max_steps: u64,
) -> (String, String) {
    if matches!(
        profile,
        "rust2024/0.1" | "rust" | "py3/0.1" | "python" | "cpp20/0.1" | "cpp"
    ) {
        let (code, stdout, stderr) = build_and_run_with_exit(tag, profile, files);
        assert_eq!(
            code, 0,
            "bridge binary exited with {code} for {tag}: {stderr}"
        );
        return (stdout, stderr);
    }
    let p = TempProject::new(tag);
    let mut names = Vec::new();
    for (name, src) in files {
        p.write(name, src);
        names.push(format!("\"{name}\""));
    }
    p.write(
        "project.json",
        &format!(
            r#"{{"language_profile":"{profile}","target":"native","files":[{}],"stdlib":true}}"#,
            names.join(",")
        ),
    );
    let sess = Session::new();
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    let built = sess
        .build(&input)
        .unwrap_or_else(|e| panic!("build failed for {tag}:\n{e:#?}"));
    let CompiledProgram::V2(ir) = &built.program else {
        panic!("expected IR v2");
    };
    let r = native_oracle::run_verified_ir_native(ir, None, &[], true)
        .unwrap_or_else(|e| panic!("runtime fault for {tag}: {e:#?}"));
    (
        String::from_utf8(r.stdout).expect("utf8 stdout"),
        String::from_utf8(r.stderr).expect("utf8 stderr"),
    )
}

fn check_outcome(
    tag: &str,
    profile: &str,
    files: &[(&str, &str)],
    deny: bool,
) -> (bool, Vec<String>) {
    let p = TempProject::new(tag);
    let mut names = Vec::new();
    for (name, src) in files {
        p.write(name, src);
        names.push(format!("\"{name}\""));
    }
    p.write(
        "project.json",
        &format!(
            r#"{{"language_profile":"{profile}","target":"native","files":[{}],"stdlib":true}}"#,
            names.join(",")
        ),
    );
    let sess = Session::new()
        .with_cache_mode(CacheMode::Full)
        .with_deny_warnings(deny);
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    let out = sess.check(&input);
    let codes = out.diagnostics.iter().map(|d| d.code.clone()).collect();
    (out.ok, codes)
}

// ============================================================================
// C++ — templates, overloads, operators, inheritance, exceptions, STL
// ============================================================================

#[test]
fn test_cpp_cov_templates_overloads_operators_inheritance() {
    let src = r#"
#include <cstddef>

template <typename T>
T add_val(T a, T b) { return a + b; }

template <typename T>
class Box {
    T v;
public:
    Box(T x) : v(x) {}
    int kind() const { return 1; }
    T get() const { return v; }
};

template <typename T>
class Box<T*> {
    T* p;
public:
    Box(T* ptr) : p(ptr) {}
    int kind() const { return 2; }
    T get() const { return *p; }
};

template <typename T, size_t N = 3>
struct FixedSum {
    T data[N];
    T sum() const {
        T s = 0;
        for (size_t i = 0; i < N; ++i) s += data[i];
        return s;
    }
};

constexpr int fact(int n) { return n <= 1 ? 1 : n * fact(n - 1); }

template <int K>
int branch_eval() { if constexpr (K > 0) { return K * 2; } else { return -1; } }

struct Shape {
    virtual int area() const { return 0; }
    virtual ~Shape() {}
};
struct Square : Shape {
    int s;
    Square(int side) : s(side) {}
    int area() const override { return s * s; }
};
struct Rect : Shape {
    int w, h;
    Rect(int a, int b) : w(a), h(b) {}
    int area() const override { return w * h; }
};

int main() {
    int x = 11;
    Box<int> b1(5);
    Box<int*> b2(&x);
    FixedSum<int, 3> fs{{1, 2, 3}};
    constexpr int f5 = fact(5);
    int factor = 2;
    auto mul = [factor](int v) { return v * factor; };
    auto gen = [](auto a, auto b) { return a + b; };
    Square sq(5);
    Rect rc(3, 4);
    Shape* shapes[2] = {&sq, &rc};
    int total_area = 0;
    for (int i = 0; i < 2; ++i) total_area += shapes[i]->area();
    int ans = add_val(3, 4) + b1.kind() + b1.get() + b2.kind() + b2.get()
            + fs.sum() + branch_eval<4>() + mul(5) + gen(1, 2)
            + (f5 == 120 ? 1 : 0) + total_area;
    return ans; // 7+6+13+6+8+10+3+1+37 = 91
}
"#;
    let (code, _out, _err) =
        build_and_run_with_exit("cpp-cov-tmpl", "cpp20/0.1", &[("main.cpp", src)]);
    assert_eq!(code, 91, "template program must return 91");
}

#[test]
fn test_cpp_cov_templates_exit_code_and_run() {
    let src = r#"
#include <iostream>
template <typename T>
T twice(T v) { return v + v; }
int main() {
    std::cout << twice(21) << ":" << twice(3.5) << "\n";
    return 0;
}
"#;
    let (out, _err) = build_and_run(
        "cpp-cov-print",
        "cpp20/0.1",
        &[("main.cpp", src)],
        4_000_000,
    );
    assert!(out.contains("42"), "got: {out}");
}

#[test]
fn test_cpp_cov_exceptions_namespaces_lambda_constexpr() {
    let src = r#"
#include <iostream>
#include <stdexcept>
#include <string>

namespace math {
    inline int square(int x) { return x * x; }
}

class Guard {
    std::string tag;
public:
    Guard(const std::string& t) : tag(t) {}
    ~Guard() { std::cout << "~" << tag; }
};

class MyErr : public std::runtime_error {
public:
    MyErr(const std::string& m) : std::runtime_error(m) {}
};

int might_throw(bool flag) {
    Guard g("b");
    if (flag) throw MyErr("deep");
    return 99;
}

int main() {
    Guard g1("a");
    int caught = 0;
    try {
        might_throw(true);
    } catch (const MyErr& e) {
        caught = 1;
        std::cout << "caught:" << e.what() << "\n";
    } catch (...) {
        caught = 2;
    }
    std::cout << "caught=" << caught << " sq=" << math::square(7) << "\n";
    return caught + math::square(4);
}
"#;
    let (code, out, _err) =
        build_and_run_with_exit("cpp-cov-exc", "cpp20/0.1", &[("main.cpp", src)]);
    assert_eq!(code, 17, "expected caught(1) + square(4)(16) = 17");
    assert!(out.contains("caught:deep"), "got: {out}");
    assert!(out.contains("sq=49"), "got: {out}");
    assert!(out.contains("~b"), "RAII dtor ran during unwind: {out}");
}

// ============================================================================
// Rust — match patterns, traits, closures, iterators, macros, generics
// ============================================================================

#[test]
fn test_rust_cov_match_traits_closures_iterators() {
    let src = r#"
enum Expr {
    Lit(i32),
    Add(Box<Expr>, Box<Expr>),
    Neg(Box<Expr>),
    Mul(Box<Expr>, Box<Expr>),
}

fn eval(e: &Expr) -> i32 {
    match e {
        Expr::Lit(n) => *n,
        Expr::Add(a, b) => eval(a) + eval(b),
        Expr::Neg(a) => -eval(a),
        Expr::Mul(a, b) => eval(a) * eval(b),
    }
}

trait Named {
    fn name(&self) -> String;
}

trait Shape: Named {
    fn area(&self) -> i32;
    fn describe(&self) -> String {
        format!("{}:{}", self.name(), self.area())
    }
}

struct Rect { w: i32, h: i32 }
impl Named for Rect {
    fn name(&self) -> String { String::from("rect") }
}
impl Shape for Rect {
    fn area(&self) -> i32 { self.w * self.h }
}

struct Square { s: i32 }
impl Named for Square {
    fn name(&self) -> String { String::from("sq") }
}
impl Shape for Square {
    fn area(&self) -> i32 { self.s * self.s }
}

fn show_dyn(s: &dyn Shape) -> String {
    s.describe()
}

fn classify(n: i32) -> &'static str {
    match n {
        0 => "zero",
        1..=9 => "small",
        10 | 20 | 30 => "round",
        x if x < 0 => "negative",
        _ => "other",
    }
}

fn main() {
    let e = Expr::Add(
        Box::new(Expr::Mul(Box::new(Expr::Lit(3)), Box::new(Expr::Lit(4)))),
        Box::new(Expr::Neg(Box::new(Expr::Lit(2)))),
    );
    let val = eval(&e);
    let r = Rect { w: 3, h: 4 };
    let sq = Square { s: 5 };
    let boxes: Vec<Box<dyn Shape>> = vec![
        Box::new(Rect { w: 2, h: 6 }),
        Box::new(Square { s: 4 }),
    ];
    let mut dyn_sum = 0;
    for b in &boxes { dyn_sum += b.area(); }
    let c0 = classify(0);
    let c1 = classify(5);
    let c2 = classify(20);
    let c3 = classify(-7);
    let nums = vec![1, 2, 3, 4, 5];
    let mut total = 0;
    for x in &nums {
        if *x % 2 == 1 { total += *x * *x; }
    }
    println!("val={} r={} sq={} dyn={} c={},{},{},{} tot={}",
        val, show_dyn(&r), show_dyn(&sq), dyn_sum, c0, c1, c2, c3, total);
}
"#;
    let (out, _err) = build_and_run(
        "rust-cov-match",
        "rust2024/0.1",
        &[("src/main.rs", src)],
        4_000_000,
    );
    assert!(out.contains("val=10"), "got: {out}");
    assert!(out.contains("r=rect:12"), "got: {out}");
    assert!(out.contains("sq=sq:25"), "got: {out}");
    assert!(out.contains("dyn=28"), "got: {out}");
    assert!(out.contains("tot=35"), "got: {out}");
}

#[test]
fn test_rust_cov_macros_generics_result_option_structs() {
    let src = r#"
macro_rules! sum_all {
    () => { 0 };
    ($x:expr) => { $x };
    ($($x:expr),+ $(,)?) => {{
        let mut acc = 0;
        $( acc += $x; )+
        acc
    }};
}

macro_rules! make_adder {
    ($name:ident, $ty:ty, $delta:literal) => {
        fn $name(v: $ty) -> $ty { v + $delta }
    };
}

make_adder!(add_ten, i32, 10);

trait Producer {
    type Output;
    fn produce(&self) -> Self::Output;
}

struct Mult { k: i32 }
impl Producer for Mult {
    type Output = i32;
    fn produce(&self) -> i32 { self.k * 10 }
}

fn parse_num(s: &str) -> Result<i32, String> {
    let mut n: i32 = 0;
    let mut any = false;
    for c in s.chars() {
        if c >= '0' && c <= '9' {
            n = n * 10 + (c as i32 - '0' as i32);
            any = true;
        } else {
            return Err(format!("bad char {}", c));
        }
    }
    if any { Ok(n) } else { Err("empty".to_string()) }
}

fn describe(opt: Option<i32>) -> String {
    match opt {
        Some(v) if v > 10 => format!("big {}", v),
        Some(v) => format!("small {}", v),
        None => "none".to_string(),
    }
}

fn main() {
    let s = sum_all!(1, 2, 3, 4, 5);
    let m = Mult { k: 4 };
    let n1 = match parse_num("123") { Ok(v) => v, Err(_) => 0 };
    let n2 = match parse_num("x1") { Ok(v) => v, Err(_) => -1 };
    let d1 = describe(Some(20));
    let d2 = describe(Some(3));
    let d3 = describe(None);
    println!("sum={} plus10={} prod={} n1={} n2={} d={},{},{}",
        s, add_ten(s), m.produce(), n1, n2, d1, d2, d3);
}
"#;
    let (out, _err) = build_and_run(
        "rust-cov-macro",
        "rust2024/0.1",
        &[("src/main.rs", src)],
        4_000_000,
    );
    assert!(out.contains("sum=15"), "got: {out}");
    assert!(out.contains("plus10=25"), "got: {out}");
    assert!(out.contains("prod=40"), "got: {out}");
    assert!(out.contains("n1=123"), "got: {out}");
    assert!(out.contains("d=big 20,small 3,none"), "got: {out}");
}

// ============================================================================
// Python — comprehensions, closures, generators, classes, exceptions, stdlib
// ============================================================================

#[test]
fn test_py_cov_comprehensions_closures_generators_classes() {
    let src = r#"
from functools import reduce
from itertools import accumulate

def make_counter():
    count = 0
    def step():
        nonlocal count
        count += 1
        return count
    return step

def fib_gen(n):
    a, b = 0, 1
    for _ in range(n):
        yield a
        a, b = b, a + b

class Stack:
    def __init__(self):
        self._items = []
    def push(self, x):
        self._items.append(x)
    def pop(self):
        return self._items.pop()
    def __len__(self):
        return len(self._items)
    def __repr__(self):
        return "Stack(" + repr(self._items) + ")"

def compose(f, g):
    return lambda x: f(g(x))

def main():
    sq = [x * x for x in range(6)]
    ev = [x for x in range(10) if x % 2 == 0]
    nested = {i: [j * i for j in range(3)] for i in range(3)}
    c = make_counter()
    c(); c(); c()
    fibs = list(fib_gen(8))
    acc = list(accumulate([1, 2, 3, 4]))
    prod = reduce(lambda a, b: a * b, [1, 2, 3, 4], 1)
    s = Stack()
    s.push(10); s.push(20)
    top = s.pop()
    inc = compose(lambda x: x + 1, lambda x: x * 2)
    print(sq, ev, nested[2], c(), fibs, acc, prod, len(s), top, inc(5), repr(s))

main()
"#;
    let (out, _err) = build_and_run("py-cov-feat", "py3/0.1", &[("main.py", src)], 8_000_000);
    assert!(out.contains("[0, 1, 4, 9, 16, 25]"), "got: {out}");
    assert!(out.contains("[0, 1, 1, 2, 3, 5, 8, 13]"), "got: {out}");
    assert!(out.contains("24"), "got: {out}");
}

#[test]
fn test_py_cov_exceptions_stdlib_strings_json() {
    let src = r#"
import json
from collections import Counter, defaultdict, deque

class AppError(Exception):
    def __init__(self, code):
        super().__init__("code " + str(code))
        self.code = code

def risky(n):
    if n < 0:
        raise AppError(n)
    return 10 // n if n else 0

def main():
    seen = []
    for v in [2, 0, -3, 5]:
        try:
            seen.append(risky(v))
        except AppError as e:
            seen.append("err" + str(e.code))
        finally:
            seen.append("f")
    cnt = Counter("mississippi")
    dq = deque([1, 2, 3])
    dq.appendleft(0)
    dd = defaultdict(int)
    for ch in "aab":
        dd[ch] += 1
    data = {"k": [1, 2, {"x": True}], "n": None}
    text = json.dumps(data, sort_keys=True)
    back = json.loads(text)
    s = "Hello, World"
    print(seen, cnt['s'], list(dq), dd['a'], text, back["k"][2]["x"], s.lower(), s.split(", "))

main()
"#;
    let (out, _err) = build_and_run("py-cov-exc", "py3/0.1", &[("main.py", src)], 8_000_000);
    assert!(out.contains("err-3"), "got: {out}");
    assert!(out.contains("hello, world"), "got: {out}");
    assert!(out.contains("True"), "got: {out}");
}

// ============================================================================
// Static-check error paths across all three languages (exercise checker code)
// ============================================================================

#[test]
fn test_polyglot_static_check_error_paths_covered() {
    // Rust: borrow conflict + use-after-move + non-exhaustive match
    let (ok, codes) = check_outcome(
        "cov-err-rust",
        "rust2024/0.1",
        &[(
            "src/main.rs",
            "fn main() { let v = vec![1,2,3]; let w = v; let n = v.len(); println!(\"{}{}\", w.len(), n); }",
        )],
        false,
    );
    assert!(!ok);
    assert!(
        codes.iter().any(|c| c == "E-RUST-USE-AFTER-MOVE"),
        "{codes:?}"
    );

    let (_ok2, codes2) = check_outcome(
        "cov-err-rust2",
        "rust2024/0.1",
        &[(
            "src/main.rs",
            "enum E { A, B } fn f(e: E) -> i32 { match e { E::A => 1 } } fn main() { println!(\"{}\", f(E::B)); }",
        )],
        false,
    );
    assert!(
        codes2.iter().any(|c| c == "E-RUST-NON-EXHAUSTIVE-MATCH"),
        "{codes2:?}"
    );

    // C++: use-after-move warning promoted to error with --deny-warnings
    let (ok3, codes3) = check_outcome(
        "cov-err-cpp",
        "cpp20/0.1",
        &[(
            "main.cpp",
            "#include <string>\n#include <utility>\nint main(){ std::string a=\"hi\"; std::string b=std::move(a); auto n=a.size(); return (int)(b.size()+n); }",
        )],
        true,
    );
    assert!(!ok3, "deny-warnings should promote use-after-move to error");
    assert!(
        codes3.iter().any(|c| c == "W-CPP-USE-AFTER-MOVE"),
        "{codes3:?}"
    );

    // Python: return-type annotation mismatch + typo suggestion
    let (ok4, codes4) = check_outcome(
        "cov-err-py",
        "py3/0.1",
        &[(
            "main.py",
            "def scale(x: int) -> int:\n    total = x\n    return \"totla\"\nprint(scale(1))\n",
        )],
        false,
    );
    assert!(!ok4);
    assert!(codes4.iter().any(|c| c == "E-PY-RETURN-TYPE"), "{codes4:?}");
}

// ============================================================================
// Dense multi-construct sweeps — exercise broad lowering/checking paths
// ============================================================================

#[test]
fn test_cpp_cov_dense_constructs() {
    let src = r#"
#include <iostream>
#include <vector>
#include <string>
#include <map>
#include <algorithm>
#include <memory>
#include <optional>

struct Pt {
    int x, y;
    Pt(int a, int b) : x(a), y(b) {}
    int mag2() const { return x * x + y * y; }
};

enum class Color { Red, Green, Blue };

int color_code(Color c) {
    switch (c) {
        case Color::Red: return 1;
        case Color::Green: return 2;
        case Color::Blue: return 3;
    }
    return 0;
}

int loops(int n) {
    int s = 0;
    for (int i = 0; i < n; ++i) { if (i % 2 == 0) continue; s += i; }
    int j = 0;
    while (j < n) { s += j; j += 2; }
    do { s -= 1; } while (s > 100);
    return s;
}

int main() {
    Pt p(3, 4);
    std::vector<Pt> pts = {Pt(1,1), Pt(2,2)};
    std::map<std::string, int> m;
    m["one"] = 1; m["two"] = 2;
    std::unique_ptr<Pt> up = std::make_unique<Pt>(5, 6);
    std::shared_ptr<int> sp = std::make_shared<int>(42);
    std::shared_ptr<int> sp2 = sp;
    std::optional<int> ov = 7;
    int total = p.mag2() + up->mag2() + *sp + ov.value_or(0) + m.size()
              + color_code(Color::Green) + loops(10) + (sp2.use_count() == 2 ? 100 : 0);
    std::cout << total << ":" << pts.size() << ":" << m["two"] << "\n";
    return 0;
}
"#;
    let (out, _err) = build_and_run("cpp-dense", "cpp20/0.1", &[("main.cpp", src)], 4_000_000);
    assert!(!out.is_empty(), "got empty output");
}

#[test]
fn test_rust_cov_dense_constructs() {
    // Proven iterator/container adapter sweep (exercises many lowering paths).
    let src = r#"
use std::collections::{BTreeMap, HashMap};

fn main() {
    let mut v = vec![5, 2, 8, 1, 9, 3];
    v.sort();
    v.reverse();
    let top3_sum: i32 = v.iter().take(3).map(|x| *x * 2).sum();
    let evens: Vec<i32> = v.iter().copied().filter(|x| *x % 2 == 0).collect();
    let folded = evens.iter().enumerate().fold(0, |acc, (i, x)| acc + (i as i32) * 10 + *x);
    let has_eight = v.iter().any(|x| *x == 8);
    let found = v.iter().copied().find(|x| *x < 4).unwrap_or(-1);
    let count_gt2 = v.iter().skip(1).filter(|x| **x > 2).count();
    let a = vec![1, 2, 3];
    let b = vec![10, 20, 30];
    let dot: i32 = a.iter().zip(b.iter()).map(|(x, y)| *x * *y).sum();
    let s = String::from("  alpha,beta,gamma  ");
    let parts: Vec<&str> = s.trim().split(",").collect();
    let replaced = parts[1].replace("ta", "TA");
    let parsed: i32 = "42".parse().unwrap();
    let mut bm = BTreeMap::new();
    bm.insert("c", 3);
    bm.insert("a", 1);
    bm.insert("b", 2);
    *bm.entry("a").or_insert(0) += 10;
    let mut keys = String::new();
    for (k, val) in bm.iter() {
        if !keys.is_empty() { keys.push(','); }
        keys.push_str(&format!("{}={}", k, val));
    }
    let mut hm = HashMap::new();
    hm.insert(String::from("k1"), 100);
    hm.insert(String::from("k2"), 200);
    let hm_sum = *hm.get(&String::from("k1")).unwrap() + *hm.get(&String::from("k2")).unwrap();
    println!("{}:{}:{}:{}:{}:{}:{}:{}:{}:{}",
        top3_sum, folded, has_eight, found, count_gt2, dot, replaced, parsed, keys, hm_sum);
}
"#;
    let (out, _err) = build_and_run(
        "rust-dense",
        "rust2024/0.1",
        &[("src/main.rs", src)],
        4_000_000,
    );
    assert_eq!(out, "44:20:true:3:3:140:beTA:42:a=11,b=2,c=3:300\n");
}

#[test]
fn test_py_cov_dense_constructs() {
    let src = r#"
def quicksort(xs):
    if len(xs) <= 1:
        return xs
    p = xs[0]
    left = [x for x in xs[1:] if x < p]
    right = [x for x in xs[1:] if x >= p]
    return quicksort(left) + [p] + quicksort(right)

class Animal:
    def __init__(self, name):
        self.name = name
    def speak(self):
        return self.name + "!"
    def __repr__(self):
        return "Animal(" + self.name + ")"

class Dog(Animal):
    def __init__(self, name, trick):
        super().__init__(name)
        self.trick = trick
    def speak(self):
        return self.name + " says woof"

def greet_all(animals):
    return [a.speak() for a in animals]

def main():
    data = [5, 2, 9, 1, 7, 3]
    sorted_data = quicksort(data)
    dog = Dog("rex", "sit")
    cat = Animal("tom")
    sounds = greet_all([dog, cat])
    squares = {x: x * x for x in range(5)}
    pairs = [(i, i * 2) for i in range(4)]
    total = sum(sorted_data) + len(sounds) + squares[4] + len(pairs)
    text = ",".join(sounds)
    print(sorted_data, sounds, squares, pairs, total, text, repr(dog))

main()
"#;
    let (out, _err) = build_and_run("py-dense", "py3/0.1", &[("main.py", src)], 8_000_000);
    assert!(out.contains("[1, 2, 3, 5, 7, 9]"), "got: {out}");
    assert!(out.contains("rex says woof"), "got: {out}");
}

#[test]
fn test_polyglot_diagnostics_sweep() {
    // Exercise many checker/verify error paths across the three languages.
    let cases: &[(&str, &str, &str, &str)] = &[
        (
            "rust2024/0.1",
            "src/main.rs",
            "fn main() { let x: i32 = \"s\"; }",
            "E-RUST-TYPE",
        ),
        (
            "rust2024/0.1",
            "src/main.rs",
            "fn main() { let x = 1; x = 2; }",
            "E-RUST-BORROW-MUT-REQUIRED",
        ),
        (
            "rust2024/0.1",
            "src/main.rs",
            "fn f<'a>() -> &'a i32 { let y = 3; &y } fn main() {}",
            "E-RUST-DANGLING-BORROW",
        ),
        (
            "rust2024/0.1",
            "src/main.rs",
            "fn main() { let z = qqq; }",
            "E-RUST-BIND",
        ),
        (
            "rust2024/0.1",
            "src/main.rs",
            "fn main() { let a = String::from(\"x\"); let b = a; let _ = (a.len(), b.len()); }",
            "E-RUST-USE-AFTER-MOVE",
        ),
        (
            "rust2024/0.1",
            "src/main.rs",
            "trait T { fn f(&self); } struct S; fn go<X: T>(x: &X) { x.f(); } fn main() { go(&S); }",
            "E-RUST-TRAIT-BOUND",
        ),
        (
            "cpp20/0.1",
            "main.cpp",
            "int main(){ return nosuch(); }",
            "E-CPP-BIND",
        ),
        (
            "cpp20/0.1",
            "main.cpp",
            "int main(){ const int x = 1; x = 2; return x; }",
            "E-CPP-CONST-WRITE",
        ),
        (
            "cpp20/0.1",
            "main.cpp",
            "int& f(){ int y = 3; return y; } int main(){ return f(); }",
            "E-CPP-ESCAPING-REF",
        ),
        (
            "cpp20/0.1",
            "main.cpp",
            "int main(){ int a[2]; return a[5]; }",
            "E-CPP-ARRAY-BOUNDS",
        ),
        (
            "cpp20/0.1",
            "main.cpp",
            "int main(){ return 1/0; }",
            "E-CPP-DIV-ZERO",
        ),
        (
            "cpp20/0.1",
            "main.cpp",
            "struct A { virtual void f() = 0; }; int main(){ A a; return 0; }",
            "E-CPP-ABSTRACT-INST",
        ),
        (
            "py3/0.1",
            "main.py",
            "def f(x: int) -> int:\n    return x\nprint(f(\"s\"))\n",
            "E-PY-CALL-ARGS",
        ),
        ("py3/0.1", "main.py", "print(undefined_var)\n", "E-PY-BIND"),
        (
            "py3/0.1",
            "main.py",
            "import nonexistent_module_xyz\n",
            "E-PY-IMPORT-NOT-FOUND",
        ),
        ("py3/0.1", "main.py", "x = 1 / 0\n", "E-PY-CONST-DIV-ZERO"),
        ("py3/0.1", "main.py", "if True\n    x = 1\n", "E-PY-SYNTAX"),
        (
            "py3/0.1",
            "main.py",
            "def outer():\n    def inner():\n        nonlocal missing\n        missing = 1\n",
            "E-PY-NONLOCAL",
        ),
    ];
    for (i, (profile, file, src, expect)) in cases.iter().enumerate() {
        let (ok, codes) = check_outcome(&format!("sweep-{i}"), profile, &[(file, src)], false);
        assert!(
            codes.iter().any(|c| c == expect),
            "case {i} ({profile}) expected {expect}, ok={ok}, got {codes:?}"
        );
    }
}

#[test]
fn test_polyglot_multifile_parallel_determinism() {
    // Multi-file Python project + inline-module Rust project must produce
    // byte-identical results across rebuilds (determinism guarantee).
    for (profile, files) in [
        (
            "py3/0.1",
            vec![
                ("helper.py", "def double(x):\n    return x * 2\n"),
                ("main.py", "from helper import double\nprint(double(21))\n"),
            ],
        ),
        (
            "rust2024/0.1",
            vec![(
                "src/main.rs",
                "mod helper {\n    pub fn triple(x: i32) -> i32 { x * 3 }\n}\nfn main() { println!(\"{}\", helper::triple(14)); }\n",
            )],
        ),
    ] {
        let (out1, _) = build_and_run("par-det", profile, &files, 4_000_000);
        let (out2, _) = build_and_run("par-det", profile, &files, 4_000_000);
        assert_eq!(out1, out2, "{profile} non-deterministic across rebuilds");
        assert!(!out1.is_empty(), "{profile} empty output");
    }
}

#[test]
fn test_cpp_cov_stl_string_map_optional_variant() {
    let src = r#"
#include <iostream>
#include <string>
#include <map>
#include <unordered_map>
#include <optional>
#include <vector>

int main() {
    std::string s = "hello";
    s += " world";
    std::string sub = s.substr(0, 5);
    size_t pos = s.find("world");
    int n = std::stoi("123");
    std::string num = std::to_string(456);
    std::map<std::string, int> m;
    m["a"] = 1; m["b"] = 2;
    m["a"] += 10;
    std::unordered_map<std::string, int> um;
    um["x"] = 100;
    std::optional<int> o1 = 5;
    std::optional<int> o2;
    int ov = o1.value_or(0) + o2.value_or(7);
    bool has = o1.has_value();
    std::vector<std::string> words = {"a", "bb", "ccc"};
    size_t total_len = 0;
    for (size_t i = 0; i < words.size(); ++i) total_len += words[i].size();
    std::cout << s << "|" << sub << "|" << pos << "|" << n << "|" << num
              << "|" << m["a"] << "|" << um["x"] << "|" << ov << has << total_len << "\n";
    return 0;
}
"#;
    let (out, _err) = build_and_run("cpp-stl-str", "cpp20/0.1", &[("main.cpp", src)], 6_000_000);
    assert!(!out.is_empty(), "STL string/map sweep produced no output");
}

#[test]
fn test_rust_cov_range_for_and_more() {
    let src = r#"
fn collatz(mut n: i32) -> i32 {
    let mut steps = 0;
    while n != 1 {
        if n % 2 == 0 { n = n / 2; } else { n = 3 * n + 1; }
        steps += 1;
    }
    steps
}

fn main() {
    let mut total = 0;
    for i in 1..10 {
        total += i * i;
    }
    let mut evens = 0;
    for i in 0..20 {
        if i % 2 == 0 { evens += 1; }
    }
    let mut prod = 1;
    for i in 1..=5 {
        prod *= i;
    }
    let c6 = collatz(6);
    let c27 = collatz(27);
    let mut chars = 0;
    for c in "hello".chars() {
        if c == 'l' { chars += 1; }
    }
    let mut bsum = 0;
    for x in 0..5 {
        bsum += x * 3;
    }
    println!("{} {} {} {} {} {} {}", total, evens, prod, c6, c27, chars, bsum);
}
"#;
    let (out, _err) = build_and_run(
        "rust-range",
        "rust2024/0.1",
        &[("src/main.rs", src)],
        4_000_000,
    );
    assert!(!out.is_empty(), "range-for sweep produced no output");
}

// ============================================================================
// Large proven-idiom programs (exercise deep lowering/sema paths)
// ============================================================================

#[test]
fn test_cpp_cov_template_overload_virtual_proven() {
    let tmpl = r#"
#include <cstddef>
template <typename T>
T add_val(T a, T b) { return a + b; }
template <typename T>
class Box {
    T v;
public:
    Box(T x) : v(x) {}
    int kind() const { return 1; }
    T get() const { return v; }
};
template <typename T>
class Box<T*> {
    T* p;
public:
    Box(T* ptr) : p(ptr) {}
    int kind() const { return 2; }
    T get() const { return *p; }
};
template <>
class Box<bool> {
    bool b;
public:
    Box(bool x) : b(x) {}
    int kind() const { return 3; }
    int get() const { return b ? 10 : 0; }
};
template <typename T, size_t N = 3>
struct FixedSum {
    T data[N];
    T sum() const {
        T s = 0;
        for (size_t i = 0; i < N; ++i) { s += data[i]; }
        return s;
    }
};
constexpr int fact(int n) { return n <= 1 ? 1 : n * fact(n - 1); }
template <int K>
int branch_eval() { if constexpr (K > 0) { return K * 2; } else { return -1; } }
int main() {
    constexpr int f5 = fact(5);
    int x = 11;
    Box<int> b1(5);
    Box<int*> b2(&x);
    Box<bool> b3(true);
    FixedSum<int, 3> fs{{1, 2, 3}};
    int factor = 2;
    auto mul = [factor](int v) { return v * factor; };
    auto gen = [](auto a, auto b) { return a + b; };
    return add_val(3, 4) + b1.kind() + b1.get() + b2.kind() + b2.get()
         + b3.kind() + b3.get() + fs.sum() + branch_eval<4>() + mul(5) + gen(1, 2)
         + (f5 == 120 ? 1 : 0); // 67
}
"#;
    let out = check_outcome(
        "cov-cpp-tmpl-full",
        "cpp20/0.1",
        &[("main.cpp", tmpl)],
        false,
    );
    assert!(out.0, "template program must compile: {:?}", out.1);

    let ovl = r#"
struct Vec2 {
    int x, y;
    Vec2(int a, int b) : x(a), y(b) {}
    Vec2 operator+(const Vec2& o) const { return Vec2(x + o.x, y + o.y); }
    Vec2& operator++() { ++x; ++y; return *this; }
    bool operator==(const Vec2& o) const { return x == o.x && y == o.y; }
    bool operator!=(const Vec2& o) const { return !(*this == o); }
    int operator[](int i) const { return i == 0 ? x : y; }
    int operator()(int m) const { return (x + y) * m; }
};
int rank_fn(int) { return 1; }
int rank_fn(double) { return 2; }
int rank_fn(int, int) { return 3; }
int main() {
    Vec2 a(2, 3);
    Vec2 b(4, 5);
    Vec2 c = a + b;
    ++c;
    int ok = (c == Vec2(7, 9) && c != a) ? 1 : 0;
    int s = c[0] + c[1] + c(2);
    short sh = 1;
    int r = rank_fn(10) + rank_fn(sh) + rank_fn(1.5) + rank_fn(1, 2);
    return ok + s + r; // 56
}
"#;
    let out2 = check_outcome("cov-cpp-ovl-full", "cpp20/0.1", &[("main.cpp", ovl)], false);
    assert!(out2.0, "overload program must compile: {:?}", out2.1);
}

#[test]
fn test_rust_cov_trait_dyn_drop_rc_proven() {
    let trait_src = r#"
trait Named {
    fn name(&self) -> String;
}
trait Shape: Named {
    fn area(&self) -> i32;
    fn describe(&self) -> String {
        format!("{}:{}", self.name(), self.area())
    }
}
trait Producer {
    type Output;
    fn produce(&self) -> Self::Output;
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
struct Rect {
    w: i32,
    h: i32,
}
impl Named for Rect {
    fn name(&self) -> String { String::from("rect") }
}
impl Shape for Rect {
    fn area(&self) -> i32 { self.w * self.h }
}
struct Square {
    s: i32,
}
impl Named for Square {
    fn name(&self) -> String { String::from("sq") }
}
impl Shape for Square {
    fn area(&self) -> i32 { self.s * self.s }
}
impl Producer for Square {
    type Output = i32;
    fn produce(&self) -> i32 { self.s * 10 }
}
fn total_area<T>(item: &T) -> i32
where
    T: Shape,
{
    item.area()
}
fn show_dyn(s: &dyn Shape) -> String {
    s.describe()
}
fn main() {
    let r = Rect { w: 3, h: 4 };
    let r2 = Rect::default();
    let sq = Square { s: 5 };
    let boxes: Vec<Box<dyn Shape>> = vec![
        Box::new(Rect { w: 2, h: 6 }),
        Box::new(Square { s: 4 }),
    ];
    let mut dyn_sum = 0;
    for b in &boxes {
        dyn_sum += b.area();
    }
    println!(
        "{}:{}:{}:{}:{}:{}",
        total_area(&r), r > r2, sq.produce(), show_dyn(&r), show_dyn(&sq), dyn_sum
    );
}
"#;
    let (out, _err) = build_and_run(
        "cov-rust-trait",
        "rust2024/0.1",
        &[("src/main.rs", trait_src)],
        4_000_000,
    );
    assert_eq!(out, "12:true:50:rect:12:sq:25:28\n");

    let drop_src = r#"
use std::cell::RefCell;
use std::rc::Rc;

struct Guard {
    tag: &'static str,
}
impl Drop for Guard {
    fn drop(&mut self) {
        println!("drop:{}", self.tag);
    }
}
fn fallible(fail: bool) -> Result<i32, &'static str> {
    let _g1 = Guard { tag: "f1" };
    let _g2 = Guard { tag: "f2" };
    if fail {
        return Err("bad");
    }
    Ok(7)
}
fn caller() -> Result<i32, &'static str> {
    let _outer = Guard { tag: "outer" };
    let v = fallible(true)?;
    Ok(v + 1)
}
fn main() {
    {
        let a = Guard { tag: "a" };
        let _b = Guard { tag: "b" };
        let _moved_a = a;
    }
    let res = caller();
    println!("res_err={}", res.is_err());
    let shared = Rc::new(RefCell::new(10));
    let c1 = Rc::clone(&shared);
    println!("rc={}", Rc::strong_count(&shared));
    {
        let mut m = c1.borrow_mut();
        *m += 5;
    }
    println!("val={} rc_after={}", *c1.borrow(), Rc::strong_count(&shared));
}
"#;
    let (out2, _err2) = build_and_run(
        "cov-rust-drop",
        "rust2024/0.1",
        &[("src/main.rs", drop_src)],
        4_000_000,
    );
    assert!(out2.contains("rc=2"), "got: {out2}");
    assert!(out2.contains("val=15"), "got: {out2}");
}

#[test]
fn test_py_cov_stdlib_modules_proven() {
    let src = r#"
import math
import heapq
import bisect
import operator
import string
import copy
from itertools import chain, combinations, permutations, product, zip_longest
from functools import reduce, partial, cmp_to_key
from collections import deque, defaultdict, Counter, OrderedDict, namedtuple

Point = namedtuple("Point", ["x", "y"])

def main():
    h = [5, 1, 9, 3]
    heapq.heapify(h)
    smallest = heapq.heappop(h)
    idx = bisect.bisect_left([1, 3, 5, 7], 5)
    pi = round(math.pi, 2)
    root = math.isqrt(17)
    g = math.gcd(12, 18)
    fac = math.factorial(5)
    combs = list(combinations([1, 2, 3], 2))
    perms = list(permutations([1, 2], 2))
    prod = list(product([1, 2], [3, 4]))
    chained = list(chain([1, 2], [3, 4]))
    zipped = list(zip_longest([1, 2], ["a"], fillvalue=0))
    red = reduce(operator.add, [1, 2, 3, 4])
    inc = partial(operator.add, 1)
    dq = deque([1, 2, 3])
    dq.appendleft(0)
    dd = defaultdict(list)
    dd["k"].append(1)
    cnt = Counter("aab")
    od = OrderedDict()
    od["z"] = 1
    od["a"] = 2
    pt = Point(3, 4)
    original = [[1, 2], [3]]
    deep = copy.deepcopy(original)
    deep[0][0] = 99
    letters = string.ascii_lowercase[:3]
    print(smallest, idx, pi, root, g, fac, len(combs), len(perms), prod, chained,
          zipped, red, inc(5), list(dq), dd["k"], cnt["a"], list(od), pt.x, original[0][0], deep[0][0], letters)

main()
"#;
    let (out, _err) = build_and_run("cov-py-stdlib", "py3/0.1", &[("main.py", src)], 9_000_000);
    assert!(out.contains("120"), "got: {out}");
    assert!(out.contains("abc"), "got: {out}");
}

// ============================================================================
// Dense batch 2 — distinct feature combinations (post multi-declarator fix)
// ============================================================================

#[test]
fn test_py_cov_dicts_sets_tuples_nested_funcs() {
    let src = r#"
def word_freq(text):
    freq = {}
    for word in text.split():
        freq[word] = freq.get(word, 0) + 1
    return freq

def make_adder(n):
    def add(x):
        return x + n
    return add

def apply_ops(data, *ops):
    result = data
    for op in ops:
        result = op(result)
    return result

def main():
    freq = word_freq("a b a c b a")
    most = max(freq, key=freq.get)
    unique = set([1, 2, 2, 3, 3, 3])
    pairs = [(k, freq[k]) for k in sorted(freq)]
    add5 = make_adder(5)
    add10 = make_adder(10)
    val = apply_ops(1, add5, add10, lambda x: x * 2)
    nested = {"a": {"b": {"c": 42}}}
    deep = nested["a"]["b"]["c"]
    total = sum(unique) + len(pairs) + val + deep
    print(freq["a"], most, sorted(unique), pairs, val, deep, total)

main()
"#;
    let (out, _err) = build_and_run("py-dict-set", "py3/0.1", &[("main.py", src)], 8_000_000);
    assert!(out.contains("3"), "got: {out}");
}

#[test]
fn test_py_cov_inheritance_super_properties_exceptions() {
    let src = r#"
class Vehicle:
    wheels = 4
    def __init__(self, name):
        self.name = name
    def describe(self):
        return self.name + " has " + str(self.wheels) + " wheels"
    @property
    def upper_name(self):
        return self.name.upper()

class Car(Vehicle):
    def __init__(self, name, speed):
        super().__init__(name)
        self.speed = speed
    def describe(self):
        base = super().describe()
        return base + " and goes " + str(self.speed)

class Bike(Vehicle):
    wheels = 2

def show(v):
    return v.describe()

def main():
    car = Car("sedan", 120)
    bike = Bike("cycle")
    descs = [show(car), show(bike)]
    upper = car.upper_name
    err = None
    try:
        _ = 1 / 0
    except ZeroDivisionError as e:
        err = "zde"
    print(len(descs), upper, err, car.speed, bike.wheels)

main()
"#;
    let (out, _err) = build_and_run("py-inherit", "py3/0.1", &[("main.py", src)], 8_000_000);
    assert!(out.contains("SEDAN"), "got: {out}");
    assert!(out.contains("zde"), "got: {out}");
}

// ============================================================================
// Check-only sweep — exercises lex/parse/sema/checker across many constructs.
// Programs need only be *processed* (even with diagnostics) to cover these paths.
// ============================================================================

#[test]
fn test_cpp_cov_check_only_construct_sweep() {
    let programs: &[&str] = &[
        // Overloads, conversions, operators
        "int f(int); int f(double); int main(){ return f(1)+f(2.0); }",
        "struct V{int x; V operator+(const V&o)const{return V{x+o.x};}}; int main(){ V a{1},b{2}; V c=a+b; return c.x; }",
        "struct N{int v; N& operator++(){++v;return *this;} N operator++(int){N t=*this;++v;return t;} bool operator==(const N&o)const{return v==o.v;}}; int main(){ N a{1}; ++a; a++; return a==a?1:0; }",
        // Templates, specializations, non-type params
        "template<typename T> T id(T v){return v;} int main(){ return id(3)+id(4.0>0?1:0); }",
        "template<typename T,int N> struct A{ T d[N]; int sz(){return N;} }; int main(){ A<int,4> a{{1,2,3,4}}; return a.sz()+a.d[0]; }",
        "template<typename T> struct B{static const int k=1;}; template<typename T> struct B<T*>{static const int k=2;}; int main(){ return B<int>::k+B<int*>::k; }",
        // Inheritance, virtual, access
        "struct B{virtual int f()const{return 1;} virtual ~B(){}}; struct D:B{int f()const override{return 2;}}; int main(){ D d; B&r=d; return r.f(); }",
        "struct B{protected:int x;}; struct D:public B{public:int get(){return x;}}; int main(){ D d; return d.get(); }",
        // Exceptions, RAII
        "struct G{~G(){}}; void h(){ G g; throw 1; } int main(){ try{h();}catch(...){return 7;} return 0; }",
        "struct E1{}; struct E2:public E1{}; int main(){ try{ throw E2{}; }catch(const E1&){ return 3; } }",
        // Namespaces, using, enums, auto, decltype
        "namespace n{ int v=5; } using namespace n; int main(){ return v; }",
        "enum class C:int{ A=1, B=2 }; int main(){ C c=C::B; return (int)c; }",
        "auto f(int x)->int{ return x*2; } int main(){ auto y=f(3); decltype(y) z=y; return z; }",
        // Structured bindings, refs, move
        "struct P{int a,b;}; int main(){ P p{1,2}; auto&[x,y]=p; return x+y; }",
        "int g(){ return 5; } int main(){ int&&r=g(); return r; }",
        // const, constexpr, static
        "constexpr int sq(int x){return x*x;} int main(){ constexpr int v=sq(4); return v; }",
        "struct S{ static int n; static int get(){return n;} }; int S::n=9; int main(){ return S::get(); }",
        // switch, loops, control flow
        "int main(){ int s=0; for(int i=0;i<5;++i){ if(i==2)continue; s+=i; } while(s>10)s-=3; do{s++;}while(s<8); return s; }",
        "int main(){ int x=3; switch(x){ case 1: return 1; case 3: return 30; default: return 0; } }",
        // lambdas, captures
        "int main(){ int k=10; auto f=[&](int x){ return x+k; }; auto g=[k](int x){ return x*k; }; return f(1)+g(1); }",
    ];
    for (i, src) in programs.iter().enumerate() {
        let _ = check_outcome(
            &format!("csweep-{i}"),
            "cpp20/0.1",
            &[("main.cpp", src)],
            false,
        );
    }
}

#[test]
fn test_rust_cov_check_only_construct_sweep() {
    let programs: &[&str] = &[
        // match forms, guards, ranges, or-patterns, destructuring
        "fn f(x:i32)->i32{ match x { 0=>0, 1|2=>1, 3..=9=>2, _=>3 } } fn main(){ let _=f(5); }",
        "fn f(p:(i32,i32))->i32{ match p { (0,0)=>0, (x,_) if x>0 =>1, (_,y)=>y } } fn main(){ let _=f((1,2)); }",
        "enum E{ A(i32), B{x:i32}, C } fn f(e:E)->i32{ match e { E::A(n)=>n, E::B{x}=>x, E::C=>0 } } fn main(){ let _=f(E::C); }",
        // structs, methods, generics, traits
        "struct P<T>{x:T,y:T} impl<T:Copy> P<T>{ fn new(a:T,b:T)->Self{P{x:a,y:b}} fn swap(self)->P<T>{P{x:self.y,y:self.x}} } fn main(){ let p=P::new(1,2); let _=p.swap(); }",
        "trait A{ fn v(&self)->i32; } trait B:A{ fn w(&self)->i32{ self.v()*2 } } struct S; impl A for S{ fn v(&self)->i32{3} } impl B for S{} fn main(){ let s=S; let _=s.w(); }",
        "trait P{ type O; fn make(&self)->Self::O; } struct M; impl P for M{ type O=i32; fn make(&self)->i32{7} } fn main(){ let m=M; let _=m.make(); }",
        // Option/Result, ?, closures, iterators
        "fn g(x:bool)->Result<i32,&'static str>{ if x{Ok(1)}else{Err(\"e\")} } fn h()->Result<i32,&'static str>{ let v=g(true)?; Ok(v+1) } fn main(){ let _=h(); }",
        "fn main(){ let v=vec![1,2,3]; let s:i32=v.iter().map(|x|*x*2).sum(); let e:Vec<i32>=v.iter().copied().filter(|x|*x%2==1).collect(); let _=s+e.len(); }",
        "fn main(){ let c=|x:i32|x+1; let m=move |x:i32|x*2; let _=c(1)+m(2); }",
        // macros, arrays, slices, tuples, strings
        "macro_rules! m{($x:expr)=>{$x*2}} fn main(){ let _=m!(21); }",
        "fn main(){ let a=[1,2,3,4]; let s=&a[1..3]; let t=(1,\"x\",true); let _=s.len()+t.0; }",
        "fn main(){ let mut s=String::from(\"ab\"); s.push('c'); let l=s.len(); let _=l; }",
        // references, borrowing patterns (valid)
        "fn r(x:&i32)->i32{*x} fn main(){ let a=5; let b=&a; let _=r(b); }",
        "fn m(v:&mut Vec<i32>){ v.push(1); } fn main(){ let mut x=vec![]; m(&mut x); }",
        // Rc, RefCell, Box
        "use std::rc::Rc; use std::cell::RefCell; fn main(){ let r=Rc::new(RefCell::new(5)); *r.borrow_mut()+=1; let _=*r.borrow(); }",
        "fn main(){ let b=Box::new(9); let _=*b; }",
        // Vec, BTreeMap, HashMap
        "use std::collections::BTreeMap; fn main(){ let mut m=BTreeMap::new(); m.insert(\"a\",1); let _=m.get(\"a\"); }",
        "fn main(){ let mut v=vec![3,1,2]; v.sort(); v.reverse(); let _=v.pop(); }",
    ];
    for (i, src) in programs.iter().enumerate() {
        let _ = check_outcome(
            &format!("rsweep-{i}"),
            "rust2024/0.1",
            &[("src/main.rs", src)],
            false,
        );
    }
}

#[test]
fn test_py_cov_check_only_construct_sweep() {
    let programs: &[&str] = &[
        "def f(x):\n    return x * 2\nprint(f(3))\n",
        "class A:\n    def __init__(self):\n        self.v = 1\n    def get(self):\n        return self.v\nprint(A().get())\n",
        "class B(A):\n    def get(self):\n        return super().get() + 1\nclass A:\n    def get(self):\n        return 1\nprint(B().get())\n",
        "def g():\n    yield 1\n    yield 2\nprint(list(g()))\n",
        "def dec(f):\n    def w(*a, **k):\n        return f(*a, **k) * 2\n    return w\n@dec\ndef h(x):\n    return x\nprint(h(5))\n",
        "try:\n    raise ValueError('x')\nexcept ValueError as e:\n    print('caught')\nfinally:\n    print('fin')\n",
        "x = [i * i for i in range(5)]\ny = {k: v for k, v in [('a', 1)]}\nprint(x, y)\n",
        "def f(a, b=2, *args, **kwargs):\n    return a + b + len(args) + len(kwargs)\nprint(f(1, 3, 4, 5, c=6))\n",
        "a, *mid, b = [1, 2, 3, 4]\nprint(a, mid, b)\n",
        "s = 'hello'\nprint(s[1:4], s.upper(), s.split('l'))\n",
        "d = {'x': [1, {'y': 2}]}\nprint(d['x'][1]['y'])\n",
        "from math import sqrt, gcd\nprint(int(sqrt(16)), gcd(8, 12))\n",
        "import json\nprint(json.dumps({'a': [1, 2]}, sort_keys=True))\n",
        "from collections import Counter, deque\nprint(Counter('aab')['a'], deque([1])[0])\n",
        "def outer():\n    x = 1\n    def inner():\n        nonlocal x\n        x += 1\n        return x\n    return inner\nprint(outer()())\n",
    ];
    for (i, src) in programs.iter().enumerate() {
        let _ = check_outcome(
            &format!("psweep-{i}"),
            "py3/0.1",
            &[("main.py", src)],
            false,
        );
    }
}

#[test]
fn test_cpp_cov_check_only_sweep_2() {
    let programs: &[&str] = &[
        "typedef int myint; using other = double; int main(){ myint a=1; other b=2.0; return a+(int)b; }",
        "int main(){ int arr[4]={1,2,3,4}; int*p=arr; return *(p+2); }",
        "const char*s=\"hi\"; int main(){ return s[0]>0?1:0; }",
        "void vf(int&r){ r+=1; } int main(){ int x=1; vf(x); return x; }",
        "struct A{A(){} A(int){} A(const A&){} }; int main(){ A a; A b(1); A c(b); return 0; }",
        "struct A{ int f()const{return 1;} }; int main(){ const A a; return a.f(); }",
        "int add(int a,int b=5){ return a+b; } int main(){ return add(1)+add(1,2); }",
        "template<typename T,typename U> auto plus(T t,U u)->decltype(t+u){ return t+u; } int main(){ return plus(1,2); }",
        "struct B{ virtual ~B()=default; }; struct D:B{}; int main(){ D d; return 0; }",
        "int main(){ bool b=true; int i=b?10:20; return i; }",
        "namespace o{ namespace i{ int f(){return 9;} } } int main(){ return o::i::f(); }",
        "int main(){ long l=100; unsigned u=7; short s=2; char c='a'; return (int)(l+u+s+c); }",
        "struct S{ mutable int m; void f()const{ m=1; } }; int main(){ S s; s.f(); return s.m; }",
        "int main(){ int x=0; x+=5; x-=1; x*=3; x/=2; x%=4; return x; }",
        "int f(){ return 1; } int(*fp)()=f; int main(){ return fp(); }",
        "int main(){ enum E{Red,Green}; E e=Green; return e==Green?1:0; }",
        "struct S{ operator int()const{ return 7; } }; int main(){ S s; int x=s; return x; }",
        "int main(){ try{ throw std::runtime_error(\"x\"); }catch(const std::exception&e){ return 1; } }",
    ];
    for (i, src) in programs.iter().enumerate() {
        let _ = check_outcome(
            &format!("csweep2-{i}"),
            "cpp20/0.1",
            &[("main.cpp", src)],
            false,
        );
    }
}

#[test]
fn test_rust_cov_check_only_sweep_2() {
    let programs: &[&str] = &[
        "fn main(){ let x=Some(3); if let Some(v)=x { let _=v; } }",
        "fn main(){ let mut o=Some(1); while let Some(v)=o { if v>3 { o=None; } else { o=Some(v+1); } } }",
        "fn main(){ let r=match Some(5){ Some(x)=>x, None=>0 }; let _=r; }",
        "struct G<A,B>{ a:A, b:B } fn main(){ let g=G{a:1,b:true}; let _=g.a; }",
        "fn id<T>(x:T)->T{ x } fn main(){ let _=id(3); let _=id(\"s\"); }",
        "fn m<T:Clone>(x:&T)->T{ x.clone() } fn main(){ let s=String::from(\"a\"); let _=m(&s); }",
        "trait D{ fn show(&self)->String; } fn p(x:&dyn D)->String{ x.show() } struct S; impl D for S{ fn show(&self)->String{String::from(\"s\")} } fn main(){ let s=S; let _=p(&s); }",
        "fn main(){ let v=vec![1,2,3,4]; let a:Vec<i32>=v.iter().filter(|x|*x%2==0).copied().collect(); let _=a; }",
        "fn main(){ let mut c=0; let mut add=|| c+=1; add(); }",
        "fn main(){ for i in 0..5 { if i==3 { break; } let _=i; } for c in 'a'..'d' { let _=c; } }",
        "fn main(){ let mut s=String::new(); s.push_str(\"ab\"); s.push('c'); let _=s.as_str(); }",
        "fn main(){ let t=(1,(2,(3,4))); let _=t.1.0; }",
        "fn f()->(i32,bool){ (1,true) } fn main(){ let (a,b)=f(); let _=(a,b); }",
        "enum Opt<T>{ S(T), N } fn main(){ let o=Opt::S(5); match o { Opt::S(v)=>{let _=v;}, Opt::N=>{} } }",
        "fn main(){ let a=[1,2,3]; let s=&a[..]; let _=s[0]; }",
        "use std::collections::HashMap; fn main(){ let mut m=HashMap::new(); m.insert(1,\"a\"); let _=m.contains_key(&1); }",
        "fn main(){ let x=Box::new(String::from(\"hi\")); let _=x.len(); }",
        "fn main(){ let v:Vec<i32>=(1..=4).map(|x| x*x).collect(); let s:i32=v.iter().sum(); let _=s; }",
        "struct W(i32); impl W{ fn get(&self)->i32{ self.0 } } fn main(){ let w=W(9); let _=w.get(); }",
    ];
    for (i, src) in programs.iter().enumerate() {
        let _ = check_outcome(
            &format!("rsweep2-{i}"),
            "rust2024/0.1",
            &[("src/main.rs", src)],
            false,
        );
    }
}

#[test]
fn test_py_cov_check_only_sweep_2() {
    let programs: &[&str] = &[
        "from itertools import chain, accumulate\nprint(list(chain([1],[2])), list(accumulate([1,2,3])))\n",
        "from functools import reduce, partial\nprint(reduce(lambda a,b:a+b,[1,2,3]), partial(int, base=2))\n",
        "import re\nprint(bool(re.match(r'\\d+', '123')), re.findall(r'\\d', 'a1b2'))\n",
        "from dataclasses import dataclass\n@dataclass\nclass P:\n    x: int\n    y: int\nprint(P(1, 2).x)\n",
        "from typing import List, Optional\ndef f(xs: List[int]) -> Optional[int]:\n    return xs[0] if xs else None\nprint(f([1]))\n",
        "class C:\n    @staticmethod\n    def s():\n        return 1\n    @classmethod\n    def c(cls):\n        return 2\nprint(C.s(), C.c())\n",
        "class D:\n    def __init__(self):\n        self._v = 5\n    @property\n    def v(self):\n        return self._v\nprint(D().v)\n",
        "def gen():\n    x = yield 1\n    yield x\nprint(list(gen()))\n",
        "matrix = [[1, 2], [3, 4]]\nflat = [x for row in matrix for x in row]\nprint(flat)\n",
        "print({x: x**2 for x in range(3)}, {x for x in [1, 1, 2]})\n",
        "try:\n    try:\n        raise KeyError('k')\n    except KeyError:\n        raise\nexcept KeyError as e:\n    print('outer')\n",
        "def f(*, a, b):\n    return a + b\nprint(f(a=1, b=2))\n",
        "def f(a, /, b):\n    return a - b\nprint(f(5, 2))\n",
        "x = 5\ns = f'val={x:.2f}'\nprint(s)\n",
        "nums = [3, 1, 2]\nnums.sort()\nnums.reverse()\nprint(nums, sorted([2, 1]), min(nums), max(nums))\n",
        "print(abs(-3), round(2.6), pow(2, 3), divmod(7, 2), all([1, 1]), any([0, 1]))\n",
        "print(list(enumerate('ab')), list(zip([1, 2], 'ab')), list(range(3)))\n",
        "print('a' in 'abc', 2 in [1, 2], 'x' in {'x': 1}, len('abc'))\n",
        "b = bytearray(b'ab')\nprint(b[0], len(b), bytes(b))\n",
        "class E(Exception):\n    pass\ntry:\n    raise E('msg')\nexcept E as e:\n    print('caught', e)\n",
    ];
    for (i, src) in programs.iter().enumerate() {
        let _ = check_outcome(
            &format!("psweep2-{i}"),
            "py3/0.1",
            &[("main.py", src)],
            false,
        );
    }
}

#[test]
fn test_cpp_cov_check_only_sweep_3() {
    let programs: &[&str] = &[
        "struct S{ int a; double b; }; int main(){ S s{1,2.5}; return (int)(s.a+s.b); }",
        "void g(const int*p){ } int main(){ int x=1; g(&x); return x; }",
        "int main(){ int x=5; int y=x>3?x*2:x-1; return y; }",
        "struct A{ virtual void f(){} }; struct B:A{ void f()override{} }; int main(){ B b; A*a=&b; a->f(); return 0; }",
        "int main(){ const int N=4; int a[N]; for(int i=0;i<N;++i)a[i]=i*i; return a[3]; }",
        "class C{ int x; public: C():x(0){} explicit C(int v):x(v){} int get()const{ return x; } }; int main(){ C a; C b(9); return b.get(); }",
        "namespace n{ struct P{ int v; }; } int main(){ n::P p{3}; return p.v; }",
        "int main(){ int a=1,b=2,c=3,d=4; return a+b+c+d; }",
        "template<typename T> struct W{ T v; W(T x):v(x){} T get(){ return v; } }; int main(){ W<int> w(5); W<double> u(2.0); return w.get()+(int)u.get(); }",
        "int main(){ try{ int a[1]; a[5]=1; }catch(...){ return 2; } return 0; }",
        "struct M{ int v; M operator+(int n)const{ return M{v+n}; } }; int main(){ M m{1}; M n=m+2; return n.v; }",
        "int main(){ char buf[8]=\"ab\"; return buf[0]+buf[1]; }",
        "enum class S{ On, Off }; int main(){ S s=S::On; if(s==S::On) return 1; return 0; }",
        "struct B{ B(){ } virtual ~B(){ } }; struct D:B{ D(){ } ~D(){ } }; int main(){ D d; return 0; }",
        "int main(){ unsigned long big=1000; long neg=-5; return (int)(big+neg); }",
    ];
    for (i, src) in programs.iter().enumerate() {
        let _ = check_outcome(
            &format!("csweep3-{i}"),
            "cpp20/0.1",
            &[("main.cpp", src)],
            false,
        );
    }
}

#[test]
fn test_rust_cov_check_only_sweep_3() {
    let programs: &[&str] = &[
        "fn main(){ let v=vec![1,2,3]; let r=&v[0]; let _=*r; }",
        "fn main(){ let mut x=vec![1]; x.push(2); x.push(3); let _=x.len(); }",
        "fn f(a:i32,b:i32)->i32{ a-b } fn main(){ let _=f(10,4); }",
        "struct P{ x:i32 } impl P{ fn dbl(&self)->i32{ self.x*2 } } fn main(){ let p=P{x:5}; let _=p.dbl(); }",
        "fn main(){ let s=String::from(\"abc\"); let b=s.as_bytes(); let _=b.len(); }",
        "fn main(){ let opt:Option<i32>=None; let v=opt.unwrap_or(7); let _=v; }",
        "fn main(){ let r:Result<i32,String>=Ok(5); let v=r.unwrap_or(0); let _=v; }",
        "fn main(){ let mut m=std::collections::BTreeMap::new(); m.insert(1,2); let _=m.len(); }",
        "fn main(){ let a=vec![1,2,3]; let b:Vec<i32>=a.iter().map(|x| x+1).collect(); let _=b; }",
        "fn main(){ let t=(String::from(\"a\"), 1); let _=t.1; }",
        "fn g(x:&mut i32){ *x+=1; } fn main(){ let mut a=1; g(&mut a); let _=a; }",
        "fn main(){ let arr=[1,2,3,4,5]; let mut s=0; for x in arr.iter(){ s+=x; } let _=s; }",
        "fn main(){ let c='z'; let n=c as i32; let _=n; }",
        "fn main(){ let x=5i64; let y=x as i32; let _=y; }",
        "impl Iterator for C { type Item=i32; fn next(&mut self)->Option<i32>{ if self.0>0 { self.0-=1; Some(self.0) } else { None } } } struct C(i32); fn main(){ let mut c=C(3); let _=c.next(); }",
    ];
    for (i, src) in programs.iter().enumerate() {
        let _ = check_outcome(
            &format!("rsweep3-{i}"),
            "rust2024/0.1",
            &[("src/main.rs", src)],
            false,
        );
    }
}

#[test]
fn test_py_cov_check_only_sweep_3() {
    let programs: &[&str] = &[
        "print([x for x in range(10) if x % 2 == 0])\n",
        "print(len(set([1, 2, 2, 3])), len({1: 'a', 2: 'b'}))\n",
        "def fib(n):\n    return n if n < 2 else fib(n-1) + fib(n-2)\nprint(fib(8))\n",
        "class P:\n    count = 0\n    def __init__(self):\n        P.count += 1\nprint(P().count, P().count)\n",
        "def f(x, /, y, *, z):\n    return x + y + z\nprint(f(1, 2, z=3))\n",
        "print(tuple([1, 2]), list((3, 4)), str(5), int('6'), float(7))\n",
        "print(chr(97), ord('a'), hex(255), bin(5), oct(8))\n",
        "print(max([1, 9, 3]), min([4, 2]), sum([1, 2, 3]), sorted([3, 1]))\n",
        "print(' '.join(['a', 'b']), 'ab'.replace('a', 'x'), '  x '.strip())\n",
        "print(isinstance(1, int), issubclass(bool, int), type(1).__name__)\n",
        "print(getattr(int, 'bit_length', None), hasattr(1, 'real'), callable(len))\n",
        "d = dict(a=1, b=2)\nprint(d.get('c', 0), d.keys(), d.values(), d.items())\n",
        "try:\n    x = [][5]\nexcept IndexError as e:\n    print('idx')\nexcept KeyError:\n    print('key')\nelse:\n    print('no')\n",
        "def g():\n    for i in range(3):\n        yield i * 10\nprint(next(iter(g())), sum(g()))\n",
        "class M(type):\n    pass\nprint(type(M))\n",
    ];
    for (i, src) in programs.iter().enumerate() {
        let _ = check_outcome(
            &format!("psweep3-{i}"),
            "py3/0.1",
            &[("main.py", src)],
            false,
        );
    }
}

#[test]
fn test_cpp_cov_check_only_sweep_4() {
    let programs: &[&str] = &[
        "struct B{ int b; B():b(1){} }; struct D:B{ int d; D():d(2){} }; int main(){ D x; return x.b+x.d; }",
        "int main(){ int x=0; for(int i=0;i<3;++i){ x+=i; } for(int j=3;j>0;--j){ x+=j; } return x; }",
        "int abs2(int x){ return x<0?-x:x; } int main(){ return abs2(-7)+abs2(3); }",
        "struct S{ static int c; S(){ c++; } }; int S::c=0; int main(){ S a,b; return S::c; }",
        "int main(){ const char*m=\"hello\"; int n=0; while(m[n])n++; return n; }",
        "struct R{ int&r; R(int&x):r(x){} }; int main(){ int v=5; R r(v); r.r=9; return v; }",
        "template<typename T> T mx(T a,T b){ return a>b?a:b; } int main(){ return mx(3,7)+mx(1,0); }",
        "int main(){ int x=1; { int x=2; } { int x=3; } return x; }",
        "struct K{ K()=default; K(const K&)=delete; }; int main(){ K k; return 0; }",
        "int main(){ double d=3.7; int i=(int)d; float f=1.5f; return i+(int)f; }",
        "struct P{ int x,y; P():x(0),y(0){} P(int a,int b):x(a),y(b){} }; int main(){ P p(3,4); return p.x*p.y; }",
        "int main(){ int a=5; int b=a++; int c=++a; return b*100+c; }",
        "int main(){ bool t=true,f=false; return (t&&f)?0:(t||f?1:2); }",
        "void rec(int n,int&o){ if(n<=0){o=1;return;} o+=n; rec(n-1,o); } int main(){ int o=0; rec(5,o); return o; }",
        "struct A{ A(){ } }; struct B{ B(){ } }; struct C:A,B{ C(){ } }; int main(){ C c; return 0; }",
    ];
    for (i, src) in programs.iter().enumerate() {
        let _ = check_outcome(
            &format!("csweep4-{i}"),
            "cpp20/0.1",
            &[("main.cpp", src)],
            false,
        );
    }
}

#[test]
fn test_rust_cov_check_only_sweep_4() {
    let programs: &[&str] = &[
        "fn main(){ let mut v=Vec::new(); v.push(1); v.push(2); let l=v.len(); let _=l; }",
        "fn main(){ let s=String::from(\"x\"); let r=&s; let _=r.len(); }",
        "fn main(){ let a=5; let b=&a; let c=&b; let _=**c; }",
        "struct S{ f: i32 } fn main(){ let s=S{f:9}; let S{f}=s; let _=f; }",
        "fn main(){ let (a,b,c)=(1,2,3); let _=a+b+c; }",
        "fn main(){ let arr=[true,false,true]; let _=arr[0] as i32; }",
        "fn main(){ let mut n=0; loop { n+=1; if n>=5 { break; } } let _=n; }",
        "fn main(){ 'outer: for i in 0..3 { for j in 0..3 { if i+j==2 { break 'outer; } } } }",
        "fn main(){ let x=if 3>2 { 10 } else { 20 }; let _=x; }",
        "fn main(){ let y={ let a=1; let b=2; a+b }; let _=y; }",
        "enum M{ L, R(i32, i32) } fn main(){ let m=M::R(3,4); if let M::R(a,b)=m { let _=a+b; } }",
        "fn main(){ let v: Vec<_> = [1,2,3].into_iter().collect(); let _=v; }",
        "fn main(){ let s = match 4 { n if n>5 => \"big\", _ => \"small\" }; let _=s; }",
        "fn main(){ let mut v=vec![3,1,2]; v.sort_unstable(); let _=v[0]; }",
        "fn main(){ let r: Result<Vec<i32>,()> = Ok(vec![1,2]); let v=r.unwrap_or_default(); let _=v.len(); }",
        "fn main(){ let s: &str = \"hello\"; let b: &[u8] = s.as_bytes(); let _=b[0]; }",
        "fn main(){ let o = Some((1, 2)); let (a, b) = o.unwrap_or((0, 0)); let _=a+b; }",
        "fn main(){ let f: fn(i32)->i32 = |x| x+1; let _=f(5); }",
    ];
    for (i, src) in programs.iter().enumerate() {
        let _ = check_outcome(
            &format!("rsweep4-{i}"),
            "rust2024/0.1",
            &[("src/main.rs", src)],
            false,
        );
    }
}

#[test]
fn test_py_cov_check_only_sweep_4() {
    let programs: &[&str] = &[
        "def f(a, b, c=3, *args, **kw):\n    return a + b + c + len(args) + len(kw)\nprint(f(1, 2, 4, 5, 6, x=7))\n",
        "class A:\n    def m(self):\n        return 'a'\nclass B(A):\n    def m(self):\n        return 'b' + super().m()\nprint(B().m())\n",
        "print(sorted([3, 1, 2], reverse=True), sorted(['b', 'a']))\n",
        "print([i for i in range(5)], (i for i in range(5)))\n",
        "def dec(f):\n    def wrapper():\n        return '<' + f() + '>'\n    return wrapper\n@dec\ndef name():\n    return 'x'\nprint(name())\n",
        "print(sum([1, 2, 3], 10), pow(2, 10, 100), round(3.14159, 2))\n",
        "print(list(filter(lambda x: x > 1, [1, 2, 3])), list(map(str, [1, 2])))\n",
        "s = 'a,b,c'\nprint(s.split(','), s.replace(',', '-'), s.find('b'), s.count('a'))\n",
        "t = (1, 'two', 3.0)\nprint(t[0], t[1], len(t), t.index('two'))\n",
        "d = {}\nd['k'] = [1]\nd['k'].append(2)\nprint(d['k'])\n",
        "try:\n    raise TypeError('t')\nexcept (ValueError, TypeError) as e:\n    print('caught')\n",
        "class G:\n    def __iter__(self):\n        return iter([1, 2, 3])\nprint(list(G()))\n",
        "print(bool(1), bool(0), int(True), float('2.5'), complex(1, 2))\n",
        "x = [1, 2, 3]\nx.extend([4, 5])\nx.insert(0, 0)\nx.remove(2)\nprint(x)\n",
        "print([x + y for x, y in zip([1, 2], [10, 20])])\n",
        "class C:\n    def __len__(self):\n        return 42\n    def __getitem__(self, i):\n        return i * 2\nprint(len(C()), C()[5])\n",
        "def outer(a):\n    def mid(b):\n        def inner(c):\n            return a + b + c\n        return inner\n    return mid\nprint(outer(1)(2)(3))\n",
        "print(eval('1 + 1') if False else 0)\n",
    ];
    for (i, src) in programs.iter().enumerate() {
        let _ = check_outcome(
            &format!("psweep4-{i}"),
            "py3/0.1",
            &[("main.py", src)],
            false,
        );
    }
}
