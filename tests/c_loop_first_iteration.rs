//! r18-c77: first-iteration alias-guarded initialization proof for nested
//! loops.
//!
//! A read inside an inner loop is safe when the enclosing outer loop's first
//! iteration is proven to execute a straight-line plain assignment to the
//! target before reaching the inner loop.  The proof binds a loop-entry
//! equality alias from a simple `for (a = b; ...)` initializer, checks that
//! the condition and body prefix do not write `a`/`b`/target, and requires a
//! guaranteed-true `if (a == b)` whose straight-line then-branch initializes
//! the target.  Every C11 source below was checked with
//! `clang -fsyntax-only -std=gnu11` on 2026-12-23.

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

const HELPERS: &str = r#"struct mountpoint { int dummy; };
struct mount {
    struct mount *mnt_master;
    struct mountpoint *mnt_root;
    struct mount *mnt_parent;
};
static void use_mnt(struct mount *p) { (void)p; }
static void use_int(int v) { (void)v; }
static struct mount *next_peer(struct mount *m) { return m; }
static struct mount *next_group(struct mount *m, struct mount *d)
{
    return m == d ? 0 : m->mnt_parent;
}
static struct mount *find_master(struct mount *n, struct mount *copy, struct mount *source)
{
    return n ? copy : source;
}
static struct mount *copy_tree(struct mount *copy, struct mountpoint *root, int type)
{
    (void)root;
    (void)type;
    return copy;
}
static int need_secondary(struct mount *n, struct mountpoint *mp)
{
    return n != 0 && mp != 0;
}
static int count_mounts(struct mount *n)
{
    (void)n;
    return 0;
}
static int is_err(struct mount *p) { return p == 0; }
static int next_i(int m, int d) { return m == d ? 0 : m + 1; }
"#;

fn with_helpers(body: &str) -> String {
    let mut src = String::from(HELPERS);
    src.push_str(body);
    src
}

const POS_PNODE: &str = r#"
#define CL_MAKE_SHARED 1
#define CL_SLAVE 2
void f(struct mount *dest_mnt, struct mountpoint *dest_mp,
       struct mount *source_mnt, struct mount *tree_list)
{
    struct mount *m, *n, *copy, *this;
    int err = 0, type;

    for (m = dest_mnt; m && !err; m = next_group(m, dest_mnt)) {
        if (m == dest_mnt) {
            copy = source_mnt;
            type = CL_MAKE_SHARED;
            n = next_peer(m);
            if (n == m)
                continue;
        } else {
            type = CL_SLAVE;
            if (m->mnt_master)
                type |= CL_MAKE_SHARED;
            n = m;
        }
        do {
            if (!need_secondary(n, dest_mp))
                continue;
            if (type & CL_SLAVE)
                copy = find_master(n, copy, source_mnt);
            this = copy_tree(copy, copy->mnt_root, type);
            if (is_err(this)) {
                err = 1;
                break;
            }
            if (n->mnt_master)
                n->mnt_master->mnt_parent = m;
            copy = this;
            tree_list = this;
            err = count_mounts(n);
            if (err)
                break;
            type = CL_MAKE_SHARED;
        } while ((n = next_peer(n)) != m);
    }
    use_mnt(tree_list);
}
"#;

const POS_NO_ELSE: &str = r#"
void f(struct mount *dest_mnt, struct mount *source_mnt, int cond)
{
    struct mount *m, *copy;
    for (m = dest_mnt; m; m = next_group(m, dest_mnt)) {
        if (m == dest_mnt) {
            copy = source_mnt;
        }
        while (cond) {
            use_mnt(copy);
            copy = source_mnt;
            cond = 0;
        }
    }
}
"#;

const POS_CONTINUE_AFTER_ASSIGN: &str = r#"
void f(struct mount *dest_mnt, struct mount *source_mnt, int skip, int cond)
{
    struct mount *m, *copy;
    for (m = dest_mnt; m; m = next_group(m, dest_mnt)) {
        if (m == dest_mnt) {
            copy = source_mnt;
            if (skip)
                continue;
        }
        do {
            use_mnt(copy);
            copy = source_mnt;
        } while (cond);
    }
}
"#;

