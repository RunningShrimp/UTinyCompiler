//! r18-c61: loop-entry null/zero guard with paired target initialization.
//!
//! A local initialized before the loop whose entry value is known null/zero
//! can guard a loop-carried read when every write that makes the guard
//! non-null/non-zero is followed by a plain assignment to the target on the
//! same statement path.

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

const USE2: &str = "\
extern int sink;
static void use2(void *p, unsigned int v) { sink += (p != 0) + (int)v; }
";

#[test]
fn scatterlist_do_while_null_guard_pairs_target_checks_clean() {
    let src = format!(
        "{USE2}\
extern void *next_sg;
int f(int cond)
{{
    void *prv;
    unsigned int prv_max_ents;
    prv = (void *)0;
    do {{
        if (prv)
            use2(prv, prv_max_ents);
        prv = next_sg;
        prv_max_ents = 4;
    }} while (cond);
    return 0;
}}
"
    );
    check_clean("scatterlist-guard", &src);
}

#[test]
fn page_alloc_for_continue_guard_pairs_both_branches_checks_clean() {
    let src = "\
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
";
    check_clean("page-alloc-guard", src);
}

#[test]
fn while_guard_write_after_read_paired_checks_clean() {
    let src = format!(
        "{USE2}\
void f(void *p, int c)
{{
    void *g = (void *)0;
    unsigned int x;
    while (c) {{
        if (g)
            use2(g, x);
        g = p;
        x = 1;
    }}
}}
"
    );
    check_clean("while-after-paired", &src);
}

#[test]
fn while_guard_write_before_read_paired_checks_clean() {
    let src = format!(
        "{USE2}\
void f(void *p, int c)
{{
    void *g = (void *)0;
    unsigned int x;
    while (c) {{
        g = p;
        x = 1;
        if (g)
            use2(g, x);
    }}
}}
"
    );
    check_clean("while-before-paired", &src);
}

#[test]
fn do_while_pairing_checks_clean() {
    let src = format!(
        "{USE2}\
void f(void *p, int c)
{{
    void *g = (void *)0;
    unsigned int x;
    do {{
        if (g)
            use2(g, x);
        g = p;
        x = 2;
    }} while (c);
}}
"
    );
    check_clean("do-while-paired", &src);
}

#[test]
fn integer_zero_guard_pairs_target_checks_clean() {
    let src = "\
extern int sink;
void f(int c, int p)
{
    int g = 0;
    int x;
    while (c) {
        if (g)
            sink += x;
        g = p;
        x = 2;
    }
}
";
    check_clean("integer-zero-guard", src);
}

#[test]
fn guard_without_target_pairing_still_reports() {
    let src = format!(
        "{USE2}\
void f(void *p, int c)
{{
    void *g = (void *)0;
    unsigned int x;
    while (c) {{
        if (g)
            use2(g, x);
        g = p;
    }}
}}
"
    );
    check_has_uninit("no-pair", &src);
}

#[test]
fn conditional_target_after_guard_write_still_reports() {
    let src = format!(
        "{USE2}\
void f(void *p, int c, int d)
{{
    void *g = (void *)0;
    unsigned int x;
    while (c) {{
        if (g)
            use2(g, x);
        g = p;
        if (d)
            x = 1;
    }}
}}
"
    );
    check_has_uninit("conditional-pair-after", &src);
}

#[test]
fn conditional_target_before_guard_write_still_reports() {
    let src = format!(
        "{USE2}\
void f(void *p, int c, int d)
{{
    void *g = (void *)0;
    unsigned int x;
    while (c) {{
        if (g)
            use2(g, x);
        if (d)
            x = 1;
        g = p;
    }}
}}
"
    );
    check_has_uninit("conditional-pair-before", &src);
}

