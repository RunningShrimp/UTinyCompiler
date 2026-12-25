//! r18 card 55: condition guards must not be invalidated by writes in the
//! branch that initializes the guarded local, and a non-constant assignment to
//! a boolean/integer flag still implies that locals initialized at that point
//! remain initialized when the flag is later truthy.

mod common;

use common::lir_testkit::TempProject;
use utiny_compiler::{ProjectInput, Session};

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

fn check_clean(tag: &str, src: &str) {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let out = Session::new().check(&manifest_in(&p));
    assert!(
        out.ok,
        "{tag}: check must accept the TU, got: {:?}",
        diags_of(&out)
    );
}

fn check_has_uninit(tag: &str, src: &str) {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let out = Session::new().check(&manifest_in(&p));
    let diags = diags_of(&out);
    assert!(
        !out.ok
            && out
                .diagnostics
                .iter()
                .any(|d| d.code == "E-CHECK-UNINIT-READ"),
        "{tag}: check must reject the TU with E-CHECK-UNINIT-READ, got {diags:?}"
    );
}

#[test]
fn sysfs_group_shape_is_clean() {
    let src = "\
struct group { const char *name; };
struct kernfs_node { int x; };
struct kobj { struct kernfs_node *sd; };
static struct kobj *kobj;
struct kernfs_node *find_kn(struct group *);
struct kernfs_node *create_kn(struct group *, int);
int kn_is_err(struct kernfs_node *);
int mode_bad(int);
void kernfs_get(struct kernfs_node *);
int internal_create_group(struct group *grp, int mode, int update)
{
    struct kernfs_node *kn;
    if (grp->name) {
        if (update) {
            kn = find_kn(grp);
            if (!kn)
                update = 0;
            else if (mode_bad(mode))
                return 0;
        }
        if (!update) {
            if (!mode)
                return 0;
            kn = create_kn(grp, mode);
            if (kn_is_err(kn))
                return -1;
        }
    } else {
        kn = kobj->sd;
    }
    kernfs_get(kn);
    return 0;
}
int main(void) { return 0; }
";
    check_clean("sysfs-group-shape", src);
}

#[test]
fn sysfs_update_flag_variants_are_clean() {
    let variants = [
        (
            "sysfs-param-update",
            "\
struct node { int x; };
struct node *get_node(int);
void use_node(struct node *);
int f(int update, int bad)
{
    struct node *k;
    if (update) {
        k = get_node(1);
        if (!k)
            update = 0;
        else if (bad)
            return 0;
    }
    if (!update) {
        if (bad)
            return 0;
        k = get_node(2);
        if (!k)
            return -1;
    }
    use_node(k);
    return 0;
}
int main(void) { return f(1, 0) + f(0, 0); }
",
        ),
        (
            "sysfs-update-true-path",
            "\
struct node { int x; };
struct node *get_node(int);
void use_node(struct node *);
int f(int bad)
{
    struct node *k;
    int update = 1;
    if (update) {
        k = get_node(1);
        if (!k)
            update = 0;
        else if (bad)
            return 0;
    }
    if (!update) {
        k = get_node(2);
        if (!k)
            return -1;
    }
    use_node(k);
    return 0;
}
int main(void) { return f(0); }
",
        ),
        (
            "sysfs-update-false-path",
            "\
struct node { int x; };
struct node *get_node(int);
void use_node(struct node *);
int f(int bad)
{
    struct node *k;
    int update = 0;
    if (update) {
        k = get_node(1);
        if (!k)
            update = 0;
        else if (bad)
            return 0;
    }
    if (!update) {
        if (bad)
            return 0;
        k = get_node(2);
        if (!k)
            return -1;
    }
    use_node(k);
    return 0;
}
int main(void) { return f(0); }
",
        ),
        (
            "sysfs-second-if-else-reads-k",
            "\
struct node { int x; };
struct node *get_node(int);
void use_node(struct node *);
int f(int update, int bad)
{
    struct node *k;
    if (update) {
        k = get_node(1);
        if (!k)
            update = 0;
        else if (bad)
            return 0;
    }
    if (!update) {
        k = get_node(2);
    } else {
        use_node(k);
    }
    return 0;
}
int main(void) { return f(1, 0); }
",
        ),
    ];
    for (tag, src) in variants {
        check_clean(tag, src);
    }
}

#[test]
fn sysfs_guard_negative_shapes_still_report() {
    let cases = [
        (
            "neg-else-writes-flag",
            "\
int f(int c)
{
    int k;
    _Bool flag = 0;
    if (flag) {
        k = 1;
    } else {
        flag = 1;
    }
    if (flag)
        return k;
    return 0;
}
int main(void) { return f(1); }
",
        ),
        (
            "neg-else-conditionally-writes-flag",
            "\
int f(int c)
{
    int k;
    _Bool flag = 0;
    if (flag) {
        k = 1;
    } else {
        if (c)
            flag = 1;
    }
    if (flag)
        return k;
    return 0;
}
int main(void) { return f(1); }
",
        ),
        (
            "neg-no-guard",
            "\
int f(int c)
{
    int k;
    if (c)
        k = 1;
    return k;
}
int main(void) { return f(1); }
",
        ),
        (
            "neg-cond-false-then-writes-flag",
            "\
int f(int flag)
{
    int k;
    if (flag) {
        flag = 0;
    } else {
        k = 1;
    }
    if (!flag)
        return k;
    return 0;
}
int main(void) { return f(1); }
",
        ),
    ];
    for (tag, src) in cases {
        check_has_uninit(tag, src);
    }
}

