//! TEST-CPP-ANON-AGG-01: anonymous aggregate definition + in-line declarator
//! + aggregate initialization (reference member binding) + member `operator()`.
//!
//! Real-world driver: fmt's `include/fmt/base.h:1440-1462` shape:
//! ```cpp
//! struct {
//!   const Char*& begin;
//!   format_specs& specs;
//!   auto operator()(pres pres_type, int set) -> const Char* { ... }
//! } parse_presentation_type{begin, specs, arg_type};
//! ```
//!
//! Covers three capability gaps (cpp-fmt fixture residual 64 x E-CPP-SYNTAX):
//! 1. `struct { ... } name{...};` — anonymous (or named) class body followed
//!    directly by a declarator (the class definition doubles as the
//!    decl-specifier of a variable list).
//! 2. Aggregate initializer `{...}` binding reference members (`const T& r`).
//! 3. Member function `operator()` with trailing return `auto f(...) -> T`
//!    defined inside the aggregate and invoked as `obj(args)`.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use utiny_backend_llvm::spi::EmitKind;
use utiny_compiler::{ProjectInput, Session};
use utiny_driver::artifact_io::NativeBuildRequest;

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let path = std::env::temp_dir().join(format!(
            "utiny-cpp-anon-agg-{tag}-{}-{}",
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

/// Build a one-file cpp program into a real native binary and return its full i32 result.
fn build_and_run_single(tag: &str, code: &str) -> i32 {
    let p = TempProject::new(tag);
    let wrapped = format!(
        "#include <cstdio>\n{}\nint main() {{ std::printf(\"%d\", utiny_test_entry()); return 0; }}\n",
        code.replacen("int main()", "int utiny_test_entry()", 1)
    );
    p.write("main.cpp", &wrapped);
    p.write(
        "project.json",
        r#"{"language_profile":"cpp20/0.1","target":"native","files":["main.cpp"],"stdlib":true}"#,
    );
    let session = Session::new();
    let input = ProjectInput::from_manifest_file(p.path("project.json")).expect("manifest");
    let exe = p.path("out.bin");
    let req = NativeBuildRequest {
        emit: EmitKind::Executable,
        cache_dir: Some(p.path(".cache")),
        ..NativeBuildRequest::default()
    };
    session
        .build_native_artifact(&input, &exe, &req)
        .unwrap_or_else(|e| panic!("build failed for {tag}:\n{e:#?}"));
    let run = std::process::Command::new(&exe)
        .output()
        .unwrap_or_else(|e| panic!("run failed for {tag}: {e}"));
    assert!(
        run.status.success(),
        "binary exited with {:?} for {tag}: {}",
        run.status,
        String::from_utf8_lossy(&run.stderr)
    );
    String::from_utf8(run.stdout)
        .expect("utf8 stdout")
        .trim()
        .parse()
        .unwrap_or_else(|_| panic!("expected i32 stdout for {tag}"))
}

/// Gap 1 (anonymous): `struct { ... } v{...};` must declare `v` directly.
#[test]
fn anon_aggregate_trailing_declarator() {
    let val = build_and_run_single(
        "anon_declarator",
        r#"int main() {
  struct { int x; int y; } v{3, 4};
  return v.x * 100 + v.y;
}
"#,
    );
    assert_eq!(val, 304);
}

/// Gap 1 (named variant): `struct P { ... } p{...};` — the class definition
/// doubles as the decl-specifier of the declarator `p`.
#[test]
fn named_aggregate_trailing_declarator() {
    let val = build_and_run_single(
        "named_declarator",
        r#"int main() {
  struct P { int x; int y; } p{1, 2};
  return p.x * 10 + p.y;
}
"#,
    );
    assert_eq!(val, 12);
}

/// Gap 2: aggregate initializer binds reference members (`const int& r`).
#[test]
fn reference_member_aggregate_init() {
    let val = build_and_run_single(
        "ref_member_init",
        r#"int main() {
  int a = 7;
  struct { const int& r; int b; } v{a, 3};
  return v.r * 10 + v.b;
}
"#,
    );
    assert_eq!(val, 73);
}

/// Gap 2+3 combined (named struct, separate declarator): reference member
/// bound by `{...}`, member function defined in-body, called on the object.
#[test]
fn named_struct_ref_member_method() {
    let val = build_and_run_single(
        "named_ref_method",
        r#"int main() {
  int base = 40;
  struct Acc {
    const int& b;
    int add(int x) { return b + x; }
  } acc{base};
  return acc.add(2);
}
"#,
    );
    assert_eq!(val, 42);
}

/// Gap 3 (base.h shape): anonymous aggregate with reference members and an
/// `operator()` member with trailing return, invoked as `obj(args)`.
#[test]
fn anon_aggregate_operator_call() {
    let val = build_and_run_single(
        "anon_operator",
        r#"int main() {
  int base = 40;
  struct {
    const int& b;
    auto operator()(int x) -> int { return b + x; }
  } acc{base};
  return acc(2);
}
"#,
    );
    assert_eq!(val, 42);
}

/// Coverage: binding a `const char&` member to a plain `char` lvalue must
/// widen qualifiers via CastAt{PtrToPtr} in aggregate lowering (int drops
/// const in the IR type map, char keeps it), then read transparently.
#[test]
fn reference_member_qualifier_widen() {
    let val = build_and_run_single(
        "ref_widen",
        r#"int main() {
  char c = 120;
  struct { const char& r; int v; } q{c, 7};
  return q.r * 1000 + q.v;
}
"#,
    );
    assert_eq!(val, 120007);
}
