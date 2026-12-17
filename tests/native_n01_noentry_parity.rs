// N-01 (2026-12-18), part 2: the unlinked entry-less object path satisfies
// AC-NATIVE-08-style determinism and caching. `--jobs 1/4` produce
// byte-identical objects (AC-NATIVE-13), the per-module `.o` is cached under
// `<cache>/v4/obj/` with the AC-NATIVE-08 key material, and `--cc-arg` /
// `--target-triple` reach the downstream compile command.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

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

fn err_of(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

static SEQ: AtomicU64 = AtomicU64::new(0);

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("utiny-n01p-{tag}-{}-{n}", std::process::id()));
        fs::create_dir_all(&dir).expect("create temp project dir");
        TempProject(dir)
    }

    fn write(&self, name: &str, content: &str) {
        let path = self.0.join(name);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create parent dir");
        }
        fs::write(&path, content).expect("write file");
    }
}

/// Same entry-less C11/0.3 unit as `native_n01_noentry_emit.rs`.
fn write_entryless_tu(p: &TempProject) {
    p.write(
        "tu.c",
        "extern int ext_probe(int x);\n\
         int add3(int a, int b, int c) { return ext_probe(a) + b + c; }\n",
    );
    p.write(
        "project.json",
        r#"{"language_profile":"c11/0.3","target":"utiny-vm64-v2","modules":[{"id":"tu.c","files":["tu.c"]}]}"#,
    );
}

fn build(p: &TempProject, extra: &[&str], out: &str) -> Output {
    let mut args = vec![
        "build",
        "--manifest",
        "project.json",
        "--target",
        "native",
        "--out",
        out,
    ];
    args.extend_from_slice(extra);
    run_cli(&p.0, &args)
}

fn cached_objs(p: &TempProject) -> Vec<PathBuf> {
    let dir = p.0.join("cache").join("v4").join("obj");
    let mut names: Vec<PathBuf> = fs::read_dir(&dir)
        .expect("obj cache dir must exist")
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("mod_") && n.ends_with(".o"))
        })
        .collect();
    names.sort();
    names
}

// N-01-05: the entry-less object is byte-identical under `--jobs 1` and
// `--jobs 4` (AC-NATIVE-13).
#[test]
fn test_n01_parity_jobs_byte_identical() {
    let p = TempProject::new("jobs");
    write_entryless_tu(&p);
    let one = build(&p, &["--emit", "obj", "--jobs", "1"], "tu-j1.o");
    assert!(
        one.status.success(),
        "--jobs 1 entry-less obj must succeed: {}",
        err_of(&one)
    );
    let four = build(&p, &["--emit", "obj", "--jobs", "4"], "tu-j4.o");
    assert!(
        four.status.success(),
        "--jobs 4 entry-less obj must succeed: {}",
        err_of(&four)
    );
    assert_eq!(
        fs::read(p.0.join("tu-j1.o")).expect("read j1"),
        fs::read(p.0.join("tu-j4.o")).expect("read j4"),
        "entry-less obj bytes must be identical across --jobs"
    );
}

// N-01-06: the per-module object is cached under `<cache>/v4/obj/` with the
// AC-NATIVE-08 key material, so an unchanged rebuild produces byte-identical
// output, and a different `--cc-arg` set partitions the cache (FEAT-F-02).
#[test]
fn test_n01_cache_key_and_cc_arg_partition() {
    let p = TempProject::new("cache");
    write_entryless_tu(&p);
    let first = build(
        &p,
        &[
            "--emit",
            "obj",
            "--safety-checks",
            "off",
            "--cache-dir",
            "cache",
        ],
        "tu1.o",
    );
    assert!(
        first.status.success(),
        "first entry-less obj build must succeed: {}",
        err_of(&first)
    );
    let objs = cached_objs(&p);
    assert_eq!(objs.len(), 1, "one cached module object after build 1");
    let bytes1 = fs::read(p.0.join("tu1.o")).expect("read tu1.o");
    assert!(!bytes1.is_empty(), "object must not be empty");

    let second = build(
        &p,
        &[
            "--emit",
            "obj",
            "--safety-checks",
            "off",
            "--cache-dir",
            "cache",
        ],
        "tu2.o",
    );
    assert!(
        second.status.success(),
        "warm rebuild must succeed: {}",
        err_of(&second)
    );
    assert_eq!(
        bytes1,
        fs::read(p.0.join("tu2.o")).expect("read tu2.o"),
        "warm rebuild must reuse the cached object byte-for-byte"
    );
    assert_eq!(cached_objs(&p).len(), 1, "unchanged rebuild adds no key");

    let probed = build(
        &p,
        &[
            "--emit",
            "obj",
            "--safety-checks",
            "off",
            "--cache-dir",
            "cache",
            "--cc-arg",
            "-DN01_PROBE=1",
        ],
        "tu3.o",
    );
    assert!(
        probed.status.success(),
        "--cc-arg build must succeed: {}",
        err_of(&probed)
    );
    assert_eq!(
        cached_objs(&p).len(),
        2,
        "a different --cc-arg set must partition the per-module object cache"
    );
}

// N-01-06b: `--target-triple` reaches the downstream compiler on the unlinked
// path — building the other supported target yields that object format.
#[test]
fn test_n01_target_triple_reaches_object() {
    let (other, magic) = if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        ("x86_64-unknown-linux-gnu", [0x7f_u8, 0x45, 0x4c, 0x46])
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        ("aarch64-apple-darwin", [0xcf_u8, 0xfa, 0xed, 0xfe])
    } else {
        return;
    };
    let p = TempProject::new("triple");
    write_entryless_tu(&p);
    let out = build(
        &p,
        &[
            "--emit",
            "obj",
            "--safety-checks",
            "off",
            "--target-triple",
            other,
        ],
        "tu-x.o",
    );
    assert!(
        out.status.success(),
        "cross-triple entry-less obj must succeed: {}",
        err_of(&out)
    );
    let bytes = fs::read(p.0.join("tu-x.o")).expect("read tu-x.o");
    assert!(bytes.len() >= 4, "object must not be empty");
    assert_eq!(
        &bytes[0..4],
        &magic,
        "object must carry the other target format"
    );
}
