//! r18-c57: 128-bit memory lvalues lowered as 64-bit (lo, hi) pairs.
//!
//! Kernel shape `mm/memory.c:539`:
//! `(unsigned long long)(*(const u128 *)entry >> 64)` and
//! `(unsigned long long)*(const u128 *)entry`. IR v2 scalars cap at 64 bits,
//! so a dereference of a pointer to `__int128`/`unsigned __int128` reads the
//! low half at byte offset 0 and the high half at byte offset 8 of a
//! little-endian object, then feeds the existing pair shift/cast lowering.

mod common;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, VmValue, execute_v2_with_output};
use utiny_compiler::{CompiledProgram, ProjectInput, Session};

use common::lir_testkit::TempProject;
use common::native_testkit::{C11_BACKEND, expect_run, native_for};

const NATIVE: &str = "c11-native/0.5";

fn manifest_in(p: &TempProject, stdlib: bool) -> ProjectInput {
    p.write(
        "project.json",
        &format!(
            "{{\"language_profile\":\"{NATIVE}\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":{stdlib}}}"
        ),
    );
    ProjectInput::from_manifest_file(p.path().join("project.json")).expect("load manifest")
}

fn check_codes(tag: &str, src: &str) -> Vec<String> {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let out = Session::new().check(&manifest_in(&p, false));
    out.diagnostics.iter().map(|d| d.code.clone()).collect()
}

fn vm_exit(tag: &str, src: &str) -> i32 {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let input = manifest_in(&p, true);
    let outcome = Session::new().build(&input).unwrap_or_else(|e| {
        panic!(
            "{tag}: must build:\n{}",
            e.diagnostics
                .iter()
                .map(|d| format!("[{}] {}: {}", d.code, d.stage, d.message))
                .collect::<Vec<_>>()
                .join("\n")
        )
    });
    let CompiledProgram::V2(v) = &outcome.program else {
        panic!("{tag}: expected a V2 program");
    };
    let exec = execute_v2_with_output(v, RunLimitsV2::default())
        .unwrap_or_else(|e| panic!("{tag}: VM must run: {e:?}"));
    match exec.values.first() {
        Some(VmValue::Int { bits, .. }) => *bits as i64 as i32,
        _ => panic!("{tag}: expected an integer return value"),
    }
}

fn native_exit(tag: &str, src: &str) -> i32 {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    manifest_in(&p, false);
    let run = expect_run(native_for(&p, C11_BACKEND, 0, false, tag), tag);
    assert_eq!(
        run.stderr, "",
        "{tag}: emitted C must compile and run cleanly"
    );
    run.exit_code
}

const MM_MEMORY_SHAPE: &str = "\
typedef unsigned __int128 u128;
unsigned long long mm_hi(const void *entry) {
    return (unsigned long long)(*(const u128 *)entry >> 64);
}
unsigned long long mm_lo(const void *entry) {
    return (unsigned long long)*(const u128 *)entry;
}
int main(void) { return 0; }
";

const RUNTIME_MATRIX: &str = "\
typedef unsigned __int128 u128;
typedef __int128 s128;
unsigned long long load_lo(const void *entry) {
    return (unsigned long long)*(const u128 *)entry;
}
unsigned long long load_hi(const void *entry) {
    return (unsigned long long)(*(const u128 *)entry >> 64);
}
unsigned long long load_shift(const void *entry, unsigned int s) {
    return (unsigned long long)(*(const u128 *)entry >> s);
}
long long load_signed_shift(const void *entry, unsigned int s) {
    return (long long)(*(const s128 *)entry >> s);
}
int main(void) {
    unsigned long long buf[2] = { 0x1122334455667788ULL, 0x99aabbccddeeff00ULL };
    const void *p = (const void *)buf;
    if (load_lo(p) != 0x1122334455667788ULL) return 1;
    if (load_hi(p) != 0x99aabbccddeeff00ULL) return 2;
    if ((unsigned long long)(*(const u128 *)p) != 0x1122334455667788ULL) return 3;
    if ((unsigned long long)(*(const u128 *)p >> 64) != 0x99aabbccddeeff00ULL) return 4;
    if (load_shift(p, 0U) != 0x1122334455667788ULL) return 5;
    if (load_shift(p, 64U) != 0x99aabbccddeeff00ULL) return 6;
    if (load_shift(p, 127U) != 1ULL) return 7;
    if ((unsigned long long)load_signed_shift(p, 0U) != 0x1122334455667788ULL) return 8;
    if ((unsigned long long)load_signed_shift(p, 64U) != 0x99aabbccddeeff00ULL) return 9;
    if ((unsigned long long)load_signed_shift(p, 65U) != 0xccd55de66ef77f80ULL) return 10;
    return 0;
}
";

const LOCAL_OBJECT: &str = "\
long f(void) {
    unsigned __int128 x = 1;
    x = x << 70;
    return (long)(x >> 64);
}
int main(void) { return (int)f(); }
";

const PARAM_AND_MEMBER: &str = "\
struct holder { unsigned __int128 v; };
unsigned __int128 param_arith(unsigned __int128 a) { return a + 1; }
long member_shift(const struct holder *h) { return (long)(h->v >> 64); }
int main(void) { return 0; }
";

const UNSUPPORTED_DIV: &str = "\
unsigned long long f(const void *entry) {
    return (unsigned long long)(*(const unsigned __int128 *)entry / 3);
}
int main(void) { return 0; }
";

fn assert_gate(tag: &str, src: &str) {
    let codes = check_codes(tag, src);
    assert!(
        codes.iter().any(|c| c == "E-ABI-INT128-UNSUPPORTED"),
        "{tag}: expected E-ABI-INT128-UNSUPPORTED, got {codes:?}"
    );
}

#[test]
fn mm_memory_shape_checks_clean() {
    let codes = check_codes("i128-mem-mm-check", MM_MEMORY_SHAPE);
    assert!(
        !codes
            .iter()
            .any(|c| c == "E-ABI-INT128-UNSUPPORTED" || c.starts_with("E-IR-")),
        "64-bit pair lowering must accept *(const u128 *)entry reads: {codes:?}"
    );
    assert!(
        codes.is_empty(),
        "mm/memory shape must check clean: {codes:?}"
    );
}

#[test]
fn memory_load_runs_on_vm_and_native() {
    assert_eq!(
        vm_exit("i128-mem-vm", RUNTIME_MATRIX),
        0,
        "VM: pair load/shift/cast of 128-bit memory lvalue"
    );
    assert_eq!(
        native_exit("i128-mem-native", RUNTIME_MATRIX),
        0,
        "c11-emit: pair load/shift/cast of 128-bit memory lvalue"
    );
}

#[test]
fn int128_objects_and_unsupported_memory_ops_keep_the_gate() {
    assert_gate("i128-mem-local", LOCAL_OBJECT);
    assert_gate("i128-mem-param-member", PARAM_AND_MEMBER);
    assert_gate("i128-mem-div", UNSUPPORTED_DIV);
}
