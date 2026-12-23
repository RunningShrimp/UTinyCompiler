//! r18-c79: direct-variable-write detection for the first-iteration alias
//! proof.
//!
//! The alias/first-iteration proof must reject only evaluated writes that
//! change the value of a watched local.  Writes through pointer members,
//! indexes, dereferences and call results do not change the pointer local
//! itself; unevaluated `sizeof`/`_Alignof`/`typeof` operands never execute.
//! Every C source below was validated with `clang -fsyntax-only -std=gnu11`
//! on 2026-12-23.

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

fn check_has_uninit(tag: &str, src: &str) {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let out = Session::new().check(&manifest_in(&p));
    let msgs: Vec<String> = out
        .diagnostics
        .iter()
        .map(|d| format!("[{}] {}", d.code, d.message))
        .collect();
    assert!(
        !out.ok
            && out
                .diagnostics
                .iter()
                .any(|d| d.code == "E-CHECK-UNINIT-READ"),
        "{tag}: check must reject the TU with E-CHECK-UNINIT-READ, got: {msgs:?}"
    );
}

const POS_FCALL_MEMBER_WRITE: &str = r#"
static int sink_i(int v) { return v; }
struct S { int x; };
static struct S g;
static struct S *f_ptr(int v) { (void)v; return &g; }
static int *f_ip(int v) { static int z; (void)v; return &z; }

int main(void)
{
    int m, copy, dest = 1, source = 3, cond = 0;
    for (m = dest; m; m = 0) {
        f_ptr(m)->x = 1;
        if (m == dest) {
            copy = source;
        }
        do {
            sink_i(copy);
            copy = source;
        } while (cond);
    }
    return 0;
}
"#;

const POS_FCALL_DEREF_WRITE: &str = r#"
static int sink_i(int v) { return v; }
struct S { int x; };
static struct S g;
static struct S *f_ptr(int v) { (void)v; return &g; }
static int *f_ip(int v) { static int z; (void)v; return &z; }

int main(void)
{
    int m, copy, dest = 1, source = 3, cond = 0;
    for (m = dest; m; m = 0) {
        *f_ip(m) = 1;
        if (m == dest) {
            copy = source;
        }
        do {
            sink_i(copy);
            copy = source;
        } while (cond);
    }
    return 0;
}
"#;

const POS_FCALL_INDEX_WRITE: &str = r#"
static int sink_i(int v) { return v; }
struct S { int x; };
static struct S g;
static struct S *f_ptr(int v) { (void)v; return &g; }
static int *f_ip(int v) { static int z; (void)v; return &z; }

int main(void)
{
    int m, copy, dest = 1, source = 3, cond = 0;
    for (m = dest; m; m = 0) {
        f_ip(m)[0] = 1;
        if (m == dest) {
            copy = source;
        }
        do {
            sink_i(copy);
            copy = source;
        } while (cond);
    }
    return 0;
}
"#;

const POS_PTR_ALIAS_MEMBER_WRITE: &str = r#"
static int sink_i(int v) { return v; }
struct S { int x; };

int main(void)
{
    struct S s = {0};
    struct S *q = &s;
    struct S *p = q;
    int copy, source = 3, cond = 0;
    for (p = q; p == q; p = 0) {
        if (p == q) {
            p->x = 1;
            copy = source;
        }
        do {
            sink_i(copy);
            copy = source;
        } while (cond);
    }
    return 0;
}
"#;

const POS_PTR_ALIAS_INDEX_WRITE: &str = r#"
static int sink_i(int v) { return v; }

int main(void)
{
    int arr[2] = {0, 0};
    int *q = arr;
    int *p = q;
    int copy, source = 3, cond = 0;
    for (p = q; p == q; p = 0) {
        if (p == q) {
            p[0] = 1;
            copy = source;
        }
        do {
            sink_i(copy);
            copy = source;
        } while (cond);
    }
    return 0;
}
"#;

const POS_SIZEOF_UNEVAL_PAREN_WRITE: &str = r#"
static int sink_i(int v) { return v; }

