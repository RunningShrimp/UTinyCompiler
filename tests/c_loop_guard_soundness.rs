//! r18-c62: soundness regressions for the loop-entry guard pairing proof.
//!
//! GNU statement expressions that hide loop control flow, backward `goto`
//! re-entry into a loop, and shadowed `NULL`/`nullptr` identifiers must not
//! let the guard pairing proof discharge an uninitialized read.

mod common;

use utiny_compiler::{ProjectInput, Session};

use common::lir_testkit::TempProject;

const NATIVE: &str = "c11-native/0.5";

fn manifest_in(p: &TempProject, profile: &str) -> ProjectInput {
    p.write(
        "project.json",
        &format!(
            "{{\"language_profile\":\"{profile}\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":false}}"
        ),
    );
    ProjectInput::from_manifest_file(p.path().join("project.json")).expect("load manifest")
}

fn check_clean_profile(tag: &str, profile: &str, src: &str) {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let out = Session::new().check(&manifest_in(&p, profile));
    let msgs: Vec<String> = out
        .diagnostics
        .iter()
        .map(|d| format!("[{}] {}", d.code, d.message))
        .collect();
    assert!(out.ok, "{tag}: check must accept the TU, got: {msgs:?}");
}

fn check_clean(tag: &str, src: &str) {
    check_clean_profile(tag, NATIVE, src);
}

fn check_has_uninit(tag: &str, src: &str) {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let out = Session::new().check(&manifest_in(&p, NATIVE));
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
fn scatterlist_macro_null_guard_pairs_target_checks_clean() {
    let src = format!(
        "{USE2}\
#define NULL ((void *)0)
extern void *next_sg;
int f(int cond)
{{
    void *prv;
    unsigned int prv_max_ents;
    prv = NULL;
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
    check_clean("scatterlist-macro-null-guard", &src);
}

#[test]
fn page_alloc_stmt_expr_warning_and_continue_guard_checks_clean() {
    let src = "\
#define WARN_ONCE(x) ({ if (x) sink += 1; 1; })
int sink;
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
";
    check_clean("page-alloc-stmt-expr-continue", src);
}

#[test]
fn stmt_expr_without_loop_control_still_pairs_target_checks_clean() {
    let src = format!(
        "{USE2}\
void f(int c, void *p, int d)
{{
    void *g = (void *)0;
    unsigned int x;
    while (c) {{
        if (g)
            use2(g, x);
        g = p;
        x = ({{ int t = d; t; }});
    }}
}}
"
    );
    check_clean("stmt-expr-no-control", &src);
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
fn loop_followed_by_label_and_goto_checks_clean() {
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
        x = 1;
    }}
    if (d)
        goto out;
out:
    return;
}}
"
    );
    check_clean("forward-goto-after-loop", &src);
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
        x = 1;
    }}
out:
    if (d)
        goto out;
}}
"
    );
    check_clean("backward-goto-after-loop", &src);
}

#[test]
fn macro_null_zero_rhs_checks_clean_and_bare_null_ident_reports() {
    let src = format!(
        "{USE2}\
#define NULL ((void *)0)
void f(int c, void *p)
{{
    void *g = NULL;
    unsigned int x;
    while (c) {{
        if (g)
            use2(g, x);
        g = NULL;
    }}
}}
"
    );
    check_clean("macro-null-zero-rhs", &src);
    // r18-c63: a bare, unexpanded `NULL` identifier is no longer accepted as
    // a zero constant; only macro-expanded casts/literals and C23 keywords are.
    let src = format!(
        "{USE2}\
void f(int c, void *p)
{{
    void *g = (void *)0;
    unsigned int x;
    while (c) {{
        if (g)
            use2(g, x);
        g = NULL;
    }}
}}
"
    );
    check_has_uninit("bare-null-ident-not-zero-rhs", &src);
}

#[test]
fn c23_false_and_nullptr_zero_rhs_check_clean() {
    let src = "\
extern int sink;
static void use2(void *p, unsigned int v) { sink += (p != 0) + (int)v; }
void f(int c)
{
    bool g = false;
    unsigned int x;
    while (c) {
        if (g)
            use2((void *)0, x);
        g = false;
    }
}
";
    check_clean_profile("c23-false-zero-rhs", "c23/0.4", src);
    let src = format!(
        "{USE2}\
void f(int c)
{{
    void *g = nullptr;
    unsigned int x;
    while (c) {{
        if (g)
            use2(g, x);
        g = nullptr;
    }}
}}
"
    );
    check_clean_profile("c23-nullptr-zero-rhs", "c23/0.4", &src);
}

#[test]
fn stmt_expr_continue_in_target_still_reports() {
    let src = format!(
        "{USE2}\
void f(int c, void *p, int d)
{{
    void *g = (void *)0;
    unsigned int x;
    while (c) {{
        if (g)
            use2(g, x);
        g = p;
        x = ({{ if (d) continue; 1; }});
    }}
}}
"
    );
    check_has_uninit("stmt-expr-continue-target", &src);
}

#[test]
fn stmt_expr_continue_between_guard_and_target_still_reports() {
    let src = format!(
        "{USE2}\
void f(int c, void *p, int d)
{{
    void *g = (void *)0;
    unsigned int x;
    unsigned int y;
    while (c) {{
        if (g)
            use2(g, x);
        g = p;
        y = ({{ if (d) continue; 1; }});
        x = 1;
    }}
}}
"
    );
    check_has_uninit("stmt-expr-continue-between", &src);
}

