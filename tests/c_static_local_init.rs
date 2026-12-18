//! W4-B2 B1: mutable `static` locals with constant initializers (C11
//! 6.2.4p4: static storage duration, initialized once, value persists
//! across calls). Kernel blockers: arch/x86/include/asm/apic.h:398,
//! arch/x86/boot/video-vga.c:233 (which also declares static arrays with
//! initializers — `card_name`, `mode_lists`, `mode_count`).
//! Expected values measured with Ubuntu clang 21.1.8 `-std=gnu11 -O0`
//! (probe source + output re-verified in logs/b1-clang.txt):
//!   B1 7 8 19 | 101 -4 102 -3 103 | addr_eq=1 before=42 writeback=77
//!   arrays: 65 66 | 8 9 10 | 15 25
//! The VM stdio shim accepts at most one variadic printf argument per call
//! (lower_stdio_call_fn), so the expected stdout lists one value per line.

use std::fs;
use std::path::PathBuf;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, execute_v2_with_output};
use utiny_compiler::{BuildOutcome, CompiledProgram, ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!("utiny-w4b-b1-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }

    fn write(&self, rel: &str, contents: &str) {
        fs::write(self.0.join(rel), contents).expect("write file");
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn build(p: &TempProject, profile: &str, src: &str) -> Result<BuildOutcome, String> {
    p.write("main.c", src);
    let manifest = format!(
        "{{\"language_profile\":\"{profile}\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":true}}"
    );
    p.write("project.json", &manifest);
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    Session::new().build(&input).map_err(|e| format!("{e:?}"))
}

fn run_expect_stdout(p: &TempProject, profile: &str, src: &str, expected: &str) {
    let outcome =
        build(p, profile, src).unwrap_or_else(|e| panic!("static-local-init must build: {e}"));
    let verified = match &outcome.program {
        CompiledProgram::V2(v) => v,
        _ => panic!("expected a V2 program"),
    };
    let exec = execute_v2_with_output(verified, RunLimitsV2::default()).expect("VM must run");
    let stdout = String::from_utf8(exec.stdout).expect("stdout must be utf-8");
    assert_eq!(stdout, expected);
}

/// `static long cache = 7; cache++` keeps one program-lifetime cell: the
/// initializer must NOT be replayed on later calls. clang: 7 8 19.
#[test]
fn mutable_static_init_persists_across_calls() {
    let p = TempProject::new("incr");
    let src = "\
#include <stdio.h>
long f(long x) { static long cache = 7; return x + cache++; }
int main(void) {
    printf(\"%ld\\n\", f(0));
    printf(\"%ld\\n\", f(0));
    printf(\"%ld\\n\", f(10));
    return 0;
}
";
    run_expect_stdout(&p, "c11-native/0.5", &src, "7\n8\n19\n");
}

/// Same-name static locals in two functions are distinct objects (clang:
/// 101 -4 102 -3 103).
#[test]
fn same_name_statics_in_different_functions_are_distinct() {
    let p = TempProject::new("distinct");
    let src = "\
#include <stdio.h>
long g1(void) { static long cache = 100; cache += 1; return cache; }
long g2(void) { static long cache = -5; cache += 1; return cache; }
int main(void) {
    printf(\"%ld\\n\", g1());
    printf(\"%ld\\n\", g2());
    printf(\"%ld\\n\", g1());
    printf(\"%ld\\n\", g2());
    printf(\"%ld\\n\", g1());
    return 0;
}
";
    run_expect_stdout(&p, "c11-native/0.5", &src, "101\n-4\n102\n-3\n103\n");
}

/// `&cache` is stable across calls and a store through the pointer is visible
/// on the next call (clang: addr_eq=1 before=42 writeback=77).
#[test]
fn address_is_stable_and_pointer_writeback_is_visible() {
    let p = TempProject::new("addr");
    let src = "\
#include <stdio.h>
long *pg(void) { static long cache = 42; return &cache; }
int main(void) {
    long *p = pg();
    long *q = pg();
    long addr_eq = (p == q);
    long before = *p;
    *p = 77;
    long readback = *pg();
    printf(\"%ld\\n\", addr_eq);
    printf(\"%ld\\n\", before);
    printf(\"%ld\\n\", readback);
    return 0;
}
";
    run_expect_stdout(&p, "c11-native/0.5", &src, "1\n42\n77\n");
}

/// Static arrays with initializers, the exact video-vga.c shapes: an array
/// of string literals, an array of pointers into a file-scope array
/// (address constants with offset arithmetic), and a mutable int array
/// whose mutations persist across calls (clang: 65 66 | 8 9 10 | 15 25).
#[test]
fn static_arrays_with_initializers() {
    let p = TempProject::new("arrays");
    let src = "\
#include <stdio.h>
static int base[3] = {8, 9, 10};
int pick(int i) { static const char *tab[] = {\"AA\", \"BB\"}; return tab[i][0]; }
int nth(int i) { static int *ptrs[] = {base, base + 1, base + 2}; return *ptrs[i]; }
int total(int add) { static int cnt[] = {3, 5, 7}; cnt[1] += add; return cnt[0] + cnt[1] + cnt[2]; }
int main(void) {
    printf(\"%d\\n\", pick(0));
    printf(\"%d\\n\", pick(1));
    printf(\"%d\\n\", nth(0));
    printf(\"%d\\n\", nth(1));
    printf(\"%d\\n\", nth(2));
    printf(\"%d\\n\", total(0));
    printf(\"%d\\n\", total(10));
    return 0;
}
";
    run_expect_stdout(&p, "c11-native/0.5", &src, "65\n66\n8\n9\n10\n15\n25\n");
}

/// Status-quo guard: `static const int k = 5;` already lowers (value
/// semantics); the initializer must stay visible across calls. clang: 6.
#[test]
fn static_const_init_keeps_value() {
    let p = TempProject::new("constk");
    let src = "\
#include <stdio.h>
int k(void) { static const int k = 5; return k + 1; }
int main(void) {
    printf(\"%d\\n\", k());
    return 0;
}
";
    run_expect_stdout(&p, "c11-native/0.5", &src, "6\n");
}

/// A non-constant initializer is rejected with a clear diagnostic, like
/// clang's "initializer element is not a compile-time constant".
#[test]
fn non_constant_initializer_is_rejected() {
    let p = TempProject::new("nonconst");
    let src = "\
long gv = 3;
long f(long x) { static long cache = gv; return x + cache; }
int main(void) { return (int)f(1); }
";
    let err = build(&p, "c11-native/0.5", &src)
        .expect_err("non-constant static initializer must be rejected");
    assert!(
        err.contains("compile-time constant"),
        "diagnostic must name the non-constant initializer, got: {err}"
    );
}

/// Static local initialization is ISO C11 6.2.4p4, not a GNU-only
/// extension: the plain `c11/0.3` profile supports it identically.
#[test]
fn plain_c11_profile_supports_it_too() {
    let p = TempProject::new("iso");
    let src = "\
#include <stdio.h>
long f(long x) { static long cache = 7; return x + cache++; }
int main(void) {
    printf(\"%ld\\n\", f(0));
    printf(\"%ld\\n\", f(0));
    printf(\"%ld\\n\", f(10));
    return 0;
}
";
    run_expect_stdout(&p, "c11/0.3", &src, "7\n8\n19\n");
}