int main(void)
{
    int m, copy, dest = 1, other = 2, source = 3, cond = 0;
    for (m = dest; m; m = 0) {
        (void)sizeof((m) = other);
        if (m == dest) {
            copy = source;
        }
        do {
            sink_i(copy);
            copy = source;
        } while (cond);
    }
    return 0;
}
"#;

const POS_ROOTCAUSE_FCALL_MEMBER_READ: &str = r#"
static int sink_i(int v) { return v; }
struct S { int x; };
static struct S g;
static struct S *f_ptr(int v) { (void)v; return &g; }

int main(void)
{
    int m, copy, dest = 1, source = 3, cond = 0;
    for (m = dest; m; m = 0) {
        (void)f_ptr(m)->x;
        if (m == dest) {
            copy = source;
        }
        do {
            sink_i(copy);
            copy = source;
        } while (cond);
    }
    return 0;
}
"#;

const POS_ROOTCAUSE_FCALL_EXPR_ARG: &str = r#"
static int sink_i(int v) { return v; }
struct S { int x; };
static struct S g;
static struct S *f_ptr(int v) { (void)v; return &g; }

int main(void)
{
    int m, copy, dest = 1, source = 3, cond = 0;
    for (m = dest; m; m = 0) {
        f_ptr(m + 0)->x = 1;
        if (m == dest) {
            copy = source;
        }
        do {
            sink_i(copy);
            copy = source;
        } while (cond);
    }
    return 0;
}
"#;

const POS_ROOTCAUSE_FCALL_LITERAL_ARG: &str = r#"
static int sink_i(int v) { return v; }
struct S { int x; };
static struct S g;
static struct S *f_ptr(int v) { (void)v; return &g; }

int main(void)
{
    int m, copy, dest = 1, source = 3, cond = 0;
    for (m = dest; m; m = 0) {
        f_ptr(0)->x = 1;
        if (m == dest) {
            copy = source;
        }
        do {
            sink_i(copy);
            copy = source;
        } while (cond);
    }
    return 0;
}
"#;

const POS_SIZEOF_UNEVAL_INC: &str = r#"
static int sink_i(int v) { return v; }

int main(void)
{
    int m, copy, dest = 1, source = 3, cond = 0;
    for (m = dest; m; m = 0) {
        (void)sizeof((m)++);
        if (m == dest) {
            copy = source;
        }
        do {
            sink_i(copy);
            copy = source;
        } while (cond);
    }
    return 0;
}
"#;

const POS_ALIGNOF_UNEVAL: &str = r#"
static int sink_i(int v) { return v; }

int main(void)
{
    int m, copy, dest = 1, other = 2, source = 3, cond = 0;
    for (m = dest; m; m = 0) {
        (void)_Alignof((m) = other);
        if (m == dest) {
            copy = source;
        }
        do {
            sink_i(copy);
            copy = source;
        } while (cond);
    }
    return 0;
}
"#;

const POS_TYPEOF_UNEVAL: &str = r#"
static int sink_i(int v) { return v; }

int main(void)
{
    int m, copy, dest = 1, other = 2, source = 3, cond = 0;
    for (m = dest; m; m = 0) {
        typeof((m) = other) t;
        (void)t;
        if (m == dest) {
            copy = source;
        }
        do {
            sink_i(copy);
            copy = source;
        } while (cond);
    }
    return 0;
}
"#;

const POS_PTR_ALIAS_DEREF_WRITE: &str = r#"
static int sink_i(int v) { return v; }

int main(void)
{
    int arr[2] = {0, 0};
    int *q = arr;
    int *p = q;
    int copy, source = 3, cond = 0;
    for (p = q; p == q; p = 0) {
        if (p == q) {
            *p = 1;
            copy = source;
        }
        do {
            sink_i(copy);
            copy = source;
        } while (cond);
    }
    return 0;
}
"#;

const POS_PTR_ALIAS_PAREN_MEMBER_WRITE: &str = r#"
static int sink_i(int v) { return v; }
struct S { int x; };

