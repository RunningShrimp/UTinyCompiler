//! r18-c68: soundness regressions for dead switch tails, local enumerator
//! shadowing, and restoration of outer shadowed guard/flag state.
//!
//! Every C source below is checked with `clang -fsyntax-only -std=gnu11`
//! before being wired into a test.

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

fn check_uninit(tag: &str, src: &str) {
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
fn switch_dead_assign_reports_uninit() {
    let src = r#"int f(int k)
{
    int x;
    switch (k) {
    case 0:
        break;
        x = 1;
    default:
        break;
    }
    return x;
}
"#;
    check_uninit("r18c68-switch-dead-assign", src);
}

#[test]
fn switch_dead_ifelse_init_reports_uninit() {
    let src = r#"int f(int k, int d)
{
    int x;
    switch (k) {
    case 0:
        break;
        if (d)
            x = 1;
        else
            x = 2;
    default:
        break;
    }
    return x;
}
"#;
    check_uninit("r18c68-switch-dead-ifelse-init", src);
}

#[test]
fn switch_dead_block_init_reports_uninit() {
    let src = r#"int f(int k, int d)
{
    int x;
    switch (k) {
    case 0:
        break;
        {
            if (d)
                x = 1;
            else
                x = 2;
        }
    default:
        break;
    }
    return x;
}
"#;
    check_uninit("r18c68-switch-dead-block-init", src);
}

#[test]
fn switch_dead_block_flow_reports_uninit() {
    let src = r#"int f(int k, int p)
{
    int huge;
    if (!p)
        return 0;
    switch (k) {
    case 0:
        p = 0;
        break;
        {
            {
                if (!p)
                    return 1;
                else
                    return 2;
            }
        }
    default:
        break;
    }
    if (p)
        huge = 1;
    return huge;
}
"#;
    check_uninit("r18c68-switch-dead-block-flow", src);
}

#[test]
fn switch_dead_ifelse_both_return_reports_uninit() {
    let src = r#"int f(int k, int p)
{
    int huge;
    if (!p)
        return 0;
    switch (k) {
    case 0:
        p = 0;
        break;
        if (!p)
            return 1;
        else
            return 2;
    default:
        break;
    }
    if (p)
        huge = 1;
    return huge;
}
"#;
    check_uninit("r18c68-switch-dead-ifelse-both-return", src);
}

#[test]
fn switch_dead_const_if_flow_reports_uninit() {
    let src = r#"int f(int k, int p)
{
    int huge;
    if (!p)
        return 0;
    switch (k) {
    case 0:
        p = 0;
        break;
        if (1) {
            if (!p)
                return 1;
            else
                return 2;
        }
    default:
        break;
    }
    if (p)
        huge = 1;
    return huge;
}
"#;
    check_uninit("r18c68-switch-dead-const-if-flow", src);
}

#[test]
fn switch_dead_flag_activation_reports_uninit() {
    let src = r#"int f(int k, int d, int c)
{
    int x;
    int flag = 0;
    if (c) {
        flag = 1;
    }
    switch (k) {
    case 0:
        break;
        if (d) {
            x = 1;
            flag = 1;
        } else {
            flag = 0;
        }
    default:
        break;
    }
    if (flag)
        return x;
    return 0;
}
"#;
    check_uninit("r18c68-switch-dead-flag-activation", src);
}

#[test]
fn switch_dead_direct_flag_activation_reports_uninit() {
    let src = r#"int f(int k, int c)
{
    int x;
    int flag = 0;
    if (c)
        flag = 1;
    switch (k) {
    case 0:
        break;
        x = 1;
        flag = 1;
    default:
        break;
    }
    if (flag)
        return x;
    return 0;
}
"#;
    check_uninit("r18c68-switch-dead-direct-flag-activation", src);
}

#[test]
fn switch_dead_incdec_reports_uninit() {
    let src = r#"int f(int k)
{
    int x;
    switch (k) {
    case 0:
        break;
        x++;
    default:
        break;
    }
    return x;
}
"#;
    check_uninit("r18c68-switch-dead-incdec", src);
}

#[test]
fn switch_dead_compound_reports_uninit() {
    let src = r#"int f(int k)
{
    int x;
    switch (k) {
    case 0:
        break;
        x += 1;
    default:
        break;
    }
    return x;
}
"#;
    check_uninit("r18c68-switch-dead-compound", src);
}

#[test]
fn switch_dead_const_if_arms_reports_uninit() {
    let src = r#"int f(int k)
{
    int x;
    switch (k) {
    case 0:
        break;
        if (1)
            x = 1;
    default:
        break;
    }
    return x;
}
int g(int k)
{
    int x;
    switch (k) {
    case 0:
        break;
        if (0)
            x = 1;
        else
            x = 2;
    default:
        break;
    }
    return x;
}
"#;
    check_uninit("r18c68-switch-dead-const-if-arms", src);
}

#[test]
fn switch_dead_member_root_write_keeps_flow_fact_clean() {
    let src = r#"void panic(const char *fmt, ...) __attribute__((noreturn));
struct S { int x; };
int f(int k, struct S *p)
{
    int huge;
    if (!p)
        panic("null");
    switch (k) {
    case 0:
        break;
        p->x = 1;
    default:
        break;
    }
    if (p)
        huge = 1;
    return huge;
}
"#;
    check_clean("r18c68-switch-dead-member-root", src);
}

#[test]
fn switch_dead_index_root_write_keeps_flow_fact_clean() {
    let src = r#"void panic(const char *fmt, ...) __attribute__((noreturn));
int f(int k, int *p)
{
    int huge;
    if (!p)
        panic("null");
    switch (k) {
    case 0:
        break;
        p[0] = 1;
    default:
        break;
    }
    if (p)
        huge = 1;
    return huge;
}
"#;
    check_clean("r18c68-switch-dead-index-root", src);
}

#[test]
fn enum_shadow_flag_reports_uninit() {
    let src = r#"int f(int c, int p)
{
    int x;
    int flag = 0;
    if (c) {
        if (p)
            x = 1;
        flag = 1;
    }
    {
        enum { flag = 1 };
        if (flag) {
            if (p)
                return x;
        }
    }
    return 0;
}
"#;
    check_uninit("r18c68-enum-shadow-flag", src);
}

#[test]
fn enum_shadow_flag_typedef_reports_uninit() {
    let src = r#"int f(int c, int p)
{
    int x;
    int flag = 0;
    if (c) {
        if (p)
            x = 1;
        flag = 1;
    }
    {
        typedef enum { flag = 1 } E;
        if (flag) {
            if (p)
                return x;
        }
    }
    return 0;
}
"#;
    check_uninit("r18c68-enum-shadow-flag-typedef", src);
}

#[test]
fn enum_shadow_flag_nested_block_reports_uninit() {
    let src = r#"int f(int c, int p)
{
    int x;
    int flag = 0;
    if (c) {
        if (p)
            x = 1;
        flag = 1;
    }
    {
        {
            enum { flag = 1 };
            if (flag) {
                if (p)
                    return x;
            }
        }
    }
    return 0;
}
"#;
    check_uninit("r18c68-enum-shadow-nested-block", src);
}

#[test]
fn enum_shadow_flag_for_init_reports_uninit() {
    let src = r#"int f(int c, int p)
{
    int x;
    int flag = 0;
    if (c) {
        if (p)
            x = 1;
        flag = 1;
    }
    for (enum { flag = 1 } e = c; e; e = 0) {
        if (flag) {
            if (p)
                return x;
        }
        break;
    }
    return 0;
}
"#;
    check_uninit("r18c68-enum-shadow-for-init", src);
}

#[test]
fn enum_shadow_param_flag_reports_uninit() {
    let src = r#"int f(int c, int p, int flag)
{
    int x;
    flag = 0;
    if (c) {
        if (p)
            x = 1;
        flag = 1;
    }
    {
        enum { flag = 1 };
        if (flag) {
            if (p)
                return x;
        }
    }
    return 0;
}
"#;
    check_uninit("r18c68-enum-shadow-param", src);
}

#[test]
fn enum_shadow_flag_after_block_outer_guard_clean() {
    let src = r#"void panic(const char *fmt, ...) __attribute__((noreturn));
int f(int c, int p)
{
    int x;
    int flag = 0;
    if (c) {
        if (p)
            x = 1;
        flag = 1;
    }
    {
        enum { flag = 0 };
        if (flag)
            return 0;
    }
    if (!flag)
        panic("flag");
    if (p)
        return x;
    return 0;
}
"#;
    check_clean("r18c68-enum-shadow-after-block-guard", src);
}

#[test]
fn enum_shadow_outer_pointer_restored_clean() {
    let src = r#"int f(int c)
{
    int *ptr = 0;
    {
        enum { ptr = 1 };
        if (ptr != 1)
            return 1;
    }
    if (c)
        return (int)(long)ptr;
    return 0;
}
"#;
    check_clean("r18c68-enum-shadow-outer-pointer", src);
}

#[test]
fn local_enum_switch_case_and_const_expr_clean() {
    let src = r#"int f(int c)
{
    enum { E_A = 1, E_B = 2 };
    switch (c) {
    case E_A:
        return 1;
    case E_B:
        return 2;
    default:
        return 0;
    }
}
int g(void)
{
    typedef enum { FLAG_ONE = 1 } E;
    enum { FLAG_TWO = FLAG_ONE + 1 };
    int arr[FLAG_TWO];
    arr[0] = FLAG_TWO;
    return (int)(sizeof(arr) / sizeof(arr[0])) + arr[0];
}
"#;
    check_clean("r18c68-local-enum-const-expr", src);
}

#[test]
fn local_enum_block_scopes_removed_clean() {
    let src = r#"int f(void)
{
    {
        enum { E_LOCAL = 3 };
        int y = E_LOCAL;
        if (y != 3)
            return 1;
    }
    {
        enum { E_LOCAL = 4 };
        int z = E_LOCAL;
        if (z != 4)
            return 2;
    }
    return 0;
}
"#;
    check_clean("r18c68-local-enum-block-scopes", src);
}

#[test]
fn shadow_inner_preserves_outer_guard_clean() {
    let src = r#"void panic(const char *fmt, ...) __attribute__((noreturn));
int f(int c, int p)
{
    int x;
    int flag = 0;
    if (c) {
        if (p)
            x = 1;
        flag = 1;
    }
    {
        int flag = 2;
        flag++;
    }
    if (!flag)
        panic("flag");
    if (p)
        return x;
    return 0;
}
"#;
    check_clean("r18c68-shadow-inner-preserves-guard", src);
}

#[test]
fn shadow_inner_reassign_preserves_outer_guard_clean() {
    let src = r#"void panic(const char *fmt, ...) __attribute__((noreturn));
int f(int c, int p)
{
    int x;
    int flag = 0;
    if (c) {
        if (p)
            x = 1;
        flag = 1;
    }
    {
        int flag = 2;
        flag = 3;
        flag++;
        if (flag)
            flag = 4;
    }
    if (!flag)
        panic("flag");
    if (p)
        return x;
    return 0;
}
"#;
    check_clean("r18c68-shadow-inner-reassign-preserves-guard", src);
}

#[test]
fn shadow_nested_preserves_outer_guard_clean() {
    let src = r#"void panic(const char *fmt, ...) __attribute__((noreturn));
int f(int c, int p)
{
    int x;
    int flag = 0;
    if (c) {
        if (p)
            x = 1;
        flag = 1;
    }
    {
        int flag = 2;
        {
            int flag = 3;
            flag++;
        }
        flag = 4;
    }
    if (!flag)
        panic("flag");
    if (p)
        return x;
    return 0;
}
"#;
    check_clean("r18c68-shadow-nested-preserves-guard", src);
}

#[test]
fn shadow_inner_writes_outer_condition_reports_uninit() {
    let src = r#"void panic(const char *fmt, ...) __attribute__((noreturn));
int f(int c, int p)
{
    int x;
    int flag = 0;
    if (c) {
        if (p)
            x = 1;
        flag = 1;
    }
    {
        int flag = 2;
        p = 1;
        flag++;
    }
    if (!flag)
        panic("flag");
    if (p)
        return x;
    return 0;
}
"#;
    check_uninit("r18c68-shadow-writes-outer-condition", src);
}

#[test]
fn shadow_inner_addressed_outer_flag_reports_uninit() {
    let src = r#"void panic(const char *fmt, ...) __attribute__((noreturn));
int f(int c, int p)
{
    int x;
    int flag = 0;
    int *pf = &flag;
    (void)pf;
    if (c) {
        if (p)
            x = 1;
        flag = 1;
    }
    {
        int flag = 2;
        flag++;
    }
    if (!flag)
        panic("flag");
    if (p)
        return x;
    return 0;
}
"#;
    check_uninit("r18c68-shadow-addressed-outer-flag", src);
}

#[test]
fn shadow_pointer_alias_writes_outer_condition_reports_uninit() {
    let src = r#"void panic(const char *fmt, ...) __attribute__((noreturn));
int f(int c, int p)
{
    int x;
    int flag = 0;
    if (c) {
        if (p)
            x = 1;
        flag = 1;
    }
    {
        int flag = 2;
        int *q = &p;
        *q = 1;
        flag++;
    }
    if (!flag)
        panic("flag");
    if (p)
        return x;
    return 0;
}
"#;
    check_uninit("r18c68-shadow-pointer-alias-writes-p", src);
}

#[test]
fn c66_c67_regression_shapes_still_clean() {
    let mm_init = r#"void panic(const char *fmt, ...) __attribute__((noreturn));
int get_table(int c);
int f(int c, int log2qty)
{
    int virt;
    int huge;
    int table;
    do {
        virt = 0;
        table = get_table(c);
        if (c) {
            table = get_table(c + 1);
            virt = 1;
            if (table)
                huge = 1;
        }
    } while (!table && log2qty-- > 0);
    if (!table)
        panic("Failed to allocate hash table");
    return virt ? (huge ? 1 : 2) : 3;
}
"#;
    check_clean("r18c68-reg-mm-init", mm_init);
    let early = r#"void panic(const char *fmt, ...) __attribute__((noreturn));
int f(int p)
{
    int huge;
    if (p)
        huge = 1;
    if (!p)
        panic("no p");
    return huge;
}
int g(int p)
{
    int huge;
    if (p)
        huge = 1;
    if (!p)
        return 0;
    return huge;
}
int h(int p)
{
    int huge;
    if (p)
        huge = 1;
    else
        panic("no p");
    return huge;
}
int nested(int p, int q)
{
    int huge;
    if (p)
        huge = 1;
    if (!p) {
        if (q)
            panic("q");
        panic("p");
    }
    if (!p)
        panic("p2");
    return huge;
}
"#;
    check_clean("r18c68-reg-early-exits", early);
    let flag = r#"void panic(const char *fmt, ...) __attribute__((noreturn));
int f(int c, int p)
{
    int x;
    int flag = 0;
    if (c) {
        if (p)
            x = 1;
        flag = 1;
    }
    if (!flag)
        panic("flag");
    if (p)
        return x;
    return 0;
}
"#;
    check_clean("r18c68-reg-flag-truthy", flag);
    let switch_src = r#"void panic(const char *fmt, ...) __attribute__((noreturn));
int f(int k, int p)
{
    int huge;
    if (!p)
        return 0;
    switch (k) {
    case 0:
        if (p)
            huge = 1;
        return huge;
    default:
        return 0;
    }
}
int g(int k, int p)
{
    int huge = 0;
    switch (k) {
    case 0:
        if (!p)
            panic("p");
        if (p)
            huge = 1;
        break;
    default:
        break;
    }
    return huge;
}
"#;
    check_clean("r18c68-reg-switch-normal", switch_src);
    let scatterlist = r#"extern int sink;
static void use2(void *p, unsigned int v) { sink += (p != 0) + (int)v; }
#define NULL ((void *)0)
extern void *next_sg;
int f(int cond)
{
    void *prv;
    unsigned int prv_max_ents;
    prv = NULL;
    do {
        if (prv)
            use2(prv, prv_max_ents);
        prv = next_sg;
        prv_max_ents = 4;
    } while (cond);
    return 0;
}
"#;
    check_clean("r18c68-reg-scatterlist", scatterlist);
    let page_alloc = r#"extern int sink;
static void use2(void *p, unsigned int v) { sink += (p != 0) + (int)v; }
#define WARN_ONCE(x) ({ if (x) sink += 1; 1; })
struct page { unsigned long flags; };
extern struct page *pfn_to_page(unsigned long pfn);
extern void free_prepared_contig_range(struct page *p, unsigned long n);
extern unsigned long memdesc_section(unsigned long flags);
extern int keep_page(struct page *p);
void f(unsigned long pfn, unsigned long nr_pages, int frozen)
{
    struct page *page, *start = (void *)0;
    unsigned long nr_start = 0;
    unsigned long start_sec;
    unsigned long i;
    for (i = 0; i < nr_pages; i++) {
        int can_free = 1;
        page = pfn_to_page(pfn + i);
        WARN_ONCE(i == 3);
        if (!frozen)
            can_free = keep_page(page);
        if (!can_free) {
            if (start) {
                free_prepared_contig_range(start, i - nr_start);
                start = (void *)0;
            }
            continue;
        }
        if (start && memdesc_section(page->flags) != start_sec) {
            free_prepared_contig_range(start, i - nr_start);
            start = page;
            nr_start = i;
            start_sec = memdesc_section(page->flags);
        } else if (!start) {
            start = page;
            nr_start = i;
            start_sec = memdesc_section(page->flags);
        }
    }
    if (start)
        free_prepared_contig_range(start, nr_pages - nr_start);
}
"#;
    check_clean("r18c68-reg-page-alloc", page_alloc);
}