const POS_INNER_LOOP_READ: &str = r#"
void f(struct mount *dest_mnt, struct mount *source_mnt, int cond)
{
    struct mount *m, *copy;
    for (m = dest_mnt; m; m = next_group(m, dest_mnt)) {
        if (m == dest_mnt) {
            copy = source_mnt;
        }
        for (int j = 0; j < cond; j++) {
            use_mnt(copy);
        }
    }
}
"#;

const POS_PRE_LOOP_ALIAS: &str = r#"
void f(struct mount *dest_mnt, struct mount *source_mnt, int cond)
{
    struct mount *m, *copy;
    m = dest_mnt;
    for (; m; m = next_group(m, dest_mnt)) {
        if (m == dest_mnt) {
            copy = source_mnt;
        }
        do {
            use_mnt(copy);
            copy = source_mnt;
        } while (cond);
    }
}
"#;

const POS_PRE_LOOP_WHILE_ALIAS: &str = r#"
void f(struct mount *dest_mnt, struct mount *source_mnt, int cond)
{
    struct mount *m, *copy;
    m = dest_mnt;
    while (m) {
        if (m == dest_mnt) {
            copy = source_mnt;
        }
        do {
            use_mnt(copy);
            copy = source_mnt;
        } while (cond);
        m = next_group(m, dest_mnt);
    }
}
"#;

const NEG_PRE_LOOP_CONDITIONAL_ALIAS: &str = r#"
void f(struct mount *dest_mnt, struct mount *other, struct mount *source_mnt, int cond)
{
    struct mount *m, *copy;
    m = other;
    if (cond) {
        m = dest_mnt;
    }
    for (; m; m = next_group(m, dest_mnt)) {
        if (m == dest_mnt) {
            copy = source_mnt;
        }
        do {
            use_mnt(copy);
            copy = source_mnt;
        } while (cond);
    }
}
"#;

const POS_ORDINARY_BEFORE_ASSIGN: &str = r#"
void f(struct mount *dest_mnt, struct mount *source_mnt, int cond)
{
    struct mount *m, *copy;
    int t;
    for (m = dest_mnt; m; m = next_group(m, dest_mnt)) {
        t = 0;
        (void)t;
        if (m == dest_mnt) {
            t = 1;
            (void)t;
            copy = source_mnt;
        }
        do {
            use_mnt(copy);
            copy = source_mnt;
        } while (cond);
    }
}
"#;

const NEG_ALIAS_PREFIX_WRITE: &str = r#"
void f(struct mount *dest_mnt, struct mount *other, struct mount *source_mnt, int cond)
{
    struct mount *m, *copy;
    for (m = dest_mnt; m; m = next_group(m, dest_mnt)) {
        m = other;
        if (m == dest_mnt) {
            copy = source_mnt;
        }
        do {
            use_mnt(copy);
            copy = source_mnt;
        } while (cond);
    }
}
"#;

const NEG_COND_WRITES_M: &str = r#"
void f(struct mount *dest_mnt, struct mount *source_mnt, int cond)
{
    struct mount *m, *copy;
    for (m = dest_mnt; (m = next_group(m, dest_mnt)) != 0; m = next_group(m, dest_mnt)) {
        if (m == dest_mnt) {
            copy = source_mnt;
        }
        do {
            use_mnt(copy);
            copy = source_mnt;
        } while (cond);
    }
}
"#;

const NEG_COND_WRITES_DEST: &str = r#"
void f(struct mount *dest_mnt, struct mount *other, struct mount *source_mnt, int cond)
{
    struct mount *m, *copy;
    for (m = dest_mnt; m && (dest_mnt = other); m = next_group(m, dest_mnt)) {
        if (m == dest_mnt) {
            copy = source_mnt;
        }
        do {
            use_mnt(copy);
            copy = source_mnt;
        } while (cond);
    }
}
"#;

const NEG_NOT_ALIAS: &str = r#"
void f(struct mount *dest_mnt, struct mount *other, struct mount *source_mnt, int cond)
{
    struct mount *m, *copy;
    for (m = other; m; m = next_group(m, dest_mnt)) {
        if (m == dest_mnt) {
            copy = source_mnt;
        }
        do {
            use_mnt(copy);
            copy = source_mnt;
        } while (cond);
    }
}
"#;

