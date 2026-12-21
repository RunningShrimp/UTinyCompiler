//! r18-c51: static initialization of C structures whose last member is a
//! flexible array (ISO C11 6.7.2.1p18) and dot-access to that member.
//!
//! Kernel shapes covered: `struct font_data` (`lib/fonts/font_8x8.c`,
//! `font_8x16.c`), `struct pid` (`kernel/pid.c`, element struct with a
//! pointer field initialized from another file-scope global) and
//! `struct mm_struct` (`mm/init-mm.c`, trailing `__aligned` and a GNU
//! `[0 ... N]` range designator). The IR keeps the fixed struct value and a
//! separate tail-array store at the flexible member offset so the backend
//! can render both parts (r18-c52).

mod common;

use utiny_compiler::{CompiledProgram, ProjectInput, Session};
use utiny_ir::v2::types::{IntWidth, TypeKind};
use utiny_ir::v2::{InstructionV2, ProgramIrV2};

use common::lir_testkit::TempProject;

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

fn diagnostics(tag: &str, src: &str) -> (bool, Vec<String>) {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let out = Session::new().check(&manifest_in(&p));
    let msgs = out
        .diagnostics
        .iter()
        .map(|d| format!("[{}] {}", d.code, d.message))
        .collect();
    (out.ok, msgs)
}

fn check_clean(tag: &str, src: &str) {
    let (ok, msgs) = diagnostics(tag, src);
    assert!(ok, "{tag}: check must accept the TU, got: {msgs:?}");
}

fn check_rejected(tag: &str, src: &str, code: &str, needle: &str) {
    let (ok, msgs) = diagnostics(tag, src);
    assert!(!ok, "{tag}: check must reject the TU");
    assert!(
        msgs.iter()
            .any(|d| d.starts_with(&format!("[{code}]")) && d.contains(needle)),
        "{tag}: expected [{code}] mentioning {needle:?}, got: {msgs:?}"
    );
}

const FONT_SHAPE: &str = r#"
#define __packed __attribute__((packed))
struct F {
    unsigned int extra[4];
    unsigned char data[];
} __packed;
static const struct F f = { { 0, 0, 3, 0 }, { 1, 2, 3 } };
const unsigned char *p = f.data;
struct Desc { const unsigned char *data; int x; };
static const struct Desc d = { .data = f.data, .x = 2 };
static void takes(const unsigned char *bytes) { (void)bytes; }
int local_field(void)
{
    struct F lf;
    lf.extra[0] = 7;
    return (int)lf.data[0] + (int)lf.extra[0];
}
int main(void)
{
    const struct F *pf = &f;
    takes(f.data);
    return (int)(p[0] + d.data[1] + f.data[2] + pf->data[0]) + local_field();
}
"#;

#[test]
fn font_shape_positional_flex_init_and_dot_decay_checks_clean() {
    check_clean("flex-font-shape", FONT_SHAPE);
}

#[test]
fn typedef_const_flex_member_pointer_keeps_pointee_const() {
    let src = r#"
typedef const unsigned char font_data_t;
struct F { unsigned int extra[4]; font_data_t data[]; };
static const struct F f = { { 0, 0, 3, 0 }, { 1, 2, 3 } };
struct D { font_data_t *data; };
static const struct D d = { .data = f.data };
const unsigned char *p = f.data;
int main(void) { return (int)(d.data[0] + p[1]); }
"#;
    check_clean("flex-typedef-const", src);
}

#[test]
fn ir_keeps_flex_tail_metadata_and_store() {
    let src = r#"
struct F { unsigned int extra[4]; unsigned char data[]; } __attribute__((packed));
static const struct F f = { { 0, 0, 3, 0 }, { 1, 2, 3 } };
int main(void) { return f.data[1]; }
"#;
    let p = TempProject::new("flex-ir-tail");
    p.write("main.c", src);
    let built = Session::new()
        .build(&manifest_in(&p))
        .unwrap_or_else(|e| panic!("build failed: {:?}", e.diagnostics));
    let program: ProgramIrV2 = match built.program {
        CompiledProgram::V2(v) => v.program().clone(),
        CompiledProgram::V1(_) => panic!("expected IR v2"),
    };
    let table = &program.type_table;
    let flex = table.entries().iter().find_map(|kind| match kind {
        TypeKind::Struct {
            nominal_id,
            flex_member: Some(flex),
            ..
        } if nominal_id.name == "F" => Some(flex),
        _ => None,
    });
    let flex = flex.expect("struct F must carry flexible-array metadata in the IR");
    assert_eq!(flex.name, "data");
    assert_eq!(flex.byte_offset, 16);
    assert_eq!(flex.align, 1);
    assert!(matches!(
        table.get(flex.elem),
        Some(TypeKind::Int {
            width: IntWidth::I8,
            signed: false
        })
    ));
    let insts = program
        .functions
        .iter()
        .flat_map(|f| f.blocks.iter())
        .flat_map(|b| b.instructions.iter());
    let mut tail_array = false;
    let mut tail_store = false;
    for inst in insts {
        match inst {
            InstructionV2::MakeArray { ty, len: 3 } => {
                tail_array |= matches!(
                    table.get(*ty),
                    Some(TypeKind::Array { elem, len: 3 })
                        if matches!(
                            table.get(*elem),
                            Some(TypeKind::Int {
                                width: IntWidth::I8,
                                signed: false
                            })
                        )
                );
            }
            InstructionV2::StorePtrAt { ptr_ty, .. } => {
                tail_store |= matches!(
                    table.get(*ptr_ty),
                    Some(TypeKind::Pointer { target, .. })
                        if matches!(table.get(*target), Some(TypeKind::Array { len: 3, .. }))
                );
            }
            _ => {}
        }
    }
    assert!(tail_array, "IR must retain the flex tail MakeArray(len=3)");
    assert!(tail_store, "IR must retain the flex tail StorePtrAt");
}

