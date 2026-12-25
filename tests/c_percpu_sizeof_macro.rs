//! r18-c48: `sizeof(expr)` over a GNU statement expression whose block
//! declares inferred locals (`__auto_type` / the kernel's `auto`) must use
//! the inferred types. This is the `mm/percpu.c` `pcpu_dump_alloc_info`
//! shape: `empty_str[min_t(int, cpu_width, sizeof(empty_str) - 1)]` and
//! `apl = rounddown_pow_of_two(max(60 / width, 1))`, where `ilog2(n)`
//! expands `sizeof(n)` with `n` expanding to the `max` statement expression
//! (`auto ux = (x); auto uy = (y); ...`). The statement expression's result
//! type is still rejected when a declaration cannot be typed statically.

mod common;

use utiny_compiler::{ProjectInput, Session};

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

fn diags_of(out: &utiny_compiler::CheckOutcome) -> Vec<String> {
    out.diagnostics
        .iter()
        .map(|d| format!("[{}] {}", d.code, d.message))
        .collect()
}

fn check(tag: &str, src: &str) -> (bool, Vec<String>) {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let out = Session::new().check(&manifest_in(&p));
    (out.ok, diags_of(&out))
}

fn check_ok(tag: &str, src: &str) {
    let (ok, diags) = check(tag, src);
    assert!(ok, "{tag}: check must pass, got:\n{}", diags.join("\n"));
}

fn check_rejected(tag: &str, src: &str, code: &str, needle: &str) {
    let (ok, diags) = check(tag, src);
    assert!(!ok, "{tag}: check must fail");
    assert!(
        diags
            .iter()
            .any(|d| d.starts_with(&format!("[{code}]")) && d.contains(needle)),
        "{tag}: expected [{code}] mentioning {needle:?}, got:\n{}",
        diags.join("\n")
    );
}

/// A local unsized array is completed before `sizeof` folds its size, and
/// the value is 9 for the 8-character string plus terminator.
#[test]
fn sizeof_local_unsized_array_is_typed_and_sized() {
    check_ok(
        "c48_unsized",
        "\
int main(void) {
    char s[] = \"--------\";
    _Static_assert(sizeof(s) == 9, \"\");
    int n = sizeof(s);
    return n - 9;
}
",
    );
}

/// Statement expressions with `__auto_type` (and the kernel `auto` macro)
/// type as their last expression; `sizeof` over them uses the inferred type.
#[test]
fn sizeof_statement_expression_with_auto_and_min_max_macros() {
    check_ok(
        "c48_macros",
        "\
#define auto __auto_type
#define MIN_T(type, x, y) ({ type a = (x); type b = (y); a < b ? a : b; })
#define MAX(x, y) ({ auto a = (x); auto b = (y); a > b ? a : b; })
#define ILOG2(n) ((sizeof(n) <= 4) ? 0 : 1)
#define RDOWN(n) (__builtin_constant_p(n) ? (1UL << ILOG2(n)) : 0UL)
int main(void) {
    char s[] = \"--------\";
    int w = 1;
    s[MIN_T(int, 1, sizeof(s) - 1)] = '\\0';
    _Static_assert(sizeof(s) == 9, \"\");
    _Static_assert(sizeof(MAX(60 / w, 1)) == sizeof(int), \"\");
    int a = (int)RDOWN(MAX(60 / w, 1));
    return a + s[0];
}
",
    );
}

/// The kernel function shape: allocated `apl` is assigned from a macro chain
/// containing `sizeof(statement-expression)` and then used.
#[test]
fn pcpu_dump_alloc_info_shape_checks_clean() {
    check_ok(
        "c48_pcpu",
        "\
#define auto __auto_type
#define MIN_T(type, x, y) ({ type __ux = (x); type __uy = (y); __ux < __uy ? __ux : __uy; })
#define MAX(x, y) ({ auto __ux = (x); auto __uy = (y); __ux > __uy ? __ux : __uy; })
#define ILOG2(n) ((sizeof(n) <= 4) ? 0 : 1)
#define RDOWN(n) (__builtin_constant_p(n) ? (1UL << ILOG2(n)) : 0UL)
int dump(int alloc_size, int unit_size) {
    int group_width = 1, cpu_width = 1, width;
    char empty_str[] = \"--------\";
    int alloc = 0, alloc_end = 0;
    int upa, apl;
    empty_str[MIN_T(int, cpu_width, sizeof(empty_str) - 1)] = '\\0';
    upa = alloc_size / unit_size;
    width = upa * (cpu_width + 1) + group_width + 3;
    apl = (int)RDOWN(MAX(60 / width, 1));
    if (!(alloc % apl)) {
        alloc++;
    }
    alloc_end += upa;
    return alloc + alloc_end + (int)empty_str[0];
}
int main(void) { return dump(64, 8); }
",
    );
}

/// A real untyped `sizeof` operand is still an error: an unsupported
/// declaration inside the statement expression (a block-scope `extern`)
/// must not be guessed from the last expression.
#[test]
fn sizeof_unknown_type_operand_still_rejected() {
    check_rejected(
        "c48_neg_extern",
        "int main(void) { int x = 1; return (int)sizeof(({ extern int g; x; })); }\n",
        "E-C11-SYNTAX",
        "sizeof",
    );
    check_rejected(
        "c48_neg_auto_init",
        "int main(void) { return (int)sizeof(({ __auto_type p = undeclared_name; p; })); }\n",
        "E-C11-SYNTAX",
        "sizeof",
    );
    check_rejected(
        "c48_neg_name",
        "int main(void) { return (int)sizeof(undeclared_name); }\n",
        "E-C11-DECLARATION",
        "unknown identifier undeclared_name",
    );
}

/// `apl` assigned from the macro chain is initialized for the later read
/// (the pre-fix RHS failure left the assignment flow unrecorded).
#[test]
fn assigned_apl_is_initialized_for_later_read() {
    check_ok(
        "c48_apl",
        "\
#define auto __auto_type
#define MAX(x, y) ({ auto a = (x); auto b = (y); a > b ? a : b; })
#define ILOG2(n) ((sizeof(n) <= 4) ? 0 : 1)
#define RDOWN(n) (__builtin_constant_p(n) ? (1UL << ILOG2(n)) : 0UL)
int main(void) {
    int width = 4;
    int alloc = 0;
    int apl;
    apl = (int)RDOWN(MAX(60 / width, 1));
    if (apl == 0) return 1;
    if (!(alloc % apl)) return 2;
    return 0;
}
",
    );
}
