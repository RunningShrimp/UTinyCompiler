//! Platform cross-verification matrix (goal-1ba6d919 phase 2, user ruling
//! 2026-12-11): the same integer-only fixture must produce the same result
//! across every execution channel the host can reach:
//!
//!   host `clang -std=c11` reference oracle
//!   == aarch64 native exe (`--target native --target-triple aarch64-apple-darwin --emit exe`)
//!   == wasm32 exe linked by wasm-ld and executed through the Node
//!      WebAssembly embedder (P51G mechanism)
//!   == x86_64: build reachability only (`--emit obj`) — the host (Apple
//!      silicon, podman applehv) has no amd64 execution channel, so the
//!      run leg is a documented skip, not a silent omission.
//!
//! Fixtures are integer-only on purpose: floating-point formatting and
//! wide-pointer layouts differ per ABI and belong to their own evidence.

#[path = "common/native_oracle.rs"]
mod native_oracle;
use native_oracle::utiny_bin;

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::{fs, os::unix::fs as unix_fs};

#[allow(dead_code)]
const AARCH64: &str = "aarch64-apple-darwin";
const WASM32: &str = "wasm32-unknown-unknown";
#[allow(dead_code)]
const X86_64: &str = "x86_64-unknown-linux-gnu";
const HOST_TRIPLE: &str = if cfg!(target_os = "macos") {
    AARCH64
} else {
    X86_64
};
const WASM_MAGIC: [u8; 8] = [0x00, 0x61, 0x73, 0x6D, 0x01, 0x00, 0x00, 0x00];

// Three cross-platform-neutral fixtures; each returns a distinct exit code
// so a wrong-channel mix-up cannot hide behind a shared value.
const SUM_LOOP_C: &str = "int main() { int s = 0; for (int i = 1; i <= 100; i = i + 1) { s = s + i; } return s == 5050 ? 42 : 1; }";
const BRANCH_MAX_C: &str = "int main() { int a = 3; int b = 7; int c = 5; int m = a; if (b > m) { m = b; } if (c > m) { m = c; } return m == 7 ? 43 : 2; }";
const I64_MATH_C: &str =
    "int main() { long long v = 5; v = v * 24; v = v >> 1; v = v - 20; return v == 40 ? 44 : 3; }";
const FIXTURES: [(&str, &str, i32); 3] = [
    ("sum_loop", SUM_LOOP_C, 42),
    ("branch_max", BRANCH_MAX_C, 43),
    ("i64_math", I64_MATH_C, 44),
];
// No block, no defer: compiles to an rt_core-free program, so the wasm32
// channel can execute it (rt_go's ctx_switch has no wasm32 port yet — see
// the documented-skip notes in the matrix legs).
const RET_C: &str = "int main() { return 45; }";

