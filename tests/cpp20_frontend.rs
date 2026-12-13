//! Comprehensive ISO C++20/23 (`cpp20/0.1`) Frontend Acceptance Suite (`SPEC-CPP-001`).
//!
//! Covers all normative acceptance IDs:
//! - `TEST-CPP-RAII-01`: RAII reverse-order destruction (block exit, early return, loop break/continue)
//! - `TEST-CPP-EXCEPT-01`: Structured exception unwinding, base/derived catch, bare rethrow, double-throw
//! - `TEST-CPP-MOVE-01`: Namespaces, references, move semantics, structured bindings, range-for, `W-CPP-USE-AFTER-MOVE`
//! - `TEST-CPP-VIRTUAL-01`: Single & interface inheritance, virtual/override/final/abstract diagnostics & dispatch
//! - `TEST-CPP-OVERLOAD-01`: Overload resolution ranking, operator overloading, ambiguity & no-match diagnostics
//! - `TEST-CPP-TEMPLATE-01`: Function/class templates, partial specialization, depth <= 64, clean inst stack, constexpr, lambdas
//! - `TEST-CPP-STL-01`: Virtual core STL (`<vector>`, `<string>`, `<string_view>`, `<array>`, `<map>`, `<unordered_map>`, `<memory>`, `<algorithm>`, `<numeric>`, `<utility>`, `<optional>`, `<cmath>`, `<iostream>`, `<sstream>`, `<stdexcept>`)
//! - `TEST-CPP-CHECK-01`: Strict static checks, all warnings, `--deny-warnings`, 100% `--explain`, `recognized_unsupported`
//! - `TEST-CPP-PARITY-01`: Multi-TU `.cpp`+`.hpp`, `CMakeLists.txt`, `compile_commands.json`, `utiny graph`, `--jobs 1==2==4==8`, Early Cutoff
//! - `TEST-CPP-REAL-GITHUB-01`: Real-world `json11` / `utfcpp` / `TheAlgorithms` C++ idioms + adversarial fuzzing

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Value, json};
use utiny_compiler::driver::cache::CacheMode;
use utiny_compiler::ir::v2::{ArtifactV2, RunLimitsV2};
use utiny_compiler::utiny_frontends::registry::FrontendRegistry;
use utiny_compiler::{CompiledProgram, ProjectInput, RunOutput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let path = std::env::temp_dir().join(format!(
            "utiny-cpp20-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }

    fn write(&self, rel: &str, contents: &str) -> PathBuf {
        let full = self.0.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).expect("create parent");
        }
        fs::write(&full, contents).expect("write file");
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
        let needs_build = match (fs::metadata(&candidate), fs::metadata(&exe)) {
            (Ok(bm), Ok(em)) => match (bm.modified().ok(), em.modified().ok()) {
                (Some(b), Some(e)) => b < e,
                _ => true,
            },
            _ => true,
        };
        if needs_build {
            let status = Command::new("cargo")
                .current_dir(env!("CARGO_MANIFEST_DIR"))
                .args(["build", "--locked", "-p", "utiny-cli", "--bin", "utiny"])
                .status()
                .expect("build utiny bin");
            assert!(status.success(), "cargo build --bin utiny failed");
        }
        candidate
    })
}

fn run_cli(cwd: &Path, args: &[&str]) -> Output {
    Command::new(utiny_bin())
        .current_dir(cwd)
        .args(args)
        .output()
        .expect("run utiny cli")
}

fn build_and_run_single(tag: &str, code: &str) -> (i32, String, String) {
    let p = TempProject::new(tag);
    p.write("main.cpp", code);
    p.write(
        "project.json",
        r#"{"language_profile":"cpp20/0.1","target":"utiny-vm64-v2","files":["main.cpp"],"stdlib":true}"#,
    );
    let session = Session::new();
    let input = ProjectInput::from_manifest_file(p.path("project.json")).expect("manifest");
    let build = session.build(&input).unwrap_or_else(|e| {
        panic!(
            "build failed for {tag}:\n{}",
            e.diagnostics
                .iter()
                .map(|d| format!("[{}] {}: {}", d.code, d.stage, d.message))
                .collect::<Vec<_>>()
                .join("\n")
        )
    });
    let out = build
        .program
        .execute_entry(RunLimitsV2::default())
        .unwrap_or_else(|d| {
            panic!(
                "run failed for {tag}: [{}] {}: {}",
                d.code, d.stage, d.message
            )
        });
    let RunOutput::V2(v2) = out else {
        panic!("expected IR v2 output for {tag}");
    };
    let val: i32 = v2
        .values
        .first()
        .expect("i32 return value")
        .display_cli()
        .trim()
        .parse()
        .unwrap_or_else(|_| panic!("expected i32 return value for {tag}"));
    (
        val,
        String::from_utf8_lossy(&v2.stdout).into_owned(),
        String::from_utf8_lossy(&v2.stderr).into_owned(),
    )
}

