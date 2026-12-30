//! Wave 6 Track 6A end-to-end C11 `-O0` vs `-O2` SROA/Mem2Reg & safety test.
//!
//! Covers:
//! - `TEST-V2-W6-OPT-E2E-01`: All 6 local allocas (including loop accumulators and `%Point`
//!   via byte-offset/direct-field-0 SROA) promoted to `0` allocas at `-O2` (dead branch eliminated),
//!   byte-identical native outputs at `-O0` and `-O2`, plus UBSan + type-punning + `volatile` +
//!   escaping struct safety at `-O2`.

#[path = "common/native_oracle.rs"]
mod native_oracle;
use native_oracle::utiny_bin;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let dir = std::env::temp_dir().join(format!(
            "utiny-w6a-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }

    fn write(&self, rel: &str, contents: &str) -> PathBuf {
        let full = self.0.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).expect("create parent");
        }
        fs::write(&full, contents).expect("write file");
        full
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.0.join(rel)
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn build_artifact(
    p: &TempProject,
    emit: &str,
    opt_level: &str,
    extra_args: &[&str],
    out_name: &str,
) -> PathBuf {
    let out = p.path(out_name);
    let mut args = vec![
        "build",
        "--manifest",
        "project.json",
        "--emit",
        emit,
        "--opt-level",
        opt_level,
        "--out",
        out_name,
    ];
    args.extend_from_slice(extra_args);
    if emit == "exe" && cfg!(target_os = "linux") && Path::new("/usr/bin/gcc").is_file() {
        args.extend(["--linker", "/usr/bin/gcc"]);
    }
    let res = Command::new(utiny_bin())
        .current_dir(&p.0)
        .args(&args)
        .output()
        .expect("spawn utiny build");
    assert!(
        res.status.success(),
        "utiny build --emit {emit} --opt-level {opt_level} failed:\nstdout={}\nstderr={}",
        String::from_utf8_lossy(&res.stdout),
        String::from_utf8_lossy(&res.stderr)
    );
    out
}

fn count_allocas(ir: &str) -> usize {
    ir.lines()
        .filter(|line| line.contains(" = alloca "))
        .count()
}

// TEST-V2-W6-OPT-E2E-01
#[test]
fn test_v2_w6_opt_e2e_01_c11_local_vars_and_structs_promoted_at_o2() {
    let p = TempProject::new("opt-e2e");
    let src = r#"
#include <stdio.h>

extern int dead_marker(void);
int dead_marker(void) { return -777; }

struct Point {
    int x;
    int y;
};

int compute_promoted(int n) {
    int x = 10;
    x += 5;
    int bonus = 0;
    if (x == 15) {
        bonus = 7;
    } else {
        bonus = dead_marker();
    }
    struct Point pt = { 3, 4 };
    int sum = bonus + pt.x + pt.y;
    for (int i = 0; i < n; i++) {
        sum += i;
    }
    return sum;
}

int main(void) {
    int r = compute_promoted(10);
    printf("sum=%d\n", r);
    return r == 59 ? 0 : 1;
}
"#;
    p.write("main.c", src);
    p.write(
        "project.json",
        r#"{"language_profile":"c11/0.3","target":"native","files":["main.c"]}"#,
    );

    let ir_o0 = fs::read_to_string(build_artifact(&p, "llvm-ir", "0", &[], "out_o0.ll"))
        .expect("read O0 IR");
    let ir_o2 = fs::read_to_string(build_artifact(&p, "llvm-ir", "2", &[], "out_o2.ll"))
        .expect("read O2 IR");

    let fn_o0 = ir_o0
        .split("define ")
        .find(|chunk| chunk.contains("@compute_promoted("))
        .expect("compute_promoted in O0 IR");
    let fn_o2 = ir_o2
        .split("define ")
        .find(|chunk| chunk.contains("@compute_promoted("))
        .expect("compute_promoted in O2 IR");

    assert!(
        fn_o0.contains("call i32 @dead_marker()"),
        "O0 IR must retain dead_marker call:\n{fn_o0}"
    );
    assert!(
        !fn_o2.contains("call i32 @dead_marker()"),
        "O2 IR must eliminate dead_marker call after Mem2Reg + ConstProp + SimplifyCfg:\n{fn_o2}"
    );

    let allocas_o0 = count_allocas(fn_o0);
    let allocas_o2 = count_allocas(fn_o2);
    assert!(
        allocas_o0 > 0,
        "expected O0 to keep stack allocas:\n{fn_o0}"
    );
    assert_eq!(
        allocas_o2, 0,
        "expected O2 to promote all local scalars and %Point to 0 allocas (had {allocas_o0} at O0):\n{fn_o2}"
    );

    let exe_o0 = build_artifact(&p, "exe", "0", &[], "app_o0");
    let exe_o2 = build_artifact(&p, "exe", "2", &[], "app_o2");
    let out_o0 = Command::new(&exe_o0).output().expect("run O0 exe");
    let out_o2 = Command::new(&exe_o2).output().expect("run O2 exe");
    assert_eq!(out_o0.status.code(), Some(0));
    assert_eq!(out_o0.status.code(), out_o2.status.code());
    assert_eq!(out_o0.stdout, b"sum=59\n");
    assert_eq!(out_o0.stdout, out_o2.stdout);
    assert_eq!(out_o0.stderr, out_o2.stderr);

    // Safety check: UBSan + -O2 + type-punning via pointer cast + volatile local vars +
    // pointer-punned / volatile / escaping structs.
    let ps = TempProject::new("opt-safety");
    let safety_src = r#"
#include <stdio.h>

struct Pair {
    int a;
    int b;
};

static unsigned pun_f32(float f) {
    return *(unsigned *)&f;
}

static int volatile_sum(int a, int b) {
    volatile int va = a;
    volatile int vb = b;
    va += vb;
    return va;
}

static int mutate_via_ptr(struct Pair *p) {
    p->a += 10;
    return p->a + p->b;
}

static unsigned pun_struct(int x, int y) {
    struct Pair p = { x, y };
    return *(unsigned *)&p;
}

static int volatile_struct(int x, int y) {
    volatile struct Pair p = { x, y };
    return p.a + p.b;
}

static int escape_struct(int x, int y) {
    struct Pair p = { x, y };
    return mutate_via_ptr(&p);
}

int main(void) {
    unsigned bits = pun_f32(1.0f);
    int vs = volatile_sum(19, 23);
    unsigned ps_bits = pun_struct(77, 88);
    int vol_s = volatile_struct(11, 22);
    int esc_s = escape_struct(5, 9);
    printf("bits=0x%08x vs=%d ps=%u vol_s=%d esc_s=%d\n", bits, vs, ps_bits, vol_s, esc_s);
    return (bits == 0x3f800000u && vs == 42 && ps_bits == 77u && vol_s == 33 && esc_s == 24) ? 0 : 1;
}
"#;
    ps.write("main.c", safety_src);
    ps.write(
        "project.json",
        r#"{"language_profile":"c11/0.3","target":"native","files":["main.c"]}"#,
    );
    let ubsan_exe = build_artifact(&ps, "exe", "2", &["--sanitize=undefined"], "app_ubsan_o2");
    let ubsan_out = Command::new(&ubsan_exe)
        .output()
        .expect("run UBSan -O2 exe");
    assert_eq!(ubsan_out.status.code(), Some(0));
    assert_eq!(
        ubsan_out.stdout,
        b"bits=0x3f800000 vs=42 ps=77 vol_s=33 esc_s=24\n"
    );
    assert!(
        ubsan_out.stderr.is_empty(),
        "unexpected UBSan stderr: {}",
        String::from_utf8_lossy(&ubsan_out.stderr)
    );
}
