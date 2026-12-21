//! r18-c59: `typeof(fn)` function-type base with a parenthesized
//! `const` function-pointer array declarator (`drivers/hid/hid-core.c`
//! `hid_parse_collections` shape). The IR verifier rejected the element
//! load at `StoreLocal` with E-IR-TYPE (expected Func, actual const
//! Pointer to that Func) because the declarator kept the const pointer
//! wrapper instead of collapsing the function-type base like an ordinary
//! function-pointer array.

use std::fs;
use std::path::PathBuf;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, VmValue, execute_v2_with_output};
use utiny_compiler::{CompiledProgram, ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "utiny-r18c59-hid-ir-type-{tag}-{}",
            std::process::id()
        ));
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

fn manifest(p: &TempProject) -> ProjectInput {
    p.write(
        "project.json",
        r#"{"language_profile":"c11-native/0.5","target":"utiny-vm64-v2","files":["main.c"],"stdlib":false}"#,
    );
    ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest")
}

const SOURCE: &str = r#"struct hid_parser { int depth; };
struct hid_item { unsigned int type; };
static int hid_parser_main(struct hid_parser *p, struct hid_item *item) {
    return p->depth + (int)item->type;
}
static int hid_parser_global(struct hid_parser *p, struct hid_item *item) {
    return p->depth + (int)item->type + 2;
}
int main(void) {
    static typeof(hid_parser_main) (* const dispatch_type[]) = {
        hid_parser_main,
        hid_parser_global
    };
    struct hid_parser parser = { 1 };
    struct hid_item item = { 1 };
    return dispatch_type[item.type](&parser, &item);
}
"#;

#[test]
fn typeof_function_const_pointer_array_checks_and_runs() {
    let p = TempProject::new("array");
    p.write("main.c", SOURCE);
    let input = manifest(&p);
    let checked = Session::new().check(&input);
    assert!(
        checked.ok,
        "hid-core typeof(fn) const function-pointer array must type-check and verify: {}",
        checked
            .diagnostics
            .iter()
            .map(|d| format!("[{}] {}: {}", d.code, d.stage, d.message))
            .collect::<Vec<_>>()
            .join("; ")
    );
    let outcome = Session::new()
        .build(&input)
        .unwrap_or_else(|e| panic!("minimal hid-core shape must build: {e:?}"));
    let CompiledProgram::V2(program) = &outcome.program else {
        panic!("expected a V2 program");
    };
    let exec = execute_v2_with_output(program, RunLimitsV2::default()).expect("VM must run");
    assert!(
        matches!(exec.values.first(), Some(VmValue::Int { bits, .. }) if *bits as i32 == 4),
        "dispatch_type[1] must call hid_parser_global and return 4, got {:?}",
        exec.values.first()
    );
}

const P6_SOURCE: &str = r#"int g(void) { return 7; }
typedef int F(void);
F *gp = g;
static typeof(g) *(*q) = &gp;
int main(void) {
    if ((*q)() != 7) return 1;
    *q = g;
    if (gp != g) return 2;
    return 0;
}
"#;

fn check_project(p: &TempProject) -> (bool, String) {
    let checked = Session::new().check(&manifest(p));
    (
        checked.ok,
        checked
            .diagnostics
            .iter()
            .map(|d| format!("[{}] {}: {}", d.code, d.stage, d.message))
            .collect::<Vec<_>>()
            .join("; "),
    )
}

fn run_main_return(p: &TempProject) -> i32 {
    let outcome = Session::new()
        .build(&manifest(p))
        .unwrap_or_else(|e| panic!("must build and verify: {e:?}"));
    let CompiledProgram::V2(program) = &outcome.program else {
        panic!("expected a V2 program");
    };
    let exec = execute_v2_with_output(program, RunLimitsV2::default()).expect("VM must run");
    match exec.values.first() {
        Some(VmValue::Int { bits, .. }) => *bits as i32,
        other => panic!("expected main's int return, got {other:?}"),
    }
}

// r18-c60 p6: `static typeof(g) *(*q) = &gp;` is pointer-to-pointer-to-function;
// the leading `*` already collapses the function-type base once, so the
// parenthesized `*` keeps its own pointer layer (`*q = g`, `(*q)()`).
#[test]
fn typeof_fn_pointer_second_level_declarator_checks_and_runs() {
    let p = TempProject::new("p6-global");
    p.write("main.c", P6_SOURCE);
    let (ok, diags) = check_project(&p);
    assert!(ok, "typeof(g) *(*q) must check clean: {diags}");
    assert_eq!(run_main_return(&p), 0, "p6 probe must run and return 0");
}

#[test]
fn local_typeof_fn_pointer_second_level_declarator_checks_and_runs() {
    let p = TempProject::new("p6-local");
    p.write(
        "main.c",
        r#"int g(void) { return 7; }
typedef int F(void);
F *gp = g;
int main(void) {
    typeof(g) *(*q) = &gp;
    if ((*q)() != 7) return 1;
    *q = g;
    if (gp != g) return 2;
    return 0;
}
"#,
    );
    let (ok, diags) = check_project(&p);
    assert!(ok, "local typeof(g) *(*q) must check clean: {diags}");
    assert_eq!(
        run_main_return(&p),
        0,
        "local p6 probe must run and return 0"
    );
}