int main(void)
{
    struct S s = {0};
    struct S *q = &s;
    struct S *p = q;
    int copy, source = 3, cond = 0;
    for (p = q; p == q; p = 0) {
        if (p == q) {
            (p)->x = 1;
            copy = source;
        }
        do {
            sink_i(copy);
            copy = source;
        } while (cond);
    }
    return 0;
}
"#;

const POS_PTR_ALIAS_PAREN_MEMBER_WHOLE: &str = r#"
static int sink_i(int v) { return v; }
struct S { int x; };

int main(void)
{
    struct S s = {0};
    struct S *q = &s;
    struct S *p = q;
    int copy, source = 3, cond = 0;
    for (p = q; p == q; p = 0) {
        if (p == q) {
            (p->x) = 1;
            copy = source;
        }
        do {
            sink_i(copy);
            copy = source;
        } while (cond);
    }
    return 0;
}
"#;

const POS_PTR_ALIAS_PAREN_INDEX_WHOLE: &str = r#"
static int sink_i(int v) { return v; }

int main(void)
{
    int arr[2] = {0, 0};
    int *q = arr;
    int *p = q;
    int copy, source = 3, cond = 0;
    for (p = q; p == q; p = 0) {
        if (p == q) {
            (p[0]) = 1;
            copy = source;
        }
        do {
            sink_i(copy);
            copy = source;
        } while (cond);
    }
    return 0;
}
"#;

const POS_COMMA_AFTER_GUARD: &str = r#"
static int sink_i(int v) { return v; }
static int f_i(int v) { return v; }

int main(void)
{
    int m, copy, dest = 1, source = 3, cond = 0;
    for (m = dest; m; m = 0) {
        if (m == dest) {
            copy = source;
        }
        (void)(f_i(m), copy = source);
        do {
            sink_i(copy);
            copy = source;
        } while (cond);
    }
    return 0;
}
"#;

const POS_FCALL_COMMA_READ: &str = r#"
static int sink_i(int v) { return v; }
static int f_i(int v) { return v; }

int main(void)
{
    int m, copy, dest = 1, source = 3, cond = 0;
    for (m = dest; m; m = 0) {
        (void)(f_i(m), 0);
        if (m == dest) {
            copy = source;
        }
        do {
            sink_i(copy);
            copy = source;
        } while (cond);
    }
    return 0;
}
"#;

const NEG_COMMA_PAREN_WRITE: &str = r#"
static int sink_i(int v) { return v; }
static int f_i(int v) { return v; }

int main(void)
{
    int m, copy, dest = 1, other = 2, source = 3, cond = 0;
    for (m = dest; m; m = 0) {
        (void)(f_i(m), (m) = other);
        if (m == dest) {
            copy = source;
        }
        do {
            sink_i(copy);
            copy = source;
        } while (cond);
    }
    return 0;
}
"#;

const NEG_COMMA_PLAIN_WRITE: &str = r#"
static int sink_i(int v) { return v; }
static int f_i(int v) { return v; }

int main(void)
{
    int m, copy, dest = 1, other = 2, source = 3, cond = 0;
    for (m = dest; m; m = 0) {
        (void)(f_i(m), m = other);
        if (m == dest) {
            copy = source;
        }
        do {
            sink_i(copy);
            copy = source;
        } while (cond);
    }
    return 0;
}
"#;

const NEG_AMP_PAREN_STMT: &str = r#"
static int sink_i(int v) { return v; }

int main(void)
{
    int m, copy, dest = 1, source = 3, cond = 0;
    for (m = dest; m; m = 0) {
        (void)&(m);
        if (m == dest) {
            copy = source;
        }
        do {
            sink_i(copy);
            copy = source;
        } while (cond);
    }
    return 0;
}
"#;

const NEG_AMP_PAREN_DEREF: &str = r#"
static int sink_i(int v) { return v; }

