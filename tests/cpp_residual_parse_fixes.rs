//! TEST-CPP-RESIDUAL-PARSE-FIXES: FIX-02/05 C++ parse-layer residual batch
//! (cpp-fmt/cpp-nlohmann fixtures, 2026-12-12). Drivers: fmt/base.h:1786
//! `grow_(*this, n)` unary-star args; base.h:2086 fn-pointer declarators;
//! base.h:2248 deref-after-cast args; base.h:333 pack params/aliases.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use utiny_compiler::{ProjectInput, RunOutput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let path = std::env::temp_dir().join(format!(
            "utiny-cpp-residual-{tag}-{}-{}",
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

/// Assert zero `E-CPP-SYNTAX` for `code`. Semantic/IR diagnostics
/// (`E-CPP-BIND`, `E-CPP-OVERLOAD-NO-MATCH`, `E-IR-TYPE`) belong to the
/// type-check/lowering lanes and are surfaced, not asserted away.
fn assert_no_parse_errors(tag: &str, code: &str) {
    let p = TempProject::new(tag);
    p.write("main.cpp", code);
    p.write(
        "project.json",
        r#"{"language_profile":"cpp20/0.1","target":"utiny-vm64-v2","files":["main.cpp"],"stdlib":true}"#,
    );
    let session = Session::new();
    let input = ProjectInput::from_manifest_file(p.path("project.json")).expect("manifest");
    if let Err(e) = session.build(&input) {
        let parse: Vec<String> = e
            .diagnostics
            .iter()
            .filter(|d| d.code == "E-CPP-SYNTAX")
            .map(|d| format!("[{}] {}", d.code, d.message))
            .collect();
        let other: Vec<String> = e
            .diagnostics
            .iter()
            .filter(|d| d.code != "E-CPP-SYNTAX")
            .map(|d| format!("[{}] {}", d.code, d.message))
            .collect();
        assert!(
            parse.is_empty(),
            "parse errors for {tag}:\n{}\n(non-parse lane diagnostics: {})",
            parse.join("\n"),
            if other.is_empty() {
                "none".to_string()
            } else {
                other.join("\n")
            }
        );
    }
}

/// Build a one-file cpp20 program and return its i32 entry value.
/// Panics with full diagnostics so a regression names the exact E-CPP-SYNTAX.
fn build_and_run_single(tag: &str, code: &str) -> i32 {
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
        .execute_entry(utiny_compiler::ir::v2::RunLimitsV2::default())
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
    val
}

/// Unary `*` as the first call argument: `f(*p)` and member `grow_(*this, n)`.
/// Former failure: the fn-pointer suffix `( *` lookahead swallowed the call
/// paren and emitted a stray `expected (` (base.h:1786 grow_ cascade).
/// Parse-only: `grow(*this, nc)` still trips E-CPP-OVERLOAD-NO-MATCH (type-check lane).
#[test]
fn unary_deref_call_args() {
    assert_no_parse_errors(
        "unary_deref_args",
        r#"struct Buf {
  int cap;
  void grow(Buf* self, int n) { cap = cap + n; }
  void try_reserve(int nc) { if (nc > cap) grow(*this, nc); }
};
int read(int* p) { return *p; }
int main() {
  int x = 40;
  int* p = &x;
  Buf b{1};
  b.try_reserve(2);
  return read(p) + b.cap;
}
"#,
    );
}

/// Deref chained after a named cast as the first argument:
/// `cf.format(*static_cast<T*>(arg), ctx)` shape (base.h:2248).
/// Parse-only: lowering reports E-IR-TYPE for void*-to-T* casts today.
#[test]
fn deref_after_named_cast_arg() {
    assert_no_parse_errors(
        "deref_after_cast",
        r#"int sink(int v) { return v + 1; }
int main() {
  int v = 41;
  void* raw = &v;
  return sink(*static_cast<int*>(raw));
}
"#,
    );
}

/// Function-pointer parameter declarator `int (*op)(int, int)` plus an
/// indirect call through the pointer (base.h:2086 field shape).
/// Parse-only: type-check lane does not bind fn-ptr param names yet (E-CPP-BIND).
#[test]
fn fnptr_param_and_indirect_call() {
    assert_no_parse_errors(
        "fnptr_param",
        r#"int add(int a, int b) { return a + b; }
int apply(int (*op)(int, int), int a, int b) { return op(a, b); }
int main() { return apply(&add, 20, 22); }
"#,
    );
}

/// Function-pointer alias `using Fn = int (*)(int, int)` and a variable of
/// that type assigned from `&func`, then called.
/// Parse-only: lowering rejects the fn-ptr variable slot today (E-IR-TYPE).
#[test]
fn fnptr_using_alias_variable() {
    assert_no_parse_errors(
        "fnptr_alias",
        r#"using Fn = int (*)(int, int);
int sub(int a, int b) { return a - b; }
int main() { Fn f = &sub; return f(50, 8); }
"#,
    );
}

