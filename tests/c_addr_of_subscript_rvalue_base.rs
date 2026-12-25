//! r19-c1j2: `&base[i]` where `base` is an array-typed value without its own
//! lvalue (`fs().arr`, `(arr, arr)`, `(cond ? arr : brr)`) must take the
//! value path: an array value on the IR stack is the address of its first
//! element, so `lower_addr_of` decays it to an element pointer and applies
//! the shared subscript tail (including the value path's constant bounds
//! check). Lvalue bases keep the existing address path byte-for-byte.
//! Test IDs: C1J2-01..08.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

const TRIPLE: &str = "x86_64-unknown-linux-gnu";

fn utiny_bin() -> &'static Path {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        if let Some(p) = option_env!("CARGO_BIN_EXE_utiny") {
            return PathBuf::from(p);
        }
        let exe = std::env::current_exe().expect("current_exe");
        let profile_dir = exe.parent().and_then(Path::parent).expect("profile dir");
        let bin_name = if cfg!(windows) { "utiny.exe" } else { "utiny" };
        profile_dir.join(bin_name)
    })
}

static SEQ: AtomicU64 = AtomicU64::new(0);

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str, src: &str) -> Self {
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "utiny-c-addr-of-rvalue-base-{tag}-{}-{n}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp project dir");
        let p = TempProject(dir);
        p.write("tu.c", src);
        p.write(
            "project.json",
            r#"{"language_profile":"c11-native/0.5","target":"utiny-vm64-v2","files":["tu.c"],"stdlib":true}"#,
        );
        p
    }

    fn write(&self, name: &str, content: &str) {
        fs::write(self.0.join(name), content).expect("write file");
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

fn combined(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

fn run_build(p: &TempProject, extra: &[&str], out: &str) -> Output {
    let mut args = vec![
        "build",
        "--manifest",
        "project.json",
        "--cache-dir",
        "cache",
        "--target",
        "native",
        "--target-triple",
        TRIPLE,
        "--backend",
        "c11-emit",
    ];
    args.extend_from_slice(extra);
    args.extend_from_slice(&["--out", out]);
    Command::new(utiny_bin())
        .current_dir(p.path())
        .args(&args)
        .output()
        .expect("spawn utiny build")
}

fn run_prog(cwd: &Path, prog: &str, args: &[&str]) -> Output {
    Command::new(prog)
        .current_dir(cwd)
        .args(args)
        .output()
        .expect("spawn program")
}

fn clang_reference(p: &TempProject, src: &str) -> (i32, Vec<u8>) {
    p.write("ref.c", src);
    let cc = run_prog(
        p.path(),
        "clang",
        &[
            "-std=gnu11",
            "-O0",
            "-fno-strict-aliasing",
            "-fwrapv",
            "ref.c",
            "-o",
            "ref.bin",
        ],
    );
    assert!(
        cc.status.success(),
        "clang reference must compile:\n{}",
        combined(&cc)
    );
    let run = run_prog(p.path(), "./ref.bin", &[]);
    assert!(
        run.stderr.is_empty(),
        "clang reference stderr must be empty: {}",
        String::from_utf8_lossy(&run.stderr)
    );
    (run.status.code().unwrap_or(-1), run.stdout)
}

fn utiny_exe(
    p: &TempProject,
    tag: &str,
    safety: &str,
    cc_arg: &str,
    opt_level: u8,
) -> (i32, Vec<u8>) {
    let opt_tag = cc_arg.trim_start_matches('-');
    let cache = format!("cache-{tag}-{safety}-{opt_tag}-{opt_level}");
    let out_name = format!("utiny-{tag}-{safety}-{opt_tag}-{opt_level}.bin");
    let opt = opt_level.to_string();
    let out = Command::new(utiny_bin())
        .current_dir(p.path())
        .args([
            "build",
            "--manifest",
            "project.json",
            "--cache-dir",
            cache.as_str(),
            "--target",
            "native",
            "--target-triple",
            TRIPLE,
            "--backend",
            "c11-emit",
            "--emit",
            "exe",
            "--cc-arg",
            cc_arg,
            "--opt-level",
            opt.as_str(),
            "--safety-checks",
            safety,
            "--error-format",
            "short",
            "--out",
            out_name.as_str(),
        ])
        .output()
        .expect("spawn utiny build");
    assert!(
        out.status.success(),
        "{tag}: utiny native exe build (safety={safety}, cc={cc_arg}, opt={opt_level}) failed:\n{}",
        combined(&out)
    );
    let run = run_prog(p.path(), &format!("./{out_name}"), &[]);
    assert!(
        run.stderr.is_empty(),
        "{tag}: utiny program stderr must be empty (safety={safety}, cc={cc_arg}, opt={opt_level}): {}",
        String::from_utf8_lossy(&run.stderr)
    );
    (run.status.code().unwrap_or(-1), run.stdout)
}

fn assert_runtime_matches_clang(tag: &str, src: &str) {
    let p = TempProject::new(tag, src);
    let (ref_code, ref_stdout) = clang_reference(&p, src);
    for safety in ["off", "on"] {
        let (code, stdout) = utiny_exe(&p, tag, safety, "-O0", 0);
        assert_eq!(
            stdout,
            ref_stdout,
            "{tag}: utiny stdout (safety={safety}) differs from clang -std=gnu11\nref={:?}\nutiny={:?}",
            String::from_utf8_lossy(&ref_stdout),
            String::from_utf8_lossy(&stdout)
        );
        assert_eq!(code, ref_code, "{tag}: exit code differs (safety={safety})");
    }
}

fn expect_rejected(tag: &str, src: &str, code: &str) {
    let p = TempProject::new(tag, src);
    let out = run_build(
        &p,
        &[
            "--emit",
            "obj",
            "--safety-checks",
            "off",
            "--error-format",
            "short",
        ],
        "tu.o",
    );
    let msg = combined(&out);
    assert!(
        !out.status.success(),
        "{tag}: must be rejected, got success: {msg}"
    );
    assert!(msg.contains(code), "{tag}: expected {code}, got: {msg}");
    assert!(
        !p.path().join("tu.o").exists(),
        "{tag}: a rejected build must not publish an object"
    );
}

/// C1J2-01: `&fs().arr[0]` / `&fs().arr[2]` write through the pointer and read
/// back within the same full expression (the temporary lives until its end),
/// a nested `&(&fs().arr[0])[1]`, and the lvalue bases `&s.arr[1]` /
/// `&p->arr[1]` keep their identity.
#[test]
fn c1j2_01_address_of_rvalue_struct_array_subscript_matches_clang() {
    let src = r#"#include <stdio.h>
struct S { int arr[4]; };
static struct S fs(void) { struct S s = {{10, 20, 33, 40}}; return s; }
int main(void) {
    int *q = 0;
    int v0 = ((*(q = &fs().arr[0])) = 111, *q);
    int v2 = ((*(q = &fs().arr[2])) = 222, *q);
    int v1 = ((*(q = &fs().arr[1])) = 555, *q);
    int vn = ((*(q = &(&fs().arr[0])[1])) = 333, *q);
    struct S s = {{1, 2, 3, 4}};
    struct S *p = &s;
    int *qa = &s.arr[1];
    int *qb = &p->arr[1];
    int vl = ((*qb) = 444, *qa);
    printf("%d %d %d %d %d %d\n", v0, v2, v1, vn, vl, qa == qb);
    return 0;
}
"#;
    let p = TempProject::new("fs-subscript", src);
    let (ref_code, ref_stdout) = clang_reference(&p, src);
    assert_eq!(ref_code, 0, "clang fs subscript exit code");
    assert_eq!(
        ref_stdout, b"111 222 555 333 444 1\n",
        "clang fs subscript output"
    );
    assert_runtime_matches_clang("fs-subscript", src);
}

/// C1J2-02: `&(arr, arr)[1]` and `&(arr, brr)[1]` address the original array
/// storage (writes are visible in the source array).
#[test]
fn c1j2_02_address_of_comma_array_subscript_matches_clang() {
    let src = r#"#include <stdio.h>
int main(void) {
    int arr[3] = {5, 6, 7};
    int brr[3] = {8, 9, 10};
    int *q = 0;
    int v1 = ((*(q = &(arr, arr)[1])) = 61, *q);
    int same1 = (q == &arr[1]);
    int v2 = ((*(q = &(arr, brr)[1])) = 82, *q);
    int same2 = (q == &brr[1]);
    printf("%d %d %d %d %d %d\n", v1, same1, v2, same2, arr[1], brr[1]);
    return 0;
}
"#;
    let p = TempProject::new("comma-subscript", src);
    let (ref_code, ref_stdout) = clang_reference(&p, src);
    assert_eq!(ref_code, 0, "clang comma subscript exit code");
    assert_eq!(
        ref_stdout, b"61 1 82 1 61 82\n",
        "clang comma subscript output"
    );
    assert_runtime_matches_clang("comma-subscript", src);
}

/// C1J2-03: `&(cond ? arr : brr)[i]` addresses the selected array for both
/// condition values (including a branching index), and writes reach it.
#[test]
fn c1j2_03_address_of_ternary_array_subscript_matches_clang() {
    let src = r#"#include <stdio.h>
int main(void) {
    int arr[3] = {5, 6, 7};
    int brr[3] = {8, 9, 10};
    int c = 1;
    int *q = 0;
    int v1 = ((*(q = &(c ? arr : brr)[1])) = 71, *q);
    int same1 = (q == &arr[1]);
    c = 0;
    int v2 = ((*(q = &(c ? arr : brr)[1])) = 92, *q);
    int same2 = (q == &brr[1]);
    c = 1;
    int c2 = 1;
    int v3 = ((*(q = &(c ? arr : brr)[c2 ? 2 : 0])) = 83, *q);
    int same3 = (q == &arr[2]);
    printf("%d %d %d %d %d %d %d %d %d\n",
        v1, same1, v2, same2, v3, same3, arr[1], arr[2], brr[1]);
    return 0;
}
"#;
    let p = TempProject::new("ternary-subscript", src);
    let (ref_code, ref_stdout) = clang_reference(&p, src);
    assert_eq!(ref_code, 0, "clang ternary subscript exit code");
    assert_eq!(
        ref_stdout, b"71 1 92 1 83 1 71 83 92\n",
        "clang ternary subscript output"
    );
    assert_runtime_matches_clang("ternary-subscript", src);
}

/// C1J2-04: asm `m` inputs on rvalue array subscripts read the object value
/// and a template store to the input reaches the original array, matching
/// clang (the temporary `fs()` case is read-only; its lifetime ends after the
/// asm statement).
#[test]
fn c1j2_04_asm_m_inputs_on_rvalue_array_subscripts_match_clang() {
    let src = r#"#include <stdio.h>
struct S { int arr[4]; };
static struct S fs(void) { struct S s = {{10, 20, 30, 40}}; return s; }
int main(void) {
    int arr[3] = {5, 6, 7};
    int brr[3] = {8, 9, 10};
    int c = 1;
    int v1 = 0, v2 = 0, v3 = 0, v4 = 0;
    __asm__ __volatile__("movl %1, %0" : "=r"(v1) : "m"(fs().arr[0]));
    __asm__ __volatile__("movl %1, %0" : "=r"(v2) : "m"((arr, arr)[1]));
    __asm__ __volatile__("movl %1, %0" : "=r"(v3) : "m"((c ? arr : brr)[1]));
    __asm__ __volatile__("movl %1, %0" : "=r"(v4) : "m"((0 ? arr : brr)[2]));
    __asm__ __volatile__("movl $0x5678, %0" : : "m"((arr, arr)[1]));
    __asm__ __volatile__("movl $0x5679, %0" : : "m"((c ? arr : brr)[1]));
    c = 0;
    __asm__ __volatile__("movl $0x5680, %0" : : "m"((c ? arr : brr)[1]));
    printf("%d %d %d %d %d %d %d\n", v1, v2, v3, v4, arr[1], brr[1], brr[2]);
    return 0;
}
"#;
    let p = TempProject::new("asm-m-rvalue", src);
    let (ref_code, ref_stdout) = clang_reference(&p, src);
    assert_eq!(ref_code, 0, "clang asm m rvalue exit code");
    assert_eq!(
        ref_stdout, b"10 6 6 10 22137 22144 10\n",
        "clang asm m rvalue output"
    );
    assert_runtime_matches_clang("asm-m-rvalue", src);
}

/// C1J2-05: the non-lvalues of the `m` contract and the existing rejected
/// shapes keep their diagnostics (`&1[arr]`, `&1[p]`, parentheseless
/// compound-literal subscript, `&fs().arr` decay).
#[test]
fn c1j2_05_rejections_and_existing_diagnostics_unchanged() {
    let cases: [(&str, &str, &str); 7] = [
        (
            "m-fs-arr",
            "struct S { int arr[4]; };\nstatic struct S fs(void) { struct S s = {{1,2,3,4}}; return s; }\nint main(void) { __asm__ __volatile__(\"nop\" : : \"m\"(fs().arr)); return 0; }",
            "E-C11-ASM-OPERAND",
        ),
        (
            "m-fs-field",
            "struct S { int f; };\nstatic struct S fs(void) { struct S s = {1}; return s; }\nint main(void) { __asm__ __volatile__(\"nop\" : : \"m\"(fs().f)); return 0; }",
            "E-C11-ASM-OPERAND",
        ),
        (
            "m-x-plus-1",
            "int main(void) { int x = 1; __asm__ __volatile__(\"nop\" : : \"m\"(x + 1)); return 0; }",
            "E-C11-ASM-OPERAND",
        ),
        (
            "addr-flipped-arr",
            "int main(void) { int arr[3] = {1,2,3}; int *q = &1[arr]; return *q; }",
            "E-TYPE-INDEX",
        ),
        (
            "addr-flipped-ptr",
            "int main(void) { int x = 1; int *p = &x; int *q = &1[p]; return *q; }",
            "E-TYPE-INDEX",
        ),
        (
            "addr-compound-literal-noparen",
            "int main(void) { int *q = &(int[2]){1,2}[1]; return *q; }",
            "E-C11-SYNTAX",
        ),
        (
            "addr-fs-decay",
            "struct S { int arr[4]; };\nstatic struct S fs(void) { struct S s = {{1,2,3,4}}; return s; }\nint main(void) { int *q = &fs().arr; return *q; }",
            "E-C11-LVALUE",
        ),
    ];
    for (tag, src, code) in cases {
        expect_rejected(tag, src, code);
    }
}

/// C1J2-08: constant out-of-bounds subscripts of a value base reuse the
/// value path's `E-CHECK-ARRAY-BOUNDS` check instead of a second copy.
#[test]
fn c1j2_08_rvalue_base_constant_out_of_bounds_reuses_check() {
    let cases: [(&str, &str); 3] = [
        (
            "addr-comma-oob",
            "int main(void) { int arr[3] = {1,2,3}; int *q = &(arr, arr)[3]; return *q; }",
        ),
        (
            "addr-fs-oob",
            "struct S { int arr[4]; };\nstatic struct S fs(void) { struct S s = {{1,2,3,4}}; return s; }\nint main(void) { int *q = &fs().arr[4]; return *q; }",
        ),
        (
            "addr-ternary-oob",
            "int main(void) { int arr[3] = {1,2,3}; int brr[3] = {4,5,6}; int c = 1; int *q = &(c ? arr : brr)[-1]; return *q; }",
        ),
    ];
    for (tag, src) in cases {
        expect_rejected(tag, src, "E-CHECK-ARRAY-BOUNDS");
    }
}

/// C1J2-06: the rvalue-base address shapes and asm `m` inputs across
/// `--safety-checks off/on`, `--cc-arg -O0/-O2` and `--opt-level 0..3` all
/// match clang and keep stderr empty.
#[test]
fn c1j2_06_rvalue_base_matrix_matches_clang() {
    let src = r#"#include <stdio.h>
struct S { int arr[4]; };
static struct S fs(void) { struct S s = {{10, 20, 30, 40}}; return s; }
int main(void) {
    int arr[3] = {5, 6, 7};
    int brr[3] = {8, 9, 10};
    int c = 1;
    int *q = 0;
    int v1 = ((*(q = &fs().arr[0])) = 111, *q);
    int v2 = ((*(q = &fs().arr[2])) = 222, *q);
    int v3 = ((*(q = &(arr, arr)[1])) = 61, *q);
    int v4 = ((*(q = &(c ? arr : brr)[1])) = 92, *q);
    int m1 = 0;
    __asm__ __volatile__("movl %1, %0" : "=r"(m1) : "m"(fs().arr[0]));
    printf("%d %d %d %d %d %d %d %d\n",
        v1, v2, v3, v4, m1, arr[1], brr[1], q == &brr[1]);
    return 0;
}
"#;
    let p = TempProject::new("matrix", src);
    let (ref_code, ref_stdout) = clang_reference(&p, src);
    assert_eq!(ref_code, 0, "clang matrix exit code");
    assert_eq!(
        ref_stdout, b"111 222 61 92 10 92 9 0\n",
        "clang matrix output"
    );
    for safety in ["off", "on"] {
        for cc_arg in ["-O0", "-O2"] {
            for opt in 0u8..=3 {
                let (code, stdout) = utiny_exe(&p, "matrix", safety, cc_arg, opt);
                assert_eq!(
                    stdout, ref_stdout,
                    "matrix stdout differs (safety={safety}, cc={cc_arg}, opt={opt})"
                );
                assert_eq!(
                    code, ref_code,
                    "matrix exit code differs (safety={safety}, cc={cc_arg}, opt={opt})"
                );
            }
        }
    }
}

/// C1J2-07: an entry-less `--emit obj` object with rvalue-base address-of
/// and an asm `m` input links with a clang driver and runs; `--jobs 4` object
/// bytes equal `--full --jobs 1`.
#[test]
fn c1j2_07_entryless_rvalue_base_object_links_runs_and_jobs_parity() {
    let src = r#"struct S { int arr[4]; };
static struct S fs(void) { struct S s = {{10, 20, 30, 40}}; return s; }
int c1j2_first(void) {
    int *q = 0;
    int v = ((*(q = &fs().arr[2])) = 0x55, *q);
    return v;
}
int c1j2_second(void) {
    int arr[3] = {1, 2, 3};
    int brr[3] = {4, 5, 6};
    int c = 0;
    int *q = 0;
    int v = ((*(q = &(c ? arr : brr)[1])) = 0x66, *q);
    return v + brr[1];
}
int c1j2_asm(const int *arr) {
    int out = 0;
    __asm__ __volatile__("movl %1, %0" : "=r"(out) : "m"((arr, arr)[1]));
    return out;
}
"#;
    let p = TempProject::new("obj-link", src);
    let j4 = run_build(
        &p,
        &[
            "--emit",
            "obj",
            "--safety-checks",
            "off",
            "--cc-arg",
            "-O0",
            "--jobs",
            "4",
        ],
        "jobs4.o",
    );
    assert!(
        j4.status.success(),
        "entry-less --emit obj --jobs 4 must succeed: {}",
        combined(&j4)
    );
    let full = run_build(
        &p,
        &[
            "--emit",
            "obj",
            "--safety-checks",
            "off",
            "--cc-arg",
            "-O0",
            "--full",
            "--jobs",
            "1",
        ],
        "full1.o",
    );
    assert!(
        full.status.success(),
        "entry-less --emit obj --full --jobs 1 must succeed: {}",
        combined(&full)
    );
    let j4_bytes = fs::read(p.path().join("jobs4.o")).expect("read jobs4.o");
    let full_bytes = fs::read(p.path().join("full1.o")).expect("read full1.o");
    assert!(
        j4_bytes.starts_with(b"\x7fELF"),
        "entry-less --emit obj must publish an ELF object"
    );
    assert_eq!(
        j4_bytes, full_bytes,
        "--jobs 4 object bytes must equal --full --jobs 1"
    );
    p.write(
        "driver.c",
        r#"#include <stdio.h>
extern int c1j2_first(void);
extern int c1j2_second(void);
extern int c1j2_asm(const int *arr);
int main(void) {
    int arr[3] = {7, 8, 9};
    if (c1j2_first() != 0x55) return 11;
    if (c1j2_second() != 0xcc) return 12;
    if (c1j2_asm(arr) != 8) return 13;
    printf("%x %x %d\n", c1j2_first(), c1j2_second(), c1j2_asm(arr));
    return 0;
}
"#,
    );
    let link = run_prog(
        p.path(),
        "clang",
        &[
            "-std=gnu11",
            "-O0",
            "driver.c",
            "jobs4.o",
            "-o",
            "linked.bin",
        ],
    );
    assert!(
        link.status.success(),
        "clang must link the driver with the emitted object:\n{}",
        combined(&link)
    );
    let run = run_prog(p.path(), "./linked.bin", &[]);
    assert!(
        run.stderr.is_empty(),
        "linked driver stderr must be empty: {}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert!(
        run.status.success(),
        "linked driver must exit 0, got {:?}:\n{}",
        run.status.code(),
        String::from_utf8_lossy(&run.stdout)
    );
    assert_eq!(
        run.stdout, b"55 cc 8\n",
        "linked driver must observe rvalue-base subscript addresses"
    );
}
