//! TEST-P2-1: three-way differential matrix (roadmap P2-1).
//!
//! For each mainstream language profile, the same non-trivial program
//! (loop control flow with an accumulating sum) must produce the same
//! observable result through all three execution channels:
//!
//!   VM (`utiny build --out a.utir` + `utiny run --artifact`)
//!   == Native -O0 (`--target native --opt-level 0 --emit exe`)
//!   == Native -O2 (`--target native --opt-level 2 --emit exe`)
//!
//! Profiles covered: c11/0.2, c11/0.3, c23/0.4, cpp20/0.1, go1/0.3,
//! go1.27/0.4, rust2024/0.1, py3/0.1, minilang/0.1, go0/0.1 (VM-only),
//! c0-safe/0.1 (VM-only).
//!
//! Documented skips (architectural, not defects): c0-safe/0.1 and go0/0.1
//! are IR-v1 compatibility-baseline profiles pinned to `utiny-vm32-v1`;
//! the native backend consumes verified IR v2 only (P0.3 lowering matrix),
//! so they assert VM equivalence and the native channel is skipped with a
//! recorded reason instead of a fake pass.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::OnceLock;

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
                .expect("cargo build utiny-cli");
            assert!(status.success(), "cargo build utiny-cli failed");
        }
        candidate
    })
}

struct Project {
    dir: PathBuf,
}

impl Project {
    fn new(profile: &str, target: &str, filename: &str, source: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "p21-{}-{}-{:?}",
            profile.replace('/', "_"),
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .subsec_nanos()
        ));
        std::fs::create_dir_all(&dir).expect("create project dir");
        std::fs::write(dir.join(filename), source).expect("write source");
        let manifest = format!(
            r#"{{"language_profile":"{profile}","target":"{target}","files":["{filename}"]}}"#
        );
        std::fs::write(dir.join("project.json"), manifest).expect("write manifest");
        Self { dir }
    }

    fn utiny() -> &'static Path {
        utiny_bin()
    }

    fn command(&self, args: &[&str]) -> Output {
        let mut full = args.to_vec();
        full.extend_from_slice(&["--manifest", "project.json"]);
        std::process::Command::new(Self::utiny())
            .args(&full)
            .current_dir(&self.dir)
            .output()
            .expect("spawn utiny")
    }

    /// VM channel: build a VM artifact and run it; returns the exit code of
    /// `utiny run` (0 = language_result success).
    fn vm_exit(&self) -> i32 {
        let build = self.command(&["build", "--out", "vm.utir"]);
        assert!(
            build.status.success(),
            "vm build failed: {}",
            String::from_utf8_lossy(&build.stderr)
        );
        // `run` takes no --manifest flag (it consumes the artifact only).
        let run = std::process::Command::new(Self::utiny())
            .args(["run", "--artifact", "vm.utir"])
            .current_dir(&self.dir)
            .output()
            .expect("spawn utiny run");
        run.status.code().expect("run exit code")
    }

    /// Native channel: build an executable at the given optimization level
    /// and run it; returns the program's exit code.
    fn native_exit(&self, opt_level: u8) -> i32 {
        let host_triple = if cfg!(target_os = "macos") {
            if cfg!(target_arch = "aarch64") {
                "aarch64-apple-darwin"
            } else {
                "x86_64-apple-darwin"
            }
        } else if cfg!(target_arch = "aarch64") {
            "aarch64-unknown-linux-gnu"
        } else {
            "x86_64-unknown-linux-gnu"
        };
        let out = format!("app-o{opt_level}");
        let lvl = opt_level.to_string();
        let build = self.command(&[
            "build",
            "--target",
            "native",
            "--target-triple",
            // Host triple: the matrix measures VM == Native equivalence on
            // whatever machine the gate runs on (Darwin or Linux ELF).
            host_triple,
            "--emit",
            "exe",
            "--opt-level",
            &lvl,
            "--out",
            &out,
        ]);
        assert!(
            build.status.success(),
            "native O{opt_level} build failed: {}",
            String::from_utf8_lossy(&build.stderr)
        );
        let exe = self.dir.join(&out);
        let run = std::process::Command::new(&exe).output().expect("run exe");
        run.status.code().expect("exe exit code")
    }

    /// Full three-way equivalence: VM == Native-O0 == Native-O2 == 0.
    fn assert_three_way(&self) {
        let vm = self.vm_exit();
        let o0 = self.native_exit(0);
        let o2 = self.native_exit(2);
        assert_eq!(
            (vm, o0, o2),
            (0, 0, 0),
            "three-way mismatch: vm={vm} o0={o0} o2={o2}"
        );
    }

    /// VM-only equivalence for IR-v1 baseline profiles (documented skip).
    fn assert_vm_only(&self, profile: &str) {
        let vm = self.vm_exit();
        assert_eq!(vm, 0, "{profile}: vm run mismatch");
        // The native channel is architecturally unavailable for IR-v1
        // targets (native backend consumes verified IR v2 only); recorded
        // here as a documented skip rather than a silent omission.
    }
}