const NEG_PLAIN_IF_OTHER: &str = r#"
void f(struct mount *dest_mnt, struct mount *other, struct mount *source_mnt, int cond)
{
    struct mount *m, *copy;
    for (m = dest_mnt; m; m = next_group(m, dest_mnt)) {
        if (m == other) {
            copy = source_mnt;
        }
        do {
            use_mnt(copy);
            copy = source_mnt;
        } while (cond);
    }
}
"#;

const NEG_ASSIGN_ONLY_ELSE: &str = r#"
void f(struct mount *dest_mnt, struct mount *source_mnt, int cond)
{
    struct mount *m, *copy;
    for (m = dest_mnt; m; m = next_group(m, dest_mnt)) {
        if (m == dest_mnt) {
            (void)m;
        } else {
            copy = source_mnt;
        }
        do {
            use_mnt(copy);
            copy = source_mnt;
        } while (cond);
    }
}
"#;

const NEG_ASSIGN_CONDITIONAL_IF: &str = r#"
void f(struct mount *dest_mnt, struct mount *source_mnt, int cond)
{
    struct mount *m, *copy;
    for (m = dest_mnt; m; m = next_group(m, dest_mnt)) {
        if (m == dest_mnt) {
            if (cond) {
                copy = source_mnt;
            }
        }
        do {
            use_mnt(copy);
            copy = source_mnt;
        } while (cond);
    }
}
"#;

const NEG_CONTINUE_BEFORE_ASSIGN: &str = r#"
void f(struct mount *dest_mnt, struct mount *source_mnt, int n, int cond)
{
    struct mount *m, *copy;
    for (m = dest_mnt; m; m = next_group(m, dest_mnt)) {
        if (m == dest_mnt) {
            if (n) {
                continue;
            }
            copy = source_mnt;
        }
        do {
            use_mnt(copy);
            copy = source_mnt;
        } while (cond);
    }
}
"#;

const NEG_NESTED_BLOCK_ASSIGN: &str = r#"
void f(struct mount *dest_mnt, struct mount *source_mnt, int cond)
{
    struct mount *m, *copy;
    for (m = dest_mnt; m; m = next_group(m, dest_mnt)) {
        if (m == dest_mnt) {
            {
                copy = source_mnt;
            }
        }
        do {
            use_mnt(copy);
            copy = source_mnt;
        } while (cond);
    }
}
"#;

const NEG_NESTED_BLOCK_BEFORE_ASSIGN: &str = r#"
void f(struct mount *dest_mnt, struct mount *source_mnt, int cond)
{
    struct mount *m, *copy;
    for (m = dest_mnt; m; m = next_group(m, dest_mnt)) {
        if (m == dest_mnt) {
            {
                (void)m;
            }
            copy = source_mnt;
        }
        do {
            use_mnt(copy);
            copy = source_mnt;
        } while (cond);
    }
}
"#;

const NEG_GOTO_ENTRY_LABEL: &str = r#"
void f(struct mount *dest_mnt, struct mount *source_mnt, int cond)
{
    struct mount *m, *copy;
    if (cond) {
        goto L;
    }
    for (m = dest_mnt; m; m = next_group(m, dest_mnt)) {
        if (m == dest_mnt) {
            copy = source_mnt;
        }
        do {
L:
            use_mnt(copy);
            copy = source_mnt;
        } while (cond);
    }
}
"#;

const NEG_TARGET_ADDRESS: &str = r#"
void f(struct mount *dest_mnt, struct mount *source_mnt, int cond)
{
    struct mount *m, *copy;
    for (m = dest_mnt; m; m = next_group(m, dest_mnt)) {
        if (m == dest_mnt) {
            copy = source_mnt;
            continue;
        }
        do {
            use_mnt(copy);
            struct mount **p = &copy;
            copy = source_mnt;
            (void)p;
        } while (cond);
    }
}
"#;

