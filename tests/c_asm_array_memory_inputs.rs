//! r19-c1c: array lvalues used as GNU asm `"m"` inputs designates the array
//! object's storage (clang/GCC contract), not the decayed pointer value.
//!
//! The r19-c1 validator rejected the baseline because `parse_asm_operands`
//! lowered input operands with `lower_expr_decayed`, so an array decayed to a
//! pointer, LIR saw a scalar `Pointer` operand, and the emitter printed
//! `"m"(vN)` binding the temporary pointer local instead of the array.
//! Test IDs: C1C-01..20.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

use utiny_compiler::{CompiledProgram, ProjectInput, Session};
use utiny_ir::v2::InstructionV2;
use utiny_ir::v2::types::{IntWidth, TypeKind};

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
        let dir =
            std::env::temp_dir().join(format!("utiny-c-asm-arr-{tag}-{}-{n}", std::process::id()));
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
    (run.status.code().unwrap_or(-1), run.stdout)
}

fn utiny_exe(p: &TempProject, safety: &str) -> (i32, Vec<u8>) {
    let cache = format!("cache-{safety}");
    let out_name = format!("utiny-{safety}.bin");
    let out = Command::new(utiny_bin())
        .current_dir(p.path())
        .args([
            "build",
            "--manifest",
            "project.json",
            "--cache-dir",
            &cache,
            "--target",
            "native",
            "--target-triple",
            TRIPLE,
            "--backend",
            "c11-emit",
            "--emit",
            "exe",
            "--cc-arg",
            "-O0",
            "--safety-checks",
            safety,
            "--error-format",
            "short",
            "--out",
            &out_name,
        ])
        .output()
        .expect("spawn utiny build");
    assert!(
        out.status.success(),
        "utiny native exe build (safety={safety}) must succeed:\n{}",
        combined(&out)
    );
    let run = run_prog(p.path(), &format!("./{out_name}"), &[]);
    (run.status.code().unwrap_or(-1), run.stdout)
}

