//! K-13a kernel C syntax wave 1 (RP3-L gap refinement, 2026-12-18): the four
//! first-wave constructs that block the most in-baseline linux-7.3.8
//! translation units.
//!
//! 1. GNU `__attribute__((...))` at any declarator position (F03/F05/F49);
//! 2. zero-length array declarators `char (*p)[0]` (F42/F34, kfifo.h);
//! 3. empty anonymous `union { };` in the GNU dialect (F16, mm/slab.h);
//! 4. quoted includes of sibling `.c` source files (F18, mm/percpu.c).
//!
//! Layout expectations were measured with host gcc/clang (`-std=gnu11`,
//! x86_64): `sizeof(*p) == 0` for `char (*p)[0]`, an empty struct/union is
//! size 0 / align 1, the packed F05 outer struct is 10 bytes, and the F34
//! kfifo struct is 24 bytes.

use std::fs;
use std::path::PathBuf;

use utiny_compiler::{BuildOutcome, CompiledProgram, ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("utiny-c-syntax-wave1-{tag}-{}", std::process::id()));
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

fn build_files(p: &TempProject, profile: &str, main: &str) -> Result<BuildOutcome, String> {
    p.write("main.c", main);
    // The manifest lists only main.c: sibling files reached through quoted
    // includes are intentionally NOT module files (the F18/F19 semantics).
    let manifest = format!(
        "{{\"language_profile\":\"{profile}\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":true}}"
    );
    p.write("project.json", &manifest);
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    Session::new().build(&input).map_err(|e| format!("{e:?}"))
}

fn build(p: &TempProject, profile: &str, src: &str) -> Result<BuildOutcome, String> {
    build_files(p, profile, src)
}

fn expect_build(p: &TempProject, profile: &str, src: &str) -> BuildOutcome {
    build(p, profile, src).unwrap_or_else(|e| panic!("translation unit must build: {e}"))
}

fn expect_err(p: &TempProject, profile: &str, src: &str, needle: &str) {
    let err = build(p, profile, src)
        .err()
        .unwrap_or_else(|| panic!("expected a diagnostic containing {needle}, got success"));
    assert!(
        err.contains(needle),
        "diagnostic must mention {needle}, got: {err}"
    );
}

fn run_expect_stdout(p: &TempProject, main: &str, expected: &str) {
    let outcome = expect_build(p, "c11-native/0.5", main);
    let CompiledProgram::V2(verified) = outcome.program else {
        panic!("expected a V2 program");
    };
    let exec = utiny_compiler::ir::v2::vm::execute_v2_with_output(
        &verified,
        utiny_compiler::ir::v2::vm::RunLimitsV2::default(),
    )
    .expect("VM must run");
    let stdout = String::from_utf8(exec.stdout).expect("stdout must be utf-8");
    assert_eq!(stdout, expected);
}

// ============================================================================
// Fix 1: GNU attributes at any declarator position.
// ============================================================================

/// F03 (fs/mount.h:71 shape): attribute between two pointer stars of a
/// file-scope declaration.
#[test]
fn attr_between_pointer_stars_global() {
    let p = TempProject::new("f03");
    let src = [
        "struct s { int x; };",
        "struct s * __attribute__((aligned(1))) *p;",
        "int main(void) { struct s v; struct s *q = &v; p = &q; return 0; }",
    ]
    .join("\n");
    expect_build(&p, "c11-native/0.5", &src);
}

/// Same position inside a struct member (declarator after two stars).
#[test]
fn attr_between_pointer_stars_member() {
    let p = TempProject::new("f03m");
    let src = [
        "struct s { int x; };",
        "struct w { struct s * __attribute__((aligned(1))) *link; };",
        "int main(void) { struct w v; v.link = 0; return 0; }",
    ]
    .join("\n");
    expect_build(&p, "c11-native/0.5", &src);
}

/// F05 (compiler_attributes.h idiom): attribute after the `struct` keyword
/// before the tag.
#[test]
fn attr_after_struct_keyword() {
    let p = TempProject::new("f05kw");
    let src = [
        "struct __attribute__((packed)) inner { char a; int b; };",
        "int main(void) { struct inner v; v.a = 1; v.b = 2; return v.a + v.b == 3 ? 0 : 1; }",
    ]
    .join("\n");
    expect_build(&p, "c11-native/0.5", &src);
}

/// F05 verbatim: keyword attribute, member-position declarator, trailing
/// `}` attribute on the nested body and on the outer definition. The packed
/// layout matches host gcc (outer = 10 bytes).
#[test]
fn attr_nested_brace_positions_layout() {
    let p = TempProject::new("f05full");
    let src = [
        "#include <stdio.h>",
        "struct outer {",
        "\tstruct __attribute__((packed)) inner { char a; int b; } __attribute__((packed)) inner;",
        "\tchar c;",
        "\tint d;",
        "} __attribute__((packed));",
        "int main(void) { printf(\"%d\\n\", sizeof(struct outer) == 10 ? 7 : 1); return 0; }",
    ]
    .join("\n");
    run_expect_stdout(&p, &src, "7\n");
}