const NEG_TARGET_VOLATILE: &str = r#"
void f(int dest_mnt, int source_mnt, int cond)
{
    int m;
    volatile int copy;
    for (m = dest_mnt; m; m = next_i(m, dest_mnt)) {
        if (m == dest_mnt) {
            copy = source_mnt;
        }
        do {
            use_int(copy);
            copy = source_mnt;
        } while (cond);
    }
}
"#;

const NEG_ALIAS_VOLATILE: &str = r#"
void f(int dest_mnt, int source_mnt, int cond)
{
    volatile int m;
    int copy;
    for (m = dest_mnt; m; m = next_i(m, dest_mnt)) {
        if (m == dest_mnt) {
            copy = source_mnt;
        }
        do {
            use_int(copy);
            copy = source_mnt;
        } while (cond);
    }
}
"#;

const NEG_ALIAS_ADDRESS: &str = r#"
void f(int dest_mnt, int source_mnt, int cond)
{
    int m, copy;
    int *pm;
    pm = &m;
    for (m = dest_mnt; m; m = next_i(m, dest_mnt)) {
        if (m == dest_mnt) {
            copy = source_mnt;
        }
        do {
            use_int(copy);
            copy = source_mnt;
        } while (cond);
    }
    (void)pm;
}
"#;

const NEG_READ_BEFORE_ASSIGN: &str = r#"
void f(struct mount *dest_mnt, struct mount *source_mnt, int cond)
{
    struct mount *m, *copy;
    for (m = dest_mnt; m; m = next_group(m, dest_mnt)) {
        if (m == dest_mnt) {
            use_mnt(copy);
            copy = source_mnt;
        }
        do {
            use_mnt(copy);
            copy = source_mnt;
        } while (cond);
    }
}
"#;

const NEG_READ_BEFORE_GUARD: &str = r#"
void f(struct mount *dest_mnt, struct mount *source_mnt, int cond)
{
    struct mount *m, *copy;
    for (m = dest_mnt; m; m = next_group(m, dest_mnt)) {
        use_mnt(copy);
        if (m == dest_mnt) {
            copy = source_mnt;
        }
        do {
            use_mnt(copy);
            copy = source_mnt;
        } while (cond);
    }
}
"#;

const NEG_ASSIGN_RHS_READS_TARGET: &str = r#"
void f(struct mount *dest_mnt, struct mount *source_mnt, int cond)
{
    struct mount *m, *copy;
    for (m = dest_mnt; m; m = next_group(m, dest_mnt)) {
        if (m == dest_mnt) {
            copy = copy;
        }
        do {
            use_mnt(copy);
            copy = source_mnt;
        } while (cond);
    }
}
"#;

const NEG_COMPOUND_NOT_PURE: &str = r#"
void f(int dest_mnt, int source_mnt, int cond)
{
    int m, copy;
    for (m = dest_mnt; m; m = next_i(m, dest_mnt)) {
        if (m == dest_mnt) {
            copy += source_mnt;
        }
        do {
            use_int(copy);
            copy = source_mnt;
        } while (cond);
    }
}
"#;

#[test]
fn pnode_first_iteration_alias_guarded_inner_loop_reads_clean() {
    check_clean("r18c77-pos-pnode", &with_helpers(POS_PNODE));
}

#[test]
fn no_else_alias_guarded_inner_loop_reads_clean() {
    check_clean("r18c77-pos-no-else", &with_helpers(POS_NO_ELSE));
}

#[test]
fn continue_after_assignment_reads_clean() {
    check_clean(
        "r18c77-pos-continue-after-assign",
        &with_helpers(POS_CONTINUE_AFTER_ASSIGN),
    );
}

#[test]
fn inner_for_loop_read_after_guarded_assignment_reads_clean() {
    check_clean(
        "r18c77-pos-inner-for-read",
        &with_helpers(POS_INNER_LOOP_READ),
    );
}

#[test]
fn pre_loop_straight_line_alias_reads_clean() {
    check_clean("r18c77-pos-pre-loop-for", &with_helpers(POS_PRE_LOOP_ALIAS));
    check_clean(
        "r18c77-pos-pre-loop-while",
        &with_helpers(POS_PRE_LOOP_WHILE_ALIAS),
    );
}

