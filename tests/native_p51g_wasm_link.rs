//! ADR-018 Phase 5 P5.1g red tests: the wasm32 --emit exe link face. The
//! native pipeline must link wasm32 objects into a runnable .wasm binary via
//! the host toolchain's wasm-ld: no C runtime or CRT scaffolding (-nostdlib),
//! no entry-point demand (-Wl,--no-entry), public functions exported for the
//! embedder (-Wl,--export-all) and unresolved symbols surfacing as embedder
//! imports (-Wl,--allow-undefined). Byte determinism of the linked image and
//! real execution through the Node WebAssembly embedder are pinned here.
//!
//! History note: P5.1c test_native_p51c_03 asserted E-NATIVE-LINKER-FAILED for
//! wasm32 exe because this host had no wasm-ld. That negative conclusion was
//! invalidated on 2026-12-09 when the user approved installing the Homebrew
//! llvm toolchain (which bundles wasm-ld); the P5.1c negative is rewritten to
//! the availability-gated positive behavior these tests pin.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

const MAIN_C: &str = "int main(void) {\n    return 42;\n}\n";
const EXT_C: &str =
    "extern int utiny_ext_magic(void);\n\nint main(void) {\n    return utiny_ext_magic();\n}\n";
const WASM_MAGIC: [u8; 8] = [0x00, 0x61, 0x73, 0x6D, 0x01, 0x00, 0x00, 0x00];
const NODE_SCRIPT: &str = "const fs=require(\"fs\");const w=new WebAssembly.Module(fs.readFileSync(process.argv[1]));const i=new WebAssembly.Instance(w,{env:{utiny_ext_magic:function(){return 7;}}});console.log(i.exports.main());";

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
        profile_dir.join(bin_name)
    })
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
            "utiny-p51g-{tag}-{}-{}",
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

    fn build_wasm(&self, src: &str, cc: &Path, wasm_ld: &Path, out: &str) -> Output {
        self.write("main.c", src);
        self.write(
            "project.json",
            "{\"language_profile\":\"c11/0.3\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":true}\n",
        );
        let out_arg = self.0.join(out);
        Command::new(utiny_bin())
            .current_dir(&self.0)
            .args([
                "build",
                "--manifest",
                "project.json",
                "--target",
                "native",
                "--target-triple",
                "wasm32-unknown-unknown",
                "--cc",
                cc.to_str().expect("cc path"),
                "--emit",
                "exe",
                "--out",
                out_arg.to_str().expect("out path"),
            ])
            .env("UTINY_WASM_LD", wasm_ld)
            .output()
            .expect("spawn utiny")
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Resolves a clang whose toolchain can link wasm (wasm-ld next to the driver,
/// in its clang resource dir, or on the caller's PATH). Returns None when no
/// wasm-capable cc exists so the tests skip instead of failing on hosts that
/// never installed one.
fn wasm_cc() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(env_cc) = std::env::var("UTINY_CC") {
        candidates.push(PathBuf::from(env_cc));
    }
    candidates.push(PathBuf::from("/opt/homebrew/opt/llvm/bin/clang"));
    for cand in candidates {
        if !cand.is_file() {
            continue;
        }
        if find_wasm_ld(&cand).is_some() {
            return Some(cand);
        }
    }
    None
}

fn find_wasm_ld(cc: &Path) -> Option<PathBuf> {
    let dir = cc.parent()?;
    let sibling = dir.join("wasm-ld");
    if sibling.is_file() {
        return Some(sibling);
    }
    let resource = dir.join("../lib/clang");
    if let Ok(entries) = fs::read_dir(&resource) {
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
        let inside = cand.join("wasm-ld");
        if inside.is_file() {
            return Some(inside);
        }
    }
    rust_lld_wasm_ld()
}

/// Last-resort wasm-ld source: rustup ships rust-lld, a multi-call driver that
/// dispatches on argv[0], so a "wasm-ld" symlink to it is a full wasm linker.
/// The symlink lives in a pid-unique scratch dir so concurrent test binaries
/// never race on the same path.
#[cfg(unix)]
fn rust_lld_wasm_ld() -> Option<PathBuf> {
    // One process-wide resolution: the harness runs tests on parallel threads
    // sharing this pid, and remove+symlink racing on the same path would hand
    // the loser an EEXIST and a spurious skip.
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
        let dir = std::env::temp_dir().join(format!("utiny-wasm-tools-{}", std::process::id()));
        fs::create_dir_all(&dir).ok()?;
        let link = dir.join("wasm-ld");
        let _ = fs::remove_file(&link);
        std::os::unix::fs::symlink(&lld, &link).ok()?;
        if link.is_file() { Some(link) } else { None }
    })
    .clone()
}

