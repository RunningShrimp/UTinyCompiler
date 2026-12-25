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

fn assert_check_rejects_i128(tag: &str, src: &str) {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let out = Session::new().check(&manifest_in(&p, false));
    assert!(
        !out.ok,
        "{tag}: check must reject the 128-bit pointer/memory operation"
    );
    let codes: Vec<String> = out.diagnostics.iter().map(|d| d.code.clone()).collect();
    assert!(
        codes.iter().any(|c| c == "E-ABI-INT128-UNSUPPORTED"),
        "{tag}: expected E-ABI-INT128-UNSUPPORTED, got {codes:?}"
    );
}

const PTR_ADD_DEREF: &str = "\
typedef unsigned __int128 u128;
unsigned long long load_plus1(const void *entry) {
    const u128 *p = (const u128 *)entry;
    return (unsigned long long)*(p + 1);
}
int main(void) { return 0; }
";

const PTR_INDEX_READ: &str = "\
typedef unsigned __int128 u128;
unsigned long long load_index1(const void *entry) {
    const u128 *p = (const u128 *)entry;
    return (unsigned long long)p[1];
}
unsigned long long load_cast_index1(const void *entry) {
    return (unsigned long long)(((const u128 *)entry)[1]);
}
int main(void) { return 0; }
";

const PTR_ADDR_INDEX: &str = "\
typedef unsigned __int128 u128;
unsigned long long addr_index1(const void *entry) {
    const u128 *p = (const u128 *)entry;
    const u128 *q = &p[1];
    return (unsigned long long)(q == p);
}
int main(void) { return 0; }
";

const PTR_SUB_DIFF: &str = "\
typedef unsigned __int128 u128;
long ptr_diff(const void *a, const void *b) {
    const u128 *p = (const u128 *)a;
    const u128 *q = (const u128 *)b;
    return (long)(q - p);
}
int main(void) { return 0; }
";

const PTR_POSTINC: &str = "\
typedef unsigned __int128 u128;
const u128 *step_ptr(const void *entry) {
    const u128 *p = (const u128 *)entry;
    p++;
    return p;
}
int main(void) { return 0; }
";

const U128_PTR_COMPOUND_WRITE: &str = "\
typedef unsigned __int128 u128;
void bump(void *entry) {
    *(u128 *)entry += 1;
}
void bump_inc(void *entry) {
    u128 *p = (u128 *)entry;
    (*p)++;
}
int main(void) { return 0; }
";

const U128_PTR_UNSUPPORTED_RHS: &str = "\
typedef unsigned __int128 u128;
long store_var(const void *entry) {
    u128 x = 1;
    *(u128 *)entry = x;
    return 0;
}
int main(void) { return 0; }
";

const MEMORY_WRITE_MATRIX: &str = "\
typedef unsigned __int128 u128;
typedef __int128 s128;
unsigned long long lo_of(const void *p) {
    return (unsigned long long)*(const u128 *)p;
}
unsigned long long hi_of(const void *p) {
    return (unsigned long long)(*(const u128 *)p >> 64);
}
int main(void) {
    unsigned long long buf[4] = {
        0xdeadbeefdeadbeefULL, 0xdeadbeefdeadbeefULL,
        0xdeadbeefdeadbeefULL, 0xdeadbeefdeadbeefULL
    };
    void *p = (void *)buf;
    *(u128 *)p = (u128)0;
    if (lo_of(p) != 0ULL) return 1;
    if (hi_of(p) != 0ULL) return 2;
    *(u128 *)p = 1;
    if (lo_of(p) != 1ULL) return 3;
    if (hi_of(p) != 0ULL) return 4;
    *(u128 *)p = ((u128)0x123456789abcdef0ULL << 64) | 0xfedcba9876543210ULL;
    if (lo_of(p) != 0xfedcba9876543210ULL) return 5;
    if (hi_of(p) != 0x123456789abcdef0ULL) return 6;
    *(u128 *)p = -1;
    if (lo_of(p) != 0xffffffffffffffffULL) return 7;
    if (hi_of(p) != 0xffffffffffffffffULL) return 8;
    *(s128 *)p = ((s128)1 << 64) | 5;
    if (lo_of(p) != 5ULL) return 9;
    if (hi_of(p) != 1ULL) return 10;
    if (buf[2] != 0xdeadbeefdeadbeefULL) return 11;
    return 0;
}
";

const LOCAL_CARRIER_ASSIGN: &str = "\
typedef unsigned __int128 u128;
long carrier_assign(void) {
    u128 x;
    x = 1;
    return (long)x;
}
int main(void) { return (int)carrier_assign(); }
";

const NULL_U128_READ: &str = "\
typedef unsigned __int128 u128;
unsigned long long f(void) {
    return (unsigned long long)*(const u128 *)0;
}
int main(void) { return 0; }
";

const NULL_U128_WRITE: &str = "\
typedef unsigned __int128 u128;
void f(void) {
    *(u128 *)0 = 1;
}
int main(void) { return 0; }
";

#[test]
fn i128_pointer_arithmetic_and_indexing_report_the_gate() {
    assert_check_rejects_i128("i128-ptr-add", PTR_ADD_DEREF);
    assert_check_rejects_i128("i128-ptr-index", PTR_INDEX_READ);
    assert_check_rejects_i128("i128-ptr-addr-index", PTR_ADDR_INDEX);
    assert_check_rejects_i128("i128-ptr-sub", PTR_SUB_DIFF);
    assert_check_rejects_i128("i128-ptr-postinc", PTR_POSTINC);
}

#[test]
fn i128_memory_store_writes_both_halves_on_vm_and_native() {
    assert_eq!(
        vm_exit("i128-store-vm", MEMORY_WRITE_MATRIX),
        0,
        "VM: 128-bit memory store must write both 64-bit halves"
    );
    assert_eq!(
        native_exit("i128-store-native", MEMORY_WRITE_MATRIX),
        0,
        "c11-emit: 128-bit memory store must write both 64-bit halves"
    );
}

#[test]
fn i128_memory_store_rejects_unsupported_forms() {
    assert_check_rejects_i128("i128-ptr-compound", U128_PTR_COMPOUND_WRITE);
    assert_check_rejects_i128("i128-ptr-rhs-var", U128_PTR_UNSUPPORTED_RHS);
}

#[test]
fn local_i128_carrier_assignment_stays_accepted() {
    let codes = check_codes("i128-local-carrier-assign", LOCAL_CARRIER_ASSIGN);
    assert!(
        codes.is_empty(),
        "local carrier assignment must stay accepted: {codes:?}"
    );
}

#[test]
fn null_i128_deref_is_still_diagnosed() {
    for (tag, src) in [
        ("i128-null-read", NULL_U128_READ),
        ("i128-null-write", NULL_U128_WRITE),
    ] {
        let codes = check_codes(tag, src);
        assert!(
            !codes.is_empty(),
            "{tag}: null 128-bit dereference must be diagnosed"
        );
    }
}