int main(void)
{
    int m, copy, dest = 1, other = 2, source = 3, cond = 0;
    for (m = dest; m; m = 0) {
        *(&(m)) = other;
        if (m == dest) {
            copy = source;
        }
        do {
            sink_i(copy);
            copy = source;
        } while (cond);
    }
    return 0;
}
"#;

const NEG_CAST_LVALUE_ADDR: &str = r#"
static int sink_i(int v) { return v; }

int main(void)
{
    int m, copy, dest = 1, other = 2, source = 3, cond = 0;
    for (m = dest; m; m = 0) {
        (*(int *)&m) = other;
        if (m == dest) {
            copy = source;
        }
        do {
            sink_i(copy);
            copy = source;
        } while (cond);
    }
    return 0;
}
"#;

const NEG_AMP_AFTER_SIZEOF: &str = r#"
static int sink_i(int v) { return v; }

int main(void)
{
    int m, copy, dest = 1, source = 3, cond = 0;
    for (m = dest; m; m = 0) {
        (void)(sizeof(m), &(m));
        if (m == dest) {
            copy = source;
        }
        do {
            sink_i(copy);
            copy = source;
        } while (cond);
    }
    return 0;
}
"#;

const NEG_SIZEOF_THEN_ASSIGN: &str = r#"
static int sink_i(int v) { return v; }

int main(void)
{
    int m, copy, dest = 1, other = 2, source = 3, cond = 0;
    for (m = dest; m; m = 0) {
        (void)(sizeof((m) = other), (m) = other);
        if (m == dest) {
            copy = source;
        }
        do {
            sink_i(copy);
            copy = source;
        } while (cond);
    }
    return 0;
}
"#;

const NEG_SIZEOF_INC_THEN_INC: &str = r#"
static int sink_i(int v) { return v; }

int main(void)
{
    int m, copy, dest = 1, source = 3, cond = 0;
    for (m = dest; m; m = 0) {
        (void)(sizeof((m)++), (m)++);
        if (m == dest) {
            copy = source;
        }
        do {
            sink_i(copy);
            copy = source;
        } while (cond);
    }
    return 0;
}
"#;

const NEG_SIZEOF_NOPAREN_THEN_ASSIGN: &str = r#"
static int sink_i(int v) { return v; }

int main(void)
{
    int m, copy, dest = 1, other = 2, source = 3, cond = 0;
    for (m = dest; m; m = 0) {
        (void)(sizeof m, (m) = other);
        if (m == dest) {
            copy = source;
        }
        do {
            sink_i(copy);
            copy = source;
        } while (cond);
    }
    return 0;
}
"#;

const NEG_TYPEOF_THEN_ASSIGN: &str = r#"
static int sink_i(int v) { return v; }

int main(void)
{
    int m, copy, dest = 1, other = 2, source = 3, cond = 0;
    for (m = dest; m; m = 0) {
        typeof((m) = other) t;
        (void)t;
        (m) = other;
        if (m == dest) {
            copy = source;
        }
        do {
            sink_i(copy);
            copy = source;
        } while (cond);
    }
    return 0;
}
"#;

const NEG_STAR_P_POSTINC: &str = r#"
static int sink_i(int v) { return v; }

int main(void)
{
    int arr[2] = {0, 0};
    int *q = arr;
    int *p = q;
    int copy, source = 3, cond = 0;
    for (p = q; p == q; p = 0) {
        if (p == q) {
            *p++ = 1;
            copy = source;
        }
        do {
            sink_i(copy);
            copy = source;
        } while (cond);
    }
    return 0;
}
"#;

#[test]
fn fcall_member_write_stays_clean() {
    check_clean("r18c79-pos-fcall-member", POS_FCALL_MEMBER_WRITE);
}

#[test]
fn fcall_deref_write_stays_clean() {
    check_clean("r18c79-pos-fcall-deref", POS_FCALL_DEREF_WRITE);
}

#[test]
fn fcall_index_write_stays_clean() {
    check_clean("r18c79-pos-fcall-index", POS_FCALL_INDEX_WRITE);
}

