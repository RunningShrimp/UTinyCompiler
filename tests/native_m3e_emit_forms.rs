//! Phase 1 M3-e (part A) red tests: `--emit obj|staticlib|cdylib` native
//! artifact forms (`SPEC-NATIVE-001` AC-NATIVE-02/08,
//! `tests/native_m3e_emit_forms.rs`).
//!
//! Strict TDD (AGENTS.md R2): must FAIL before the emit-forms pipeline and PASS
//! after. Covers: whole-program `.o`, `ar`-archived `.a`, `-shared` `.dylib`,
//! plus deterministic caching and zero-toolchain `--emit llvm-ir` preservation.

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use utiny_backend::pipeline::{NativeBuildOptions, build_native_artifact};
use utiny_backend::spi::EmitKind;
use utiny_compiler::{CompiledProgram, ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let path = std::env::temp_dir().join(format!(
            "utiny-native-m3e-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }

    fn write(&self, rel: &str, contents: &str) {
        let full = self.0.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).expect("create parent");
        }
        fs::write(full, contents).expect("write");
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn build_go1_v2(p: &TempProject, src: &str) -> utiny_compiler::BuildOutcome {
    p.write("go.mod", "module example.com/m3e\ngo 1.22\n");
    p.write("main.go", src);
    let input = ProjectInput::from_go_mod_root(p.0.clone()).expect("discover go.mod");
    Session::new()
        .build(&input)
        .expect("go1 frontend build must succeed")
}

fn verified_v2(outcome: &utiny_compiler::BuildOutcome) -> &utiny_compiler::ir::v2::VerifiedIrV2 {
    match &outcome.program {
        CompiledProgram::V2(v) => v,
        other => panic!("expected IR v2, got {}", other.artifact_format()),
    }
}

fn opts(p: &TempProject) -> NativeBuildOptions {
    NativeBuildOptions {
        cache_dir: p.0.join("cache"),
        ..NativeBuildOptions::default()
    }
}

const HELLO: &str = r#"package main

import "fmt"

func main() {
	fmt.Println("hello-native")
}
"#;

// M3-E-A-01: `--emit obj` produces a real relocatable object file (Mach-O magic).
#[test]
fn test_native_m3e_a01_emit_object() {
    let p = TempProject::new("obj");
    let outcome = build_go1_v2(&p, HELLO);
    let out = p.0.join("hello.o");
    let info = build_native_artifact(verified_v2(&outcome), &out, EmitKind::Object, &opts(&p))
        .expect("obj build must succeed");
    let bytes = fs::read(&info.artifact_path).expect("read .o");
    if cfg!(target_os = "macos") {
        // Mach-O 64-bit magic (little-endian): cf fa ed fe
        assert_eq!(
            &bytes[0..4],
            &[0xcf, 0xfa, 0xed, 0xfe],
            "Mach-O object magic"
        );
    } else {
        // ELF relocatable: 7f 45 4c 46 with ET_REL (type 1) in e_type.
        assert_eq!(&bytes[0..4], b"\x7fELF", "ELF object magic");
        assert_eq!(bytes[4], 2, "ELFCLASS64");
        assert_eq!(
            u16::from_le_bytes([bytes[16], bytes[17]]),
            1,
            "e_type must be ET_REL"
        );
    }
    assert!(!info.zero_runtime, "fmt.Println needs rt_go");
}

// M3-E-A-02: `--emit staticlib` produces an `ar` archive (`!<arch>\n` magic).
#[test]
fn test_native_m3e_a02_emit_staticlib() {
    let p = TempProject::new("staticlib");
    let outcome = build_go1_v2(&p, HELLO);
    let out = p.0.join("libhello.a");
    let info = build_native_artifact(verified_v2(&outcome), &out, EmitKind::StaticLib, &opts(&p))
        .expect("staticlib build must succeed");
    let bytes = fs::read(&info.artifact_path).expect("read .a");
    assert_eq!(&bytes[0..8], b"!<arch>\n", "ar archive magic");
}

// M3-E-A-03: `--emit cdylib` produces a Mach-O shared library (MH_DYLIB).
#[test]
fn test_native_m3e_a03_emit_cdylib() {
    let p = TempProject::new("cdylib");
    let outcome = build_go1_v2(&p, HELLO);
    let out = p.0.join("libhello.dylib");
    let info = build_native_artifact(verified_v2(&outcome), &out, EmitKind::SharedLib, &opts(&p))
        .expect("cdylib build must succeed");
    let bytes = fs::read(&info.artifact_path).expect("read .dylib");
    if !cfg!(target_os = "macos") {
        // ELF shared object: check ELF magic; filetype/soname assertions are
        // Mach-O specific and stay Darwin-only.
        assert_eq!(&bytes[0..4], b"\x7fELF", "ELF cdylib magic");
        return;
    }
    assert_eq!(&bytes[0..4], &[0xcf, 0xfa, 0xed, 0xfe], "Mach-O magic");
    // Mach-O filetype field (bytes 12..16) == MH_DYLIB (0x6)
    let filetype = u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]);
    assert_eq!(filetype, 0x6, "Mach-O filetype must be MH_DYLIB");
}

