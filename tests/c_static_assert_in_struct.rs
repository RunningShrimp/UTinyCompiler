//! W9-E: `static_assert-declaration` inside struct/union member lists followed
//! by further members, in particular the kernel `BUILD_BUG_ON_ZERO` shape
//! `((int)sizeof(struct { _Static_assert(!(e), msg); int:(-!!(e)); }))`
//! (include/linux/find.h GENMASK chain, 591 kernel TUs). C11 6.7.2.1p1 allows
//! `static_assert-declaration` in a `struct-declaration-list`.
//!
//! Clang 21.1.8 `-std=gnu11 -fsyntax-only` measurements on this host
//! (2026-12-19): every shape below that utiny must accept compiles with 0
//! diagnostics, and `GENMASK(5, 2) == 60UL` exits 0 (`clang -std=gnu11 -O0`
//! compiled and run on this host). The true root cause of the old rejection
//! is the constant-expression `sizeof(*E)` fold reporting
//! `E-TYPE-INCOMPLETE` for a void pointee instead of the GNU `sizeof(void)
//! == 1` the non-constant `__is_constexpr` arm relies on (see
//! `parse_const_sizeof_deref_fn.rs`, whose `merge_branches` comment already
//! promises "void (sizeof 1 — the non-constant `__is_constexpr` arm)").

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use utiny_compiler::{ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "utiny-static-assert-in-struct-{tag}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }

    fn write(&self, rel: &str, contents: &str) {
        fs::write(self.0.join(rel), contents).expect("write file");
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.0.join(rel)
    }

    fn dir(&self) -> PathBuf {
        self.0.clone()
    }

    fn input(&self, src: &str) -> ProjectInput {
        self.write("main.c", src);
        self.write(
            "project.json",
            "{\"language_profile\":\"c11-native/0.5\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":false}",
        );
        ProjectInput::from_manifest_file(self.path("project.json")).expect("load manifest")
    }

    fn check(&self, tag: &str, src: &str) -> utiny_compiler::CheckOutcome {
        let _ = tag;
        let input = self.input(src);
        Session::new().check(&input)
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The minimal `BUILD_BUG_ON_ZERO` macro chain (the w9_27b shape): a member
/// `_Static_assert` followed by an unnamed bit-field, with a non-constant
/// `const_true((l) > (h))` argument. clang accepts; utiny must too.
const BUILD_BUG_ON_ZERO_SRC: &str = r#"typedef _Bool bool;
#define false 0
#define __force
#define __is_constexpr(x) (sizeof(int) == sizeof(*(8 ? ((void *)((long)(x) * 0l)) : (int *)8)))
#define const_true(x) __builtin_choose_expr(__is_constexpr(x), x, false)
#define __BUILD_BUG_ON_ZERO_MSG(e, msg) ((int)sizeof(struct { _Static_assert(!(e), msg); int:(-!!(e)); }))
#define BUILD_BUG_ON_ZERO(e, ...) __BUILD_BUG_ON_ZERO_MSG(e, #e " is true")
unsigned long f(unsigned long l, unsigned long h) { return (unsigned long)BUILD_BUG_ON_ZERO(const_true((l) > (h))); }
"#;

/// The full GENMASK chain from include/linux/find.h (the w9_25b shape).
const GENMASK_CHAIN_SRC: &str = r#"typedef _Bool bool;
#define false 0
#define __always_inline inline
#define unlikely(x) __builtin_expect(!!(x), 0)
#define __force
#define BITS_PER_LONG 64
#define BITS_PER_BYTE 8
#define BITS_PER_TYPE(type) (sizeof(type) * BITS_PER_BYTE)
#define __is_constexpr(x) (sizeof(int) == sizeof(*(8 ? ((void *)((long)(x) * 0l)) : (int *)8)))
#define const_true(x) __builtin_choose_expr(__is_constexpr(x), x, false)
#define __BUILD_BUG_ON_ZERO_MSG(e, msg) ((int)sizeof(struct { _Static_assert(!(e), msg); int:(-!!(e)); }))
#define BUILD_BUG_ON_ZERO(e, ...) __BUILD_BUG_ON_ZERO_MSG(e, #e " is true")
#define GENMASK_INPUT_CHECK(h, l) BUILD_BUG_ON_ZERO(const_true((l) > (h)))
#define is_signed_type(type) (((type)(-1)) < (__force type)1)
#define __type_half_max(type) ((type)1 << (8*sizeof(type) - 1 - is_signed_type(type)))
#define __type_max(T) ((T)((__type_half_max(T) - 1) + __type_half_max(T)))
#define type_max(t) __type_max(typeof(t))
#define GENMASK_TYPE(t, h, l) ((t)(GENMASK_INPUT_CHECK(h, l) + (type_max(t) << (l) & type_max(t) >> (BITS_PER_TYPE(t) - 1 - (h)))))
#define GENMASK(h, l) GENMASK_TYPE(unsigned long, h, l)
#define small_const_nbits(nbits) (__builtin_constant_p(nbits) && (nbits) <= BITS_PER_LONG && (nbits) > 0)
static inline unsigned long __ffs(unsigned long w) { return w; }
static inline unsigned long find_next_bit(const unsigned long *addr, unsigned long size, unsigned long offset)
{
	if (small_const_nbits(size)) {
		unsigned long val;
		if (unlikely(offset >= size))
			return size;
		val = *addr & GENMASK(size - 1, offset);
		return val ? __ffs(val) : size;
	}
	return 0;
}
"#;

/// TEST-1 — the minimal BUILD_BUG_ON_ZERO chain is accepted (w9_27b).
#[test]
fn build_bug_on_zero_minimal_chain_accepted() {
    let p = TempProject::new("bbz-min");
    let out = p.check("bbz-min", BUILD_BUG_ON_ZERO_SRC);
    assert!(
        out.ok,
        "clang accepts the BUILD_BUG_ON_ZERO chain; diagnostics: {:?}",
        out.diagnostics
    );
}

/// TEST-2 — the full find.h GENMASK chain is accepted (w9_25b).
#[test]
fn genmask_find_bit_chain_accepted() {
    let p = TempProject::new("genmask-check");
    let out = p.check("genmask-check", GENMASK_CHAIN_SRC);
    assert!(
        out.ok,
        "clang accepts the find.h GENMASK chain; diagnostics: {:?}",
        out.diagnostics
    );
}

fn utiny_bin() -> &'static Path {
    static BIN: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    BIN.get_or_init(|| {
        if let Some(p) = option_env!("CARGO_BIN_EXE_utiny") {
            return PathBuf::from(p);
        }
        let exe = std::env::current_exe().expect("current_exe");
        let profile_dir = exe.parent().and_then(Path::parent).expect("profile dir");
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
            // Mirrors tests/c_gnu_builtins_overflow.rs: the `utiny` CLI lives
            // in another package, so `cargo test -p utiny-compiler` does not
            // build it; rebuild it next to the test binary when missing or
            // stale (under `cargo llvm-cov` this lands in the coverage
            // profile dir).
            let status = Command::new("cargo")
                .current_dir(env!("CARGO_MANIFEST_DIR"))
                .args(["build", "--locked", "-p", "utiny-cli", "--bin", "utiny"])
                .status()
                .expect("build utiny");
            assert!(status.success(), "cargo build --bin utiny failed");
        }
        candidate
    })
}