#[test]
fn stmt_expr_break_and_return_still_report() {
    let break_src = format!(
        "{USE2}\
void f(int c, void *p, int d)
{{
    void *g = (void *)0;
    unsigned int x;
    while (c) {{
        if (g)
            use2(g, x);
        g = p;
        x = ({{ if (d) break; 1; }});
    }}
}}
"
    );
    check_has_uninit("stmt-expr-break-target", &break_src);
    let return_src = format!(
        "{USE2}\
void f(int c, void *p, int d)
{{
    void *g = (void *)0;
    unsigned int x;
    while (c) {{
        if (g)
            use2(g, x);
        g = p;
        x = ({{ if (d) return; 1; }});
    }}
}}
"
    );
    check_has_uninit("stmt-expr-return-target", &return_src);
}

#[test]
fn backward_goto_reentry_pointer_guards_still_report() {
    let src = "\
extern int sink;
extern int obj;
static void use2(void *p, unsigned int v) { sink += (p != 0) + (int)v; }
void f(int c, int d)
{
    void *g = (void *)0;
    void *p = (void *)&obj;
    unsigned int x;
L:
    while (c) {
        if (g)
            use2(g, x);
        g = p;
        x = 1;
    }
    c = 1;
    g = p;
    if (d)
        goto L;
}
";
    check_has_uninit("backward-goto-pointer-reentry", src);
    let src = format!(
        "{USE2}\
void f(int c, int d, void *p)
{{
    void *g = (void *)0;
    unsigned int x;
L:
    while (c) {{
        if (g)
            use2(g, x);
        g = p;
        x = 1;
    }}
    c = 1;
    g = p;
    if (d)
        goto L;
}}
"
    );
    check_has_uninit("backward-goto-param-pointer-reentry", &src);
}

#[test]
fn backward_goto_reentry_integer_guard_still_reports() {
    let src = "\
extern int sink;
void f(int c, int d, int p)
{
    int g = 0;
    int x;
L:
    while (c) {
        if (g)
            sink += x;
        g = p;
        x = 1;
    }
    c = 1;
    g = p;
    if (d)
        goto L;
}
";
    check_has_uninit("backward-goto-int-reentry", src);
}

#[test]
fn shadowed_local_nullptr_is_not_zero_still_reports() {
    let src = format!(
        "{USE2}\
void f(int c)
{{
    int nullptr = 5;
    int g = 0;
    unsigned int x;
    while (c) {{
        if (g)
            use2(0, x);
        g = nullptr;
    }}
}}
"
    );
    check_has_uninit("local-nullptr-shadow", &src);
}

#[test]
fn shadowed_global_nullptr_is_not_zero_still_reports() {
    let src = format!(
        "{USE2}\
int nullptr = 5;
void f(int c)
{{
    int g = 0;
    unsigned int x;
    while (c) {{
        if (g)
            use2(0, x);
        g = nullptr;
    }}
}}
"
    );
    check_has_uninit("global-nullptr-shadow", &src);
}

#[test]
fn shadowed_pointer_null_is_not_zero_still_reports() {
    let src = format!(
        "{USE2}\
void f(int c, void *p)
{{
    void *NULL = p;
    void *g = (void *)0;
    unsigned int x;
    while (c) {{
        if (g)
            use2(g, x);
        g = NULL;
    }}
}}
"
    );
    check_has_uninit("pointer-null-shadow", &src);
}

#[test]
fn shadowed_body_and_enum_constants_are_not_zero_still_report() {
    let body_src = format!(
        "{USE2}\
void f(int c)
{{
    int g = 0;
    unsigned int x;
    while (c) {{
        if (g)
            use2(0, x);
        int nullptr = 5;
        g = nullptr;
    }}
}}
"
    );
    check_has_uninit("body-nullptr-shadow", &body_src);
    let enum_src = format!(
        "{USE2}\
enum {{ nullptr = 5 }};
void f(int c)
{{
    int g = 0;
    unsigned int x;
    while (c) {{
        if (g)
            use2(0, x);
        g = nullptr;
    }}
}}
"
    );
    check_has_uninit("enum-nullptr-shadow", &enum_src);
}

#[test]
fn stmt_expr_label_still_reports() {
    let src = format!(
        "{USE2}\
void f(int c, void *p)
{{
    void *g = (void *)0;
    unsigned int x;
    while (c) {{
        if (g)
            use2(g, x);
        g = p;
        x = ({{ L: 1; }});
    }}
}}
"
    );
    check_has_uninit("stmt-expr-label", &src);
}

#[test]
fn ordinary_asm_after_loop_does_not_block_pairing_proof() {
    let src = format!(
        "{USE2}\
void f(int c, void *p)
{{
    void *g = (void *)0;
    unsigned int x;
    while (c) {{
        if (g)
            use2(g, x);
        g = p;
        x = 1;
    }}
    __asm__ __volatile__(\"\" : : : \"memory\");
}}
"
    );
    check_clean("ordinary-asm-after-loop", &src);
}

#[test]
fn asm_goto_in_function_still_reports() {
    let src = format!(
        "{USE2}\
void f(int c, void *p)
{{
    void *g = (void *)0;
    unsigned int x;
    while (c) {{
        if (g)
            use2(g, x);
        g = p;
        x = 1;
    }}
    asm goto(\"jmp %l[out];\" : : : : out);
out:
    return;
}}
"
    );
    check_has_uninit("asm-goto-function", &src);
}
