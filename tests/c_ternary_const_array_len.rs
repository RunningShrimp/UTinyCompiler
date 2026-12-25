//! r18 card 30: a constant ternary (`Expr::Ternary`, the kernel `MAX(a, b)`
//! expansion `((a) > (b) ? (a) : (b))`) must participate in the block-scope
//! array-length constant check, including branches that contain `sizeof`
//! expressions. Baseline cff6039 sent `char sym[MAX(...)]` down the VLA path,
//! so `sizeof(sym)` failed with E-TYPE-INCOMPLETE (lib/vsprintf.c:1103).
//!
//! TEST-C-TERNARY-CONST-ARRAY-LEN-01 — kernel-shaped MAX/sizeof constant
//!   ternaries and direct constant ternaries check clean with fixed sizes.
//! TEST-C-TERNARY-CONST-ARRAY-LEN-02 — the folded lengths drive runtime
//!   results in the VM (sizeof values checked at run time).
//! TEST-C-TERNARY-CONST-ARRAY-LEN-03 — runtime ternaries in file-scope array
//!   lengths stay rejected, never folded to a branch constant.
//! TEST-C-TERNARY-CONST-ARRAY-LEN-04 — a local runtime-condition ternary
//!   stays a VLA (check clean), never misclassified as a fixed array.

mod common;

use utiny_compiler::{ProjectInput, Session};

use common::lir_testkit::{TempProject, vm_exit_and_stdout};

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

fn check_clean(tag: &str, src: &str) {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let out = Session::new().check(&manifest_in(&p));
    let msgs: Vec<String> = out
        .diagnostics
        .iter()
        .map(|d| format!("[{}] {}", d.code, d.message))
        .collect();
    assert!(out.ok, "{tag}: check must accept the TU, got: {msgs:?}");
}

fn check_diagnostics(tag: &str, src: &str) -> (bool, Vec<String>) {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let out = Session::new().check(&manifest_in(&p));
    (
        out.ok,
        out.diagnostics
            .iter()
            .map(|d| format!("[{}] {}", d.code, d.message))
            .collect(),
    )
}

fn vm_run(tag: &str, src: &str) -> i32 {
    let p = TempProject::new(tag);
    let input = manifest_in(&p);
    p.write("main.c", src);
    let outcome = Session::new()
        .build(&input)
        .unwrap_or_else(|e| panic!("{tag}: native build must succeed: {e:?}"));
    let (exit, stdout) = vm_exit_and_stdout(&outcome);
    assert!(stdout.is_empty(), "{tag}: unexpected stdout: {stdout:?}");
    exit
}

const KERNEL_SHAPES: &str = r#"
#define MAX(a, b) ((a) > (b) ? (a) : (b))
#define RSRC_BUF_SIZE ((2 * sizeof(unsigned long)) + 4)
#define FLAG_BUF_SIZE (2 * sizeof(int))
#define DECODED_BUF_SIZE sizeof("[mem - 64bit pref window disabled]")
#define RAW_BUF_SIZE sizeof("[mem - flags 0x]")
struct flags_holder { unsigned long flags; };
static int kernel_shapes(const struct flags_holder *res) {
    char sym[MAX(2 * RSRC_BUF_SIZE + DECODED_BUF_SIZE,
                 2 * RSRC_BUF_SIZE + FLAG_BUF_SIZE + RAW_BUF_SIZE)];
    char a[sizeof("abc") > 3 ? 8 : 4];
    char b[(1 ? 5 : 2)];
    char c[MAX(10, 20)];
    char d[MAX(sizeof(res->flags), 3)];
    char *p = sym, *pend = sym + sizeof(sym);
    if (sizeof(sym) != 75) return 1;
    if (sizeof(a) != 8) return 2;
    if (sizeof(b) != 5) return 3;
    if (sizeof(c) != 20) return 4;
    if (sizeof(d) != 8) return 5;
    if (pend - p != 75) return 6;
    return 0;
}
"#;

/// TEST-C-TERNARY-CONST-ARRAY-LEN-01: constant ternary local array lengths
/// are fixed arrays, so `sizeof` over each is legal and exact.
#[test]
fn ternary_const_local_array_lengths_check_clean() {
    let src = format!(
        "{KERNEL_SHAPES}\nint main(void) {{ struct flags_holder h = {{ 0 }}; return kernel_shapes(&h); }}\n"
    );
    check_clean("ternary-const-arrays", &src);
}

/// TEST-C-TERNARY-CONST-ARRAY-LEN-02: the fixed lengths produce the clang
/// (`x86_64-linux-gnu`) sizes at run time.
#[test]
fn ternary_const_array_lengths_drive_vm_results() {
    let src = format!(
        "{KERNEL_SHAPES}\nint main(void) {{ struct flags_holder h = {{ 0 }}; return kernel_shapes(&h); }}\n"
    );
    assert_eq!(
        vm_run("ternary-const-arrays-vm", &src),
        0,
        "VM run must observe sizeof(sym)==75, sizeof(a)==8, sizeof(b)==5, \
         sizeof(c)==20, sizeof(d)==8"
    );
}

/// TEST-C-TERNARY-CONST-ARRAY-LEN-03: a runtime ternary in a file-scope array
/// length is not a constant expression: the condition must itself be constant
/// and so must the selected branch.
#[test]
fn file_scope_runtime_ternary_array_length_rejected() {
    let cond = "\
int n;
char a[n ? 2 : 4];
int main(void) { return 0; }
";
    let (ok, msgs) = check_diagnostics("file-runtime-cond", cond);
    assert!(!ok, "runtime ternary condition must be rejected");
    assert!(
        msgs.iter()
            .any(|m| m.contains("E-TYPE-ARRAY-LENGTH") || m.contains("integer constant")),
        "expected a constant-expression diagnostic, got: {msgs:?}"
    );

    let branch = "\
int n;
char b[1 ? n : 2];
int main(void) { return 0; }
";
    let (ok2, msgs2) = check_diagnostics("file-runtime-branch", branch);
    assert!(!ok2, "non-constant selected branch must be rejected");
    assert!(
        msgs2
            .iter()
            .any(|m| m.contains("E-TYPE-ARRAY-LENGTH") || m.contains("integer constant")),
        "expected a constant-expression diagnostic, got: {msgs2:?}"
    );
}

/// TEST-C-TERNARY-CONST-ARRAY-LEN-04: a local array whose length depends on a
/// runtime variable stays a VLA (valid C11) instead of being misclassified as
/// a fixed constant array.
#[test]
fn local_runtime_ternary_array_stays_vla() {
    let cond = "\
int main(void) {
    int n = 3;
    char a[n ? 2 : 4];
    a[0] = 1;
    return a[0] == 1 ? 0 : 1;
}
";
    check_clean("local-runtime-cond", cond);

    let branch = "\
int main(void) {
    int n = 3;
    char b[1 ? n : 4];
    b[0] = 2;
    return b[0] == 2 ? 0 : 1;
}
";
    check_clean("local-runtime-branch", branch);
}
