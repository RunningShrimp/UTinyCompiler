//! r18-c63: second round of loop-guard soundness regressions.
//!
//! Declaration prefixes (typedef enums, `_Alignas`, GNU/C23 attributes,
//! `_Thread_local`), bare identifier null shadows, forward gotos to labels
//! before a loop, and parenthesized statement-expression control flow must
//! not let the loop-carried guard proof discharge uninitialized reads.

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

fn check_has_uninit_profile(tag: &str, profile: &str, src: &str) {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let out = Session::new().check(&manifest_in(&p, profile));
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

fn check_has_uninit(tag: &str, src: &str) {
    check_has_uninit_profile(tag, NATIVE, src);
}

const USE2: &str = "\
extern int sink;
static void use2(void *p, unsigned int v) { sink += (p != 0) + (int)v; }
";

#[test]
fn typedef_enum_nullptr_in_body_still_reports() {
    let src = format!(
        "{USE2}\
void f(int c)
{{
    int g = 0;
    unsigned int x;
    while (c) {{
        if (g) use2(0, x);
        typedef enum {{ nullptr = 5 }} E;
        g = nullptr;
    }}
}}
"
    );
    check_has_uninit("typedef-enum-nullptr-body", &src);
}

#[test]
fn alignas_nullptr_in_body_still_reports() {
    let src = format!(
        "{USE2}\
void f(int c)
{{
    int g = 0;
    unsigned int x;
    while (c) {{
        if (g) use2(0, x);
        _Alignas(16) int nullptr = 5;
        g = nullptr;
    }}
}}
"
    );
    check_has_uninit("alignas-nullptr-body", &src);
}

#[test]
fn attribute_nullptr_in_body_still_reports() {
    let src = format!(
        "{USE2}\
void f(int c)
{{
    int g = 0;
    unsigned int x;
    while (c) {{
        if (g) use2(0, x);
        __attribute__((unused)) int nullptr = 5;
        g = nullptr;
    }}
}}
"
    );
    check_has_uninit("attribute-nullptr-body", &src);
}

#[test]
fn thread_local_static_nullptr_in_body_still_reports() {
    let src = format!(
        "{USE2}\
void f(int c)
{{
    int g = 0;
    unsigned int x;
    while (c) {{
        if (g) use2(0, x);
        _Thread_local static int nullptr = 5;
        g = nullptr;
    }}
}}
"
    );
    check_has_uninit("thread-local-static-nullptr-body", &src);
}

#[test]
fn c23_attribute_nullptr_in_body_still_reports() {
    let src = format!(
        "{USE2}\
void f(int c)
{{
    int g = 0;
    unsigned int x;
    while (c) {{
        if (g) use2(0, x);
        [[maybe_unused]] int nullptr = 5;
        g = nullptr;
    }}
}}
"
    );
    check_has_uninit("c23-attribute-nullptr-body", &src);
}

#[test]
fn c23_attribute_null_local_still_reports() {
    let src = format!(
        "{USE2}\
void f(int c, void *p)
{{
    void *g = (void *)0;
    unsigned int x;
    while (c) {{
        if (g) use2(g, x);
        [[maybe_unused]] void *NULL = p;
        g = NULL;
    }}
}}
"
    );
    check_has_uninit("c23-attribute-null-local", &src);
}

#[test]
fn alignas_null_local_still_reports() {
    let src = format!(
        "{USE2}\
void f(int c, void *p)
{{
    void *g = (void *)0;
    unsigned int x;
    while (c) {{
        if (g) use2(g, x);
        _Alignas(16) void *NULL = p;
        g = NULL;
    }}
}}
"
    );
    check_has_uninit("alignas-null-local", &src);
}

#[test]
fn alignas_declared_target_shadow_still_reports() {
    let src = "\
extern int sink;
void f(int c, int p)
{
    int g = 0;
    int x;
    while (c) {
        if (g) sink += x;
        _Alignas(16) int x = 0;
        g = p;
        x = 1;
    }
}
";
    check_has_uninit("alignas-target-shadow", src);
}

#[test]
fn alignas_declared_guard_shadow_still_reports() {
    let src = "\
extern int sink;
void f(int c, int p)
{
    int g = 0;
    int x;
    while (c) {
        if (g) sink += x;
        _Alignas(16) int g = 0;
        g = p;
        x = 1;
    }
}
";
    check_has_uninit("alignas-guard-shadow", src);
}

#[test]
fn int_guard_stmt_expr_break_still_reports() {
    let src = "\
extern int sink;
void f(int c, int p, int d)
{
    int g = 0;
    int x;
    while (c) {
        if (g) sink += x;
        g = p;
        x = ({ if (d) break; 1; });
    }
}
";
    check_has_uninit("int-guard-stmt-expr-break", src);
}

#[test]
fn bool_guard_stmt_expr_break_still_reports() {
    let src = "\
extern int sink;
void f(int c, int p, int d)
{
    _Bool g = 0;
    int x;
    while (c) {
        if (g) sink += x;
        g = (_Bool)p;
        x = ({ if (d) break; 1; });
    }
}
";
    check_has_uninit("bool-guard-stmt-expr-break", src);
}

#[test]
fn parameter_nullptr_shadow_still_reports() {
    let src = format!(
        "{USE2}\
void f(int c, int nullptr)
{{
    int g = 0;
    unsigned int x;
    while (c) {{
        if (g) use2(0, x);
        g = nullptr;
    }}
}}
"
    );
    check_has_uninit("param-nullptr-shadow", &src);
}

#[test]
fn c11_false_local_shadow_still_reports() {
    let src = "\
extern int sink;
void f(int c)
{
    int false = 5;
    int g = 0;
    unsigned int x;
    while (c) {
        if (g) sink += x;
        g = false;
    }
}
";
    check_has_uninit("c11-false-local-shadow", src);
}

#[test]
fn c23_constexpr_null_body_still_reports() {
    let src = format!(
        "{USE2}\
void f(int c)
{{
    int g = 0;
    unsigned int x;
    while (c) {{
        if (g) use2(0, x);
        constexpr int NULL = 5;
        g = NULL;
    }}
}}
"
    );
    check_has_uninit_profile("c23-constexpr-null-body", "c23/0.4", &src);
}

#[test]
fn forward_goto_to_pre_loop_label_checks_clean() {
    let src = format!(
        "{USE2}\
void f(int c, void *p, int d)
{{
    void *g = (void *)0;
    unsigned int x;
    if (d)
        goto L;
L:
    while (c) {{
        if (g) use2(g, x);
        g = p;
        x = 1;
    }}
}}
"
    );
    check_clean("forward-goto-pre-loop-label", &src);
}

#[test]
fn goto_to_label_after_loop_checks_clean() {
    let src = format!(
        "{USE2}\
void f(void *p, int c, int d)
{{
    void *g = (void *)0;
    unsigned int x;
    while (c) {{
        if (g) use2(g, x);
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
    check_clean("goto-after-loop-label", &src);
}

#[test]
fn ordinary_asm_after_loop_checks_clean() {
    let src = format!(
        "{USE2}\
void f(int c, void *p)
{{
    void *g = (void *)0;
    unsigned int x;
    while (c) {{
        if (g) use2(g, x);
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
fn scatterlist_macro_null_and_page_alloc_continue_check_clean() {
    let scatter = format!(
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
    check_clean("scatterlist-macro-null", &scatter);
    let page_alloc = format!(
        "{USE2}\
#define WARN_ONCE(x) ({{ if (x) sink += 1; 1; }})
struct page {{ unsigned long flags; }};
extern struct page *pfn_to_page(unsigned long pfn);
extern void free_prepared_contig_range(struct page *p, unsigned long n);
extern unsigned long memdesc_section(unsigned long flags);
extern int keep_page(struct page *p);
void f(unsigned long pfn, unsigned long nr_pages, int frozen)
{{
    struct page *page, *start = (void *)0;
    unsigned long nr_start = 0;
    unsigned long start_sec;
    unsigned long i;
    for (i = 0; i < nr_pages; i++) {{
        int can_free = 1;
        page = pfn_to_page(pfn + i);
        WARN_ONCE(i == 3);
        if (!frozen)
            can_free = keep_page(page);
        if (!can_free) {{
            if (start) {{
                free_prepared_contig_range(start, i - nr_start);
                start = (void *)0;
            }}
            continue;
        }}
        if (start && memdesc_section(page->flags) != start_sec) {{
            free_prepared_contig_range(start, i - nr_start);
            start = page;
            nr_start = i;
            start_sec = memdesc_section(page->flags);
        }} else if (!start) {{
            start = page;
            nr_start = i;
            start_sec = memdesc_section(page->flags);
        }}
    }}
    if (start)
        free_prepared_contig_range(start, nr_pages - nr_start);
}}
"
    );
    check_clean("page-alloc-stmt-expr-continue", &page_alloc);
}

#[test]
fn macro_null_and_zero_cast_rhs_check_clean() {
    let macro_null = format!(
        "{USE2}\
#define NULL ((void *)0)
void f(int c)
{{
    void *g = NULL;
    unsigned int x;
    while (c) {{
        if (g) use2(g, x);
        g = NULL;
    }}
}}
"
    );
    check_clean("macro-null-guard", &macro_null);
    let cast_and_zero = format!(
        "{USE2}\
void f(int c)
{{
    void *g = (void *)0;
    unsigned int x;
    while (c) {{
        if (g) use2(g, x);
        g = (void *)0;
    }}
}}
void h(int c)
{{
    int g = 0;
    unsigned int x;
    while (c) {{
        if (g) sink += (int)x;
        g = 0;
    }}
}}
"
    );
    check_clean("zero-cast-and-literal", &cast_and_zero);
}

#[test]
fn c23_false_and_nullptr_keywords_check_clean() {
    let false_src = "\
extern int sink;
static void use2(void *p, unsigned int v) { sink += (p != 0) + (int)v; }
void f(int c)
{
    bool g = false;
    unsigned int x;
    while (c) {
        if (g) use2((void *)0, x);
        g = false;
    }
}
";
    check_clean_profile("c23-false-keyword", "c23/0.4", false_src);
    let nullptr_src = format!(
        "{USE2}\
void f(int c)
{{
    void *g = nullptr;
    unsigned int x;
    while (c) {{
        if (g) use2(g, x);
        g = nullptr;
    }}
}}
"
    );
    check_clean_profile("c23-nullptr-keyword", "c23/0.4", &nullptr_src);
}