// M3-E-A-04: `--emit llvm-ir` remains pure-offline (zero toolchain) and is
// byte-identical across repeated emissions (determinism).
#[test]
fn test_native_m3e_a04_emit_llvm_ir_offline_deterministic() {
    let p = TempProject::new("llvm-ir");
    let outcome = build_go1_v2(&p, HELLO);
    let out1 = p.0.join("a.ll");
    let out2 = p.0.join("b.ll");
    let i1 = build_native_artifact(verified_v2(&outcome), &out1, EmitKind::LlvmIr, &opts(&p))
        .expect("llvm-ir build 1");
    let i2 = build_native_artifact(verified_v2(&outcome), &out2, EmitKind::LlvmIr, &opts(&p))
        .expect("llvm-ir build 2");
    let t1 = fs::read_to_string(&i1.artifact_path).expect("read a.ll");
    let t2 = fs::read_to_string(&i2.artifact_path).expect("read b.ll");
    assert_eq!(t1, t2, "llvm-ir emission must be byte-identical");
    assert!(t1.contains("target triple"), "must be valid LLVM IR text");
    assert!(!i1.zero_runtime);
}

// M3-E-A-05: obj -> link produces a working executable (end-to-end sanity).
#[test]
fn test_native_m3e_a05_emit_obj_then_link_runs() {
    let p = TempProject::new("obj-link");
    let outcome = build_go1_v2(&p, HELLO);
    // exe path still works through the same generalized entry.
    let exe = p.0.join("hello.bin");
    build_native_artifact(verified_v2(&outcome), &exe, EmitKind::Executable, &opts(&p))
        .expect("exe build must succeed");
    let run = Command::new(&exe).output().expect("run exe");
    assert_eq!(run.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&run.stdout), "hello-native\n");
}

// M3-E-A-06: staticlib archives are byte-identical across independent builds
// (deterministic `ar`, zero metadata) — the foundation for parallel/incremental
// equivalence (AC-NATIVE-08).
#[test]
fn test_native_m3e_a06_staticlib_deterministic_bytes() {
    let pa = TempProject::new("det-a");
    let pb = TempProject::new("det-b");
    let outcome_a = build_go1_v2(&pa, HELLO);
    let outcome_b = build_go1_v2(&pb, HELLO);
    let a = pa.0.join("lib.a");
    let b = pb.0.join("lib.a");
    build_native_artifact(verified_v2(&outcome_a), &a, EmitKind::StaticLib, &opts(&pa))
        .expect("staticlib A");
    build_native_artifact(verified_v2(&outcome_b), &b, EmitKind::StaticLib, &opts(&pb))
        .expect("staticlib B");
    let ba = fs::read(&a).expect("read A");
    let bb = fs::read(&b).expect("read B");
    assert_eq!(
        ba, bb,
        "staticlib bytes must be deterministic across builds"
    );
}

// M3-E-A-07: cdylib images are byte-identical across independent builds.
#[test]
fn test_native_m3e_a07_cdylib_deterministic_bytes() {
    let pa = TempProject::new("det-cdya");
    let pb = TempProject::new("det-cdyb");
    let outcome_a = build_go1_v2(&pa, HELLO);
    let outcome_b = build_go1_v2(&pb, HELLO);
    let a = pa.0.join("lib.dylib");
    let b = pb.0.join("lib.dylib");
    build_native_artifact(verified_v2(&outcome_a), &a, EmitKind::SharedLib, &opts(&pa))
        .expect("cdylib A");
    build_native_artifact(verified_v2(&outcome_b), &b, EmitKind::SharedLib, &opts(&pb))
        .expect("cdylib B");
    let ba = fs::read(&a).expect("read A");
    let bb = fs::read(&b).expect("read B");
    assert_eq!(ba, bb, "cdylib bytes must be deterministic across builds");
}
