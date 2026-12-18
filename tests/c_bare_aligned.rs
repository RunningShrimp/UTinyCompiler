//! W5-O2 (AC-STD-NATIVE-22): bare `aligned` attribute — GNU semantics: an
//! `aligned` attribute without an argument raises the alignment to the
//! largest useful alignment of the target (x86_64 System V: 16).
//!
//! Kernel source: include/linux/compiler_attributes.h:34
//! `#define __aligned_largest __attribute__((__aligned__))`, entering TUs
//! via include/linux/instrumented.h:66. Both spellings (`__aligned__` and
//! `aligned`) and the empty-parens form `aligned()` must be accepted on
//! struct specifiers (anonymous, tagged, file-scope, sizeof/_Alignof
//! type-name), typedefs, variables and members.
//!
//! Every expected value below was measured on `clang -std=gnu11 -O0 -Wall`
//! (Ubuntu clang 21.1.8, x86_64-pc-linux-gnu) on 2026-12-18 by this card:
//! - `_Alignof(struct { long x; } __attribute__((__aligned__)))` = 16 and
//!   sizeof = 16 (type-name position rounds the record size up);
//! - the plain `aligned` spelling behaves identically;
//! - file-scope `_Alignof(g)` = 16 (struct object) — a 16-aligned object
//!   necessarily satisfies `&g % 16 == 0`, which is what the object tests
//!   pin (utiny does not yet accept `_Alignof(<expression>)`, a pre-existing
//!   gap tracked separately, so the object-position tests assert storage
//!   alignment via the address instead);
//! - `struct s16 { long x; } __attribute__((__aligned__));` has sizeof 16
//!   with the static object 16-aligned;
//! - typedef position only raises `_Alignof`, keeps `sizeof`:
//!   `typedef struct { long x; } Ta __attribute__((aligned));` = 8 / 16 and
//!   `typedef int U __attribute__((__aligned__));` = 4 / 16;
//! - member-level bare aligned
//!   `struct { char c; long x __attribute__((__aligned__)); }` is
//!   32 / 16 / 16 (size / align / offsetof(x));
//! - the kernel `__aligned_largest` mask shape: sizeof 16 → mask 15;
//! - the empty-parens form `aligned()` is accepted like the bare spelling.
//!
//! The VM stdlib `printf` accepts a single variadic argument per call
//! (`E-C11-CALL-TYPE "unsupported variadic printf argument count"` for more,
//! pre-existing platform constraint), so multi-value measurements are printed
//! through consecutive single-argument `printf` calls; each printed value is
//! individually clang-measured.
//!
//! Out of scope (handled by a separate W5 card): a named bit-field as a
//! direct union member stays hard-rejected with `E-TYPE-BITFIELD`.

use std::fs;
use std::path::PathBuf;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, execute_v2_with_output};
use utiny_compiler::{BuildOutcome, CompiledProgram, ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!("utiny-w5o2-{tag}-{}", std::process::id()));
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
    let outcome = build(p, profile, src)
        .unwrap_or_else(|e| panic!("clang accepts this declaration shape, utiny must too: {e}"));
    let verified = match &outcome.program {
        CompiledProgram::V2(v) => v,
        _ => panic!("expected a V2 program"),
    };
    let exec = execute_v2_with_output(verified, RunLimitsV2::default()).expect("VM must run");
    let stdout = String::from_utf8(exec.stdout).expect("stdout must be utf-8");
    assert_eq!(
        stdout, expected,
        "stdout diverges from clang-measured value"
    );
}

