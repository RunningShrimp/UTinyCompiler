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

use utiny_backend_llvm::spi::EmitKind;
use utiny_compiler::{ProjectInput, Session};
use utiny_driver::artifact_io::NativeBuildRequest;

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

fn go_input(p: &TempProject, src: &str) -> ProjectInput {
    p.write("go.mod", "module example.com/m3e\ngo 1.24\n");
    p.write("main.go", src);
    ProjectInput::from_go_mod_root(p.0.clone()).expect("discover go.mod")
}

fn c11_input(p: &TempProject) -> ProjectInput {
    p.write(
        "main.c",
        "#include <stdio.h>\nint main(void) { puts(\"hello-native\"); return 0; }\n",
    );
    p.write(
        "project.json",
        "{\"language_profile\":\"c11/0.3\",\"target\":\"native\",\"files\":[\"main.c\"],\"stdlib\":true}\n",
    );
    ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest")
}

fn req(p: &TempProject, emit: EmitKind) -> NativeBuildRequest {
    NativeBuildRequest {
        emit,
        cache_dir: Some(p.0.join("cache")),
        ..NativeBuildRequest::default()
    }
}

const HELLO: &str = r#"package main

import "fmt"

func main() {
	fmt.Println("hello-native")
}
"#;

// M3-E-A-01: `--emit obj` produces a real relocatable object file on C11 and
// honestly fails closed with E-NATIVE-EMIT-UNSUPPORTED on Go NativeBridge.
#[test]
fn test_native_m3e_a01_emit_object() {
    let p = TempProject::new("obj");
    let input = c11_input(&p);
    let out = p.0.join("hello.o");
    Session::new()
        .build_native_artifact(&input, &out, &req(&p, EmitKind::Object))
        .expect("c11 obj build must succeed");
    let bytes = fs::read(&out).expect("read .o");
    if cfg!(target_os = "macos") {
        assert_eq!(
            &bytes[0..4],
            &[0xcf, 0xfa, 0xed, 0xfe],
            "Mach-O object magic"
        );
    } else {
        assert_eq!(&bytes[0..4], b"\x7fELF", "ELF object magic");
        assert_eq!(bytes[4], 2, "ELFCLASS64");
        assert_eq!(
            u16::from_le_bytes([bytes[16], bytes[17]]),
            1,
            "e_type must be ET_REL"
        );
    }

    let pg = TempProject::new("obj-go");
    let g_in = go_input(&pg, HELLO);
    let g_out = pg.0.join("hello.o");
    let err = Session::new()
        .build_native_artifact(&g_in, &g_out, &req(&pg, EmitKind::Object))
        .expect_err("go bridge must reject --emit obj");
    assert_eq!(err.diagnostics[0].code, "E-NATIVE-EMIT-UNSUPPORTED");
    assert!(!g_out.exists());
}

// M3-E-A-02: `--emit staticlib` produces an `ar` archive (`!<arch>\n` magic).
#[test]
fn test_native_m3e_a02_emit_staticlib() {
    let p = TempProject::new("staticlib");
    let input = go_input(&p, HELLO);
    let out = p.0.join("libhello.a");
    Session::new()
        .build_native_artifact(&input, &out, &req(&p, EmitKind::StaticLib))
        .expect("staticlib build must succeed");
    let bytes = fs::read(&out).expect("read .a");
    assert_eq!(&bytes[0..8], b"!<arch>\n", "ar archive magic");
}

// M3-E-A-03: `--emit cdylib` produces a native shared library.
#[test]
fn test_native_m3e_a03_emit_cdylib() {
    let p = TempProject::new("cdylib");
    let input = go_input(&p, HELLO);
    let out = p.0.join("libhello.dylib");
    Session::new()
        .build_native_artifact(&input, &out, &req(&p, EmitKind::SharedLib))
        .expect("cdylib build must succeed");
    let bytes = fs::read(&out).expect("read .dylib");
    if !cfg!(target_os = "macos") {
        assert_eq!(&bytes[0..4], b"\x7fELF", "ELF cdylib magic");
        return;
    }
    assert_eq!(&bytes[0..4], &[0xcf, 0xfa, 0xed, 0xfe], "Mach-O magic");
    let filetype = u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]);
    assert_eq!(filetype, 0x6, "Mach-O filetype must be MH_DYLIB");
}