/// Attribute in an abstract parameter declarator (`int (*)(void)` family).
#[test]
fn attr_on_abstract_param_declarator() {
    let p = TempProject::new("f03abs");
    let src = [
        "int f(int (* __attribute__((may_alias)))(void));",
        "int main(void) { return 0; }",
    ]
    .join("\n");
    expect_build(&p, "c11-native/0.5", &src);
}

/// F49 (mm/percpu.c shape): the kernel `__percpu_qual` macro chain leaves a
/// reserved ident between the specifier and the pointer declarator.
#[test]
fn reserved_gap_ident_before_pointer() {
    let p = TempProject::new("f49");
    let src = [
        "typedef unsigned int u32;",
        "typedef u32 note_buf_t[4];",
        "#define __percpu __percpu_qual __attribute__((btf_type_tag(\"percpu\")))",
        "extern note_buf_t __percpu *crash_notes;",
        "int main(void) { return 0; }",
    ]
    .join("\n");
    expect_build(&p, "c11-native/0.5", &src);
}

/// Declarator-tail attributes keep working (regression lock: kernel
/// `__read_mostly` idiom).
#[test]
fn attr_trailing_declarator_lock() {
    let p = TempProject::new("tail");
    let src = [
        "int debug_locks __attribute__((aligned(4)));",
        "extern int quiet __attribute__((weak));",
        "int main(void) { debug_locks = 1; return quiet == 0 ? 0 : 1; }",
    ]
    .join("\n");
    expect_build(&p, "c11-native/0.5", &src);
}

/// An attribute argument list must still be balanced: unterminated
/// `__attribute__((` keeps the existing syntax diagnostic.
#[test]
fn unterminated_attr_still_rejected() {
    let p = TempProject::new("unterm");
    let src = "int g __attribute__((aligned(4);\nint main(void) { return 0; }";
    expect_err(&p, "c11-native/0.5", &src, "E-C11-SYNTAX");
}

// ============================================================================
// Fix 2: zero-length array declarators.
// ============================================================================

/// `char (*p)[0]` as a local: `sizeof(*p) == 0` matches host gcc/clang.
#[test]
fn zero_len_ptr_to_array_local() {
    let p = TempProject::new("z0loc");
    let src = [
        "#include <stdio.h>",
        "int main(void) {",
        "\tchar (*p)[0];",
        "\tprintf(\"%d\\n\", sizeof(*p) == 0 ? 7 : 1);",
        "\treturn 0;",
        "}",
    ]
    .join("\n");
    run_expect_stdout(&p, &src, "7\n");
}

/// F42 (kfifo.h:86 shape): pointer-to-zero-length-array struct member.
#[test]
fn zero_len_ptr_member() {
    let p = TempProject::new("f42");
    let src = [
        "#include <stdio.h>",
        "struct a { char (*r)[0]; };",
        "int main(void) { struct a v; printf(\"%d\\n\", sizeof(*v.r) == 0 ? 7 : 1); return 0; }",
    ]
    .join("\n");
    run_expect_stdout(&p, &src, "7\n");
}

/// F34 verbatim (include/linux/kfifo.h): anonymous union mixing a pointer to
/// zero-length array with regular members; host gcc reports 24 bytes.
#[test]
fn kfifo_zero_len_mix_layout() {
    let p = TempProject::new("f34");
    let src = [
        "#include <stdio.h>",
        "struct __kfifo { unsigned int in; unsigned int out; unsigned int mask; unsigned int esize; void *data; };",
        "struct kfifo { union { struct __kfifo kfifo; unsigned char *type; const unsigned char *const_type; char (*rectype)[0]; void *ptr; void const *ptr_const; }; unsigned char buf[0]; };",
        "int main(void) { printf(\"%d\\n\", sizeof(struct kfifo) == 24 ? 7 : 1); return 0; }",
    ]
    .join("\n");
    run_expect_stdout(&p, &src, "7\n");
}

/// Zero-length array declarator at file scope.
#[test]
fn zero_len_ptr_to_array_global() {
    let p = TempProject::new("z0glob");
    let src = [
        "#include <stdio.h>",
        "char (*g)[0];",
        "int main(void) { printf(\"%d\\n\", sizeof(*g) == 0 ? 7 : 1); return 0; }",
    ]
    .join("\n");
    run_expect_stdout(&p, &src, "7\n");
}

/// Zero-length array behind a typedef alias, both as the aliased array and
/// as a pointer-to-array typedef (kfifo typedef shapes): the `[0]` length
/// must survive alias expansion in every declarator position.
#[test]
fn zero_len_array_typedef_alias() {
    let p = TempProject::new("z0td");
    let src = [
        "#include <stdio.h>",
        "typedef char t0_ty[0];",
        "typedef char (*t0_ptr)[0];",
        "int main(void) {",
        "\tt0_ty *p;",
        "\tt0_ptr q;",
        "\tprintf(\"%d\\n\", sizeof(*p) == 0 && sizeof(*q) == 0 ? 7 : 1);",
        "\treturn 0;",
        "}",
    ]
    .join("\n");
    run_expect_stdout(&p, &src, "7\n");
}