/// TEST-3 — `GENMASK(5, 2)` folds to 60 on every channel. clang 21.1.8
/// `-std=gnu11 -O0` compiled and ran this exact program on this host
/// (2026-12-19): exit 0. The VM channel and the native channel must agree.
#[test]
fn genmask_value_vm_and_native_match_clang() {
    let src = format!(
        "{GENMASK_CHAIN_SRC}int main(void) {{ return (GENMASK(5, 2) == 60UL) ? 0 : 1; }}\n"
    );
    let p = TempProject::new("genmask-val");
    let input = p.input(&src);
    let session = Session::new();
    let build = session.build(&input).unwrap_or_else(|e| {
        panic!(
            "genmask VM build failed:\n{}",
            e.diagnostics
                .iter()
                .map(|d| format!("[{}] {}", d.code, d.message))
                .collect::<Vec<_>>()
                .join("\n")
        )
    });
    let out = build
        .program
        .execute_entry(utiny_compiler::ir::v2::vm::RunLimitsV2::default())
        .expect("VM must run the genmask program");
    let utiny_compiler::RunOutput::V2(v2) = out else {
        panic!("expected IR v2 output");
    };
    let val: i32 = v2
        .values
        .first()
        .expect("i32 return value")
        .display_cli()
        .trim()
        .parse()
        .expect("i32 return value");
    assert_eq!(val, 0, "GENMASK(5, 2) must equal 60 (clang-measured)");

    // Native channel (c11-emit backend, clang driver, -O0).
    let status = Command::new(utiny_bin())
        .current_dir(p.dir())
        .args([
            "build",
            "--manifest",
            "project.json",
            "--target",
            "native",
            "--target-triple",
            "x86_64-unknown-linux-gnu",
            "--backend",
            "c11-emit",
            "--emit",
            "exe",
            "--opt-level",
            "0",
            "--out",
            "genmask_app",
        ])
        .status()
        .expect("spawn utiny native build");
    assert!(status.success(), "native build must succeed");
    let run = Command::new(p.path("genmask_app"))
        .status()
        .expect("run native exe");
    assert_eq!(run.code(), Some(0), "native channel must also exit 0");
}