const LOOP_C: &str = "int main() { int s = 0; for (int i = 1; i <= 10; i = i + 1) { s = s + i; } return s == 55 ? 0 : 1; }";
const LOOP_GO: &str = "package main\n\nfunc main() { s := 0\nfor i := 1; i <= 10; i++ { s += i }\nif s != 55 { panic(\"bad\") } }";
const LOOP_RS: &str = "fn main() {\nlet mut s = 0i32;\nlet mut i = 1i32;\nwhile i <= 10 { s += i; i += 1; }\nassert!(s == 55); }";
const LOOP_ML: &str = "fn main() -> i32 {\nlet s: i32 = 0;\nlet i: i32 = 1;\nwhile i <= 10 { s = s + i; i = i + 1; }\nif s == 55 { return 0; }\nreturn 1; }";
const LOOP_PY: &str = "def main():\n    s = 0\n    for i in range(1, 11):\n        s = s + i\n    assert s == 55\n\nmain()";

#[test]
fn test_p2_1_c11_02_three_way_loop_equivalence() {
    Project::new("c11/0.2", "utiny-vm64-v2", "main.c", LOOP_C).assert_three_way();
}

#[test]
fn test_p2_1_c11_03_three_way_loop_equivalence() {
    Project::new("c11/0.3", "utiny-vm64-v2", "main.c", LOOP_C).assert_three_way();
}

#[test]
fn test_p2_1_c23_04_three_way_loop_equivalence() {
    Project::new("c23/0.4", "utiny-vm64-v2", "main.c", LOOP_C).assert_three_way();
}

#[test]
fn test_p2_1_cpp20_01_three_way_loop_equivalence() {
    Project::new("cpp20/0.1", "utiny-vm64-v2", "main.cpp", LOOP_C).assert_three_way();
}

#[test]
fn test_p2_1_go1_03_three_way_loop_equivalence() {
    Project::new("go1/0.3", "utiny-vm64-v2", "main.go", LOOP_GO).assert_three_way();
}

#[test]
fn test_p2_1_go1_27_three_way_loop_equivalence() {
    Project::new("go1.27/0.4", "utiny-vm64-v2", "main.go", LOOP_GO).assert_three_way();
}

#[test]
fn test_p2_1_rust2024_three_way_loop_equivalence() {
    Project::new("rust2024/0.1", "utiny-vm64-v2", "main.rs", LOOP_RS).assert_three_way();
}

#[test]
fn test_p2_1_py3_three_way_loop_equivalence() {
    Project::new("py3/0.1", "utiny-vm64-v2", "main.py", LOOP_PY).assert_three_way();
}

#[test]
fn test_p2_1_minilang_three_way_loop_equivalence() {
    Project::new("minilang/0.1", "utiny-vm64-v2", "main.ml", LOOP_ML).assert_three_way();
}

#[test]
fn test_p2_1_c0_safe_vm_only_documented_native_skip() {
    // IR-v1 compatibility baseline pinned to utiny-vm32-v1; native backend
    // consumes verified IR v2 only. VM equivalence asserted, native skipped
    // with reason (see module docs).
    Project::new(
        "c0-safe/0.1",
        "utiny-vm32-v1",
        "main.c",
        "int main(void) { int s = 0; int i = 1; while (i <= 10) { s = s + i; i = i + 1; } if (s == 55) { return 0; } return 1; }",
    )
    .assert_vm_only("c0-safe/0.1");
}

#[test]
fn test_p2_1_go0_vm_only_documented_native_skip() {
    // IR-v1 compatibility baseline pinned to utiny-vm32-v1 (same rationale
    // as c0-safe/0.1).
    Project::new(
        "go0/0.1",
        "utiny-vm32-v1",
        "main.go",
        // go0 dialect: plain assignments only, no panic/print builtins —
        // smoke-level loop execution (the data assertion lives in the nine
        // three-way profiles above).
        "package main\n\nfunc main() { s := 0\nfor i := 1; i <= 10; i = i + 1 { s = s + i }\nif s == 55 { return } }",
    )
    .assert_vm_only("go0/0.1");
}
