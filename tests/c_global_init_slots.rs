//! r18-c50: the synthetic global initializer has a hard 1024 local-slot
//! budget (`MAX_LOCAL_SLOTS`). Two kernel TUs hit E-LOCAL-SLOT-LIMIT:
//! kernel/ucount.c's `[0 ... 1023]` designated table and a large
//! uncore_snbep TU whose cumulative globals + initialization temporaries
//! exceed 1024 slots. These tests pin the range-designator shape, the
//! large-TU split, cross-chunk dependency/cycle order, and ordinary global
//! initialization semantics.

mod common;

use utiny_compiler::{ProjectInput, Session};

use common::lir_testkit::{TempProject, build_c11, vm_exit_and_stdout};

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

fn vm_exit(tag: &str, src: &str) -> i32 {
    let p = TempProject::new(tag);
    let outcome = build_c11(&p, src);
    let (exit, _) = vm_exit_and_stdout(&outcome);
    exit
}

const RANGE_UCOUNTS_SHAPE: &str = r#"
struct hlist_nulls_node;
struct hlist_nulls_head { struct hlist_nulls_node *first; };
#define NULLS_MARKER(v) (1UL | (((long)(v)) << 1))
#define HLIST_NULLS_HEAD_INIT(n) { .first = (struct hlist_nulls_node *)NULLS_MARKER(n) }
static struct hlist_nulls_head ucounts_hashtable[1024] = {
    [0 ... 1023] = HLIST_NULLS_HEAD_INIT(0)
};
struct entry { void *first; int v; };
static struct entry zeroes[1024] = { [0 ... 1023] = { 0 } };
static struct entry designated[1024] = {
    [0 ... 1023] = { .first = (void *)7UL, .v = 5 },
    [17] = { .first = 0, .v = 42 },
    [1023] = { .first = (void *)9UL, .v = 99 },
};
int main(void)
{
    struct hlist_nulls_node *sentinel = (struct hlist_nulls_node *)1UL;
    if (ucounts_hashtable[0].first != sentinel) return 1;
    if (ucounts_hashtable[1023].first != sentinel) return 2;
    if (zeroes[0].first != 0 || zeroes[1023].first != 0) return 3;
    if (zeroes[0].v != 0 || zeroes[1023].v != 0) return 4;
    if (designated[0].first != (void *)7UL || designated[0].v != 5) return 5;
    if (designated[17].first != 0 || designated[17].v != 42) return 6;
    if (designated[1023].first != (void *)9UL || designated[1023].v != 99) return 7;
    return 0;
}
"#;

#[test]
fn range_designator_ucount_shape_checks_and_runs() {
    check_clean("global-init-range-ucount", RANGE_UCOUNTS_SHAPE);
    assert_eq!(
        vm_exit("global-init-range-ucount-vm", RANGE_UCOUNTS_SHAPE),
        0
    );
}

#[test]
fn large_tu_many_globals_split_init_functions() {
    let mut src = String::from(
        "\
static int seed = 41;
static int derived = seed + 1;
",
    );
    for i in 0..1100u32 {
        src.push_str(&format!("static int g{i:04} = {i};\n"));
    }
    src.push_str(
        "\
int main(void)
{
    if (g0000 != 0) return 1;
    if (g0500 != 500) return 2;
    if (g1023 != 1023) return 3;
    if (g1024 != 1024) return 4;
    if (g1099 != 1099) return 5;
    if (derived != 42) return 6;
    return 0;
}
",
    );
    check_clean("global-init-large-tu", &src);
    assert_eq!(vm_exit("global-init-large-tu-vm", &src), 0);
}

#[test]
fn dependency_and_cycle_globals_split_across_init_functions() {
    let mut src = String::from("struct node { struct node *peer; int v; };\n");
    for i in 0..63u32 {
        src.push_str(&format!("static int a{i:02} = {i};\n"));
    }
    // Sorted DFS order places m_node_b at index 63 (chunk 0) and
    // m_node_a at index 64 (chunk 1), so the cycle straddles the chunk cut.
    src.push_str(
        "\
static struct node m_node_a = { &m_node_b, 1 };
static struct node m_node_b = { &m_node_a, 2 };
",
    );
    for i in 0..1040u32 {
        src.push_str(&format!("static int z{i:04} = {i};\n"));
    }
    src.push_str(
        "\
static int zz_dep_base = 7;
static int zz_dep_use = zz_dep_base + 1;
static int *zz_dep_addr = &zz_dep_base;
int main(void)
{
    if (m_node_a.peer != &m_node_b || m_node_a.v != 1) return 1;
    if (m_node_b.peer != &m_node_a || m_node_b.v != 2) return 2;
    if (zz_dep_base != 7) return 3;
    if (zz_dep_use != 8) return 4;
    if (*zz_dep_addr != 7) return 5;
    if (a00 != 0 || a62 != 62) return 6;
    if (z0000 != 0 || z1039 != 1039) return 7;
    return 0;
}
",
    );
    check_clean("global-init-dep-split", &src);
    assert_eq!(vm_exit("global-init-dep-split-vm", &src), 0);
}

const ORDINARY_GLOBALS: &str = r#"
struct pair { int a; long b; };
static int scalar = 3;
static const int cval = 9;
static int arr[4] = { 1, 2, 3, 4 };
static struct pair sp = { .a = 5, .b = 6 };
static int *ap = &arr[2];
static int bump_counter = 10;
static void bump(void) { bump_counter = bump_counter + 1; }
int main(void)
{
    bump();
    if (scalar != 3 || cval != 9) return 1;
    if (arr[0] != 1 || arr[3] != 4) return 2;
    if (sp.a != 5 || sp.b != 6) return 3;
    if (*ap != 3) return 4;
    if (bump_counter != 11) return 5;
    return 0;
}
"#;

#[test]
fn ordinary_global_initializers_regression() {
    check_clean("global-init-ordinary", ORDINARY_GLOBALS);
    assert_eq!(vm_exit("global-init-ordinary-vm", ORDINARY_GLOBALS), 0);
}