fn check_single(tag: &str, code: &str, deny_warnings: bool) -> (bool, Vec<String>, String) {
    let p = TempProject::new(tag);
    p.write("main.cpp", code);
    p.write(
        "project.json",
        r#"{"language_profile":"cpp20/0.1","target":"utiny-vm64-v2","files":["main.cpp"],"stdlib":true}"#,
    );
    let session = Session::new().with_deny_warnings(deny_warnings);
    let input = ProjectInput::from_manifest_file(p.path("project.json")).expect("manifest");
    let res = session.check(&input);
    let codes = res.diagnostics.iter().map(|d| d.code.clone()).collect();
    let summary = res
        .diagnostics
        .iter()
        .map(|d| {
            let rels = d
                .related
                .iter()
                .map(|r| format!("  rel: {}", r.label))
                .collect::<Vec<_>>()
                .join("\n");
            let helps = d
                .help
                .iter()
                .map(|h| format!("  help: {h}"))
                .collect::<Vec<_>>()
                .join("\n");
            format!(
                "{}[{}]: {}\n{}\n{}",
                d.severity, d.code, d.message, rels, helps
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    (res.ok, codes, summary)
}

// ============================================================================
// TEST-CPP-RAII-01: RAII Reverse-Order Destruction (Block, Early Return, Loop Break/Continue)
// ============================================================================

#[test]
fn test_cpp_raii_01_reverse_order_scope_exit_early_return_and_loop_break() {
    let code = r#"
#include <iostream>
#include <string>

class Guard {
    std::string name;
public:
    Guard(std::string n) : name(std::move(n)) {
        std::cout << "+Guard(" << name << ")\n";
    }
    ~Guard() {
        std::cout << "~Guard(" << name << ")\n";
    }
};

int early_ret(bool flag) {
    Guard g1("e1");
    if (flag) {
        Guard g2("e2");
        return 10;
    }
    Guard g3("e3");
    return 20;
}

int main() {
    {
        Guard a("a");
        Guard b("b");
    }
    int r = early_ret(true);
    for (int i = 0; i < 3; ++i) {
        Guard lg("loop");
        if (i == 1) {
            break;
        }
    }
    return r;
}
"#;
    let (rc, stdout, _stderr) = build_and_run_single("raii-01", code);
    assert_eq!(rc, 10);
    assert_eq!(
        stdout,
        "+Guard(a)\n+Guard(b)\n~Guard(b)\n~Guard(a)\n\
         +Guard(e1)\n+Guard(e2)\n~Guard(e2)\n~Guard(e1)\n\
         +Guard(loop)\n~Guard(loop)\n+Guard(loop)\n~Guard(loop)\n"
    );
}

// ============================================================================
// TEST-CPP-EXCEPT-01: Structured Exception Unwinding, Hierarchy Catch, Rethrow & Double Throw
// ============================================================================

#[test]
fn test_cpp_except_01_structured_unwinding_hierarchy_rethrow_and_double_throw() {
    // 1. CPP-01 scenario: RAII reverse-order destruction across function frames + derived/base catch + rethrow
    let code = r#"
#include <iostream>
#include <stdexcept>
#include <string>

class Guard {
    std::string tag;
public:
    Guard(const std::string& t) : tag(t) {}
    ~Guard() {
        std::cout << "~Guard(" << tag << ")\n";
    }
};

class MyError : public std::runtime_error {
public:
    MyError(const std::string& m) : std::runtime_error(m) {}
};

void inner_boom() {
    Guard g1("a");
    Guard g2("b");
    throw MyError("boom");
}

void middle_rethrow() {
    Guard gm("m");
    try {
        inner_boom();
    } catch (const std::exception&) {
        std::cout << "rethrow\n";
        throw;
    }
}

int main() {
    int ok = 0;
    try {
        middle_rethrow();
    } catch (const MyError& e) {
        std::cout << "caught:" << e.what() << "\n";
        ok += 30;
    }
    try {
        throw 12;
    } catch (...) {
        ok += 12;
    }
    return ok;
}
"#;
    let (rc, stdout, _) = build_and_run_single("except-01", code);
    assert_eq!(rc, 42);
    assert_eq!(
        stdout,
        "~Guard(b)\n~Guard(a)\nrethrow\n~Guard(m)\ncaught:boom\n"
    );

    // 2. Throwing inside destructor during stack unwinding -> deterministic E-VM-DOUBLE-THROW
    let double_throw = r#"
#include <stdexcept>

struct BadGuard {
    ~BadGuard() {
        throw std::runtime_error("dtor_boom");
    }
};

int main() {
    try {
        BadGuard bg;
        throw std::runtime_error("first");
    } catch (...) {
        return 1;
    }
    return 0;
}
"#;
    let p = TempProject::new("except-double-throw");
    p.write("main.cpp", double_throw);
    p.write(
        "project.json",
        r#"{"language_profile":"cpp20/0.1","target":"utiny-vm64-v2","files":["main.cpp"],"stdlib":true}"#,
    );
    let session = Session::new();
    let input = ProjectInput::from_manifest_file(p.path("project.json")).expect("manifest");
    let built = session.build(&input).expect("build double throw");
    let err = built
        .program
        .execute_entry(RunLimitsV2::default())
        .expect_err("expected E-VM-DOUBLE-THROW");
    assert_eq!(err.code, "E-VM-DOUBLE-THROW");
}

// ============================================================================
// TEST-CPP-MOVE-01: Namespaces, References, Move Semantics, Structured Bindings & W-CPP-USE-AFTER-MOVE
// ============================================================================

#[test]
fn test_cpp_move_01_namespaces_refs_move_semantics_and_use_after_move() {
    let code = r#"
#include <iostream>
#include <string>
#include <utility>
#include <vector>

namespace outer::inner {
    enum class Color { Red = 1, Green = 2, Blue = 4 };
    using IntPair = std::pair<int, int>;

    class Buffer {
        int val;
    public:
        Buffer(int v) : val(v) {}
        Buffer(const Buffer& o) : val(o.val) {
            std::cout << "copy;";
        }
        Buffer(Buffer&& o) noexcept : val(o.val) {
            o.val = 0;
            std::cout << "move;";
        }
        int get() const { return val; }
    };
}

namespace {
    int bump(int& x) {
        x += 5;
        return x;
    }
}

int main() {
    using namespace outer::inner;
    Buffer a(10);
    Buffer b = a;
    Buffer c = std::move(a);

    IntPair pr = std::make_pair(3, 4);
    auto [px, py] = pr;

    std::vector<int> nums = {1, 2, 3};
    int sum = 0;
    for (auto& n : nums) {
        n *= 2;
        sum += n;
    }
    int k = 1;
    bump(k);

    int col = static_cast<int>(Color::Blue);
    return b.get() + c.get() + px + py + sum + k + col;
}
"#;
    let (rc, stdout, _) = build_and_run_single("move-01", code);
    // 10 + 10 + 3 + 4 + 12 + 6 + 4 = 49
    assert_eq!(rc, 49);
    assert_eq!(stdout, "copy;move;");

    // CPP-04: W-CPP-USE-AFTER-MOVE warning + promotion under --deny-warnings
    let uam_code = r#"
#include <string>
#include <utility>

int main() {
    std::string a = "hi";
    std::string b = std::move(a);
    auto n = a.size();
    return static_cast<int>(n + b.size());
}
"#;
    let (ok_default, codes_default, summary_default) = check_single("uam-warn", uam_code, false);
    assert!(
        ok_default,
        "default check should succeed:\n{summary_default}"
    );
    assert!(
        codes_default.contains(&"W-CPP-USE-AFTER-MOVE".to_owned()),
        "expected W-CPP-USE-AFTER-MOVE:\n{summary_default}"
    );
    let (ok_deny, codes_deny, summary_deny) = check_single("uam-deny", uam_code, true);
    assert!(
        !ok_deny,
        "--deny-warnings must reject W-CPP-USE-AFTER-MOVE:\n{summary_deny}"
    );
    assert!(codes_deny.contains(&"W-CPP-USE-AFTER-MOVE".to_owned()));
}

// ============================================================================
// TEST-CPP-VIRTUAL-01: Inheritance, Virtual Dispatch, override, final, Abstract, Access Control
// ============================================================================

#[test]
fn test_cpp_virtual_01_inheritance_vtable_override_final_abstract() {
    // 1. Positive: pure virtual interface + single & multi-interface inheritance + virtual dtor
    let code = r#"
#include <iostream>
#include <memory>

class Shape {
public:
    virtual int area() const = 0;
    virtual ~Shape() {
        std::cout << "~Shape;";
    }
};

class Printable {
public:
    virtual int tag() const = 0;
    virtual ~Printable() = default;
};

class Rect final : public Shape, public Printable {
    int w;
    int h;
public:
    Rect(int width, int height) : w(width), h(height) {}
    int area() const override { return w * h; }
    int tag() const override { return 7; }
    ~Rect() override {
        std::cout << "~Rect;";
    }
};

int eval_shape(const Shape& s) {
    return s.area();
}

int eval_tag(const Printable* p) {
    return p->tag();
}

int main() {
    int total = 0;
    {
        std::unique_ptr<Shape> sp = std::make_unique<Rect>(5, 6);
        total += eval_shape(*sp);
    }
    {
        Rect r(2, 3);
        total += eval_shape(r);
        total += eval_tag(&r);
    }
    return total;
}
"#;
    let (rc, stdout, _) = build_and_run_single("virtual-01", code);
    // 30 + 6 + 7 = 43
    assert_eq!(rc, 43);
    assert_eq!(stdout, "~Rect;~Shape;~Rect;~Shape;");

    // 2. Negative diagnostics: E-CPP-OVERRIDE-MISMATCH, E-CPP-FINAL-OVERRIDE, E-CPP-ABSTRACT-INST, E-CPP-ACCESS-DENIED
    let bad_oop = r#"
class Base {
public:
    virtual int compute(int x) const = 0;
    virtual int locked() const final { return 1; }
private:
    int secret = 99;
};

class FinalCls final {};

class BadDerived : public Base {
public:
    int compute(double x) const override { return static_cast<int>(x); }
    int locked() const override { return 2; }
};

class SubFinal : public FinalCls {};

int main() {
    Base b;
    BadDerived d;
    return d.secret;
}
"#;
    let (ok, codes, summary) = check_single("virtual-neg", bad_oop, false);
    assert!(!ok);
    for expected in [
        "E-CPP-OVERRIDE-MISMATCH",
        "E-CPP-FINAL-OVERRIDE",
        "E-CPP-ABSTRACT-INST",
        "E-CPP-ACCESS-DENIED",
    ] {
        assert!(
            codes.contains(&expected.to_owned()),
            "missing {expected} in:\n{summary}"
        );
    }
}

// ============================================================================
// TEST-CPP-OVERLOAD-01: Overload Resolution, Operator Overloading, Ambiguity & No-Match
// ============================================================================

#[test]
fn test_cpp_overload_01_overload_resolution_operators_ambiguity_and_no_match() {
    let code = r#"
struct Vec2 {
    int x;
    int y;
    Vec2(int a = 0, int b = 0) : x(a), y(b) {}
    Vec2 operator+(const Vec2& o) const { return Vec2(x + o.x, y + o.y); }
    Vec2 operator-(const Vec2& o) const { return Vec2(x - o.x, y - o.y); }
    bool operator==(const Vec2& o) const { return x == o.x && y == o.y; }
    bool operator!=(const Vec2& o) const { return !(*this == o); }
    int operator[](int idx) const { return idx == 0 ? x : y; }
    int operator()(int scale) const { return (x + y) * scale; }
    Vec2& operator++() { x += 1; y += 1; return *this; }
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
    // ok=1, s=7+9+32=48, r=1+1+2+3=7 => 56
    return ok + s + r;
}
"#;
    let (rc, _, _) = build_and_run_single("overload-01", code);
    assert_eq!(rc, 56);

    // CPP-03: Overload ambiguity & no-match diagnostics with clear candidate listings
    let bad_overload = r#"
#include <string>

int pick(long x) { return static_cast<int>(x); }
int pick(double x) { return static_cast<int>(x); }

int only_nums(int a) { return a; }
int only_nums(int a, int b) { return a + b; }

int main() {
    int a = pick(0);
    int b = only_nums(std::string("nope"));
    return a + b;
}
"#;
    let (ok, codes, summary) = check_single("overload-neg", bad_overload, false);
    assert!(!ok);
    assert!(
        codes.contains(&"E-CPP-OVERLOAD-AMBIGUOUS".to_owned()),
        "missing E-CPP-OVERLOAD-AMBIGUOUS:\n{summary}"
    );
    assert!(
        codes.contains(&"E-CPP-OVERLOAD-NO-MATCH".to_owned()),
        "missing E-CPP-OVERLOAD-NO-MATCH:\n{summary}"
    );
    assert!(
        !summary.contains("_Z"),
        "diagnostic leaked mangled symbol noise:\n{summary}"
    );
}

// ============================================================================
// TEST-CPP-TEMPLATE-01: Function/Class Templates, Partial Spec, Depth <= 64, Clean Inst Stack, Constexpr, Lambdas
// ============================================================================

#[test]
fn test_cpp_template_01_fn_class_partial_spec_depth_inst_stack_constexpr_lambda() {
    let code = r#"
#include <cstddef>

template <typename T>
T add_val(T a, T b) {
    return a + b;
}

template <typename T>
class Box {
    T v;
public:
    Box(T x) : v(x) {}
    int kind() const { return 1; }
    T get() const { return v; }
};

// Class template partial specialization for pointer types!
template <typename T>
class Box<T*> {
    T* p;
public:
    Box(T* ptr) : p(ptr) {}
    int kind() const { return 2; }
    T get() const { return *p; }
};

// Explicit full specialization!
template <>
class Box<bool> {
    bool b;
public:
    Box(bool x) : b(x) {}
    int kind() const { return 3; }
    int get() const { return b ? 10 : 0; }
};

// Non-type template parameter with default
template <typename T, size_t N = 3>
struct FixedSum {
    T data[N];
    T sum() const {
        T s = 0;
        for (size_t i = 0; i < N; ++i) {
            s += data[i];
        }
        return s;
    }
};

constexpr int fact(int n) {
    return n <= 1 ? 1 : n * fact(n - 1);
}

template <int K>
int branch_eval() {
    if constexpr (K > 0) {
        return K * 2;
    } else {
        return -1;
    }
}

int main() {
    constexpr int f5 = fact(5); // 120
    int x = 11;
    Box<int> b1(5);
    Box<int*> b2(&x);
    Box<bool> b3(true);
    FixedSum<int, 3> fs{{1, 2, 3}};

    int factor = 2;
    auto mul = [factor](int v) { return v * factor; };
    auto gen = [](auto a, auto b) { return a + b; };

    int ans = add_val(3, 4)         // 7
            + b1.kind() + b1.get()  // 6
            + b2.kind() + b2.get()  // 13
            + b3.kind() + b3.get()  // 13
            + fs.sum()              // 6
            + branch_eval<4>()      // 8
            + mul(5)                // 10
            + gen(1, 2)             // 3
            + (f5 == 120 ? 1 : 0);  // 1
    // 7+6+13+13+6+8+10+3+1 = 67
    return ans;
}
"#;
    let (rc, _, _) = build_and_run_single("template-01", code);
    assert_eq!(rc, 67);

    // Template instantiation stack error (E-CPP-TEMPLATE-INST, clean human names, zero _Z noise)
    let bad_inst = r#"
struct BadType { int v; };

template <typename T>
int wrap(T x) {
    return x.missing_method();
}

int main() {
    BadType bt{1};
    return wrap<BadType>(bt);
}
"#;
    let (ok, codes, summary) = check_single("template-inst-err", bad_inst, false);
    assert!(!ok);
    assert!(
        codes.contains(&"E-CPP-TEMPLATE-INST".to_owned()),
        "expected E-CPP-TEMPLATE-INST:\n{summary}"
    );
    assert!(
        !summary.contains("_Z"),
        "template diagnostic must not leak mangled names:\n{summary}"
    );

    // Template recursion depth > 64 -> E-CPP-TEMPLATE-DEPTH (no stack overflow!)
    let deep_tmpl = r#"
template <int N>
struct Recur {
    static constexpr int value = Recur<N - 1>::value + 1;
};

int main() {
    return Recur<100>::value;
}
"#;
    let (ok_d, codes_d, summary_d) = check_single("template-depth-err", deep_tmpl, false);
    assert!(!ok_d);
    assert!(
        codes_d.contains(&"E-CPP-TEMPLATE-DEPTH".to_owned()),
        "expected E-CPP-TEMPLATE-DEPTH:\n{summary_d}"
    );
}

// ============================================================================
// TEST-CPP-STL-01: Deterministic Virtual Core STL
// ============================================================================

#[test]
fn test_cpp_stl_01_virtual_core_stl_containers_smart_ptrs_optional_algo_math_io() {
    let code = r#"
#include <algorithm>
#include <array>
#include <cmath>
#include <iostream>
#include <map>
#include <memory>
#include <numeric>
#include <optional>
#include <sstream>
#include <string>
#include <string_view>
#include <unordered_map>
#include <utility>
#include <vector>

std::optional<int> find_even(const std::vector<int>& v) {
    for (int x : v) {
        if (x % 2 == 0) {
            return x;
        }
    }
    return std::nullopt;
}

int main() {
    // <vector> + <algorithm> + <numeric>
    std::vector<int> v;
    v.push_back(5);
    v.push_back(2);
    v.push_back(8);
    v.push_back(1);
    std::sort(v.begin(), v.end());
    int sum = std::accumulate(v.begin(), v.end(), 0); // 16
    bool has8 = std::binary_search(v.begin(), v.end(), 8);

    // <array>
    std::array<int, 3> arr = {10, 20, 30};
    int arr_sum = arr[0] + arr.at(1) + arr[2]; // 60

    // <string> + <string_view> + <sstream>
    std::string s = "hello";
    s.append("_world");
    std::string_view sv(s);
    auto sub = s.substr(0, 5);
    int parsed = std::stoi(std::to_string(42));
    std::ostringstream oss;
    oss << sub << ":" << parsed << ":" << sv.size();

    // <map> & <unordered_map> deterministic ordering
    std::map<std::string, int> m;
    m["b"] = 2;
    m["a"] = 1;
    m["c"] = 3;
    std::string map_keys;
    for (const auto& kv : m) {
        map_keys += kv.first;
    }

    std::unordered_map<std::string, int> um;
    um["z"] = 9;
    um["a"] = 4;
    int um_val = um.contains("z") ? um.at("z") : 0;

    // <memory>: unique_ptr & shared_ptr (Rc)
    auto up = std::make_unique<int>(7);
    auto sp1 = std::make_shared<int>(13);
    auto sp2 = sp1;
    int rc_cnt = static_cast<int>(sp1.use_count()); // 2
    int ptr_sum = *up + *sp2 + rc_cnt;              // 22

    // <optional> (TaggedEnum)
    auto opt1 = find_even(v);
    std::vector<int> odds = {1, 3, 5};
    auto opt2 = find_even(odds);
    int opt_val = opt1.value_or(-1) + opt2.value_or(5); // 2 + 5 = 7

    // <cmath>
    int math_v = static_cast<int>(std::sqrt(81.0) + std::floor(3.9) + std::fabs(-4.0)); // 9+3+4 = 16

    std::cout << oss.str() << "|" << map_keys << "|" << (has8 ? 1 : 0);
    // 16 + 60 + 9 + 22 + 7 + 16 = 130
    return sum + arr_sum + um_val + ptr_sum + opt_val + math_v;
}
"#;
    let (rc, stdout, _) = build_and_run_single("stl-01", code);
    assert_eq!(rc, 130);
    assert_eq!(stdout, "hello:42:11|abc|1");
}

// ============================================================================
// TEST-CPP-CHECK-01: Strict Static Checks, Warnings, --deny-warnings, 100% --explain, recognized_unsupported
// ============================================================================

#[test]
fn test_cpp_check_01_strict_static_checks_warnings_deny_warnings_explain_unsupported() {
    // 1. Strict error codes
    let err_cases: &[(&str, &str)] = &[
        (
            "E-CPP-BIND",
            "int main() { int counter = 1; return countr + counter; }",
        ),
        (
            "E-CPP-REDEF",
            "int main() { int x = 1; int x = 2; return x; }",
        ),
        (
            "E-CPP-CONST-WRITE",
            "int main() { const int x = 1; x = 2; return x; }",
        ),
        (
            "E-CPP-ESCAPING-REF",
            "int& bad() { int local = 5; return local; } int main() { return bad(); }",
        ),
        (
            "E-CPP-NULL-DEREF",
            "int main() { int* p = nullptr; return *p; }",
        ),
        (
            "E-CPP-ARRAY-BOUNDS",
            "int main() { int a[3] = {1, 2, 3}; return a[5]; }",
        ),
        ("E-CPP-DIV-ZERO", "int main() { return 10 / 0; }"),
        (
            "E-CPP-MISSING-RETURN",
            "int f(int x) { if (x > 0) { return 1; } } int main() { return f(1); }",
        ),
        ("E-CPP-UNINIT-MEMBER", "int main() { int x; return x; }"),
        (
            "E-CPP-DELETED-FN",
            "#include <memory>\nint main() { auto a = std::make_unique<int>(1); auto b = a; return *b; }",
        ),
        (
            "E-CPP-CONSTEXPR",
            "int runtime_v(int x) { return x; } int main() { constexpr int c = runtime_v(3); return c; }",
        ),
    ];

    for (expected_code, src) in err_cases {
        let (ok, codes, summary) = check_single(&format!("err-{expected_code}"), src, false);
        assert!(!ok, "expected error {expected_code}, but check passed");
        assert!(
            codes.contains(&(*expected_code).to_owned()),
            "expected {expected_code}, got {codes:?}:\n{summary}"
        );
        if *expected_code == "E-CPP-BIND" {
            assert!(
                summary.contains("counter"),
                "E-CPP-BIND should include typo suggestion for 'counter':\n{summary}"
            );
        }
    }

    // 2. All strict warnings + --deny-warnings promotion
    let warn_code = r#"
int warn_fn(int used, int unused_param) {
    int unused_local = 9;
    double d = 3.7;
    int narrowed = d;
    unsigned int u = 5u;
    int s = -1;
    int cmp = (s < u) ? 1 : 0;
    int res = used + narrowed + cmp;
    switch (used) {
        case 1:
            res += 1;
        case 2:
            res += 2;
            break;
    }
    return res;
    int dead = 42;
    return dead;
}
int main() { return warn_fn(1, 0); }
"#;
    let (ok_w, codes_w, summary_w) = check_single("warn-all", warn_code, false);
    assert!(ok_w, "warnings alone should pass check:\n{summary_w}");
    for expected_w in [
        "W-CPP-IMPLICIT-NARROWING",
        "W-CPP-SIGN-COMPARE",
        "W-CPP-UNUSED-LOCAL",
        "W-CPP-UNUSED-PARAM",
        "W-CPP-UNREACHABLE",
        "W-CPP-SWITCH-DEFAULT",
        "W-CPP-SWITCH-FALLTHROUGH",
    ] {
        assert!(
            codes_w.contains(&expected_w.to_owned()),
            "missing warning {expected_w} in:\n{summary_w}"
        );
    }
    let (ok_wd, _, _) = check_single("warn-all-deny", warn_code, true);
    assert!(!ok_wd, "--deny-warnings must fail when warnings exist");

    // 3. Recognized unsupported features -> E-CPP-UNSUPPORTED
    for (tag, src) in [
        (
            "unsup-thread",
            "#include <thread>\nint main() { return 0; }",
        ),
        (
            "unsup-fstream",
            "#include <fstream>\nint main() { return 0; }",
        ),
        (
            "unsup-chrono",
            "#include <chrono>\nint main() { return 0; }",
        ),
        // R2 decision 21/25: the <filesystem> virtual registrations are gone;
        // both spellings must fail loudly as unsupported host headers.
        (
            "unsup-filesystem",
            "#include <filesystem>\nint main() { return 0; }",
        ),
        (
            "unsup-exp-filesystem",
            "#include <experimental/filesystem>\nint main() { return 0; }",
        ),
        ("unsup-asm", "int main() { asm(\"nop\"); return 0; }"),
        (
            "unsup-coro",
            "int f() { co_return 1; } int main() { return 0; }",
        ),
    ] {
        let (ok, codes, summary) = check_single(tag, src, false);
        assert!(!ok, "expected E-CPP-UNSUPPORTED for {tag}");
        assert!(
            codes.contains(&"E-CPP-UNSUPPORTED".to_owned()),
            "expected E-CPP-UNSUPPORTED for {tag}:\n{summary}"
        );
    }

    // 4. 100% --explain registration check for all 29 normative codes
    let session = Session::new();
    let all_normative = [
        "E-CPP-SYNTAX",
        "E-CPP-BIND",
        "E-CPP-REDEF",
        "E-CPP-OVERLOAD-AMBIGUOUS",
        "E-CPP-OVERLOAD-NO-MATCH",
        "E-CPP-ACCESS-DENIED",
        "E-CPP-OVERRIDE-MISMATCH",
        "E-CPP-FINAL-OVERRIDE",
        "E-CPP-ABSTRACT-INST",
        "E-CPP-TEMPLATE-INST",
        "E-CPP-TEMPLATE-DEPTH",
        "E-CPP-CONSTEXPR",
        "E-CPP-CONST-WRITE",
        "E-CPP-ESCAPING-REF",
        "E-CPP-NULL-DEREF",
        "E-CPP-ARRAY-BOUNDS",
        "E-CPP-DIV-ZERO",
        "E-CPP-MISSING-RETURN",
        "E-CPP-UNINIT-MEMBER",
        "E-CPP-DELETED-FN",
        "E-CPP-UNSUPPORTED",
        "W-CPP-USE-AFTER-MOVE",
        "W-CPP-IMPLICIT-NARROWING",
        "W-CPP-SIGN-COMPARE",
        "W-CPP-UNUSED-LOCAL",
        "W-CPP-UNUSED-PARAM",
        "W-CPP-UNREACHABLE",
        "W-CPP-SWITCH-DEFAULT",
        "W-CPP-SWITCH-FALLTHROUGH",
    ];
    for code in all_normative {
        let rule = session
            .explain(code, Some("cpp20/0.1"))
            .unwrap_or_else(|| panic!("missing explain rule for {code}"));
        assert!(!rule.summary.trim().is_empty(), "empty summary for {code}");
        assert!(!rule.rule.trim().is_empty(), "empty rule for {code}");
        assert!(
            !rule.examples.is_empty()
                && !rule.examples[0].bad.trim().is_empty()
                && !rule.examples[0].good.trim().is_empty(),
            "missing bad/good example for {code}"
        );
    }
}

// ============================================================================
// TEST-CPP-PARITY-01: Multi-TU .cpp+.hpp, CMakeLists.txt, compile_commands.json, Graph, --jobs & Early Cutoff
// ============================================================================

/// Encodes an artifact exactly like `utiny build` publish does (sorted
/// manifest files, sha256 manifest digest, dev build id), so Session-produced
/// programs can be compared byte-for-byte with CLI-produced artifacts.
fn cli_like_artifact_bytes(
    input: &ProjectInput,
    v: &utiny_compiler::ir::v2::VerifiedIrV2,
) -> Vec<u8> {
    let mut manifest = input.manifest.clone();
    manifest.files.sort_unstable();
    let manifest_bytes = serde_json::to_vec(&manifest).expect("manifest json");
    let manifest_digest = utiny_compiler::source::digest_bytes(&manifest_bytes);
    ArtifactV2::from_build("cpp20/0.1", v, "dev", &manifest_digest)
        .expect("art")
        .encode()
        .expect("encode")
}

#[test]
fn test_cpp_parity_01_multi_tu_cmake_ccdb_graph_jobs_and_early_cutoff() {
    // 1. Multi-TU CMakeLists.txt project (CPP-02 + CPP-05)
    let p = TempProject::new("parity-cmake");
    p.write(
        "CMakeLists.txt",
        "cmake_minimum_required(VERSION 3.16)\n\
         project(shapes_demo CXX)\n\
         include_directories(include)\n\
         add_executable(app src/shapes.cpp src/main.cpp)\n",
    );
    p.write(
        "include/shapes.hpp",
        r#"#pragma once
#include <memory>

namespace geo {

template <typename T>
class Box {
    T val;
public:
    Box(T v) : val(v) {}
    T unwrap() const { return val; }
};

template <typename T>
class Box<T*> {
    T* ptr;
public:
    Box(T* p) : ptr(p) {}
    T unwrap() const { return *ptr; }
};

class Shape {
public:
    virtual int area() const = 0;
    virtual ~Shape() = default;
};

class Circle final : public Shape {
    int r;
public:
    Circle(int radius);
    int area() const override;
};

int scale(int x);
int scale(int x, int factor);

} // namespace geo
"#,
    );
    p.write(
        "src/shapes.cpp",
        r#"#include "shapes.hpp"

namespace {
    int private_bonus() { return 1; }
}

namespace geo {

Circle::Circle(int radius) : r(radius) {}

int Circle::area() const {
    return 3 * r * r + private_bonus();
}

int scale(int x) { return x * 2; }
int scale(int x, int factor) { return x * factor; }

} // namespace geo
"#,
    );
    p.write(
        "src/main.cpp",
        r#"#include "shapes.hpp"
#include <iostream>

int main() {
    std::shared_ptr<geo::Shape> s = std::make_shared<geo::Circle>(3);
    int a = s->area(); // 3*9 + 1 = 28
    int k = 5;
    geo::Box<int> b1(4);
    geo::Box<int*> b2(&k);
    int total = a + b1.unwrap() + b2.unwrap() + geo::scale(2) + geo::scale(2, 3);
    // 28 + 4 + 5 + 4 + 6 = 47
    std::cout << "total=" << total << "\n";
    return total;
}
"#,
    );

    // Offline discovery via Cpp20Frontend::discover_workspace / ProjectInput::from_auto_root
    let reg = FrontendRegistry::builtin();
    let fe = reg.get("cpp20/0.1").expect("cpp20/0.1 registered");
    let discovered = fe
        .discover_workspace(&p.0)
        .expect("CMakeLists.txt discovered")
        .expect("valid cmake workspace");
    assert_eq!(discovered.manifest.language_profile, "cpp20/0.1");

    // Graph includes & links_stdlib edges
    let session = Session::new();
    let graph = session.graph(&discovered).expect("build graph");
    assert!(
        graph
            .edges
            .iter()
            .any(|e| e.kind == "includes" && e.to.contains("shapes.hpp")),
        "expected includes edge to shapes.hpp: {:?}",
        graph.edges
    );
    assert!(
        graph
            .edges
            .iter()
            .any(|e| e.kind == "links_stdlib" && e.to.contains("memory")),
        "expected links_stdlib edge to <memory>: {:?}",
        graph.edges
    );

    // Byte-for-byte parity across --full --jobs 1, 2, 4, 8 and warm incremental cache
    let cache = p.path(".cache");
    let art1 = p.path("a1.utir");
    let out1 = run_cli(
        &p.0,
        &[
            "build",
            "--root",
            p.0.to_str().unwrap(),
            "--full",
            "--jobs",
            "1",
            "--out",
            art1.to_str().unwrap(),
        ],
    );
    assert_eq!(
        out1.status.code(),
        Some(0),
        "jobs=1 failed:\n{}",
        String::from_utf8_lossy(&out1.stderr)
    );
    let bytes1 = fs::read(&art1).expect("read a1");

    for jobs in ["2", "4", "8"] {
        let art = p.path(&format!("a{jobs}.utir"));
        let out = run_cli(
            &p.0,
            &[
                "build",
                "--root",
                p.0.to_str().unwrap(),
                "--full",
                "--jobs",
                jobs,
                "--out",
                art.to_str().unwrap(),
            ],
        );
        assert_eq!(out.status.code(), Some(0), "jobs={jobs} failed");
        assert_eq!(
            fs::read(&art).expect("read art"),
            bytes1,
            "byte-level mismatch for --jobs {jobs}"
        );
    }

    // Run artifact and check exact output
    let run_out = run_cli(&p.0, &["run", "--artifact", art1.to_str().unwrap()]);
    assert_eq!(
        run_out.status.code(),
        Some(0),
        "run failed: {}",
        String::from_utf8_lossy(&run_out.stderr)
    );
    let run_stdout = String::from_utf8_lossy(&run_out.stdout);
    assert!(
        run_stdout.contains("total=47\n"),
        "expected total=47 in stdout: {run_stdout:?}"
    );

    // Warm incremental + private-only edit Early Cutoff check
    let s_inc = Session::with_cache_dir(cache.clone())
        .with_cache_mode(CacheMode::Default)
        .with_jobs(4);
    let res_cold = s_inc.build(&discovered).expect("cold inc build");
    let CompiledProgram::V2(ref v_cold) = res_cold.program else {
        panic!("expected v2");
    };
    let bytes_cold = cli_like_artifact_bytes(&discovered, v_cold);
    assert_eq!(bytes_cold, bytes1);

    let res_warm = s_inc.build(&discovered).expect("warm inc build");
    let CompiledProgram::V2(ref v_warm) = res_warm.program else {
        panic!("expected v2");
    };
    let bytes_warm = cli_like_artifact_bytes(&discovered, v_warm);
    assert_eq!(bytes_warm, bytes1);
    let warm_hits = res_warm.reuse.modules.hits;
    assert!(
        warm_hits >= 2,
        "expected warm module hits, got {:?}",
        res_warm.reuse
    );

    // Modify ONLY private_bonus() body in src/shapes.cpp (public interface unchanged!)
    p.write(
        "src/shapes.cpp",
        r#"#include "shapes.hpp"

namespace {
    int private_bonus() { return 2; }
}

namespace geo {

Circle::Circle(int radius) : r(radius) {}

int Circle::area() const {
    return 3 * r * r + private_bonus();
}

int scale(int x) { return x * 2; }
int scale(int x, int factor) { return x * factor; }

} // namespace geo
"#,
    );
    let rediscovered = ProjectInput::from_auto_root(p.0.clone()).expect("rediscover");
    let res_cutoff = s_inc
        .build(&rediscovered)
        .expect("private-edit incremental build");
    let cutoff_hits = res_cutoff.reuse.modules.hits;
    assert!(
        cutoff_hits >= 1,
        "unchanged src/main.cpp should hit cache on private shapes.cpp edit: {:?}",
        res_cutoff.reuse
    );
    let RunOutput::V2(v2_updated) = res_cutoff
        .program
        .execute_entry(RunLimitsV2::default())
        .expect("run updated")
    else {
        panic!("expected v2");
    };
    assert_eq!(v2_updated.values[0].display_cli(), "48");
    assert_eq!(String::from_utf8_lossy(&v2_updated.stdout), "total=48\n");

    // 2. compile_commands.json discovery for C++
    let ccp = TempProject::new("parity-ccdb");
    ccp.write("main.cc", "int main() { return 7; }\n");
    let ccdb = json!([{
        "directory": ccp.0.to_str().unwrap(),
        "file": "main.cc",
        "arguments": ["clang++", "-std=c++20", "-c", "main.cc"]
    }]);
    ccp.write("compile_commands.json", &ccdb.to_string());
    let cc_input = fe
        .discover_workspace(&ccp.0)
        .expect("ccdb discovered")
        .expect("valid ccdb");
    assert_eq!(cc_input.manifest.language_profile, "cpp20/0.1");
    let cc_built = session.build(&cc_input).expect("build ccdb");
    let RunOutput::V2(cc_v2) = cc_built
        .program
        .execute_entry(RunLimitsV2::default())
        .expect("run ccdb")
    else {
        panic!("expected v2");
    };
    assert_eq!(cc_v2.values[0].display_cli(), "7");
}

// ============================================================================
// TEST-CPP-REAL-GITHUB-01: Real-World Idioms (json11, utfcpp, TheAlgorithms) + Adversarial Fuzzing
// ============================================================================

#[test]
fn test_cpp_real_github_01_json11_utfcpp_algorithms_idioms_and_adversarial_fuzz() {
    // 1. json11-style polymorphic Value<Tag, T> + shared_ptr<JsonValue> + map/vector/string dump
    let json11_idiom = r#"
#include <iostream>
#include <map>
#include <memory>
#include <string>
#include <vector>

namespace mini_json {

class JsonValue {
public:
    virtual int type_tag() const = 0;
    virtual void dump(std::string& out) const = 0;
    virtual ~JsonValue() = default;
};

template <int Tag, typename T>
class ValueBase : public JsonValue {
protected:
    T m_value;
public:
    explicit ValueBase(const T& v) : m_value(v) {}
    int type_tag() const override { return Tag; }
};

class JsonInt final : public ValueBase<1, int> {
public:
    explicit JsonInt(int v) : ValueBase<1, int>(v) {}
    void dump(std::string& out) const override {
        out += std::to_string(m_value);
    }
};

class JsonStr final : public ValueBase<2, std::string> {
public:
    explicit JsonStr(const std::string& v) : ValueBase<2, std::string>(v) {}
    void dump(std::string& out) const override {
        out += "\"";
        out += m_value;
        out += "\"";
    }
};

class Json final {
    std::shared_ptr<JsonValue> m_ptr;
public:
    Json(int v) : m_ptr(std::make_shared<JsonInt>(v)) {}
    Json(const std::string& s) : m_ptr(std::make_shared<JsonStr>(s)) {}
    std::string dump() const {
        std::string out;
        m_ptr->dump(out);
        return out;
    }
    int tag() const { return m_ptr->type_tag(); }
};

} // namespace mini_json

int main() {
    std::map<std::string, mini_json::Json> obj;
    obj.emplace("age", mini_json::Json(25));
    obj.emplace("name", mini_json::Json(std::string("alice")));
    std::string res = "{";
    bool first = true;
    for (const auto& kv : obj) {
        if (!first) { res += ","; }
        res += kv.first + ":" + kv.second.dump();
        first = false;
    }
    res += "}";
    std::cout << res;
    return obj.at("age").tag() + obj.at("name").tag();
}
"#;
    let (rc1, out1, _) = build_and_run_single("real-json11", json11_idiom);
    assert_eq!(rc1, 3);
    assert_eq!(out1, "{age:25,name:\"alice\"}");

    // 2. utfcpp-style nested namespace + template octet decoder + exception inheritance
    let utfcpp_idiom = r#"
#include <cstdint>
#include <iostream>
#include <stdexcept>
#include <string>

namespace utf8_mini {
    class exception : public ::std::exception {};
    class invalid_utf8 : public exception {
        uint8_t u8;
    public:
        invalid_utf8(uint8_t u) : u8(u) {}
        const char* what() const noexcept override { return "Invalid UTF-8"; }
        uint8_t octet() const { return u8; }
    };

    namespace internal {
        template <typename T>
        inline uint8_t mask8(T oc) {
            return static_cast<uint8_t>(0xff & oc);
        }
    }

    uint32_t decode_one(uint8_t b) {
        uint8_t m = internal::mask8(b);
        if (m < 0x80u) {
            return static_cast<uint32_t>(m);
        }
        throw invalid_utf8(m);
    }
}

int main() {
    uint32_t ok_cp = utf8_mini::decode_one(65u);
    int caught_octet = 0;
    try {
        (void)utf8_mini::decode_one(0xFFu);
    } catch (const utf8_mini::invalid_utf8& e) {
        std::cout << e.what();
        caught_octet = static_cast<int>(e.octet());
    }
    return static_cast<int>(ok_cp) + caught_octet; // 65 + 255 = 320
}
"#;
    let (rc2, out2, _) = build_and_run_single("real-utfcpp", utfcpp_idiom);
    assert_eq!(rc2, 320);
    assert_eq!(out2, "Invalid UTF-8");

    // 3. Adversarial malformed input fuzzing (must NEVER panic or hang!)
    let adversarial_inputs = [
        "",
        "{{{",
        "}}}",
        "template <typename T",
        "class A : public B, public C { virtual void f() = ;",
        "int main() { auto [ = ; try { throw } catch ( } }",
        "namespace a::b:: { struct S { ~S( ; };",
        "int main() { std::vector<std::map<std::pair<int, int>>> x; ",
        "#if 1\nint x = \"unterminated",
        "operator<<<>>>() { return [&, =, x](auto &&...){}; }",
        "0xZZZZ 1''2 0b999 'ab '",
        "void f() { switch (x) { case : default: case 1: }}}}}",
        "template<int N> struct X : X<N+1> {}; X<0> x;",
    ];
    for (idx, bad) in adversarial_inputs.iter().enumerate() {
        let _ = check_single(&format!("fuzz-{idx}"), bad, false);
    }
    let _ = Value::Null;
}

// ============================================================================
// Regression: multi-declarator declarations + std::swap + std::copy lowering
// (E-IR-SHAPE / E-IR-TYPE crashes fixed in Wave-2.5 hardening pass)
// ============================================================================

#[test]
fn test_cpp_regression_multi_declarator_scope_persists() {
    // `int a = 1, b = 2;` must declare BOTH a and b in the enclosing scope
    // (they must NOT be popped out by a spurious declaration-group block).
    let src = r#"
int add3() {
    int a = 1, b = 2, c = 3;
    return a + b + c;
}
int swap2() {
    int x = 10, y = 20;
    int t = x, u = y;
    return t + u;
}
int main() {
    int p = 5, q = 6;
    int r = add3(), s = swap2();
    return p + q + r + s;
}
"#;
    let (rc, _, _) = build_and_run_single("multi-decl", src);
    // p+q = 11, add3 = 6, swap2 = 30 => 47
    assert_eq!(rc, 47);

    // Scoped braced block with a multi-declarator inside still scopes correctly.
    let scoped = r#"
int main() {
    int outer = 100;
    { int a = 1, b = 2; outer = a + b; }
    return outer;
}
"#;
    let (rc2, _, _) = build_and_run_single("multi-decl-scoped", scoped);
    assert_eq!(rc2, 3);
}

#[test]
fn test_cpp_regression_swap_and_copy_lowering() {
    // std::swap must actually exchange values (previously produced malformed IR).
    let swap_src = r#"
#include <algorithm>
#include <utility>
int main() {
    int a = 1, b = 2;
    std::swap(a, b);
    return a * 10 + b;
}
"#;
    let (rc, _, _) = build_and_run_single("swap-reg", swap_src);
    assert_eq!(rc, 21);

    // std::copy must copy elements into the destination range.
    let copy_src = r#"
#include <algorithm>
#include <vector>
int main() {
    std::vector<int> v;
    v.push_back(3);
    v.push_back(1);
    v.push_back(4);
    std::vector<int> d;
    d.push_back(0);
    d.push_back(0);
    d.push_back(0);
    std::copy(v.begin(), v.end(), d.begin());
    return d[0] * 100 + d[1] * 10 + d[2];
}
"#;
    let (rc2, _, _) = build_and_run_single("copy-reg", copy_src);
    assert_eq!(rc2, 314);
}