#[test]
fn font_shape_string_literal_tail_checks_clean() {
    let src = r#"
struct S { int n; char text[]; };
static struct S s = { 1, "abc" };
static struct S t = { .text = "xy", .n = 2 };
int main(void) { return s.n + t.n + s.text[0]; }
"#;
    check_clean("flex-string-tail", src);
}

const PID_SHAPE: &str = r#"
struct NS { int id; };
static struct NS ns_global = { 5 };
struct U { int nr; struct NS *ns; };
struct P { int x; struct U numbers[]; };
static struct P p = { 1, .numbers = { { .nr = 0, .ns = &ns_global } } };
static struct P q = { .x = 2, .numbers = { [0] = { .nr = 1 }, [2] = { .nr = 2, .ns = &ns_global } } };
static struct P r = { .numbers[0].nr = 7, .numbers[1].ns = &ns_global, .x = 1 };
static struct P s = { 0, { { .nr = 3, .ns = &ns_global } } };
int main(void)
{
    return p.numbers[0].nr + q.numbers[2].nr + r.numbers[0].nr + s.numbers[0].ns->id;
}
"#;

#[test]
fn pid_shape_flex_designators_and_struct_elements_check_clean() {
    check_clean("flex-pid-shape", PID_SHAPE);
}

const MM_SHAPE: &str = r#"
#define __aligned(x) __attribute__((__aligned__(x)))
struct M {
    int a;
    char flexible_array[] __aligned(__alignof__(unsigned long));
};
static struct M m = { .a = 1, .flexible_array = { [0 ... 31] = 0 } };
_Static_assert(__builtin_offsetof(struct M, flexible_array) == 8, "flex offset");
_Static_assert(sizeof(struct M) == 8, "fixed size unchanged");
int main(void) { return m.a; }
"#;

#[test]
fn mm_shape_aligned_flex_range_designator_checks_clean() {
    check_clean("flex-mm-shape", MM_SHAPE);
}

#[test]
fn too_many_positional_initializers_after_flex_is_rejected() {
    let src = r#"
struct F { unsigned int extra[4]; unsigned char data[]; };
static const struct F f = { { 0, 0, 3, 0 }, { 1, 2, 3 }, 4 };
int main(void) { return 0; }
"#;
    check_rejected(
        "flex-too-many",
        src,
        "E-TYPE-STRUCT-INIT",
        "too many initializers for struct F",
    );
}

#[test]
fn unknown_designator_with_flex_present_keeps_unknown_field_error() {
    let src = r#"
struct F { unsigned int extra[4]; unsigned char data[]; };
static const struct F f = { .bogus = 1 };
int main(void) { return 0; }
"#;
    check_rejected(
        "flex-unknown-field",
        src,
        "E-TYPE-UNKNOWN-FIELD",
        "struct F has no field bogus",
    );
}

#[test]
fn local_flex_initializer_is_rejected_explicitly() {
    let src = r#"
struct F { unsigned int extra[4]; unsigned char data[]; };
int main(void)
{
    struct F f = { { 0, 0, 3, 0 }, { 1, 2, 3 } };
    return (int)f.data[0];
}
"#;
    check_rejected(
        "flex-local-init",
        src,
        "E-TYPE-STRUCT-INIT",
        "flexible array member is only supported in file-scope initializers",
    );
}

#[test]
fn oversized_flex_array_initializer_is_rejected() {
    let src = r#"
struct Big { int n; char bytes[]; };
static struct Big b = { .n = 0, .bytes = { [16777216] = 0 } };
int main(void) { return 0; }
"#;
    check_rejected(
        "flex-oversized",
        src,
        "E-IR-AGGREGATE-SIZE",
        "flexible array initializer",
    );
}