/// TEST-4 — a false member assertion still fires `E-C11-STATIC-ASSERT` at the
/// condition, with the same message and location convention as the file-scope
/// form (clang: `static assertion failed: boom` at the condition).
#[test]
fn false_member_assertion_reports_at_condition() {
    let src =
        "int f(void) { return (int)sizeof(struct { _Static_assert(0, \"boom\"); int a; }); }\n";
    let p = TempProject::new("false-assert");
    let out = p.check("false-assert", src);
    assert!(!out.ok, "a false member assertion must fail the TU");
    let fired: Vec<_> = out
        .diagnostics
        .iter()
        .filter(|d| d.code == "E-C11-STATIC-ASSERT")
        .collect();
    assert!(
        !fired.is_empty(),
        "E-C11-STATIC-ASSERT must fire: {:?}",
        out.diagnostics
    );
    let first = fired[0];
    assert!(
        first.message.contains("static assertion failed: boom"),
        "message must match the file-scope form: {:?}",
        first.message
    );
    let primary = first.primary.as_ref().expect("primary span");
    assert_eq!(primary.file, "main.c");
    let want = src.find("_Static_assert(0").expect("cond offset") + "_Static_assert(".len();
    assert_eq!(
        primary.start, want,
        "must point at the condition, not the keyword"
    );
}