#[test]
fn ptr_alias_member_write_stays_clean() {
    check_clean("r18c79-pos-alias-member", POS_PTR_ALIAS_MEMBER_WRITE);
}

#[test]
fn ptr_alias_index_write_stays_clean() {
    check_clean("r18c79-pos-alias-index", POS_PTR_ALIAS_INDEX_WRITE);
}

#[test]
fn sizeof_unevaluated_paren_write_stays_clean() {
    check_clean("r18c79-pos-sizeof-paren", POS_SIZEOF_UNEVAL_PAREN_WRITE);
}

#[test]
fn rootcause_fcall_member_read_stays_clean() {
    check_clean(
        "r18c79-pos-rootcause-member-read",
        POS_ROOTCAUSE_FCALL_MEMBER_READ,
    );
    check_clean(
        "r18c79-pos-rootcause-expr-arg",
        POS_ROOTCAUSE_FCALL_EXPR_ARG,
    );
    check_clean(
        "r18c79-pos-rootcause-literal-arg",
        POS_ROOTCAUSE_FCALL_LITERAL_ARG,
    );
}

#[test]
fn sizeof_inc_and_alignof_typeof_unevaluated_stay_clean() {
    check_clean("r18c79-pos-sizeof-inc", POS_SIZEOF_UNEVAL_INC);
    check_clean("r18c79-pos-alignof-uneval", POS_ALIGNOF_UNEVAL);
    check_clean("r18c79-pos-typeof-uneval", POS_TYPEOF_UNEVAL);
}

#[test]
fn pointer_pointee_writes_stay_clean() {
    check_clean("r18c79-pos-alias-deref", POS_PTR_ALIAS_DEREF_WRITE);
    check_clean(
        "r18c79-pos-alias-paren-member",
        POS_PTR_ALIAS_PAREN_MEMBER_WRITE,
    );
    check_clean(
        "r18c79-pos-alias-paren-member-whole",
        POS_PTR_ALIAS_PAREN_MEMBER_WHOLE,
    );
    check_clean(
        "r18c79-pos-alias-paren-index-whole",
        POS_PTR_ALIAS_PAREN_INDEX_WHOLE,
    );
}

#[test]
fn comma_expr_and_fcall_read_stay_clean() {
    check_clean("r18c79-pos-comma-after-guard", POS_COMMA_AFTER_GUARD);
    check_clean("r18c79-pos-fcall-comma-read", POS_FCALL_COMMA_READ);
}

#[test]
fn comma_direct_alias_writes_still_report() {
    check_has_uninit("r18c79-neg-comma-paren", NEG_COMMA_PAREN_WRITE);
    check_has_uninit("r18c79-neg-comma-plain", NEG_COMMA_PLAIN_WRITE);
}

#[test]
fn address_of_paren_escape_still_reports() {
    check_has_uninit("r18c79-neg-amp-paren-stmt", NEG_AMP_PAREN_STMT);
    check_has_uninit("r18c79-neg-amp-paren-deref", NEG_AMP_PAREN_DEREF);
    check_has_uninit("r18c79-neg-cast-lvalue-addr", NEG_CAST_LVALUE_ADDR);
    check_has_uninit("r18c79-neg-amp-after-sizeof", NEG_AMP_AFTER_SIZEOF);
}

#[test]
fn sizeof_skip_does_not_hide_later_writes() {
    check_has_uninit("r18c79-neg-sizeof-then-assign", NEG_SIZEOF_THEN_ASSIGN);
    check_has_uninit("r18c79-neg-sizeof-inc-then-inc", NEG_SIZEOF_INC_THEN_INC);
    check_has_uninit(
        "r18c79-neg-sizeof-noparen-then-assign",
        NEG_SIZEOF_NOPAREN_THEN_ASSIGN,
    );
    check_has_uninit("r18c79-neg-typeof-then-assign", NEG_TYPEOF_THEN_ASSIGN);
}

#[test]
fn postfix_inc_through_deref_still_reports() {
    check_has_uninit("r18c79-neg-star-p-postinc", NEG_STAR_P_POSTINC);
}
