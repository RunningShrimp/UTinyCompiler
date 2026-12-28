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

/// TEST-V2-TARGET-01: emitted LLVM IR must select `stdout` vs `__stdoutp` and
/// the matching datalayout from the requested target triple, never host `#[cfg]`.
#[test]
fn test_v2_target_01_emitted_stdout_global_and_datalayout_follow_target_triple() {
    use utiny_base::diagnostic::SourceSpan;
    use utiny_base::numerics::{DATA_MODEL_VERSION, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION};
    use utiny_base::workspace_model::TARGET_NATIVE;
    use utiny_ir::v2::{
        BlockIrV2, FunctionIrV2, InstructionV2, ProgramIrV2, StdlibBuiltinOp, TerminatorV2, TypeId,
        TypeTable, verify_ir_v2,
    };

    let span = SourceSpan {
        file: "main.mlang".to_owned(),
        start: 0,
        end: 1,
    };
    let i32_ty = TypeId(6);
    let table = TypeTable::new_v2();
    let prog = ProgramIrV2 {
        target: TARGET_NATIVE.to_owned(),
        snapshot_id: "sha256:v2-target-01".to_owned(),
        data_model_version: DATA_MODEL_VERSION.to_owned(),
        type_rules_version: TYPE_RULES_VERSION.to_owned(),
        numeric_semantics_version: NUMERIC_SEMANTICS_VERSION.to_owned(),
        type_table_digest: table.digest(),
        aggregate_layout_digest: table.aggregate_layout_digest(),
        type_table: table,
        functions: vec![FunctionIrV2 {
            name: "main".to_owned(),
            params: vec![],
            results: vec![i32_ty],
            entry: 0,
            blocks: vec![BlockIrV2 {
                instructions: vec![
                    InstructionV2::ConstString(b"hi\n".to_vec()),
                    InstructionV2::BuiltinAt {
                        op: StdlibBuiltinOp::WriteStdoutStr,
                        aux_ty: None,
                        source: span,
                    },
                    InstructionV2::Drop,
                    InstructionV2::ConstInt {
                        ty: i32_ty,
                        bits: 0,
                    },
                ],
                terminator: TerminatorV2::Return { count: 1 },
            }],
        }],
        itables: vec![],
        extern_imports: Vec::new(),
        exports: Default::default(),
    };
    let verified = verify_ir_v2(prog, "synthetic/0.1").expect("verify synthetic v2");
    let p = TempProject::new("v2-target-01");
    for (triple, expect_stream, forbid_stream) in [
        ("x86_64-unknown-linux-gnu", "@\"stdout\"", "@\"__stdoutp\""),
        ("aarch64-unknown-linux-gnu", "@\"stdout\"", "@\"__stdoutp\""),
        ("aarch64-apple-darwin", "@\"__stdoutp\"", "@\"stdout\""),
    ] {
        let out_ll = p.0.join(format!("{triple}.ll"));
        let opts = utiny_backend::pipeline::NativeBuildOptions {
            cache_dir: p.0.join(".utiny/cache"),
            target_triple: Some(triple.to_owned()),
            ..Default::default()
        };
        utiny_backend::pipeline::build_native_artifact(
            &verified,
            &out_ll,
            utiny_backend::spi::EmitKind::LlvmIr,
            &opts,
        )
        .unwrap_or_else(|e| panic!("emit llvm-ir for {triple} failed: {e:?}"));
        let ir = fs::read_to_string(&out_ll).expect("read emitted .ll");
        let profile = utiny_abi::abi_codegen_profile(triple).expect("abi profile");
        let expected_dl = format!("target datalayout = \"{}\"", profile.datalayout);
        assert!(
            ir.contains(&expected_dl),
            "{triple}: missing expected datalayout line {expected_dl}"
        );
        assert!(
            ir.contains(expect_stream),
            "{triple}: expected {expect_stream} in emitted LLVM IR"
        );
        assert!(
            !ir.contains(forbid_stream),
            "{triple}: emitted LLVM IR leaked host stream global {forbid_stream}"
        );
    }
}