#[cfg(not(unix))]
fn rust_lld_wasm_ld() -> Option<PathBuf> {
    None
}

fn node_bin() -> Option<PathBuf> {
    let path_var = std::env::var("PATH").ok()?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join("node");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn run_node(node: &Path, wasm: &Path) -> Output {
    Command::new(node)
        .arg("-e")
        .arg(NODE_SCRIPT)
        .arg(wasm)
        .output()
        .expect("spawn node")
}

#[test]
fn test_native_p51g_01_wasm32_exe_emits_wasm_binary() {
    let Some(cc) = wasm_cc() else {
        eprintln!("skipping wasm link tests: no wasm-capable clang (wasm-ld) found");
        return;
    };
    let wasm_ld = find_wasm_ld(&cc).expect("wasm-ld path");
    let p = TempProject::new("t01");
    let out = p.build_wasm(MAIN_C, &cc, &wasm_ld, "out.wasm");
    assert!(
        out.status.success(),
        "wasm32 exe link must succeed once wasm-ld is available, stderr: {}",
        stderr_of(&out)
    );
    let bytes = fs::read(p.0.join("out.wasm")).expect("read wasm artifact");
    assert!(
        bytes.len() >= 8 && bytes[..8] == WASM_MAGIC,
        "linked artifact must carry the wasm magic + version header, got {} bytes",
        bytes.len()
    );
}

#[test]
fn test_native_p51g_02_wasm32_exe_is_byte_deterministic() {
    let Some(cc) = wasm_cc() else {
        eprintln!("skipping wasm link tests: no wasm-capable clang (wasm-ld) found");
        return;
    };
    let wasm_ld = find_wasm_ld(&cc).expect("wasm-ld path");
    let p = TempProject::new("t02");
    let first = p.build_wasm(MAIN_C, &cc, &wasm_ld, "one.wasm");
    let second = p.build_wasm(MAIN_C, &cc, &wasm_ld, "two.wasm");
    assert!(
        first.status.success(),
        "first link failed: {}",
        stderr_of(&first)
    );
    assert!(
        second.status.success(),
        "second link failed: {}",
        stderr_of(&second)
    );
    let a = fs::read(p.0.join("one.wasm")).expect("read first wasm");
    let b = fs::read(p.0.join("two.wasm")).expect("read second wasm");
    assert_eq!(a, b, "identical wasm32 exe links must be byte-identical");
}

#[test]
fn test_native_p51g_03_wasm32_main_returns_42_in_node() {
    let Some(cc) = wasm_cc() else {
        eprintln!("skipping wasm link tests: no wasm-capable clang (wasm-ld) found");
        return;
    };
    let Some(node) = node_bin() else {
        eprintln!("skipping node execution test: node is not on PATH");
        return;
    };
    let wasm_ld = find_wasm_ld(&cc).expect("wasm-ld path");
    let p = TempProject::new("t03");
    let build = p.build_wasm(MAIN_C, &cc, &wasm_ld, "run.wasm");
    assert!(build.status.success(), "link failed: {}", stderr_of(&build));
    let run = run_node(&node, &p.0.join("run.wasm"));
    assert!(
        run.status.success(),
        "node instantiation failed: {}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(stdout_of(&run).trim(), "42", "exported main must return 42");
}

#[test]
fn test_native_p51g_04_wasm32_imports_host_function_from_node() {
    let Some(cc) = wasm_cc() else {
        eprintln!("skipping wasm link tests: no wasm-capable clang (wasm-ld) found");
        return;
    };
    let Some(node) = node_bin() else {
        eprintln!("skipping node execution test: node is not on PATH");
        return;
    };
    let wasm_ld = find_wasm_ld(&cc).expect("wasm-ld path");
    let p = TempProject::new("t04");
    let build = p.build_wasm(EXT_C, &cc, &wasm_ld, "imp.wasm");
    assert!(build.status.success(), "link failed: {}", stderr_of(&build));
    let run = run_node(&node, &p.0.join("imp.wasm"));
    assert!(
        run.status.success(),
        "node instantiation failed: {}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(
        stdout_of(&run).trim(),
        "7",
        "imported host function must be called"
    );
}