#[test]
fn sysfs_initialization_branch_flag_write_keeps_guard() {
    let sources = [
        (
            "pos-then-writes-flag-unknown",
            "\
int foo(void);
int f(int flag)
{
    int k;
    if (flag) {
        k = 1;
        flag = foo();
    }
    if (flag)
        return k;
    return 0;
}
int main(void) { return f(1); }
",
        ),
        (
            "pos-then-writes-flag-true",
            "\
int f(void)
{
    int k;
    _Bool flag = 0;
    if (flag) {
        k = 1;
        flag = 1;
    }
    if (flag)
        return k;
    return 0;
}
int main(void) { return f(); }
",
        ),
    ];
    for (tag, src) in sources {
        check_clean(tag, src);
    }
}

#[test]
fn sysfs_escaped_or_overwritten_flag_still_reports() {
    let cases = [
        (
            "neg-flag-address-escape",
            "\
static void setf(int *p) { *p = 1; }
int foo(void);
int f(int flag)
{
    int k;
    if (flag) {
        k = 1;
        flag = foo();
    }
    setf(&flag);
    if (flag)
        return k;
    return 0;
}
int main(void) { return f(1); }
",
        ),
        (
            "neg-flag-intermediate-const-write",
            "\
int f(int flag)
{
    int k;
    if (flag) {
        k = 1;
    }
    flag = 0;
    if (flag)
        return k;
    return 0;
}
int main(void) { return f(1); }
",
        ),
        (
            "neg-flag-intermediate-unknown-write",
            "\
int foo(void);
int f(int flag)
{
    int k;
    if (flag) {
        k = 1;
    }
    flag = foo();
    if (flag)
        return k;
    return 0;
}
int main(void) { return f(1); }
",
        ),
    ];
    for (tag, src) in cases {
        check_has_uninit(tag, src);
    }
}

#[test]
fn io_apic_legacy_flag_shape_is_clean() {
    let src = "\
int mp_is_legacy_irq(int);
int find_mapping(void);
int find_other_mapping(void);
int alloc_isa_irq_from_domain(int, int);
int alloc_irq_from_domain(int);
void lock_ioapic(void);
void use_irq(int);
#define guard(x) lock_ioapic()
int mp_map_pin_to_irq(int flags, int idx, int c)
{
    _Bool legacy = 0;
    int irq;
    if (idx >= 0 && c) {
        irq = idx + 1;
        legacy = mp_is_legacy_irq(irq);
    }
    guard(mutex);
    if (!(flags & 4)) {
        if (!legacy)
            irq = find_mapping();
    } else {
        if (legacy) {
            irq = alloc_isa_irq_from_domain(7, irq);
        } else if ((irq = find_other_mapping()) == 0) {
            irq = alloc_irq_from_domain(3);
        }
    }
    use_irq(irq);
    return irq;
}
int main(void) { return mp_map_pin_to_irq(0, 0, 1) + mp_map_pin_to_irq(4, 1, 1); }
";
    check_clean("io-apic-legacy-shape", src);
}

#[test]
fn io_apic_nonconst_flag_negative_still_reports() {
    let cases = [
        (
            "neg-flag-true-branch-x-uninit",
            "\
int pred(void);
void use_x(int);
int f(int c)
{
    _Bool flag = 0;
    int x;
    if (c) {
        flag = 1;
    }
    if (flag)
        use_x(x);
    return 0;
}
int main(void) { return f(1); }
",
        ),
        (
            "neg-nonconst-flag-other-branch-init",
            "\
int pred(void);
int f(int c)
{
    _Bool flag = 0;
    int x;
    if (c) {
        flag = pred();
    } else {
        x = 1;
    }
    if (flag)
        return x;
    return 0;
}
int main(void) { return f(1); }
",
        ),
    ];
    for (tag, src) in cases {
        check_has_uninit(tag, src);
    }
}

#[test]
fn nonconst_flag_implication_soundness() {
    let clean_cases = [
        (
            "pos-nonconst-after-init",
            "\
int pred(void);
int f(int c)
{
    _Bool flag = 0;
    int x;
    if (c) {
        x = 1;
        flag = pred();
    }
    if (flag)
        return x;
    return 0;
}
int main(void) { return f(1); }
",
        ),
        (
            "pos-nonconst-init-before-flag-before-use",
            "\
int pred(void);
int f(int c)
{
    _Bool flag = 0;
    int x;
    if (c) {
        x = 1;
        flag = pred();
        x = 2;
    }
    if (flag)
        return x;
    return 0;
}
int main(void) { return f(1); }
",
        ),
    ];
    for (tag, src) in clean_cases {
        check_clean(tag, src);
    }

    let error_cases = [
        (
            "neg-nonconst-before-init-order",
            "\
int pred(void);
int f(int c)
{
    _Bool flag = 0;
    int x;
    if (c) {
        flag = pred();
        x = 1;
    }
    if (flag)
        return x;
    return 0;
}
int main(void) { return f(1); }
",
        ),
        (
            "neg-stale-implied-overwritten",
            "\
int pred(int);
int f(int c, int y)
{
    _Bool flag = 0;
    int v;
    if (c) {
        v = 1;
        flag = 1;
    }
    flag = pred(y);
    if (flag)
        return v;
    return 0;
}
int main(void) { return f(1, 0); }
",
        ),
    ];
    for (tag, src) in error_cases {
        check_has_uninit(tag, src);
    }
}