/// TEST-C-DECL-01 (A, ww40/ww41): bare `__attribute__((__aligned__))` on an
/// anonymous struct in a sizeof/_Alignof type-name — clang 21.1.8 measured
/// 2026-12-18: align 16, size 16 (type-name position rounds the size up;
/// the two values are printed through two single-argument printfs).
#[test]
fn bare_aligned_on_anon_struct_in_type_name() {
    let p = TempProject::new("tn");
    let src = [
        "#include <stdio.h>",
        "int main(void) {",
        "  printf(\"%d\\n\",",
        "    (int)_Alignof(struct { long x; } __attribute__((__aligned__))));",
        "  printf(\"%d\\n\",",
        "    (int)sizeof(struct { long x; } __attribute__((__aligned__))));",
        "  return 0;",
        "}",
    ]
    .join("\n");
    run_expect_stdout(&p, "c11/0.3", &src, "16\n16\n");
}

/// TEST-C-DECL-02 (A): the plain `aligned` spelling behaves identically
/// (clang 21.1.8 measured 2026-12-18: `_Alignof` = 16; the survey draft of
/// this source missed the closing paren of `printf` — fixed here).
#[test]
fn bare_aligned_plain_spelling_in_type_name() {
    let p = TempProject::new("spell");
    let src = [
        "#include <stdio.h>",
        "int main(void) {",
        "  printf(\"%d\\n\",",
        "    (int)_Alignof(struct { long x; } __attribute__((aligned))));",
        "  return 0;",
        "}",
    ]
    .join("\n");
    run_expect_stdout(&p, "c11/0.3", &src, "16\n");
}

/// TEST-C-DECL-03 (A, ww42): file-scope anonymous struct definition with a
/// trailing bare `__aligned__` and a declarator — clang 21.1.8 measured
/// 2026-12-18: `_Alignof(g)` = 16, so the object must be 16-byte aligned
/// (`&g % 16` = 0; utiny does not yet take `_Alignof` of an expression, so
/// the address pins the storage alignment).
#[test]
fn bare_aligned_file_scope_anonymous_object() {
    let p = TempProject::new("fscope");
    let src = [
        "#include <stdio.h>",
        "struct { long x; } __attribute__((__aligned__)) g;",
        "int main(void) { printf(\"%lu\\n\", (unsigned long)&g % 16); return 0; }",
    ]
    .join("\n");
    run_expect_stdout(&p, "c11/0.3", &src, "0\n");
}

/// TEST-C-DECL-04 (A, ww43): tagged struct with a trailing bare
/// `__aligned__` and no declarator (kernel `struct s16 {...}
/// __attribute__((__aligned__));`) — clang 21.1.8 measured 2026-12-18:
/// sizeof 16 and the static object is 16-aligned
/// (1600 = 16 * 100 + (&g % 16)).
#[test]
fn bare_aligned_tagged_struct_no_declarator() {
    let p = TempProject::new("tagged");
    let src = [
        "#include <stdio.h>",
        "struct s16 { long x; } __attribute__((__aligned__));",
        "static struct s16 g;",
        "int main(void) {",
        "  printf(\"%d\\n\", (int)(sizeof(struct s16) * 100 + (unsigned long)&g % 16));",
        "  return 0;",
        "}",
    ]
    .join("\n");
    run_expect_stdout(&p, "c11/0.3", &src, "1600\n");
}

/// TEST-C-DECL-05 (A): typedef trailing bare `aligned` — the alias carries
/// align 16 while the record size is NOT changed (clang 21.1.8 measured
/// 2026-12-18: sizeof 8, _Alignof 16).
#[test]
fn bare_aligned_on_typedef() {
    let p = TempProject::new("typedef");
    let src = [
        "#include <stdio.h>",
        "typedef struct { long x; } Ta __attribute__((aligned));",
        "int main(void) {",
        "  printf(\"%d\\n\", (int)sizeof(Ta));",
        "  printf(\"%d\\n\", (int)_Alignof(Ta));",
        "  return 0;",
        "}",
    ]
    .join("\n");
    run_expect_stdout(&p, "c11/0.3", &src, "8\n16\n");
}

