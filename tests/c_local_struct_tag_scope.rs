//! r18-c49: C11 6.2.1/6.7.2.3 block-scope struct tags. The kernel
//! `kernel/events/core.c` shape defines a different local `struct
//! perf_aux_event` inside three functions; each block-scope tag is an
//! independent type that shadows outer tags while its block is active.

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

fn check(tag: &str, src: &str) -> (bool, Vec<String>) {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let out = Session::new().check(&manifest_in(&p));
    let diags = out
        .diagnostics
        .iter()
        .map(|d| format!("[{}] {}", d.code, d.message))
        .collect();
    (out.ok, diags)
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

#[test]
fn local_tags_in_distinct_functions_are_independent() {
    check_ok(
        "c49_functions",
        "\
int f1(void) {
    struct S { int a; };
    struct S x; x.a = 1;
    return x.a;
}
int f2(void) {
    struct S { int b; int c; };
    struct S x; x.b = 2; x.c = 3;
    return x.b + x.c;
}
int f3(void) {
    struct S { long h; int p; int t; };
    struct S x; x.h = 4; x.p = 5; x.t = 6;
    return (int)x.h + x.p + x.t;
}
int main(void) { return f1() + f2() + f3() - 21; }
",
    );
}

#[test]
fn events_core_local_aux_event_shape_checks_clean() {
    check_ok(
        "c49_events_shape",
        "\
struct perf_header { unsigned long long type; unsigned long long size; };
int perf_event_aux_event(void) {
    struct perf_aux_event {
        struct perf_header header;
        unsigned long long offset;
        unsigned long long size;
        unsigned long long flags;
    };
    struct perf_aux_event e;
    e.header.type = 4; e.offset = 1; e.size = 2; e.flags = 3;
    return (int)(e.header.type + e.offset + e.size + e.flags);
}
int perf_log_itrace_start(void) {
    struct perf_aux_event {
        struct perf_header header;
        unsigned int pid;
        unsigned int tid;
    };
    struct perf_aux_event e;
    e.header.type = 1; e.pid = 2; e.tid = 3;
    return (int)(e.header.type + e.pid + e.tid);
}
int perf_report_aux_output_id(void) {
    struct perf_aux_event {
        struct perf_header header;
        unsigned long long hw_id;
    };
    struct perf_aux_event e;
    e.header.size = 1; e.hw_id = 2;
    return (int)(e.header.size + e.hw_id);
}
int main(void) {
    return perf_event_aux_event() + perf_log_itrace_start()
        + perf_report_aux_output_id() - 16;
}
",
    );
}

#[test]
fn sibling_blocks_can_define_distinct_same_named_tags() {
    check_ok(
        "c49_siblings",
        "\
int f(void) {
    int acc = 0;
    {
        struct S { int a; };
        struct S x; x.a = 1;
        acc += x.a;
    }
    {
        struct S { int b; int c; };
        struct S x; x.b = 2; x.c = 3;
        acc += x.b + x.c;
    }
    return acc;
}
int main(void) { return f() - 6; }
",
    );
}

#[test]
fn tag_defined_in_block_is_not_visible_outside() {
    let (ok, diags) = check(
        "c49_outside",
        "\
int f(void) {
    int acc = 0;
    {
        struct S { int a; };
        struct S x; x.a = 1;
        acc += x.a;
    }
    {
        struct S y;
        y.a = 2;
        acc += y.a;
    }
    return acc;
}
int main(void) { return f(); }
",
    );
    assert!(
        !ok,
        "a block-local tag must not be visible in a sibling block"
    );
    assert!(
        diags.iter().any(|d| d.contains("E-TYPE-INCOMPLETE")
            || d.contains("E-TYPE-UNKNOWN-FIELD")
            || d.contains("incomplete")
            || d.contains("conflicting")
            || d.contains("unknown")),
        "expected an incomplete/unknown tag diagnostic, got:\n{}",
        diags.join("\n")
    );
}

#[test]
fn same_block_conflicting_redefinition_is_rejected() {
    check_rejected(
        "c49_conflict",
        "\
int main(void) {
    struct S { int a; };
    struct S { int b; int c; };
    return 0;
}
",
        "E-TYPE-STRUCT-FIELD",
        "conflicting redefinition of struct S",
    );
}