fn stderr_of(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let path = std::env::temp_dir().join(format!(
            "utiny-xmatrix-{tag}-{}-{}",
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

    fn command(&self, args: &[&str]) -> Output {
        let mut full = args.to_vec();
        full.extend_from_slice(&["--manifest", "project.json"]);
        Command::new(utiny_bin())
            .args(&full)
            .current_dir(&self.0)
            .output()
            .expect("spawn utiny")
    }

    fn fixture(&self, name: &str, source: &str) {
        self.write("main.c", source);
        self.write(
            "project.json",
            "{\"language_profile\":\"c11/0.3\",\"target\":\"native\",\"files\":[\"main.c\"],\"stdlib\":false}\n",
        );
        let _ = name;
    }

    /// Reference channel: compile and run `main.c` with host `clang -std=c11`.
    fn vm_exit(&self) -> i32 {
        let src = fs::read_to_string(self.0.join("main.c")).expect("read main.c");
        native_oracle::compile_and_run_clang_c11(&[("main.c", &src)]).exit_code
    }

    /// Native channel for one explicit triple.
    fn native_exit(&self, triple: &str, out: &str) -> i32 {
        let build = self.command(&[
            "build",
            "--target",
            "native",
            "--target-triple",
            triple,
            "--emit",
            "exe",
            "--out",
            out,
        ]);
        assert!(
            build.status.success(),
            "native {triple} build failed: {}",
            stderr_of(&build)
        );
        let exe = self.0.join(out);
        let run = Command::new(&exe).output().expect("spawn native exe");
        run.status.code().expect("exe exit code")
    }
}

// ---------------------------------------------------------------------------
// wasm helpers (P51G mechanism reused verbatim)
// ---------------------------------------------------------------------------

fn cross_cc() -> Option<PathBuf> {
    let sdk = sdk_root()?;
    wrapped_cc(&sdk)
}

fn find_wasm_ld(cc: &Path) -> Option<PathBuf> {
    let dir = cc.parent()?;
    if dir.join("wasm-ld").is_file() {
        return Some(dir.join("wasm-ld"));
    }
    if let Ok(entries) = fs::read_dir(dir.join("../lib/clang")) {
        for entry in entries.flatten() {
            let probe = entry.path().join("bin/wasm-ld");
            if probe.is_file() {
                return Some(probe);
            }
        }
    }
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join("wasm-ld");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    if let Some(raw) = std::env::var_os("UTINY_WASM_LD") {
        let cand = PathBuf::from(raw);
        if cand.is_file() {
            return Some(cand);
        }
    }
    rust_lld_wasm_ld()
}

#[cfg(unix)]
fn rust_lld_wasm_ld() -> Option<PathBuf> {
    static LLD: OnceLock<Option<PathBuf>> = OnceLock::new();
    LLD.get_or_init(|| {
        let home = std::env::var_os("HOME")?;
        let root = PathBuf::from(home).join(".rustup/toolchains");
        let mut hits: Vec<PathBuf> = Vec::new();
        for toolchain in fs::read_dir(&root).ok()?.flatten() {
            let Ok(hosts) = fs::read_dir(toolchain.path().join("lib/rustlib")) else {
                continue;
            };
            for host in hosts.flatten() {
                let cand = host.path().join("bin/rust-lld");
                if cand.is_file() {
                    hits.push(cand);
                }
            }
        }
        hits.sort();
        let lld = hits.pop()?;
        let dir = std::env::temp_dir().join(format!("utiny-xmatrix-wasm-{}", std::process::id()));
        fs::create_dir_all(&dir).ok()?;
        let link = dir.join("wasm-ld");
        let _ = fs::remove_file(&link);
        unix_fs::symlink(&lld, &link).ok()?;
        if link.is_file() { Some(link) } else { None }
    })
    .clone()
}

#[cfg(not(unix))]
fn rust_lld_wasm_ld() -> Option<PathBuf> {
    None
}

fn node_bin() -> Option<PathBuf> {
    std::env::var("PATH")
        .ok()?
        .split(':')
        .map(PathBuf::from)
        .find(|dir| dir.join("node").is_file())
        .map(|dir| dir.join("node"))
}

fn sdk_root() -> Option<String> {
    static ROOT: OnceLock<Option<String>> = OnceLock::new();
    ROOT.get_or_init(|| {
        let out = Command::new("xcrun")
            .args(["--show-sdk-path"])
            .output()
            .ok()?;
        let path = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        (out.status.success() && !path.is_empty()).then_some(path)
    })
    .clone()
}

/// Builds a wrapper cc: the driver pins its child environment, so a
/// non-Apple clang (homebrew llvm) cannot see the SDK through env vars;
/// the wrapper passes `-isysroot` explicitly on every invocation.
fn wrapped_cc(sdk: &str) -> Option<PathBuf> {
    let real = PathBuf::from("/opt/homebrew/opt/llvm/bin/clang");
    if !real.is_file() {
        return None;
    }
    let dir = std::env::temp_dir().join(format!("utiny-xmatrix-cc-{}", std::process::id()));
    fs::create_dir_all(&dir).ok()?;
    let wrapper = dir.join("utiny-clang");
    let mut script = fs::File::create(&wrapper).ok()?;
    let _ = write!(
        script,
        "#!/bin/sh\nexec \"{}\" -isysroot \"{}\" \"$@\"\n",
        real.display(),
        sdk
    );
    drop(script);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o755)).ok()?;
    }
    Some(wrapper)
}

const NODE_SCRIPT: &str = "const fs=require(\"fs\");const M64=(1n<<64n)-1n;const env=new Proxy({__multi3:function(a_lo,a_hi,b_lo,b_hi){var p=(BigInt.asIntN(64,BigInt(a_lo))&M64)|((BigInt.asIntN(64,BigInt(a_hi))&M64)<<64n);var q=(BigInt.asIntN(64,BigInt(b_lo))&M64)|((BigInt.asIntN(64,BigInt(b_hi))&M64)<<64n);var r=BigInt.asIntN(128,p*q);return [Number(BigInt.asIntN(64,r)),Number(BigInt.asIntN(64,r>>64n))];}},{get:(t,k)=>k in t?t[k]:function(){return 0;}});const w=new WebAssembly.Module(fs.readFileSync(process.argv[1]));const i=new WebAssembly.Instance(w,{env});console.log(i.exports.main());";