#[test]
fn guard_write_before_read_unpaired_still_reports() {
    let src = format!(
        "{USE2}\
void f(void *p, int c)
{{
    void *g = (void *)0;
    unsigned int x;
    while (c) {{
        g = p;
        if (g)
            use2(g, x);
        x = 1;
    }}
}}
"
    );
    check_has_uninit("before-unpaired", &src);
}

#[test]
fn continue_skipping_target_pairing_still_reports() {
    let src = format!(
        "{USE2}\
void f(void *p, int c, int d)
{{
    void *g = (void *)0;
    unsigned int x;
    while (c) {{
        if (g)
            use2(g, x);
        g = p;
        if (d)
            continue;
        x = 1;
    }}
}}
"
    );
    check_has_uninit("continue-skips-pair", &src);
}

#[test]
fn guard_not_zero_at_entry_still_reports() {
    let src = format!(
        "{USE2}\
extern void *getp(void);
void f(int c)
{{
    void *g = getp();
    unsigned int x;
    while (c) {{
        if (g)
            use2(g, x);
        g = getp();
        x = 1;
    }}
}}
"
    );
    check_has_uninit("guard-entry-unknown", &src);
}

#[test]
fn guard_address_escape_still_reports() {
    let src = format!(
        "{USE2}\
extern void touch(void **p);
void f(void *p, int c)
{{
    void *g = (void *)0;
    unsigned int x;
    while (c) {{
        if (g)
            use2(g, x);
        g = p;
        x = 1;
        touch(&g);
    }}
}}
"
    );
    check_has_uninit("guard-address-escape", &src);
}

#[test]
fn guard_alias_write_through_address_still_reports() {
    let src = format!(
        "{USE2}\
void f(void *p, int c)
{{
    void *g = (void *)0;
    unsigned int x;
    while (c) {{
        if (g)
            use2(g, x);
        g = p;
        x = 1;
        *(&g) = p;
    }}
}}
"
    );
    check_has_uninit("guard-alias-write", &src);
}

#[test]
fn target_address_escape_still_reports() {
    let src = format!(
        "{USE2}\
void f(void *p, int c)
{{
    void *g = (void *)0;
    unsigned int x;
    unsigned int *px;
    while (c) {{
        if (g)
            use2(g, x);
        g = p;
        x = 1;
        px = &x;
        *px = 2;
    }}
}}
"
    );
    check_has_uninit("target-address-escape", &src);
}

#[test]
fn target_compound_write_is_not_a_pair_still_reports() {
    let src = format!(
        "{USE2}\
void f(void *p, int c)
{{
    void *g = (void *)0;
    unsigned int x;
    while (c) {{
        if (g)
            use2(g, x);
        g = p;
        x += 1;
    }}
}}
"
    );
    check_has_uninit("target-compound", &src);
}

#[test]
fn nested_loop_outer_guard_context_still_reports() {
    let src = format!(
        "{USE2}\
void f(void *p, int c, int n)
{{
    void *g = (void *)0;
    unsigned int x;
    int i, j;
    for (i = 0; i < n; i++) {{
        for (j = 0; j < n; j++) {{
            if (g)
                use2(g, x);
            g = p;
            x = 1;
        }}
    }}
}}
"
    );
    check_has_uninit("nested-loop-outer-ctx", &src);
}

#[test]
fn guard_increment_write_still_reports() {
    let src = format!(
        "{USE2}\
void f(int c)
{{
    char *g = (char *)0;
    unsigned int x;
    while (c) {{
        if (g)
            use2(g, x);
        ++g;
        x = 1;
    }}
}}
"
    );
    check_has_uninit("guard-incdec", &src);
}

#[test]
fn guard_compound_assignment_still_reports() {
    let src = format!(
        "{USE2}\
void f(int c)
{{
    char *g = (char *)0;
    unsigned int x;
    while (c) {{
        if (g)
            use2(g, x);
        g += 1;
        x = 1;
    }}
}}
"
    );
    check_has_uninit("guard-compound", &src);
}
