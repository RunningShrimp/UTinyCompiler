//! P3.1r: a linked whole program exposes the C ABI export surface, and its
//! native emission is byte-identical across --jobs (SPEC-ABI-001 ABI-CC-05,
//! ABI-CC-12).
//!
//! A c11/0.3 program is compiled module by module and linked into one
//! ProgramIrV2; the internal function names stay module-prefixed. The C ABI
//! wrapper for each public export must therefore be emitted by whole-program
//! codegen, and its shape must not depend on the job count: --jobs 1 and
//! --jobs 4 must produce identical LLVM IR and identical object bytes.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

/// The rust:1.85 container runs on aarch64-linux and only ships the host
/// multiarch sysroot; cross-target fixtures that need another sysroot are
/// skipped there instead of failing on missing glibc headers.
fn sysroot_available(triple: &str) -> bool {
    if cfg!(target_os = "macos") {
        return true;
    }
    if triple == "aarch64-unknown-linux-gnu" {
        return true;
    }
    !Path::new("/usr/include").exists()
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
                .expect("build utiny");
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
        .expect("spawn utiny")
}

fn stderr_of(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let path = std::env::temp_dir().join(format!(
            "utiny-abi-cc12-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }

    fn write(&self, rel: &str, contents: &str) {
        let full = self.0.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).expect("create parent");
        }
        fs::write(full, contents).expect("write fixture");
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const MANIFEST: &str = r#"{"language_profile":"c11/0.3","target":"utiny-vm64-v2","files":["src/leaf.c","src/mid_a.c","src/mid_b.c","src/main.c"],"include_dirs":["include"],"stdlib":true}"#;

const HEADER: &str = r#"struct S24 { long a; long b; long c; };
struct A12 { int a; int b; int c; };
long leaf_val(long x);
struct A12 abi_export_sum(struct A12 v);
struct S24 abi_export_s24(struct S24 v);
int mid_a(void);
int mid_b(void);
"#;

const LEAF: &str = r#"#include "api.h"

long leaf_val(long x) { return x + 1; }

struct A12 abi_export_sum(struct A12 v) {
    v.a = v.a + 1;
    v.b = v.b + 2;
    v.c = v.c + 3;
    return v;
}

struct S24 abi_export_s24(struct S24 v) {
    v.a = v.a + 1;
    v.b = v.b + 2;
    v.c = v.c + 3;
    return v;
}
"#;

const MID_A: &str = r#"#include "api.h"

int mid_a(void) { return (int)leaf_val(4); }
"#;

const MID_B: &str = r#"#include "api.h"

int mid_b(void) { return (int)leaf_val(5); }
"#;

const MAIN: &str = r#"#include "api.h"

int main(void) { return mid_a() + mid_b() - 9; }
"#;

fn fixture() -> TempProject {
    let p = TempProject::new("linked");
    p.write("project.json", MANIFEST);
    p.write("include/api.h", HEADER);
    p.write("src/leaf.c", LEAF);
    p.write("src/mid_a.c", MID_A);
    p.write("src/mid_b.c", MID_B);
    p.write("src/main.c", MAIN);
    p
}

fn build_ll(p: &TempProject, triple: &str, jobs: &str, out: &str) -> String {
    let result = run_cli(
        &p.0,
        &[
            "build",
            "--root",
            ".",
            "--target",
            "native",
            "--target-triple",
            triple,
            "--emit",
            "llvm-ir",
            "--jobs",
            jobs,
            "--out",
            out,
        ],
    );
    assert!(
        result.status.success(),
        "build must succeed for {triple} with --jobs {jobs}: {}",
        stderr_of(&result)
    );
    fs::read_to_string(p.0.join(out)).expect("read llvm ir")
}

// P3.1r-01: the linked whole program carries one C ABI wrapper per public
// export, in the measured register-class shape of the requested target, and
// --jobs 1 and --jobs 4 emit the same bytes.
#[test]
fn test_p31r_01_whole_program_emits_c_abi_wrappers_deterministically() {
    let p = fixture();
    for triple in ["aarch64-apple-darwin", "x86_64-unknown-linux-gnu"] {
        if !sysroot_available(triple) {
            eprintln!("skip {triple}: no multiarch sysroot in this environment");
            continue;
        }
        let first = build_ll(&p, triple, "1", &format!("{triple}-j1.ll"));
        let fourth = build_ll(&p, triple, "4", &format!("{triple}-j4.ll"));
        assert_eq!(
            first, fourth,
            "--jobs 1 and --jobs 4 must emit byte-identical LLVM IR for {triple}"
        );

        assert!(
            first.contains("define void @abi_export_s24(ptr sret({i64, i64, i64}) align 8 %sret"),
            "the 24-byte export must cross through sret for {triple}:\n{first}"
        );
        assert!(
            first.contains(
                "define hidden {i64, i64, i64} @abi_export_s24.utiny_internal({i64, i64, i64} %arg0)"
            ),
            "the real definition must keep the plain signature and hidden visibility for {triple}:\n{first}"
        );
        assert!(
            first.contains("store {i64, i64, i64} %r0, ptr %sret, align 8"),
            "the sret wrapper must store the aggregate result for {triple}:\n{first}"
        );

        if triple.starts_with("aarch64") {
            assert!(
                first.contains("define [2 x i64] @abi_export_sum([2 x i64] %arg0_0)"),
                "AAPCS64 passes a 12-byte aggregate in one i64 argument chunk:\n{first}"
            );
            assert!(
                first.contains(
                    "define hidden {i32, i32, i32} @abi_export_sum.utiny_internal({i32, i32, i32} %arg0)"
                ),
                "the AAPCS64 wrapper must call the plain internal definition:\n{first}"
            );
        } else {
            assert!(
                first.contains("define { i64, i32 } @abi_export_sum(i64 %arg0_0, i32 %arg0_1)"),
                "SysV splits the 12-byte aggregate by eightbyte:\n{first}"
            );
        }

        // libc-utiny is compiler support code, never a C ABI promise: its
        // symbols keep module-prefixed names and get no export wrapper. A
        // wrapper around ceil would both redefine the host declaration that
        // the internal body calls and recurse into itself.
        for runtime in [
            "define double @ceil(",
            "define double @pow(",
            "define ptr @malloc(",
            "define i32 @putchar(",
        ] {
            assert!(
                !first.contains(runtime),
                "libc-utiny must stay out of the C ABI surface ({runtime}) for {triple}:\n{first}"
            );
        }
    }
}

// P3.1r-02: the object artifacts and their symbol tables are identical across
// --jobs, and the promised C ABI symbols are exported (ABI-CC-12).
#[test]
fn test_p31r_02_object_symbol_tables_match_across_jobs() {
    let p = fixture();
    for jobs in ["1", "4"] {
        let out = format!("app-j{jobs}.o");
        let result = run_cli(
            &p.0,
            &[
                "build", "--root", ".", "--target", "native", "--emit", "obj", "--jobs", jobs,
                "--out", &out,
            ],
        );
        assert!(
            result.status.success(),
            "--emit obj must succeed with --jobs {jobs}: {}",
            stderr_of(&result)
        );
    }
    let one = fs::read(p.0.join("app-j1.o")).expect("read j1 object");
    let four = fs::read(p.0.join("app-j4.o")).expect("read j4 object");
    assert_eq!(
        one, four,
        "--jobs 1 and --jobs 4 must emit byte-identical object files"
    );
    let one_nm = nm_symbols(&p.0.join("app-j1.o"));
    let four_nm = nm_symbols(&p.0.join("app-j4.o"));
    assert_eq!(
        one_nm, four_nm,
        "--jobs 1 and --jobs 4 must emit the same symbol table"
    );
    for symbol in ["abi_export_s24", "abi_export_sum"] {
        assert!(
            exports_symbol(&one_nm, symbol),
            "the object must export the C ABI symbol {symbol}:\n{one_nm}"
        );
    }
    for symbol in ["ceil", "malloc", "putchar", "puts"] {
        assert!(
            !exports_symbol(&one_nm, symbol),
            "the compiler support symbol {symbol} must not be exported:\n{one_nm}"
        );
    }
}

fn exports_symbol(nm_output: &str, symbol: &str) -> bool {
    let expected = if cfg!(target_os = "macos") {
        format!("_{symbol}")
    } else {
        symbol.to_owned()
    };
    nm_output.lines().any(|line| {
        let mut fields = line.split_whitespace();
        let _address = fields.next();
        let kind = fields.next();
        let name = fields.next();
        kind == Some("T") && name == Some(expected.as_str())
    })
}

fn nm_symbols(object: &Path) -> String {
    let mut cmd = Command::new("nm");
    if cfg!(target_os = "macos") {
        cmd.arg("-gU");
    } else {
        // Relocatable objects have no dynamic-symbol table: plain nm reads
        // .symtab, while -D only works on shared libraries and executables.
        cmd.arg("--defined-only");
    }
    let out = cmd.arg(object).output().expect("spawn nm");
    assert!(
        out.status.success(),
        "nm failed on {}: {}",
        object.display(),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}