#[test]
fn function_typedef_second_level_declarator_checks_and_runs() {
    let p = TempProject::new("F-second-level");
    p.write(
        "main.c",
        r#"int g(void) { return 7; }
typedef int F(void);
F *gp = g;
static F *(*q) = &gp;
int main(void) {
    if ((*q)() != 7) return 1;
    *q = g;
    if (gp != g) return 2;
    return 0;
}
"#,
    );
    let (ok, diags) = check_project(&p);
    assert!(ok, "F *(*q) must check clean: {diags}");
    assert_eq!(run_main_return(&p), 0);
}

#[test]
fn typeof_function_const_pointer_array_const_write_rejected() {
    let p = TempProject::new("hid-const-write");
    p.write(
        "main.c",
        r#"static int hf1(void) { return 1; }
static int hf2(void) { return 2; }
static typeof(hf1) (* const dispatch[]) = { hf1, hf2 };
int main(void) { dispatch[0] = hf1; return 0; }
"#,
    );
    let (ok, diags) = check_project(&p);
    assert!(
        !ok,
        "writing a const function-pointer array element must fail"
    );
    assert!(
        diags.contains("[E-TYPE-CONST-WRITE]"),
        "expected E-TYPE-CONST-WRITE, got: {diags}"
    );
}

#[test]
fn void_function_pointer_declarator_checks_and_runs() {
    let p = TempProject::new("void-fp");
    p.write(
        "main.c",
        r#"static void noop(void) { }
void (*fp)(void);
int main(void) { fp = noop; fp(); return 0; }
"#,
    );
    let (ok, diags) = check_project(&p);
    assert!(ok, "void (*fp)(void) must check clean: {diags}");
    assert_eq!(run_main_return(&p), 0);
}

// Existing behavior for the layering forms named by the review:
// `typeof(g) **pp` stays accepted (parent limitation: parsed with an extra
// pointer layer); `typeof(g) (*fp)(void)` with a function-type base is the
// parent's function-returning-function declarator and keeps its existing
// initializer mismatch diagnostic.
#[test]
fn function_pointer_declarator_layers_keep_existing_forms() {
    let p = TempProject::new("fnptr-double-star");
    p.write(
        "main.c",
        r#"int g(void) { return 7; }
static typeof(g) **double_star = 0;
int main(void) { return 0; }
"#,
    );
    let (ok, diags) = check_project(&p);
    assert!(
        ok,
        "typeof(g) **pp must stay accepted as on parent: {diags}"
    );

    let p2 = TempProject::new("typeof-paren-fp");
    p2.write(
        "main.c",
        r#"int g(void) { return 7; }
static typeof(g) (*fp)(void) = g;
int main(void) { return 0; }
"#,
    );
    let (ok2, diags2) = check_project(&p2);
    assert!(
        !ok2,
        "existing typeof(g) (*fp)(void) initializer mismatch stays rejected"
    );
    assert!(
        diags2.contains("[E-TYPE-ASSIGN]"),
        "expected E-TYPE-ASSIGN, got: {diags2}"
    );
}

// Verifier p2 / parent-commit limitation: `F **pp` with a function-type
// typedef does not model pointer-to-pointer-to-function; keep the existing
// diagnostic rather than changing unrelated semantics in this card.
#[test]
fn function_typedef_double_star_limitation_preserved() {
    let p = TempProject::new("F-double-star");
    p.write(
        "main.c",
        r#"int g(void) { return 7; }
typedef int F(void);
F *gp = g;
F **pp = &gp;
int main(void) { if ((*pp)() != 7) return 1; return 0; }
"#,
    );
    let (ok, diags) = check_project(&p);
    assert!(
        !ok,
        "known parent limitation: F **pp is not pointer-to-fn-pointer"
    );
    assert!(
        diags.contains("[E-TYPE-ASSIGN]"),
        "recorded limitation diagnostic changed: {diags}"
    );
}

#[test]
fn incompatible_function_pointer_assignment_and_non_function_call_rejected() {
    let p = TempProject::new("neg-assign");
    p.write(
        "main.c",
        r#"static int g(void) { return 7; }
static void h(void) { }
int main(void) { int (*p)(int) = g; void (*q)(void) = h; q = g; (void)p; return 0; }
"#,
    );
    let (ok, diags) = check_project(&p);
    assert!(!ok, "incompatible function pointer assignment must fail");
    assert_eq!(
        diags.matches("[E-TYPE-ASSIGN]").count(),
        2,
        "expected two E-TYPE-ASSIGN diagnostics, got: {diags}"
    );
    let p2 = TempProject::new("neg-call");
    p2.write("main.c", "int main(void) { int x = 0; return x(); }\n");
    let (ok2, diags2) = check_project(&p2);
    assert!(!ok2, "calling a non-function must fail");
    assert!(
        diags2.contains("[E-C11-TYPE]"),
        "expected E-C11-TYPE, got: {diags2}"
    );
}
