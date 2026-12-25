//! r18-c28: string-literal initialization of a character array member
//! carrying a `C11Type::Aligned` wrapper.
//!
//! Kernel shape (RP10, `init/version.c` `BUILD_SALT` through
//! `include/linux/elfnote.h`):
//! `unsigned char _name[sizeof("Linux")] __attribute__((aligned(4)));`
//! initialized from the string literal `"Linux"`. `lower_init_tree` matches
//! the aggregate shape through `strip_aligned()`, but `lower_initializer`
//! only recognized a bare `C11Type::Array`, so the aligned array fell into
//! the generic expression conversion and failed with `E-TYPE-ASSIGN`.
//!
//! Strict TDD (R2): the aligned character-array shapes FAIL with
//! `E-TYPE-ASSIGN` before the fix; the plain array regression and the
//! non-character array guard stay green before and after.

mod common;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, VmValue, execute_v2_with_output};
use utiny_compiler::{CompiledProgram, ProjectInput, Session};

use common::lir_testkit::TempProject;

const NATIVE: &str = "c11-native/0.5";

fn manifest_in(p: &TempProject, src: &str) -> ProjectInput {
    p.write("main.c", src);
    p.write(
        "project.json",
        &format!(
            "{{\"language_profile\":\"{NATIVE}\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":true}}"
        ),
    );
    ProjectInput::from_manifest_file(p.path().join("project.json")).expect("load manifest")
}

fn assert_check_ok(name: &str, src: &str) {
    let p = TempProject::new(name);
    let res = Session::new().check(&manifest_in(&p, src));
    assert!(res.ok, "{name}: check must pass: {:#?}", res.diagnostics);
}

fn vm_exit(name: &str, src: &str) -> i32 {
    let p = TempProject::new(name);
    let outcome = Session::new()
        .build(&manifest_in(&p, src))
        .unwrap_or_else(|e| {
            panic!(
                "{name}: must build:\n{}",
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

/// Aligned field attribute, aligned array typedef and plain char array in
/// one translation unit; initialized globally and at block scope.
const ALIGNED_STRING_ARRAY_MATRIX: &str = "\
typedef unsigned char note_name_t[6] __attribute__((aligned(4)));\n\
struct plain { char name[6]; unsigned char tail[4]; };\n\
struct aligned_attr {\n\
\tunsigned char name[6] __attribute__((aligned(4)));\n\
\tunsigned char tail[4];\n\
};\n\
struct aligned_typedef {\n\
\tnote_name_t name;\n\
\tunsigned char tail[4];\n\
};\n\
static const struct plain p0 = { \"Linux\", \"abc\" };\n\
static const struct aligned_attr a0 = { \"Linux\", \"abc\" };\n\
static struct aligned_typedef a1 = { \"abc\", \"xyz\" };\n\
int check_globals(void)\n\
{\n\
\tconst struct plain *pp = &p0;\n\
\tconst struct aligned_attr *pa = &a0;\n\
\tconst struct aligned_typedef *pt = &a1;\n\
\tif (pp->name[0] != 'L' || pp->name[5] != 0 || pp->tail[2] != 'c')\n\
\t\treturn 1;\n\
\tif (pa->name[0] != 'L' || pa->name[5] != 0 || pa->tail[2] != 'c')\n\
\t\treturn 2;\n\
\tif (pt->name[0] != 'a' || pt->name[3] != 0 || pt->tail[1] != 'y')\n\
\t\treturn 3;\n\
\treturn 0;\n\
}\n\
int main(void)\n\
{\n\
\tstruct aligned_attr ls = { \"Linux\", \"abc\" };\n\
\tstruct aligned_typedef lt = { \"abc\", \"xyz\" };\n\
\tconst struct aligned_attr *pl = &ls;\n\
\tconst struct aligned_typedef *plt = &lt;\n\
\tif (pl->name[4] != 'x' || pl->name[5] != 0 || pl->tail[0] != 'a')\n\
\t\treturn 4;\n\
\tif (plt->name[3] != 0 || plt->tail[1] != 'y')\n\
\t\treturn 6;\n\
\treturn check_globals();\n\
}\n";

/// Exact `include/linux/elfnote.h` field shape as expanded in
/// `init/version.c` (`BUILD_SALT`).
const ELFNOTE_SHAPE: &str = "\
typedef unsigned int Elf32_Word;\n\
struct elf32_note {\n\
\tElf32_Word n_namesz;\n\
\tElf32_Word n_descsz;\n\
\tElf32_Word n_type;\n\
};\n\
static const struct {\n\
\tstruct elf32_note _nhdr;\n\
\tunsigned char _name[sizeof(\"Linux\")] __attribute__((aligned(sizeof(Elf32_Word))));\n\
\tunsigned char _desc[4] __attribute__((aligned(sizeof(Elf32_Word))));\n\
} note __attribute__((used)) = {\n\
\t{ (Elf32_Word)sizeof(\"Linux\"), (Elf32_Word)sizeof(\"abc\"), 1 },\n\
\t\"Linux\",\n\
\t\"abc\",\n\
};\n\
int note_name_len(void) { return note._nhdr.n_namesz; }\n";

/// TEST-C-ALIGNED-STRING-ARRAY-01: aligned struct field, aligned array
/// typedef and plain char array accept string literals at file and block
/// scope, and the initialized bytes match on the VM.
#[test]
fn aligned_string_array_struct_field_builds_and_runs_on_vm() {
    assert_eq!(
        vm_exit("aligned-string-array-vm", ALIGNED_STRING_ARRAY_MATRIX),
        0,
        "VM: nonzero marks wrong initialized bytes"
    );
}

#[test]
fn aligned_string_array_struct_field_passes_check() {
    assert_check_ok("aligned-string-array-check", ALIGNED_STRING_ARRAY_MATRIX);
}

/// TEST-C-ALIGNED-STRING-ARRAY-02: kernel `ELFNOTE` field shape passes check.
#[test]
fn elfnote_aligned_name_array_passes_check() {
    assert_check_ok("elfnote-aligned-name-check", ELFNOTE_SHAPE);
}

/// Guard: a non-character aligned array member still rejects string-literal
/// initialization with `E-TYPE-ASSIGN`.
#[test]
fn aligned_non_char_array_rejects_string_literal() {
    let p = TempProject::new("aligned-non-char-array-guard");
    let res = Session::new().check(&manifest_in(
        &p,
        "struct Bad { unsigned int name[6] __attribute__((aligned(4))); };\n\
         static const struct Bad bad = { \"Linux\" };\n",
    ));
    assert!(!res.ok, "non-char aligned array must stay rejected");
    assert!(
        res.diagnostics
            .iter()
            .any(|d| { d.code == "E-TYPE-ASSIGN" && d.message.contains("cannot convert char*") }),
        "expected E-TYPE-ASSIGN char* conversion error, got {:#?}",
        res.diagnostics
    );
}