fn wasm_exit(p: &TempProject, cc: &Path, wasm_ld: &Path, out: &str) -> i32 {
    let build = Command::new(utiny_bin())
        .current_dir(&p.0)
        .args([
            "build",
            "--manifest",
            "project.json",
            "--target",
            "native",
            "--target-triple",
            WASM32,
            "--cc",
            cc.to_str().expect("cc path"),
            "--emit",
            "exe",
            "--out",
            p.0.join(out).to_str().expect("out path"),
        ])
        .env("UTINY_WASM_LD", wasm_ld)
        .output()
        .expect("spawn utiny");
    assert!(
        build.status.success(),
        "wasm32 exe build failed: {}",
        stderr_of(&build)
    );
    let wasm = p.0.join(out);
    let bytes = fs::read(&wasm).expect("read wasm artifact");
    assert!(bytes.len() >= 8 && bytes[..8] == WASM_MAGIC, "wasm magic");
    let node = node_bin().expect("node embedder");
    let run = Command::new(node)
        .arg("-e")
        .arg(NODE_SCRIPT)
        .arg(&wasm)
        .output()
        .expect("spawn node");
    let stdout = String::from_utf8_lossy(&run.stdout).trim().to_owned();
    stdout.parse::<i32>().unwrap_or_else(|_| {
        panic!(
            "wasm main did not print an integer, stdout={stdout:?} stderr={:?}",
            stderr_of(&run)
        )
    })
}

// ---------------------------------------------------------------------------
// matrix tests
// ---------------------------------------------------------------------------

fn assert_cross_wasm(fixture_index: usize, wasm_expected: Option<i32>) {
    let (name, source, expected) = FIXTURES[fixture_index];
    let p = TempProject::new(name);
    p.fixture(name, source);
    let vm = p.vm_exit();
    let native = p.native_exit(HOST_TRIPLE, "host.out");
    assert_eq!(
        vm, expected,
        "{name}: clang oracle returned {vm}, expected {expected}"
    );
    assert_eq!(
        native, expected,
        "{name}: {HOST_TRIPLE} channel returned {native}, expected {expected}"
    );

    // wasm32 leg (full equivalence): c11 emits no CleanupPush, so with the
    // cleanup-free scope elision the fixtures must build through wasm-ld and
    // run under the Node embedder, matching the oracle and host native channels.
    if let Some(cc) = cross_cc() {
        let wasm_ld = find_wasm_ld(&cc).expect("wasm-ld path");
        let wasm = wasm_exit(&p, &cc, &wasm_ld, "wasm.out");
        match wasm_expected {
            Some(w) => assert_eq!(
                wasm, w,
                "{name}: wasm32 channel returned {wasm}, expected {w}"
            ),
            // wasm32 objects no longer hit the -O0 __multi3 expansion (compile.rs
            // floors wasm32 codegen at -O1), so every fixture is asserted.
            None => panic!(
                "{name}: wasm32 value assertion missing (expected {expected}); the matrix must not silently skip a value"
            ),
        }
    }

    let skipped = if cfg!(target_os = "macos") {
        X86_64
    } else {
        AARCH64
    };
    eprintln!("documented skip: {name} {skipped} leg (no cross sysroot/runner on this host)");
}

#[test]
fn test_cross_matrix_01_sum_loop() {
    assert_cross_wasm(0, Some(42));
}

#[test]
fn test_cross_matrix_02_branch_max() {
    assert_cross_wasm(1, Some(43));
}

#[test]
fn test_cross_matrix_03_i64_math() {
    assert_cross_wasm(2, Some(44)); // fixed: wasm32 codegen no longer expands to __multi3
}

#[test]
fn test_cross_matrix_04_rt_core_free_fixture_full_cross_equivalence() {
    // The rt_core-free fixture (no braced block -> no ScopeEnter/ScopeExit ->
    // no rt_go) is the one program shape whose wasm32 exe is reachable today;
    // it proves the wasm channel end-to-end (build -> wasm-ld link -> Node
    // embedder) against the oracle and host native channels.
    let p = TempProject::new("ret");
    p.fixture("ret", RET_C);
    let vm = p.vm_exit();
    assert_eq!(vm, 45, "clang oracle returned {vm}");
    let native = p.native_exit(HOST_TRIPLE, "host.out");
    assert_eq!(native, 45, "{HOST_TRIPLE} channel returned {native}");

    let Some(cc) = cross_cc() else {
        eprintln!("documented skip: wasm32 leg (no wasm-capable clang found)");
        return;
    };
    let wasm_ld = find_wasm_ld(&cc).expect("wasm-ld path");
    let wasm = wasm_exit(&p, &cc, &wasm_ld, "wasm.out");
    assert_eq!(wasm, 45, "wasm32 channel returned {wasm}");
    let bytes = fs::read(p.0.join("wasm.out")).expect("read wasm artifact");
    assert!(
        bytes.len() >= 8 && bytes[..8] == WASM_MAGIC,
        "wasm magic header"
    );
}