/// Negative and non-constant lengths keep their existing diagnostics
/// (regression lock).
#[test]
fn negative_array_length_still_rejected() {
    let p = TempProject::new("neg");
    expect_err(
        &p,
        "c11-native/0.5",
        "int main(void) { int a[-1]; return 0; }",
        "E-TYPE-ARRAY-LENGTH",
    );
}

#[test]
fn nonconst_array_length_still_rejected() {
    let p = TempProject::new("nc");
    expect_err(
        &p,
        "c11-native/0.5",
        "int main(void) { int a[N]; return 0; }",
        "E-C11-DECLARATION",
    );
}

/// Strict C11 profiles keep rejecting `[0]` lengths through the new
/// pointer-to-array path (regression lock).
#[test]
fn strict_profile_still_rejects_zero_length() {
    let p = TempProject::new("strict0");
    expect_err(
        &p,
        "c11/0.3",
        "int main(void) { char (*p)[0]; return 0; }",
        "E-TYPE-ARRAY-LENGTH",
    );
}

// ============================================================================
// Fix 3: empty anonymous unions in the GNU dialect.
// ============================================================================

/// F16 (mm/slab.h:616 shape): CONFIG-off residual `union { };`.
#[test]
fn empty_anon_union_native() {
    let p = TempProject::new("f16");
    let src = [
        "struct slabobj_ext { union { }; };",
        "int main(void) { return 0; }",
    ]
    .join("\n");
    expect_build(&p, "c11-native/0.5", &src);
}

/// Empty union layout matches host gcc: `union E` and a struct containing
/// only that union are 0 bytes.
#[test]
fn empty_union_layout_matches_gcc() {
    let p = TempProject::new("f16sz");
    let src = [
        "#include <stdio.h>",
        "union E { };",
        "struct Wrap { union E u; };",
        "int main(void) { printf(\"%d\\n\", sizeof(union E) == 0 && sizeof(struct Wrap) == 0 ? 7 : 1); return 0; }",
    ]
    .join("\n");
    run_expect_stdout(&p, &src, "7\n");
}

/// Strict C11 profiles keep `E-TYPE-EMPTY-STRUCT` (regression lock).
#[test]
fn strict_profiles_keep_empty_union_error() {
    for profile in ["c11/0.2", "c11/0.3"] {
        let tag = format!("strict-{}", profile.replace('/', ""));
        let p = TempProject::new(&tag);
        p.write("main.c", "struct slabobj_ext { union { }; };");
        let manifest = format!(
            "{{\"language_profile\":\"{profile}\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"]}}"
        );
        p.write("project.json", &manifest);
        let input =
            ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
        let err = Session::new()
            .build(&input)
            .err()
            .map(|e| format!("{e:?}"))
            .unwrap_or_else(|| panic!("expected E-TYPE-EMPTY-STRUCT for {profile}, got success"));
        assert!(err.contains("E-TYPE-EMPTY-STRUCT"), "{profile}: {err}");
    }
}

// ============================================================================
// Fix 4: quoted includes of sibling source files.
// ============================================================================

/// F18 (mm/percpu.c:1576 shape): `#include "sib.c"` pulls in the sibling's
/// macros and functions; the sibling is not a manifest module file.
#[test]
fn quoted_include_c_sibling() {
    let p = TempProject::new("f18");
    let main = [
        "#include \"sib.c\"",
        "#include <stdio.h>",
        "int main(void) { pad(); printf(\"%d\\n\", Q == 7 ? 7 : 1); return 0; }",
    ]
    .join("\n");
    let sib = "#define Q 7\nstatic int pad(void) { return 0; }\n";
    p.write("sib.c", sib);
    run_expect_stdout(&p, &main, "7\n");
}

/// Control: quoted sibling `.h` includes keep working.
#[test]
fn quoted_include_h_sibling_control() {
    let p = TempProject::new("f19");
    let main = [
        "#include \"sibh.h\"",
        "#include <stdio.h>",
        "int main(void) { printf(\"%d\\n\", Q == 7 ? 7 : 1); return 0; }",
    ]
    .join("\n");
    let sibh = "#define Q 7\n";
    p.write("sibh.h", sibh);
    run_expect_stdout(&p, &main, "7\n");
}

/// Angle includes of a `.c` outside every include dir keep failing
/// (regression lock for the quoted-form-only relaxation).
#[test]
fn angled_c_include_outside_include_dirs_rejected() {
    let p = TempProject::new("f18a");
    let main = ["#include <sib.c>", "int main(void) { return Q; }"].join("\n");
    let sib = "#define Q 7\n";
    p.write("sib.c", sib);
    expect_err(&p, "c11-native/0.5", &main, "E-PP-INCLUDE-NOT-FOUND");
}