// M3-E-A-04: `--emit llvm-ir` remains pure-offline deterministic on C11 and
// honestly fails closed on Go NativeBridge.
#[test]
fn test_native_m3e_a04_emit_llvm_ir_offline_deterministic() {
    let p = TempProject::new("llvm-ir");
    let input = c11_input(&p);
    let out1 = p.0.join("a.ll");
    let out2 = p.0.join("b.ll");
    Session::new()
        .build_native_artifact(&input, &out1, &req(&p, EmitKind::LlvmIr))
        .expect("llvm-ir build 1");
    Session::new()
        .build_native_artifact(&input, &out2, &req(&p, EmitKind::LlvmIr))
        .expect("llvm-ir build 2");
    let t1 = fs::read_to_string(&out1).expect("read a.ll");
    let t2 = fs::read_to_string(&out2).expect("read b.ll");
    assert_eq!(t1, t2, "llvm-ir emission must be byte-identical");
    assert!(t1.contains("target triple"), "must be valid LLVM IR text");

    let pg = TempProject::new("llvm-ir-go");
    let g_in = go_input(&pg, HELLO);
    let g_out = pg.0.join("a.ll");
    let err = Session::new()
        .build_native_artifact(&g_in, &g_out, &req(&pg, EmitKind::LlvmIr))
        .expect_err("go bridge must reject --emit llvm-ir");
    assert_eq!(err.diagnostics[0].code, "E-NATIVE-EMIT-UNSUPPORTED");
    assert!(!g_out.exists());
}

// M3-E-A-05: exe emit produces a working Go executable (end-to-end sanity).
#[test]
fn test_native_m3e_a05_emit_obj_then_link_runs() {
    let p = TempProject::new("obj-link");
    let input = go_input(&p, HELLO);
    let exe = p.0.join("hello.bin");
    Session::new()
        .build_native_artifact(&input, &exe, &req(&p, EmitKind::Executable))
        .expect("exe build must succeed");
    let run = Command::new(&exe).output().expect("run exe");
    assert_eq!(run.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&run.stdout), "hello-native\n");
}

// M3-E-A-06: staticlib archives are byte-identical across independent C11 builds.
#[test]
fn test_native_m3e_a06_staticlib_deterministic_bytes() {
    let pa = TempProject::new("det-a");
    let pb = TempProject::new("det-b");
    let in_a = c11_input(&pa);
    let in_b = c11_input(&pb);
    let a = pa.0.join("lib.a");
    let b = pb.0.join("lib.a");
    Session::new()
        .build_native_artifact(&in_a, &a, &req(&pa, EmitKind::StaticLib))
        .expect("staticlib A");
    Session::new()
        .build_native_artifact(&in_b, &b, &req(&pb, EmitKind::StaticLib))
        .expect("staticlib B");
    let ba = fs::read(&a).expect("read A");
    let bb = fs::read(&b).expect("read B");
    assert_eq!(
        ba, bb,
        "staticlib bytes must be deterministic across builds"
    );
}

// M3-E-A-07: cdylib images are byte-identical across independent C11 builds.
#[test]
fn test_native_m3e_a07_cdylib_deterministic_bytes() {
    let pa = TempProject::new("det-cdya");
    let pb = TempProject::new("det-cdyb");
    let in_a = c11_input(&pa);
    let in_b = c11_input(&pb);
    let a = pa.0.join("lib.dylib");
    let b = pb.0.join("lib.dylib");
    Session::new()
        .build_native_artifact(&in_a, &a, &req(&pa, EmitKind::SharedLib))
        .expect("cdylib A");
    Session::new()
        .build_native_artifact(&in_b, &b, &req(&pb, EmitKind::SharedLib))
        .expect("cdylib B");
    let ba = fs::read(&a).expect("read A");
    let bb = fs::read(&b).expect("read B");
    assert_eq!(ba, bb, "cdylib bytes must be deterministic across builds");
}