fn assert_runtime_matches_clang(tag: &str, src: &str) {
    let p = TempProject::new(tag, src);
    let (ref_code, ref_stdout) = clang_reference(&p, src);
    for safety in ["off", "on"] {
        let (code, stdout) = utiny_exe(&p, safety);
        assert_eq!(
            stdout,
            ref_stdout,
            "{tag}: utiny stdout (safety={safety}) differs from clang -std=gnu11\nref: {:?}\nutiny: {:?}",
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

/// C1C-01..10: array `m` inputs denote the original array storage. Every
/// shape is compared byte for byte against a clang -std=gnu11 reference under
/// both `--safety-checks off` and `on`.
#[test]
fn array_memory_inputs_match_clang_reference() {
    let shapes: [(&str, &str); 9] = [
        (
            "local",
            r#"#include <stdio.h>
int main(void) {
    unsigned char a[4] = {0x11, 0x22, 0x33, 0x44};
    unsigned int out = 0;
    __asm__ __volatile__("movzbl %1, %0" : "=r"(out) : "m"(a));
    printf("out=%u\n", out);
    return 0;
}
"#,
        ),
        (
            "member",
            r#"#include <stdio.h>
struct Box { unsigned int pad; unsigned char a[4]; };
int main(void) {
    struct Box b;
    b.pad = 0xdeadbeefu;
    b.a[0] = 0x11; b.a[1] = 0x22; b.a[2] = 0x33; b.a[3] = 0x44;
    unsigned int out = 0;
    __asm__ __volatile__("movzbl %1, %0" : "=r"(out) : "m"(b.a));
    printf("out=%u\n", out);
    return 0;
}
"#,
        ),
        (
            "deref",
            r#"#include <stdio.h>
int main(void) {
    unsigned char a[4] = {0x11, 0x22, 0x33, 0x44};
    unsigned char (*p)[4] = &a;
    unsigned int out = 0;
    __asm__ __volatile__("movzbl %1, %0" : "=r"(out) : "m"(*p));
    printf("out=%u\n", out);
    return 0;
}
"#,
        ),
        (
            "typedef",
            r#"#include <stdio.h>
typedef unsigned char Bytes4[4];
int main(void) {
    Bytes4 a = {0x51, 0x52, 0x53, 0x54};
    unsigned int out = 0;
    __asm__ __volatile__("movzbl 2%1, %0" : "=r"(out) : "m"(a));
    printf("out=%u\n", out);
    return 0;
}
"#,
        ),
        (
            "struct_array_whole",
            r#"#include <stdio.h>
struct P { unsigned int x; unsigned int y; };
int main(void) {
    struct P p[3] = {{1, 2}, {3, 4}, {5, 6}};
    unsigned int out = 0;
    __asm__ __volatile__("movl 16%1, %0" : "=r"(out) : "m"(p));
    printf("out=%u\n", out);
    return 0;
}
"#,
        ),
        (
            "const_array",
            r#"#include <stdio.h>
int main(void) {
    const unsigned char a[4] = {0x61, 0x62, 0x63, 0x64};
    unsigned int out = 0;
    __asm__ __volatile__("movzbl 3%1, %0" : "=r"(out) : "m"(a));
    printf("out=%u\n", out);
    return 0;
}
"#,
        ),
        (
            "two_dimensional",
            r#"#include <stdio.h>
int main(void) {
    unsigned char a[2][4] = {{1, 2, 3, 4}, {5, 6, 7, 8}};
    unsigned int out = 0;
    __asm__ __volatile__("movzbl 5%1, %0" : "=r"(out) : "m"(a));
    printf("out=%u\n", out);
    return 0;
}
"#,
        ),
        (
            "static_local",
            r#"#include <stdio.h>
int main(void) {
    static unsigned char a[4] = {0x71, 0x72, 0x73, 0x74};
    unsigned int out = 0;
    __asm__ __volatile__("movzbl %1, %0" : "=r"(out) : "m"(a));
    printf("out=%u\n", out);
    return 0;
}
"#,
        ),
        (
            "mixed_numbering",
            r#"#include <stdio.h>
int main(void) {
    unsigned char a[4] = {0x21, 0x22, 0x23, 0x24};
    unsigned int o0 = 0, o1 = 0;
    __asm__ __volatile__("movzbl %2, %0\n\tmovzbl 2%2, %1"
        : "=&r"(o0), "=&r"(o1) : "m"(a));
    printf("%u %u\n", o0, o1);
    return 0;
}
"#,
        ),
    ];
    for (tag, src) in shapes {
        assert_runtime_matches_clang(tag, src);
    }
}

/// C1C-11: a string literal is an array lvalue; `"m"("ABCD")` reads its first
/// byte (`'A'`), matching clang.
#[test]
fn string_literal_memory_input_runtime() {
    let src = r#"#include <stdio.h>
int main(void) {
    unsigned int out = 0;
    __asm__ __volatile__("movzbl %1, %0" : "=r"(out) : "m"("ABCD"));
    printf("out=%u\n", out);
    return 0;
}
"#;
    let p = TempProject::new("strlit", src);
    let (_, ref_stdout) = clang_reference(&p, src);
    assert_eq!(ref_stdout, b"out=65\n");
    let (_, off) = utiny_exe(&p, "off");
    let (_, on) = utiny_exe(&p, "on");
    assert_eq!(off, b"out=65\n");
    assert_eq!(on, b"out=65\n");
}

/// C1C-12: the array input is really read. Two programs identical except for
/// the array contents must produce different, clang-matching output: an
/// implementation that ignores the input operand cannot pass.
#[test]
fn array_memory_input_is_actually_read() {
    let template = |bytes: &str| {
        format!(
            r#"#include <stdio.h>
int main(void) {{
    unsigned char a[4] = {{{bytes}}};
    unsigned int out = 0;
    __asm__ __volatile__("movzbl 1%1, %0" : "=r"(out) : "m"(a));
    printf("out=%u\n", out);
    return 0;
}}
"#
        )
    };
    let mut outputs = Vec::new();
    for (tag, bytes) in [
        ("seed-a", "0x11, 0x22, 0x33, 0x44"),
        ("seed-b", "0x51, 0x66, 0x77, 0x88"),
    ] {
        let src = template(bytes);
        let p = TempProject::new(tag, &src);
        let (_, ref_stdout) = clang_reference(&p, &src);
        let (_, utiny_stdout) = utiny_exe(&p, "off");
        assert_eq!(
            utiny_stdout, ref_stdout,
            "{tag}: must match clang reference"
        );
        outputs.push(utiny_stdout);
    }
    assert_ne!(
        outputs[0],
        outputs[1],
        "array input operand must affect the output; got {:?} twice",
        String::from_utf8_lossy(&outputs[0])
    );
}

/// C1C-13: `rm`/`mr`/`m|r` cannot be guaranteed to select the `m` alternative;
/// the decayed pointer would be miscompiled under that alternative, so the
/// frontend rejects the operand and publishes no object.
#[test]
fn array_with_m_alternative_constraints_are_rejected() {
    for constraint in ["rm", "mr", "m|r"] {
        let src = format!(
            "void f(void)\n{{\n    unsigned char a[4] = {{1, 2, 3, 4}};\n    __asm__ __volatile__(\"nop\" : : \"{constraint}\"(a));\n}}\n"
        );
        expect_rejected(
            &format!("alt-{}", constraint.replace('|', "o")),
            &src,
            "E-C11-ASM-OPERAND",
        );
    }
}

/// C1C-14: an incomplete array has no compile-time size and stays rejected by
/// the existing aggregate-size refusal (`E-LIR-UNSUPPORTED-TYPE`), no object.
#[test]
fn incomplete_array_memory_input_is_rejected() {
    let src = "extern char buf[];\nvoid f(void)\n{\n    __asm__ __volatile__(\"nop\" : : \"m\"(buf));\n}\n";
    expect_rejected("incomplete-array", src, "E-LIR-UNSUPPORTED-TYPE");
}

/// C1C-15: a VLA has a runtime size, so it is rejected as a memory operand
/// (`E-LIR-UNSUPPORTED-TYPE`), never silently compiled as its data pointer.
#[test]
fn vla_memory_input_is_rejected() {
    let src = "void f(int n)\n{\n    char a[n];\n    __asm__ __volatile__(\"\" : : \"m\"(a));\n}\n";
    expect_rejected("vla-array", src, "E-LIR-UNSUPPORTED-TYPE");
}

/// C1C-16: array + `"r"` keeps the existing decayed-pointer semantics (the
/// register receives the array address) and still runs correctly.
#[test]
fn array_register_constraint_runtime_unchanged() {
    let src = r#"#include <stdio.h>
int main(void) {
    unsigned char a[4] = {0x19, 0x28, 0x37, 0x46};
    unsigned int out = 0;
    __asm__ __volatile__("movzbl (%1), %0" : "=r"(out) : "r"(a));
    printf("out=%u\n", out);
    return 0;
}
"#;
    assert_runtime_matches_clang("reg-array", src);
}

/// C1C-17: the verified IR records the array type on the input operand (not
/// the decayed pointer type).
#[test]
fn array_memory_input_ir_operand_has_array_type() {
    let src = r#"int main(void) {
    unsigned char a[4] = {1, 2, 3, 4};
    unsigned int out = 0;
    __asm__ __volatile__("movzbl %1, %0" : "=r"(out) : "m"(a));
    return (int)out;
}
"#;
    let p = TempProject::new("ir-type", src);
    p.write(
        "project.json",
        r#"{"language_profile":"c11-native/0.5","target":"utiny-vm64-v2","files":["tu.c"],"stdlib":false}"#,
    );
    let input = ProjectInput::from_manifest_file(p.path().join("project.json")).expect("manifest");
    let built = Session::new().build(&input).expect("IR build must succeed");
    let program = match &built.program {
        CompiledProgram::V2(v) => v.program(),
        _ => panic!("expected V2"),
    };
    let mut input_ty = None;
    let mut found_asm = false;
    for f in program
        .functions
        .iter()
        .chain(program.lazy_functions.values())
    {
        for block in &f.blocks {
            for inst in &block.instructions {
                if let InstructionV2::AsmAt { operands, .. } = inst {
                    found_asm = true;
                    for op in operands {
                        if !op.is_output && op.constraint == "m" {
                            input_ty = Some(op.ty);
                        }
                    }
                }
            }
        }
    }
    assert!(found_asm, "IR must carry an AsmAt instruction");
    let ty = input_ty.expect("IR must carry the array m input operand");
    match program.type_table.get(ty) {
        Some(TypeKind::Array { elem, len: 4 }) => assert!(
            matches!(
                program.type_table.get(*elem),
                Some(TypeKind::Int {
                    width: IntWidth::I8,
                    signed: false
                })
            ),
            "array element must be unsigned char"
        ),
        other => panic!("asm input operand type must be an array[4], got {other:?}"),
    }
}

/// C1C-18: `utiny run` still refuses the opaque asm instruction (`E-VM-ASM`).
#[test]
fn array_memory_input_still_refused_by_vm_run() {
    let src = r#"int main(void) {
    unsigned char a[4] = {1, 2, 3, 4};
    unsigned int out = 0;
    __asm__ __volatile__("movzbl %1, %0" : "=r"(out) : "m"(a));
    return (int)out;
}
"#;
    let p = TempProject::new("vm-run", src);
    p.write(
        "project.json",
        r#"{"language_profile":"c11-native/0.5","target":"utiny-vm64-v2","files":["tu.c"],"stdlib":false}"#,
    );
    let build = Command::new(utiny_bin())
        .current_dir(p.path())
        .args([
            "build",
            "--manifest",
            "project.json",
            "--out",
            "vm.utir",
            "--cache-dir",
            "cache",
            "--error-format",
            "short",
        ])
        .output()
        .expect("spawn utiny build");
    assert!(
        build.status.success(),
        "VM build must accept the array m asm: {}",
        combined(&build)
    );
    assert!(
        p.path().join("vm.utir").exists(),
        "VM build must publish utir"
    );
    let run = Command::new(utiny_bin())
        .current_dir(p.path())
        .args(["run", "--artifact", "vm.utir", "--error-format", "short"])
        .output()
        .expect("spawn utiny run");
    assert!(!run.status.success(), "VM run must refuse asm");
    assert!(
        combined(&run).contains("E-VM-ASM"),
        "expected E-VM-ASM, got: {}",
        combined(&run)
    );
}

/// C1C-19: entry-less `--emit obj` publishes an ELF object, and `--jobs 4`
/// matches `--full --jobs 1` byte for byte.
#[test]
fn array_memory_input_entryless_object_and_jobs_parity() {
    let src = r#"unsigned int read_first(void)
{
    unsigned char a[4] = {0x11, 0x22, 0x33, 0x44};
    unsigned int out = 0;
    __asm__ __volatile__("movzbl %1, %0" : "=r"(out) : "m"(a));
    return out;
}
"#;
    let p = TempProject::new("obj-parity", src);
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
        "entry-less --emit obj must succeed: {}",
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
}

// ============================================================================
// r19-c1f: a local array that shadows a same-named file-scope unsized extern
// keeps its local storage for `"m"` operands and `sizeof`; only the visible
// file-scope `extern T name[]` placeholder is sizeless. Test IDs C1F-01..04.
// ============================================================================

/// C1F-01: a local array shadows the same-named `extern char buf[]`; `"m"(buf)`
/// denotes the 4-byte local storage and matches the clang reference under
/// both `--safety-checks off` and `on`.
#[test]
fn c1f_01_local_array_shadowing_unsized_extern_is_accepted_and_matches_clang() {
    let src = r#"#include <stdio.h>
extern char buf[];
int read_local(void) {
    char buf[4] = {1, 2, 3, 4};
    unsigned int out = 0;
    __asm__ __volatile__("movzbl %1, %0" : "=r"(out) : "m"(buf));
    return out;
}
int main(void) {
    printf("%u\n", read_local());
    return 0;
}
"#;
    assert_runtime_matches_clang("shadow-extern", src);
}

/// C1F-02: the file-scope unsized extern itself stays rejected with no object.
#[test]
fn c1f_02_file_scope_unsized_extern_memory_operand_still_rejected() {
    let src = "extern char buf[];\nunsigned int read_global(void)\n{\n    unsigned int out = 0;\n    __asm__ __volatile__(\"movzbl %1, %0\" : \"=r\"(out) : \"m\"(buf));\n    return out;\n}\n";
    expect_rejected("fs-extern-m", src, "E-LIR-UNSUPPORTED-TYPE");
}

/// C1F-03: `sizeof` of a local length-1 array that shadows an unsized extern
/// is the local array's size (1), not the sizeless-extern rejection.
#[test]
fn c1f_03_sizeof_local_array_shadowing_unsized_extern_matches_clang() {
    let src = r#"#include <stdio.h>
extern char buf[];
int main(void) {
    char buf[1] = {7};
    printf("%d %u\n", (int)sizeof(buf), (unsigned)(unsigned char)buf[0]);
    return 0;
}
"#;
    assert_runtime_matches_clang("sizeof-shadow", src);
}

/// C1F-04: `sizeof` of the file-scope unsized extern placeholder stays
/// rejected as incomplete.
#[test]
fn c1f_04_sizeof_file_scope_unsized_extern_still_rejected() {
    let src = "extern char buf[];\nunsigned long buf_size(void)\n{\n    return sizeof(buf);\n}\n";
    expect_rejected("sizeof-fs-extern", src, "E-TYPE-INCOMPLETE");
}

// ============================================================================
// r19-c1h: a block-scope `static` local array shadowing a file-scope unsized
// extern is not the file-scope placeholder; only the innermost visible
// file-scope binding is sizeless. Test IDs C1H-20..23.
// ============================================================================

/// C1H-20: a function-body `static char buf[4]` shadows `extern char buf[]`;
/// `"m"(buf)` addresses the static local storage and matches clang under both
/// `--safety-checks off` and `on`.
#[test]
fn c1h_20_static_local_array_shadowing_unsized_extern_m_input_matches_clang() {
    let src = r#"#include <stdio.h>
extern char buf[];
int read_static_local(void) {
    static char buf[4] = {1, 2, 3, 4};
    unsigned int out = 0;
    __asm__ __volatile__("movzbl %1, %0" : "=r"(out) : "m"(buf));
    return out;
}
int main(void) {
    printf("%u\n", read_static_local());
    return 0;
}
"#;
    assert_runtime_matches_clang("static-shadow-m", src);
}

/// C1H-21: `sizeof` of a function-body static local length-1 and length-4
/// array shadowing `extern char buf[]` is the local array's size, matching
/// clang.
#[test]
fn c1h_21_sizeof_static_local_array_shadowing_unsized_extern_matches_clang() {
    let shapes = [
        (
            "sizeof-static-shadow-1",
            r#"#include <stdio.h>
extern char buf[];
int main(void) {
    static char buf[1] = {7};
    printf("%zu %u\n", sizeof(buf), (unsigned)(unsigned char)buf[0]);
    return 0;
}
"#,
        ),
        (
            "sizeof-static-shadow-4",
            r#"#include <stdio.h>
extern char buf[];
int main(void) {
    static char buf[4] = {7, 8, 9, 10};
    printf("%zu %u\n", sizeof(buf), (unsigned)(unsigned char)buf[3]);
    return 0;
}
"#,
        ),
    ];
    for (tag, src) in shapes {
        assert_runtime_matches_clang(tag, src);
    }
}

/// C1H-22: the file-scope unsized extern itself stays rejected for both `m`
/// operands and `sizeof`, publishing no object.
#[test]
fn c1h_22_file_scope_unsized_extern_still_rejected() {
    let m_src = "extern char buf[];\nunsigned int read_global(void)\n{\n    unsigned int out = 0;\n    __asm__ __volatile__(\"movzbl %1, %0\" : \"=r\"(out) : \"m\"(buf));\n    return out;\n}\n";
    expect_rejected("c1h-fs-m", m_src, "E-LIR-UNSUPPORTED-TYPE");
    let sz_src =
        "extern char buf[];\nunsigned long buf_size(void)\n{\n    return sizeof(buf);\n}\n";
    expect_rejected("c1h-fs-sizeof", sz_src, "E-TYPE-INCOMPLETE");
}

/// C1H-23: the same binding check scopes the array-bounds check: a constant
/// out-of-bounds index into a function-body static local array shadowing an
/// unsized extern is rejected like any complete local array.
#[test]
fn c1h_23_static_local_shadow_array_bounds_still_checked() {
    let read_src = "extern char buf[];\nint main(void)\n{\n    static char buf[1] = {7};\n    return buf[3];\n}\n";
    expect_rejected("c1h-oob-read", read_src, "E-CHECK-ARRAY-BOUNDS");
    let write_src = "extern char buf[];\nint main(void)\n{\n    static char buf[1] = {7};\n    buf[3] = 1;\n    return 0;\n}\n";
    expect_rejected("c1h-oob-write", write_src, "E-CHECK-ARRAY-BOUNDS");
}