#[test]
fn same_block_forward_declaration_completion_and_self_reference() {
    check_ok(
        "c49_forward_recursive",
        "\
int link(void) {
    struct Node;
    struct Node *head = 0;
    struct Node { int value; struct Node *next; };
    struct Node n;
    n.value = 1;
    n.next = head;
    head = &n;
    return head->value - 1;
}
int main(void) { return link(); }
",
    );
}

#[test]
fn inner_block_shadows_global_tag_like_clang() {
    check_ok(
        "c49_shadow_global",
        "\
struct S { int a; };
int use_global(struct S *p) { return p->a; }
int shadow(void) {
    struct S outer;
    outer.a = 3;
    {
        struct S { int b; int c; };
        struct S inner;
        inner.b = 1;
        inner.c = 2;
        _Static_assert(sizeof(struct S) == 8, \"inner layout\");
        outer.a += inner.b + inner.c;
    }
    _Static_assert(sizeof(struct S) == 4, \"outer layout restored\");
    return use_global(&outer) - 6;
}
int main(void) { return shadow(); }
",
    );
}

#[test]
fn bare_forward_declaration_in_block_shadows_global_like_clang() {
    // clang 21.1.8 -std=gnu11: `struct S;` inside the block declares a new
    // incomplete local tag, so `sizeof(*p)` on it is rejected.
    let (ok, diags) = check(
        "c49_shadow_forward",
        "\
struct S { int a; };
int f(void) {
    {
        struct S;
        struct S *p;
        return (int)sizeof(*p);
    }
}
int main(void) { return f(); }
",
    );
    assert!(
        !ok,
        "bare block forward declaration must shadow the global tag"
    );
    assert!(
        diags
            .iter()
            .any(|d| d.contains("incomplete") || d.contains("E-TYPE-INCOMPLETE")),
        "expected an incomplete-type diagnostic, got:\n{}",
        diags.join("\n")
    );
}

#[test]
fn nested_control_blocks_and_statement_expression_local_tags() {
    check_ok(
        "c49_nested_stmt_expr",
        "\
int f(int n) {
    int acc = 0;
    if (n > 0) {
        struct S { int a; };
        struct S x; x.a = n;
        acc += x.a;
    } else {
        struct S { int b; int c; };
        struct S x; x.b = n; x.c = 1;
        acc += x.b + x.c;
    }
    for (int i = 0; i < n; i++) {
        while (i < 1) {
            struct S { int v[2]; };
            struct S x; x.v[0] = i; x.v[1] = 1;
            acc += x.v[0] + x.v[1];
            break;
        }
    }
    int sum = ({
        struct S { int a; int b; };
        struct S s;
        s.a = 2;
        s.b = 3;
        s.a + s.b;
    });
    return acc + sum;
}
int main(void) { return f(1) - 10; }
",
    );
}

#[test]
fn typeof_statement_expression_local_struct() {
    check_ok(
        "c49_typeof_stmt_expr",
        "\
int f(void) {
    __typeof__(({ struct T { int v; }; struct T t; t.v = 7; t; })) copy;
    copy.v = 7;
    int n = (int)sizeof(copy);
    return copy.v + n - 11;
}
int main(void) { return f(); }
",
    );
}

#[test]
fn file_scope_conflicting_redefinition_still_rejected() {
    check_rejected(
        "c49_file_conflict",
        "\
struct S { int a; };
struct S { int b; int c; };
int main(void) { return 0; }
",
        "E-TYPE-STRUCT-FIELD",
        "conflicting redefinition of struct S",
    );
}

#[test]
fn anonymous_plain_and_typedef_structs_still_work() {
    check_ok(
        "c49_struct_forms",
        "\
typedef struct { int a; long b; } AnonT;
typedef struct Named { int v; } NamedT;
struct Plain { int x; int y; };
int f(void) {
    AnonT a; a.a = 1; a.b = 2;
    NamedT n; n.v = 3;
    struct Plain p; p.x = 4; p.y = 5;
    typedef struct LocalNamed { int q; } LocalT;
    LocalT l; l.q = 6;
    return a.a + (int)a.b + n.v + p.x + p.y + l.q - 21;
}
int main(void) { return f(); }
",
    );
}