/// TEST-C-DECL-06 (A): member-level bare `__aligned__` on a field —
/// clang 21.1.8 measured 2026-12-18: layout 32 / 16 / 16 for
/// `struct { char c; long x __attribute__((__aligned__)); }`.
#[test]
fn bare_aligned_on_member_field() {
    let p = TempProject::new("member");
    let src = [
        "#include <stdio.h>",
        "struct S { char c; long x __attribute__((__aligned__)); };",
        "int main(void) {",
        "  printf(\"%d\\n\", (int)sizeof(struct S));",
        "  printf(\"%d\\n\", (int)_Alignof(struct S));",
        "  printf(\"%d\\n\", (int)__builtin_offsetof(struct S, x));",
        "  return 0;",
        "}",
    ]
    .join("\n");
    run_expect_stdout(&p, "c11/0.3", &src, "32\n16\n16\n");
}

/// TEST-C-DECL-07 (A, ww44): the kernel `__aligned_largest` shape —
/// `mask &= sizeof(struct { long x; } __aligned_largest) - 1` gives 15 for
/// size 64 (compiler_attributes.h:34 via instrumented.h:66; clang 21.1.8
/// measured 2026-12-18).
#[test]
fn bare_aligned_largest_kernel_mask_shape() {
    let p = TempProject::new("largest");
    let src = [
        "#define __aligned_largest __attribute__((__aligned__))",
        "#include <stdio.h>",
        "int mask_of(unsigned int size) {",
        "  unsigned int mask = size - 1;",
        "  mask &= sizeof(struct { long x; } __aligned_largest) - 1;",
        "  return (int)mask;",
        "}",
        "int main(void) { printf(\"%d\\n\", mask_of(64)); return 0; }",
    ]
    .join("\n");
    run_expect_stdout(&p, "c11/0.3", &src, "15\n");
}

/// TEST-C-DECL-08 (A): the empty-parens form `__attribute__((aligned()))`
/// is accepted like the bare spelling (clang 21.1.8 measured 2026-12-18:
/// `_Alignof` = 16; the survey draft of this source missed the closing
/// paren of `printf` — fixed here).
#[test]
fn bare_aligned_empty_parens() {
    let p = TempProject::new("emptyp");
    let src = [
        "#include <stdio.h>",
        "int main(void) {",
        "  printf(\"%d\\n\",",
        "    (int)_Alignof(struct { long x; } __attribute__((aligned()))));",
        "  return 0;",
        "}",
    ]
    .join("\n");
    run_expect_stdout(&p, "c11/0.3", &src, "16\n");
}

/// TEST-C-DECL-09 (A): scalar file-scope object with a trailing bare
/// `__aligned__` — clang 21.1.8 measured 2026-12-18: `_Alignof(g)` = 16 and
/// the object address is 16-byte aligned (`&g % 16` = 0; the address pins
/// the storage alignment, see the module note on `_Alignof` of expressions).
#[test]
fn bare_aligned_on_scalar_object() {
    let p = TempProject::new("scalar");
    let src = [
        "#include <stdio.h>",
        "int g __attribute__((__aligned__));",
        "int main(void) {",
        "  printf(\"%lu\\n\", (unsigned long)&g % 16);",
        "  return 0;",
        "}",
    ]
    .join("\n");
    run_expect_stdout(&p, "c11/0.3", &src, "0\n");
}

/// TEST-C-DECL-10 (A): scalar typedef with trailing bare `__aligned__` —
/// clang 21.1.8 measured 2026-12-18: sizeof 4 (unchanged), _Alignof 16.
#[test]
fn bare_aligned_on_scalar_typedef() {
    let p = TempProject::new("stypedef");
    let src = [
        "#include <stdio.h>",
        "typedef int U __attribute__((__aligned__));",
        "int main(void) {",
        "  printf(\"%d\\n\", (int)sizeof(U));",
        "  printf(\"%d\\n\", (int)_Alignof(U));",
        "  return 0;",
        "}",
    ]
    .join("\n");
    run_expect_stdout(&p, "c11/0.3", &src, "4\n16\n");
}