/// TEST-5 — passing assertions and the neighboring shapes keep working:
/// `_Static_assert` then a normal member (sizeof == 4, clang-measured), the
/// unnamed-bit-field-only control (w9_26), the assertion-only control
/// (w9s_11), a named struct at file scope, a union, a block-scope struct, and
/// an anonymous struct member carrying an assertion.
#[test]
fn passing_assertion_sizeof_and_neighbor_shapes() {
    // sizeof(struct { _Static_assert(1, "ok"); int a; }) == 4 (clang run).
    let p = TempProject::new("sizeof4");
    let input = p.input(
        "int main(void) { return (int)sizeof(struct { _Static_assert(1, \"ok\"); int a; }) == 4 ? 0 : 1; }\n",
    );
    let session = Session::new();
    let build = session.build(&input).expect("build sizeof4");
    let out = build
        .program
        .execute_entry(utiny_compiler::ir::v2::vm::RunLimitsV2::default())
        .expect("run sizeof4");
    let utiny_compiler::RunOutput::V2(v2) = out else {
        panic!("expected IR v2 output");
    };
    let val: i32 = v2
        .values
        .first()
        .expect("i32")
        .display_cli()
        .trim()
        .parse()
        .expect("i32");
    assert_eq!(val, 0, "sizeof(struct with int) must stay 4");

    let shapes = [
        (
            "bitfield-only",
            "int f(void) { return (int)sizeof(struct { int:(-!!(0)); }); }\n",
        ),
        (
            "assertion-only",
            "int x = (int)sizeof(struct { _Static_assert(1, \"ok\"); });\nint main(void) { return x; }\n",
        ),
        (
            "named-struct",
            "struct s { _Static_assert(1, \"ok\"); int a; };\nunsigned long f(void) { return (unsigned long)sizeof(struct s); }\n",
        ),
        (
            "union-member",
            "union u { _Static_assert(1, \"ok\"); int a; };\nunsigned long f(void) { return (unsigned long)sizeof(union u); }\n",
        ),
        (
            "block-scope",
            "int f(void) { struct t { _Static_assert(1, \"ok\"); int b; } v; v.b = 1; return v.b; }\n",
        ),
        (
            "anon-struct-member",
            "struct outer { struct { _Static_assert(1, \"ok\"); int x; }; int y; };\nint f(void) { struct outer o; o.x = 1; o.y = 2; return o.x + o.y; }\n",
        ),
        (
            "is-constexpr-expr-ternary",
            "int f(unsigned long x) { return (sizeof(int) == sizeof(*(8 ? ((void *)((long)(x) * 0l)) : (int *)8))); }\n",
        ),
    ];
    for (tag, src) in shapes {
        let p = TempProject::new(tag);
        let out = p.check(tag, src);
        assert!(
            out.ok,
            "{tag}: clang accepts this shape; diagnostics: {:?}",
            out.diagnostics
        );
    }
}

/// TEST-6 — lesson (a): an earlier error in the TU must not turn the
/// assertion chain into extra misreports (no panic, no cascade).
#[test]
fn prior_error_no_extra_misreports_from_assert_chain() {
    let src = format!("{BUILD_BUG_ON_ZERO_SRC}int g(void) {{ return undeclared_x; }}\n");
    let p = TempProject::new("prior-error");
    let out = p.check("prior-error", &src);
    assert!(!out.ok, "the TU must still fail on the earlier error");
    assert!(
        out.diagnostics
            .iter()
            .any(|d| d.code == "E-C11-DECLARATION" || d.message.contains("undeclared_x")),
        "the earlier error must be reported: {:?}",
        out.diagnostics
    );
    for d in &out.diagnostics {
        assert!(
            d.code != "E-TYPE-INCOMPLETE" && d.message != "expected declarator identifier",
            "the assertion chain must not misreport under recovery: {:?}",
            d
        );
    }
}

/// TEST-7 — lesson (b): the same construct in unreachable code must not
/// panic or misreport.
#[test]
fn unreachable_build_bug_on_zero_not_misreported() {
    let src = format!(
        "{BUILD_BUG_ON_ZERO_SRC}unsigned long g(unsigned long l, unsigned long h) {{ return 0; return (unsigned long)BUILD_BUG_ON_ZERO(const_true((l) > (h))); }}\n"
    );
    let p = TempProject::new("unreachable");
    let out = p.check("unreachable", &src);
    assert!(
        out.ok,
        "unreachable code with the assertion chain must not misreport: {:?}",
        out.diagnostics
    );
}

/// TEST-8 — a member `_Static_assert` whose condition is not an integer
/// constant keeps failing (clang rejects this too), without extra noise
/// beyond the existing constant-expression diagnostic.
#[test]
fn non_constant_member_assertion_keeps_failing() {
    let src =
        "int f(int x) { return (int)sizeof(struct { _Static_assert(!(x), \"m\"); int a; }); }\n";
    let p = TempProject::new("non-const");
    let out = p.check("non-const", src);
    assert!(
        !out.ok,
        "clang rejects a non-constant member assertion; utiny must too"
    );
}
