//! r18-c17: `&obj->array[i]` where the struct field array carries a
//! `C11Type::Aligned` wrapper (GNU `__aligned` on a member declarator).
//!
//! Kernel shape (RP10, `lib/crypto/sha256.c`): `struct __sha256_ctx` has
//! `u8 buf[SHA256_BLOCK_SIZE] __aligned(__alignof__(__be64));`
//! (`include/crypto/sha2.h:130`) and `memcpy(&ctx->buf[partial], …)` /
//! `memset(&ctx->buf[partial], …)` take the address of a subscript of that
//! aligned array field. The address computation must see through the
//! `Aligned` wrapper to the `Array` type while preserving the element type,
//! qualifiers and pointer IR conversions.
//!
//! Strict TDD (R2): the accepted shapes FAIL with `E-TYPE-INDEX` before the
//! fix; the non-array guard stays green before and after.

mod common;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, VmValue, execute_v2_with_output};
use utiny_compiler::{CompiledProgram, ProjectInput, Session};

use common::lir_testkit::TempProject;
use common::native_testkit::{C11_BACKEND, expect_run, native_for};

const NATIVE: &str = "c11-native/0.5";

/// Exercises `&p->buf[i]` with a runtime index, `&s.buf[i]` on a local struct
/// object, constant-index pointer identity, writes through the returned
/// pointer and const-qualified propagation. Returns nonzero if any check fails.
const FIELD_SUBSCRIPT_MATRIX: &str = "\
struct S {\n\
\tunsigned char buf[16] __attribute__((aligned(8)));\n\
\tunsigned short tag;\n\
};\n\
static int check_ptr(struct S *p, int i)\n\
{\n\
\tunsigned char *q = &p->buf[i];\n\
\t*q = 0x5a;\n\
\tif (p->buf[i] != 0x5a)\n\
\t\treturn 1;\n\
\tif (q - p->buf != i)\n\
\t\treturn 2;\n\
\tif (&p->buf[15] != p->buf + 15)\n\
\t\treturn 3;\n\
\tif (&p->buf[0] != p->buf)\n\
\t\treturn 4;\n\
\treturn 0;\n\
}\n\
static int check_const(const struct S *cp, int i)\n\
{\n\
\tconst unsigned char *cq = &cp->buf[i];\n\
\treturn *cq != 0x5a ? 5 : 0;\n\
}\n\
int main(void)\n\
{\n\
\tstruct S s;\n\
\tint i;\n\
\tfor (i = 0; i < 16; i++)\n\
\t\ts.buf[i] = 0;\n\
\ts.tag = 7;\n\
\tstruct S *p = &s;\n\
\tif (&s.buf[3] != s.buf + 3)\n\
\t\treturn 6;\n\
\tint r = check_ptr(p, 5);\n\
\tr += check_const(p, 5);\n\
\tif (p->tag != 7)\n\
\t\tr += 1;\n\
\treturn r;\n\
}\n";

/// Exact kernel declaration shape from `include/crypto/sha2.h:127-131`.
const KERNEL_SHA256_SHAPE: &str = "\
#define SHA256_BLOCK_SIZE 64\n\
typedef unsigned char u8;\n\
typedef unsigned long long __be64;\n\
#define __aligned(x) __attribute__((__aligned__(x)))\n\
struct __sha256_ctx {\n\
\t__be64 state;\n\
\tunsigned long long bytecount;\n\
\tu8 buf[SHA256_BLOCK_SIZE] __aligned(__alignof__(__be64));\n\
};\n\
int probe(struct __sha256_ctx *ctx, int partial)\n\
{\n\
\treturn &ctx->buf[partial] != 0;\n\
}\n";

fn manifest_in(p: &TempProject, profile: &str, src: &str) -> ProjectInput {
    p.write("main.c", src);
    p.write(
        "project.json",
        &format!(
            "{{\"language_profile\":\"{profile}\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":true}}"
        ),
    );
    ProjectInput::from_manifest_file(p.path().join("project.json")).expect("load manifest")
}

fn vm_exit(p: &TempProject, profile: &str, src: &str) -> i32 {
    let outcome = Session::new()
        .build(&manifest_in(p, profile, src))
        .unwrap_or_else(|e| {
            panic!(
                "must build:\n{}",
                e.diagnostics
                    .iter()
                    .map(|d| format!("[{}] {}: {}", d.code, d.stage, d.message))
                    .collect::<Vec<_>>()
                    .join("\n")
            )
        });
    let CompiledProgram::V2(v) = &outcome.program else {
        panic!("expected a V2 program");
    };
    let exec = execute_v2_with_output(v, RunLimitsV2::default()).expect("VM must run");
    match exec.values.first() {
        Some(VmValue::Int { bits, .. }) => *bits as i64 as i32,
        _ => 1,
    }
}

/// TEST-C-ADDR-ALIGNED-SUBSCRIPT-01: struct field array with `__aligned`
/// accepts `&p->buf[i]` / `&s.buf[i]` and computes element addresses on the VM.
#[test]
fn address_of_aligned_field_subscript_builds_and_runs_on_vm() {
    let p = TempProject::new("addr-aligned-field-vm");
    assert_eq!(
        vm_exit(&p, NATIVE, FIELD_SUBSCRIPT_MATRIX),
        0,
        "VM: nonzero bit marks a wrong address or write"
    );
}

/// ... and passes `check`.
#[test]
fn address_of_aligned_field_subscript_passes_check() {
    let p = TempProject::new("addr-aligned-field-check");
    let res = Session::new().check(&manifest_in(&p, NATIVE, FIELD_SUBSCRIPT_MATRIX));
    assert!(res.ok, "{:#?}", res.diagnostics);
}

/// ... and through the `c11-emit` native backend.
#[test]
fn address_of_aligned_field_subscript_runs_natively() {
    let p = TempProject::new("addr-aligned-field-native");
    Session::new()
        .build(&manifest_in(&p, NATIVE, FIELD_SUBSCRIPT_MATRIX))
        .unwrap_or_else(|e| panic!("native channel must build: {e:?}"));
    let run = expect_run(
        native_for(&p, C11_BACKEND, 0, true, "addr-aligned-field-native"),
        "addr-aligned-field-native",
    );
    assert_eq!(run.exit_code, 0, "native: {run:?}");
}

/// TEST-C-ADDR-ALIGNED-SUBSCRIPT-02: kernel `sha256.c` declaration shape
/// (`u8 buf[SHA256_BLOCK_SIZE] __aligned(__alignof__(__be64))`).
#[test]
fn address_of_kernel_sha256_aligned_buf_subscript_passes_check() {
    let p = TempProject::new("addr-aligned-sha256-check");
    let res = Session::new().check(&manifest_in(&p, NATIVE, KERNEL_SHA256_SHAPE));
    assert!(res.ok, "{:#?}", res.diagnostics);
}

/// Guard: a subscript of a scalar field is still not addressable
/// (`E-TYPE-INDEX`), so the fix only unwraps `Aligned` for array targets.
#[test]
fn address_of_scalar_field_subscript_still_rejected() {
    let p = TempProject::new("addr-aligned-field-guard");
    let res = Session::new().check(&manifest_in(
        &p,
        NATIVE,
        "struct S { int x; };\n\
         int f(struct S *p) { return &p->x[0] != 0; }\n",
    ));
    assert!(
        res.diagnostics
            .iter()
            .any(|d| d.code == "E-TYPE-INDEX" && d.message.contains("non-addressable subscript")),
        "expected E-TYPE-INDEX, got {:#?}",
        res.diagnostics
    );
}