#[test]
fn ordinary_statements_before_first_iteration_assignment_read_clean() {
    check_clean(
        "r18c77-pos-ordinary-before-assign",
        &with_helpers(POS_ORDINARY_BEFORE_ASSIGN),
    );
}

#[test]
fn alias_prefix_write_still_reports() {
    check_has_uninit(
        "r18c77-neg-prefix-write",
        &with_helpers(NEG_ALIAS_PREFIX_WRITE),
    );
}

#[test]
fn conditional_pre_loop_alias_still_reports() {
    check_has_uninit(
        "r18c77-neg-pre-loop-conditional",
        &with_helpers(NEG_PRE_LOOP_CONDITIONAL_ALIAS),
    );
}

#[test]
fn condition_write_to_alias_still_reports() {
    check_has_uninit("r18c77-neg-cond-write-m", &with_helpers(NEG_COND_WRITES_M));
    check_has_uninit(
        "r18c77-neg-cond-write-dest",
        &with_helpers(NEG_COND_WRITES_DEST),
    );
}

#[test]
fn non_alias_loop_init_still_reports() {
    check_has_uninit("r18c77-neg-not-alias", &with_helpers(NEG_NOT_ALIAS));
}

#[test]
fn plain_if_equality_without_alias_still_reports() {
    check_has_uninit(
        "r18c77-neg-plain-if-other",
        &with_helpers(NEG_PLAIN_IF_OTHER),
    );
}

#[test]
fn assignment_only_in_else_still_reports() {
    check_has_uninit(
        "r18c77-neg-assign-only-else",
        &with_helpers(NEG_ASSIGN_ONLY_ELSE),
    );
}

#[test]
fn conditional_assignment_in_then_still_reports() {
    check_has_uninit(
        "r18c77-neg-conditional-assign",
        &with_helpers(NEG_ASSIGN_CONDITIONAL_IF),
    );
}

#[test]
fn continue_before_assignment_still_reports() {
    check_has_uninit(
        "r18c77-neg-continue-before-assign",
        &with_helpers(NEG_CONTINUE_BEFORE_ASSIGN),
    );
}

#[test]
fn assignment_in_nested_block_still_reports() {
    check_has_uninit(
        "r18c77-neg-nested-block-assign",
        &with_helpers(NEG_NESTED_BLOCK_ASSIGN),
    );
    check_has_uninit(
        "r18c77-neg-nested-block-before-assign",
        &with_helpers(NEG_NESTED_BLOCK_BEFORE_ASSIGN),
    );
}

#[test]
fn goto_into_loop_body_label_still_reports() {
    check_has_uninit(
        "r18c77-neg-goto-entry-label",
        &with_helpers(NEG_GOTO_ENTRY_LABEL),
    );
}

#[test]
fn addressed_or_volatile_target_still_reports() {
    check_has_uninit(
        "r18c77-neg-target-address",
        &with_helpers(NEG_TARGET_ADDRESS),
    );
    check_has_uninit(
        "r18c77-neg-target-volatile",
        &with_helpers(NEG_TARGET_VOLATILE),
    );
}

#[test]
fn volatile_or_addressed_alias_still_reports() {
    check_has_uninit(
        "r18c77-neg-alias-volatile",
        &with_helpers(NEG_ALIAS_VOLATILE),
    );
    check_has_uninit("r18c77-neg-alias-address", &with_helpers(NEG_ALIAS_ADDRESS));
}

#[test]
fn read_before_assignment_or_guard_still_reports() {
    check_has_uninit(
        "r18c77-neg-read-before-assign",
        &with_helpers(NEG_READ_BEFORE_ASSIGN),
    );
    check_has_uninit(
        "r18c77-neg-read-before-guard",
        &with_helpers(NEG_READ_BEFORE_GUARD),
    );
}

#[test]
fn assignment_rhs_reading_target_still_reports() {
    check_has_uninit(
        "r18c77-neg-rhs-reads-target",
        &with_helpers(NEG_ASSIGN_RHS_READS_TARGET),
    );
    check_has_uninit(
        "r18c77-neg-compound-not-pure",
        &with_helpers(NEG_COMPOUND_NOT_PURE),
    );
}
