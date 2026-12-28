//! ADR-018 Phase 5 P5.1h red tests: wasm32 small-aggregate ABI interop.
//! The 2026-12-09 clang 23.1.5 wasm32 probe measured that aggregates of
//! 4 bytes or fewer cross a call site directly as an i32 scalar (both in
//! parameter position and in return position), while anything larger than
//! four bytes crosses as a byval pointer (parameters) or a hidden sret
//! pointer (results) with alignment 4. The P5.1c wasm32 route sent every
//! aggregate through byval/sret regardless of size, which mismatches real
//! clang-C providers on the smallest aggregates: a utiny consumer linked
//! against a clang provider would read garbage through the scalar the
//! provider actually returns. These tests pin the measured scalar shape.

#[path = "common/native_oracle.rs"]
mod native_oracle;
use native_oracle::utiny_bin;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

const WASM32: &str = "wasm32-unknown-unknown";

fn run_cli(cwd: &Path, args: &[&str]) -> Output {
    Command::new(utiny_bin())
        .current_dir(cwd)
        .args(args)
        .output()
        .expect("spawn utiny")
}

fn stderr_of(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn stdout_of(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let path = std::env::temp_dir().join(format!(
            "utiny-p51h-{tag}-{}-{}",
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

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Returns the clang that ships wasm-ld, or None when no wasm-capable
/// toolchain is installed (tests then skip instead of failing).
fn wasm_link_cc() -> Option<PathBuf> {
    let candidates: Vec<PathBuf> = Vec::new();
    let _ = candidates;
    if let Ok(env_cc) = std::env::var("UTINY_CC") {
        let p = PathBuf::from(env_cc);
        if ships_wasm_ld(&p) {
            return Some(p);
        }
    }
    let brew = PathBuf::from("/opt/homebrew/opt/llvm/bin/clang");
    if ships_wasm_ld(&brew) {
        return Some(brew);
    }
    None
}

fn ships_wasm_ld(cc: &Path) -> bool {
    if !cc.is_file() {
        return false;
    }
    let dir = cc.parent().expect("clang parent");
    if dir.join("wasm-ld").is_file() {
        return true;
    }
    let lib_dir = dir.parent().expect("llvm prefix");
    let clang_bins = lib_dir.join("lib").join("clang");
    if let Ok(entries) = fs::read_dir(&clang_bins) {
        for entry in entries.flatten() {
            if entry.path().join("bin").join("wasm-ld").is_file() {
                return true;
            }
        }
    }
    false
}

const PROVIDER_C: &str = "struct S4 { int x; };\nstruct S4 mk4(void) { struct S4 s; s.x = 1; return s; }\nint sum4(struct S4 s) { return s.x; }\n";
const CONSUMER_C: &str = "struct S4 { int x; };\nstruct S4 mk4(void);\nint sum4(struct S4 s);\nint main(void) { struct S4 s = mk4(); return sum4(s) + s.x; }\n";
const INTEROP_NODE: &str = "const fs=require(\"fs\");const w=new WebAssembly.Module(fs.readFileSync(process.argv[1]));const i=new WebAssembly.Instance(w,{});console.log(i.exports.main());";

/// The true differential: a clang-compiled provider linked against a utiny
/// consumer must round-trip the 4-byte aggregate through the scalar shape
/// both sides agree on. Skipped when no wasm-capable toolchain is installed.
#[test]
fn test_native_p51h_04_clang_provider_interop_round_trips_small_aggregate() {
    let Some(cc) = wasm_link_cc() else {
        eprintln!("skip: no wasm-capable clang (wasm-ld) installed");
        return;
    };
    let cc_str = cc.to_str().expect("cc path");
    let p = TempProject::new("interop");
    p.write("main.c", CONSUMER_C);
    p.write("provider.c", PROVIDER_C);
    p.write(
        "project.json",
        "{\"language_profile\":\"c11/0.3\",\"target\":\"native\",\"files\":[\"main.c\"],\"stdlib\":true}",
    );
    let consumer_o = p.path().join("consumer.o");
    let provider_o = p.path().join("provider.o");
    let out_wasm = p.path().join("out.wasm");

    let cc_out = Command::new(&cc)
        .args(["--target=wasm32-unknown-unknown", "-c", "provider.c", "-o"])
        .arg(&provider_o)
        .current_dir(p.path())
        .output()
        .expect("spawn clang provider compile");
    assert!(
        cc_out.status.success(),
        "clang provider compile failed: {}",
        String::from_utf8_lossy(&cc_out.stderr)
    );

    let build = run_cli(
        p.path(),
        &[
            "build",
            "--manifest",
            "project.json",
            "--target",
            "native",
            "--target-triple",
            WASM32,
            "--cc",
            cc_str,
            "--emit",
            "obj",
            "--out",
            consumer_o.to_str().expect("consumer path"),
        ],
    );
    assert!(
        build.status.success(),
        "utiny consumer obj build failed: {}{}",
        stdout_of(&build),
        stderr_of(&build)
    );

    let link = Command::new(&cc)
        .args([
            "--target=wasm32-unknown-unknown",
            "-nostdlib",
            "-Wl,--no-entry",
            "-Wl,--export-all",
        ])
        .arg(&consumer_o)
        .arg(&provider_o)
        .arg("-o")
        .arg(&out_wasm)
        .output()
        .expect("spawn final wasm link");
    assert!(
        link.status.success(),
        "final wasm link failed: {}",
        String::from_utf8_lossy(&link.stderr)
    );

    let node_out = Command::new("node")
        .arg("-e")
        .arg(INTEROP_NODE)
        .arg(&out_wasm)
        .output()
        .expect("spawn node");
    let got = stdout_of(&node_out);
    assert!(
        node_out.status.success() && got.trim() == "2",
        "interop must return 2 (mk4().x=1 plus sum4=1), got {got:?} stderr={}",
        stderr_of(&node_out)
    );
}