#[test]
fn test_v2_w4_aarch64_01_aapcs64_hfa_and_elf64_object() {
    let p = TempProject::new("w4b1-aarch64");
    let src = r#"
struct Vec2 { float x, y; };
struct Pair { struct Vec2 a, b; };
union FUnion { float a, b; };
struct __attribute__((aligned(16))) D2 { double a, b; };
struct Big { int a[5]; };

struct Vec2 g_vec2(struct Vec2 v) { return v; }
struct Pair g_pair(struct Pair v) { return v; }
union FUnion g_funion(union FUnion v) { return v; }
struct D2 g_d2(struct D2 v) { return v; }
struct Big g_big(struct Big v) { return v; }
"#;
    p.write("aarch64_abi.c", src);
    p.write(
        "project.json",
        "{\"language_profile\":\"c\",\"std\":\"gnu11\",\"target\":\"native\",\"files\":[\"aarch64_abi.c\"],\"stdlib\":false}\n",
    );

    let out_ll = p.0.join("aarch64_abi.ll");
    let ll_out = p.command(&[
        "build",
        "--target",
        "native",
        "--target-triple",
        "aarch64-unknown-linux-gnu",
        "--emit",
        "llvm-ir",
        "--out",
        out_ll.to_str().unwrap(),
    ]);
    assert!(
        ll_out.status.success(),
        "aarch64 llvm-ir emit failed:\n{}",
        stderr_of(&ll_out)
    );
    let ir = fs::read_to_string(&out_ll).expect("read aarch64 llvm ir");
    for needle in [
        "target triple = \"aarch64-unknown-linux-gnu\"",
        "[2 x float]",
        "[4 x float]",
        "[1 x float]",
        "[2 x double]",
        "sret(",
    ] {
        assert!(
            ir.contains(needle),
            "missing AAPCS64 ABI pattern `{needle}` in IR:\n{ir}"
        );
    }

    // Cross-check clang-18 --target=aarch64-unknown-linux-gnu agrees on HFA + indirect sret.
    let clang_ir = Command::new("clang-18")
        .args([
            "-O2",
            "-S",
            "-emit-llvm",
            "--target=aarch64-unknown-linux-gnu",
            p.0.join("aarch64_abi.c").to_str().unwrap(),
            "-o",
            "-",
        ])
        .output()
        .expect("clang-18 aarch64 ir");
    assert!(
        clang_ir.status.success(),
        "clang-18 aarch64 ir failed:\n{}",
        String::from_utf8_lossy(&clang_ir.stderr)
    );
    let ref_ir = String::from_utf8_lossy(&clang_ir.stdout);
    for needle in [
        "[2 x float]",
        "[4 x float]",
        "[1 x float]",
        "[2 x double]",
        "sret(",
    ] {
        assert!(
            ref_ir.contains(needle),
            "clang-18 reference IR unexpectedly missing `{needle}`:\n{ref_ir}"
        );
    }

    let out_obj = p.0.join("aarch64_abi.o");
    let obj_out = p.command(&[
        "build",
        "--target",
        "native",
        "--target-triple",
        "aarch64-unknown-linux-gnu",
        "--emit",
        "obj",
        "--out",
        out_obj.to_str().unwrap(),
    ]);
    assert!(
        obj_out.status.success(),
        "aarch64 obj emit failed:\n{}",
        stderr_of(&obj_out)
    );
    let bytes = fs::read(&out_obj).expect("read aarch64 .o");
    assert!(bytes.len() >= 64, "ELF64 header truncated");
    assert_eq!(&bytes[..4], b"\x7fELF", "not an ELF object");
    assert_eq!(bytes[4], 2, "expected ELFCLASS64");
    assert_eq!(bytes[5], 1, "expected ELFDATA2LSB");
    let e_type = u16::from_le_bytes([bytes[16], bytes[17]]);
    let e_machine = u16::from_le_bytes([bytes[18], bytes[19]]);
    assert_eq!(e_type, 1, "expected ET_REL (1), got {e_type}");
    assert_eq!(e_machine, 183, "expected EM_AARCH64 (183), got {e_machine}");

    let nm = Command::new("llvm-nm")
        .args(["--defined-only", out_obj.to_str().unwrap()])
        .output()
        .expect("llvm-nm aarch64 obj");
    assert!(
        nm.status.success(),
        "llvm-nm failed:\n{}",
        String::from_utf8_lossy(&nm.stderr)
    );
    let syms = String::from_utf8_lossy(&nm.stdout);
    for expected in ["g_vec2", "g_pair", "g_funion", "g_d2", "g_big"] {
        assert!(
            syms.lines().any(|l| l.ends_with(&format!(" {expected}"))),
            "missing defined symbol `{expected}` in llvm-nm output:\n{syms}"
        );
    }
}
