//! r14 card 4: 128-bit rvalue arithmetic lowered to 64-bit IR pairs.
//!
//! include/vdso/math64.h `mul_u64_u32_add_u64_shr` (`(u64)((((unsigned
//! __int128)a * mul) + b) >> shift)`) is the RP17 only-error of 131 kernel
//! TUs. The frontend evaluates supported 128-bit rvalue trees (leaves are
//! narrow integers converted to 128 bits) as (lo, hi) 64-bit pairs at an
//! explicit cast to a narrower type. 128-bit objects (locals, parameters,
//! globals, members) still report E-ABI-INT128-UNSUPPORTED. Expected values
//! were computed with Python arbitrary-precision arithmetic.

mod common;

use utiny_compiler::{ProjectInput, Session};

use common::lir_testkit::TempProject;
use common::native_testkit::{C11_BACKEND, expect_run, native_for};

const NATIVE: &str = "c11-native/0.5";

fn manifest_in(p: &TempProject) -> ProjectInput {
    p.write(
        "project.json",
        &format!(
            "{{\"language_profile\":\"{NATIVE}\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":false}}"
        ),
    );
    ProjectInput::from_manifest_file(p.path().join("project.json")).expect("load manifest")
}

fn check_codes(tag: &str, src: &str) -> Vec<String> {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let out = Session::new().check(&manifest_in(&p));
    out.diagnostics.iter().map(|d| d.code.clone()).collect()
}

fn native_exit(tag: &str, src: &str) -> i32 {
    let p = TempProject::new(tag);
    manifest_in(&p);
    p.write("main.c", src);
    let run = expect_run(native_for(&p, C11_BACKEND, 0, false, tag), tag);
    assert_eq!(
        run.stderr, "",
        "{tag}: emitted C must compile and run cleanly"
    );
    run.exit_code
}

#[test]
fn kernel_mul_u64_u32_add_u64_shr_shape_runs() {
    let src = "\
typedef unsigned long long u64;
typedef unsigned int u32;
static inline u64 mul_u64_u32_add_u64_shr(u64 a, u32 mul, u64 b, unsigned int shift)
{
    return (u64)((((unsigned __int128)a * mul) + b) >> shift);
}
int main(void) {
    u64 a = 0x123456789abcdef0ULL;
    u32 m = 0xfedcba98U;
    u64 b = 0x1111111122222222ULL;
    unsigned int s0 = 0, s1 = 1, s37 = 37, s63 = 63, s64 = 64, s65 = 65, s127 = 127;
    if (mul_u64_u32_add_u64_shr(a, m, b, s0) != 0xe024689bf280e0a2ULL) return 1;
    if (mul_u64_u32_add_u64_shr(a, m, b, s1) != 0x7012344df9407051ULL) return 2;
    if (mul_u64_u32_add_u64_shr(a, m, b, s37) != 0x0090fd0057012344ULL) return 3;
    if (mul_u64_u32_add_u64_shr(a, m, b, s63) != 0x00000000243f4015ULL) return 4;
    if (mul_u64_u32_add_u64_shr(a, m, b, s64) != 0x00000000121fa00aULL) return 5;
    if (mul_u64_u32_add_u64_shr(a, m, b, s65) != 0x00000000090fd005ULL) return 6;
    if (mul_u64_u32_add_u64_shr(a, m, b, s127) != 0ULL) return 7;
    if (mul_u64_u32_add_u64_shr(0xffffffffffffffffULL, 3U, 10ULL, 64) != 3ULL) return 8;
    return 0;
}
";
    let codes = check_codes("i128-kernel-check", src);
    assert!(
        !codes
            .iter()
            .any(|c| c == "E-ABI-INT128-UNSUPPORTED" || c.starts_with("E-IR-")),
        "the kernel shape must lower without the int128 gate: {codes:?}"
    );
    assert_eq!(native_exit("i128-kernel", src), 0);
}

#[test]
fn pair_mul_cross_terms_and_shifts_run() {
    let src = "\
int main(void) {
    unsigned long long a = 0x123456789abcdef0ULL;
    unsigned int m = 0xfedcba98U;
    unsigned long long b = 0x1111111122222222ULL;
    unsigned int s37 = 37;
    if ((unsigned long long)((((((unsigned __int128)1 << 64) + 3) * (((unsigned __int128)1 << 64) + 5)) >> 64)) != 8ULL) return 1;
    if ((unsigned long long)(((((unsigned __int128)1 << 64) + 3) * (((unsigned __int128)1 << 64) + 5))) != 15ULL) return 2;
    if ((unsigned long long)((0xffffffffffffffffULL * (unsigned __int128)0xffffffffffffffffULL) >> 64)
        != 0xfffffffffffffffeULL) return 3;
    if ((unsigned long long)(((unsigned __int128)a << 37) + b) != 0x68acef1122222222ULL) return 4;
    if ((unsigned long long)(((((unsigned __int128)a << 37) + b) >> 64)) != 0x2468acf13ULL) return 5;
    if ((unsigned long long)((((unsigned __int128)a * m) + b) >> s37) != 0x0090fd0057012344ULL)
        return 6;
    return 0;
}
";
    assert_eq!(native_exit("i128-pair", src), 0);
}

#[test]
fn pair_sub_neg_bitnot_bitwise_and_signed_shifts_run() {
    let src = "\
int main(void) {
    unsigned long long a = 0x123456789abcdef0ULL;
    unsigned long long b = 0x1111111122222222ULL;
    if ((unsigned long long)(((unsigned __int128)1 << 64) + 5 - 10) != 0xfffffffffffffffbULL)
        return 1;
    if ((unsigned long long)(((((unsigned __int128)1 << 64) + 5 - 10) >> 64)) != 0ULL) return 2;
    if ((unsigned long long)((-(unsigned __int128)1) >> 64) != 0xffffffffffffffffULL) return 3;
    if ((unsigned long long)(~(unsigned __int128)0xffffffffffffffffULL) != 0ULL) return 4;
    if ((unsigned long long)((~(unsigned __int128)0) >> 64) != 0xffffffffffffffffULL) return 5;
    if ((unsigned long long)(((unsigned __int128)a | b)) != (a | b)) return 6;
    if ((unsigned long long)(((unsigned __int128)a ^ b)) != (a ^ b)) return 7;
    if ((unsigned long long)(((unsigned __int128)a & b)) != (a & b)) return 8;
    if ((unsigned long long)((((__int128)-0x7fffffffffffffffLL - 1) >> 64))
        != 0xffffffffffffffffULL) return 9;
    if ((unsigned long long)(((__int128)0x7fffffffffffffffLL << 1) >> 63) != 1ULL) return 10;
    if ((unsigned long long)((((__int128)-1) >> 64)) != 0xffffffffffffffffULL) return 11;
    if ((unsigned long long)((((unsigned __int128)a) >> 37)) != (a >> 37)) return 12;
    return 0;
}
";
    assert_eq!(native_exit("i128-ops", src), 0);
}

#[test]
fn int128_objects_still_report_the_gate() {
    let src = "\
long f(void) {
    unsigned __int128 x = 1;
    x = x << 70;
    return (long)(x >> 64);
}
int main(void) { return (int)f(); }
";
    let codes = check_codes("i128-object", src);
    assert!(
        codes.iter().any(|c| c == "E-ABI-INT128-UNSUPPORTED"),
        "a stored 128-bit object still reports E-ABI-INT128-UNSUPPORTED: {codes:?}"
    );
}