/// `f(*p)` must never be re-interpreted as a fn-pointer declarator guard:
/// the parse layer returns to the expression statement cleanly.
#[test]
fn fnptr_lookahead_rejects_call_args() {
    let val = build_and_run_single(
        "fnptr_guard",
        r#"int twice(int v) { return v * 2; }
int main() {
  int x = 21;
  int* p = &x;
  return twice(*p);
}
"#,
    );
    assert_eq!(val, 42);
}

/// decltype with a comma expression and a dependent `::value` suffix
/// (has_formatter_impl trait shape, base.h:1132).
#[test]
fn decltype_comma_and_value_suffix() {
    let val = build_and_run_single(
        "decltype_comma",
        r#"struct TrueT { static const bool value = true; };
template <typename U> int probe(U&& u) { return 1; }
int main() {
  int x = 1;
  decltype(probe(x), TrueT())::value;
  bool ok = TrueT::value;
  return ok ? 42 : 0;
}
"#,
    );
    assert_eq!(val, 42);
}

/// Named pack parameter `bool... Tail` in a template parameter list and
/// pack expansion `args...` at a call argument position.
#[test]
fn pack_params_and_expansion() {
    let val = build_and_run_single(
        "pack_args",
        r#"int first(int a) { return a; }
template <typename T, bool... Tail> int call_first(T v) { return first(v); }
int main() { return call_first<int, true, false>(42); }
"#,
    );
    assert_eq!(val, 42);
}

/// Unsized array alias `using unused = int[];` (FMT_APPLY_VARIADIC shape).
#[test]
fn unsized_array_alias() {
    let val = build_and_run_single(
        "unsized_alias",
        r#"using unused = int[];
int main() { return 42; }
"#,
    );
    assert_eq!(val, 42);
}

/// Inline namespace declaration is parsed as a namespace (fmt detail hoist).
/// Parse-only: type-check lane does not hoist inline-namespace members yet (E-CPP-BIND).
#[test]
fn inline_namespace() {
    assert_no_parse_errors(
        "inline_ns",
        r#"inline namespace v2 { int magic() { return 42; } }
int main() { return magic(); }
"#,
    );
}

/// `_Pragma` operator lines are skipped by the preprocessor without leaking
/// raw tokens into the parser.
#[test]
fn pragma_operator_line() {
    let val = build_and_run_single(
        "pragma_line",
        r#"_Pragma("GCC diagnostic ignored \"-Wall\"")
int main() { return 42; }
"#,
    );
    assert_eq!(val, 42);
}

/// sizeof... pack query inside a template body.
/// Parse-only: lowering evaluates sizeof...(Ts) as sizeof(pack head type)
/// today (3 types -> 4, 1 double -> 8); the value contract is a semantic-lane residual.
#[test]
fn sizeof_pack_query() {
    assert_no_parse_errors(
        "sizeof_pack",
        r#"template <typename... Ts> int count() { return int(sizeof...(Ts)); }
int main() { return count<int, char, double>(); }
"#,
    );
}

/// Explicit instantiation declaration: `template FMT_API auto name(args)
/// noexcept -> T;` (fixture src/format.cc shapes, FIX-22).
#[test]
fn explicit_instantiation_declaration() {
    assert_no_parse_errors(
        "explicit_inst",
        r#"template <typename T> struct box2 { T v; };
struct locale_ref2 {
  locale_ref2(const int& l);
  template <typename L> L get() const;
};
namespace detail2 {
template <typename C> struct tsr2 { C s; };
template <typename C> tsr2<C> tsi2(int) noexcept;
template <typename C> struct buf2 { void append(const C*, const C*); };
}
template int box2<int>::v;
template locale_ref2::locale_ref2(const int&);
template auto locale_ref2::get<float>() const -> float;
template auto detail2::tsi2(char) noexcept -> detail2::tsr2<char>;
template void detail2::buf2<char>::append(const char*, const char*);
int main() { return 0; }
"#,
    );
}

/// Out-of-line qualified member definition following a class definition:
/// `struct C { ... };  Ns::Impl::Impl(...) {}` — the class-trailing-vars
/// path must not swallow the qualified-name start (FIX-25).
#[test]
fn qualified_def_after_class_definition() {
    assert_no_parse_errors(
        "qual_def_after_class",
        r#"struct string_view2 { const char* p; };
struct Holder { int parse(); };
namespace detail3 {
struct utf8_to_utf162 {
  utf8_to_utf162(string_view2 s);
  int size() const;
};
}
detail3::utf8_to_utf162::utf8_to_utf162(string_view2 s) {
  int n = int(s.p != nullptr);
  (void)n;
}
int main() { return 0; }
"#,
    );
}

/// Class trailing variable declaration still parses alongside the
/// qualified-definition gate (regression guard for FIX-25).
#[test]
fn class_trailing_vars_still_parse() {
    assert_no_parse_errors(
        "class_trailing_vars",
        r#"struct Pt { int x; } origin{0};
struct { int a; int b; } pair2{1, 2};
struct Tag2 { int v; } tags2[2] = {{1}, {2}};
int main() { return origin.x + pair2.a + tags2[1].v; }
"#,
    );
}
