//! r18-U1: soundness regressions for uninitialized-read analysis.
//!
//! Every negative source below is a program that can read an uninitialized
//! deterministic value under C11 semantics; positives must keep being proven
//! initialized.

mod common;

use utiny_compiler::{CheckOutcome, ProjectInput, Session};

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

fn diags_of(out: &CheckOutcome) -> Vec<String> {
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

fn line_of(src: &str, needle: &str) -> usize {
    let at = src
        .find(needle)
        .unwrap_or_else(|| panic!("needle {needle:?} missing from source"));
    1 + src[..at].matches('\n').count()
}

fn check_uninit_at(tag: &str, src: &str, needle: &str) {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let out = Session::new().check(&manifest_in(&p));
    let expected_line = line_of(src, needle);
    let found = out.diagnostics.iter().any(|d| {
        if d.code != "E-CHECK-UNINIT-READ" {
            return false;
        }
        let Some(span) = d.primary.as_deref() else {
            return false;
        };
        let line = 1 + src[..span.start.min(src.len())].matches('\n').count();
        span.file == "main.c" && line == expected_line && src.get(span.start..span.end) == Some("p")
    });
    assert!(
        !out.ok && found,
        "{tag}: expected E-CHECK-UNINIT-READ on `p` at line {expected_line} ({needle}), got {:?}",
        diags_of(&out)
    );
}

const BIO_PREFIX: &str = r#"struct bio { int x; };
static struct bio g1 = { 1 };
static struct bio g2 = { 2 };
struct bio *alloc_bio(void) { return &g1; }
struct bio *other_bio(void) { return &g2; }
void *get_void(void) { return &g2; }
int touch(void *p) { return p == (void *)&g1 ? 1 : 2; }
int consume_int(int x) { return x; }
int c_global = 1;
"#;

fn bio_shape(guard: &str, active: &str, sig: &str) -> String {
    format!(
        "{BIO_PREFIX}int f({sig}) {{
    struct bio *bio = 0;
    void *p;
    if ({guard}) bio = alloc_bio();
    if (!bio) {{ p = get_void(); if (p) bio = p; }}
    if (bio && ({active})) return touch(p);
    return 3;
}}
int main(void) {{ return 0; }}
"
    )
}

fn assert_bio_uninit(tag: &str, guard: &str, active: &str, sig: &str) {
    let src = bio_shape(guard, active, sig);
    check_uninit_at(tag, &src, "touch(p)");
}

#[test]
fn blocker_unsigned_complementary_fold_is_conservative() {
    let src = r#"struct bio { int x; };
struct bio *alloc_bio(void) { return (struct bio *)16; }
void *get_void(void) { return (void *)16; }
int touch(void *p) { return p != 0; }
int f(unsigned int nr_vecs) {
    struct bio *bio = 0;
    void *p;
    if (nr_vecs <= (~0u) / 2u)
        bio = alloc_bio();
    if (!bio) {
        p = get_void();
        if (p)
            bio = (struct bio *)p;
    }
    if (bio && nr_vecs > 0u)
        return touch(p);
    return 3;
}
int main(void) { return f(100); }
"#;
    check_uninit_at("u1-blocker", src, "touch(p)");
}

#[test]
fn constfold_division_variants_do_not_prove() {
    let variants = [
        ("div_u", "nr_vecs <= (0u - 1u) / 2u", "nr_vecs > 0"),
        ("not_u", "nr_vecs <= (~0u) / 2u", "nr_vecs > 0u"),
        ("neg1u", "nr_vecs <= (-1u) / 2u", "nr_vecs > 0"),
        ("div4", "nr_vecs <= (~0u) / 4u", "nr_vecs > 0u"),
    ];
    for (tag, guard, active) in variants {
        assert_bio_uninit(
            &format!("u1-constfold-{tag}"),
            guard,
            active,
            "unsigned int nr_vecs",
        );
    }
}

#[test]
fn non_literal_constant_sides_never_prove() {
    let cases: &[(&str, &str, &str, &str, &str)] = &[
        (
            "not_u_div",
            "unsigned int",
            "nr_vecs <= (~0u) / 2u",
            "nr_vecs > 0u",
            "",
        ),
        (
            "shift_sub",
            "unsigned int",
            "nr_vecs <= (1 << 31) - 1",
            "nr_vecs > 0u",
            "",
        ),
        (
            "sizeof",
            "unsigned int",
            "nr_vecs <= sizeof(int)",
            "nr_vecs > 3",
            "",
        ),
        (
            "cast_float",
            "unsigned int",
            "nr_vecs <= (int)4.0",
            "nr_vecs > 3",
            "",
        ),
        (
            "add_zero",
            "unsigned int",
            "nr_vecs <= 4 + 0",
            "nr_vecs > 3",
            "",
        ),
        ("double_neg", "int", "nr_vecs <= -(-4)", "nr_vecs > 3", ""),
        (
            "char_const",
            "unsigned int",
            "nr_vecs <= 'a'",
            "nr_vecs > 96",
            "",
        ),
        (
            "enum_const",
            "unsigned int",
            "nr_vecs <= E_K",
            "nr_vecs > 3",
            "enum { E_K = 4 };\n",
        ),
    ];
    for (tag, sig, guard, active, extra) in cases {
        let src = format!(
            "{extra}{BIO_PREFIX}int f({sig}) {{
    struct bio *bio = 0;
    void *p;
    if ({guard}) bio = alloc_bio();
    if (!bio) {{ p = get_void(); if (p) bio = p; }}
    if (bio && ({active})) return touch(p);
    return 3;
}}
int main(void) {{ return 0; }}
"
        );
        check_uninit_at(&format!("u1-nonlit-{tag}"), &src, "touch(p)");
    }
}

#[test]
fn bare_literal_parens_and_signed_negative_still_prove() {
    check_clean(
        "u1-paren-literal",
        &bio_shape("(nr_vecs <= (4))", "(nr_vecs > 4)", "int nr_vecs"),
    );
    check_clean(
        "u1-signed-minus",
        &bio_shape("nr_vecs <= -4", "nr_vecs > -4", "int nr_vecs"),
    );
}

fn k1_positive_sources() -> Vec<(String, String)> {
    let mut out = Vec::new();
    let shapes: &[(&str, &str, &str, &str)] = &[
        (
            "p_red_bio",
            "nr_vecs <= 4",
            "nr_vecs > 4",
            "int nr_vecs, int c",
        ),
        (
            "p_lt4_ge4",
            "nr_vecs < 4",
            "nr_vecs >= 4",
            "int nr_vecs, int c",
        ),
        (
            "p_lt5_ge5",
            "nr_vecs < 5",
            "nr_vecs >= 5",
            "int nr_vecs, int c",
        ),
        (
            "p_le4_ge5",
            "nr_vecs <= 4",
            "nr_vecs >= 5",
            "int nr_vecs, int c",
        ),
        (
            "p_lt4_gt3",
            "nr_vecs < 4",
            "nr_vecs > 3",
            "int nr_vecs, int c",
        ),
        (
            "p_eq4_ne4",
            "nr_vecs == 4",
            "nr_vecs != 4",
            "int nr_vecs, int c",
        ),
        (
            "p_ne4_eq4",
            "nr_vecs != 4",
            "nr_vecs == 4",
            "int nr_vecs, int c",
        ),
        (
            "p_gt4_le4",
            "nr_vecs > 4",
            "nr_vecs <= 4",
            "int nr_vecs, int c",
        ),
        (
            "p_ge4_lt4",
            "nr_vecs >= 4",
            "nr_vecs < 4",
            "int nr_vecs, int c",
        ),
        (
            "p_uchar_200",
            "nr_vecs <= 200",
            "nr_vecs > 200",
            "unsigned char nr_vecs, int c",
        ),
        (
            "p_uchar_gt200_le200",
            "nr_vecs > 200",
            "nr_vecs <= 200",
            "unsigned char nr_vecs, int c",
        ),
        (
            "p_ushort_40000",
            "nr_vecs <= 40000",
            "nr_vecs > 40000",
            "unsigned short nr_vecs, int c",
        ),
        (
            "p_schar_127",
            "nr_vecs <= 127",
            "nr_vecs > 127",
            "signed char nr_vecs, int c",
        ),
        (
            "p_i64_max",
            "nr_vecs <= 9223372036854775807LL",
            "nr_vecs > 9223372036854775807LL",
            "long long nr_vecs, int c",
        ),
        (
            "p_i64_neg",
            "nr_vecs <= -9223372036854775807LL",
            "nr_vecs > -9223372036854775807LL",
            "long long nr_vecs, int c",
        ),
        (
            "p_u64_max",
            "nr_vecs <= 18446744073709551615ULL",
            "nr_vecs > 18446744073709551615ULL",
            "unsigned long long nr_vecs, int c",
        ),
        (
            "p_unsigned_4u",
            "nr_vecs <= 4",
            "nr_vecs > 4u",
            "unsigned int nr_vecs, int c",
        ),
        (
            "p_unsigned_4_left",
            "nr_vecs <= 4u",
            "nr_vecs > 4",
            "unsigned int nr_vecs, int c",
        ),
        (
            "p_int_lt0_ge0",
            "nr_vecs < 0",
            "nr_vecs >= 0",
            "int nr_vecs, int c",
        ),
        (
            "p_int_ge0_lt0",
            "nr_vecs >= 0",
            "nr_vecs < 0",
            "int nr_vecs, int c",
        ),
        (
            "p_restrict",
            "nr_vecs <= 4",
            "nr_vecs > 4",
            "int nr_vecs, int c",
        ),
    ];
    for (name, guard, active, sig) in shapes {
        out.push(((*name).to_owned(), bio_shape(guard, active, sig)));
    }
    let custom: &[(&str, &str)] = &[
        (
            "p_nested_if_c",
            r#"int f(int nr_vecs, int c) {
    struct bio *bio = 0; void *p;
    if (c) { if (nr_vecs <= 4) bio = alloc_bio(); }
    if (!bio) { p = get_void(); if (p) bio = p; }
    if (bio && nr_vecs > 4 && c) return touch(p);
    return 3;
}"#,
        ),
        (
            "p_early_return",
            r#"int f(int nr_vecs, int c) {
    struct bio *bio = 0; void *p;
    if (c) return 3;
    if (nr_vecs <= 4) bio = alloc_bio();
    if (!bio) { p = get_void(); if (p) bio = p; }
    if (bio && nr_vecs > 4) return touch(p);
    return 3;
}"#,
        ),
        (
            "p_comma_assign",
            r#"int f(int nr_vecs, int c) {
    struct bio *bio = 0; void *p;
    if (nr_vecs <= 4) (bio = alloc_bio(), 0);
    if (!bio) { p = get_void(); if (p) bio = p; }
    if (bio && nr_vecs > 4) return touch(p);
    return 3;
}"#,
        ),
        (
            "p_branch_null",
            r#"int f(int nr_vecs, int c) {
    struct bio *bio = 0; void *p;
    if (nr_vecs <= 4) bio = alloc_bio();
    if (!bio) {
        if (c) { p = get_void(); bio = p; }
        else { bio = 0; }
    }
    if (bio && nr_vecs > 4) return touch(p);
    return 3;
}"#,
        ),
        (
            "p_guard_byvalue_call",
            r#"int f(int nr_vecs, int c) {
    struct bio *bio = 0; void *p;
    if (nr_vecs <= 4) bio = alloc_bio();
    if (!bio) { p = get_void(); if (p) bio = p; }
    consume_int(nr_vecs);
    if (bio && nr_vecs > 4) return touch(p);
    return 3;
}"#,
        ),
        (
            "p_else_branch",
            r#"int f(int nr_vecs, int c) {
    struct bio *bio = 0; void *p;
    if (nr_vecs <= 4) bio = alloc_bio();
    else { p = get_void(); bio = p; }
    if (bio && nr_vecs > 4) return touch(p);
    return 3;
}"#,
        ),
        (
            "p_cond_and",
            r#"int f(int nr_vecs, int c) {
    struct bio *bio = 0; void *p;
    if (nr_vecs <= 4 && c) bio = alloc_bio();
    if (!bio) { p = get_void(); if (p) bio = p; }
    if (bio && nr_vecs > 4 && c) return touch(p);
    return 3;
}"#,
        ),
        (
            "p_not_gt4",
            r#"int f(int nr_vecs, int c) {
    struct bio *bio = 0; void *p;
    if (!(nr_vecs > 4)) bio = alloc_bio();
    if (!bio) { p = get_void(); if (p) bio = p; }
    if (bio && nr_vecs > 4) return touch(p);
    return 3;
}"#,
        ),
        (
            "p_reverse_ge5_lt5",
            r#"int f(int nr_vecs, int c) {
    struct bio *bio = 0; void *p;
    if (nr_vecs >= 5) bio = alloc_bio();
    if (!bio) { p = get_void(); if (p) bio = p; }
    if (bio && nr_vecs < 5) return touch(p);
    return 3;
}"#,
        ),
        (
            "p_constant_left",
            r#"int f(int nr_vecs, int c) {
    struct bio *bio = 0; void *p;
    if (4 >= nr_vecs) bio = alloc_bio();
    if (!bio) { p = get_void(); if (p) bio = p; }
    if (bio && nr_vecs > 4) return touch(p);
    return 3;
}"#,
        ),
    ];
    for (name, body) in custom {
        out.push((
            (*name).to_owned(),
            format!("{BIO_PREFIX}{body}\nint main(void) {{ return 0; }}\n"),
        ));
    }
    out
}

#[test]
fn k1_thirty_one_positive_shapes_stay_accepted() {
    let cases = k1_positive_sources();
    assert_eq!(cases.len(), 31);
    for (name, src) in cases {
        check_clean(&format!("u1-k1-pos-{name}"), &src);
    }
}

#[test]
fn k1_else_if_shape_still_reports() {
    let src = format!(
        "{BIO_PREFIX}int f(int nr_vecs, int c) {{
    struct bio *bio = 0; void *p;
    if (nr_vecs <= 4) bio = alloc_bio();
    else if (c) {{ bio = other_bio(); }}
    if (!bio) {{ p = get_void(); if (p) bio = p; }}
    if (bio && nr_vecs > 4) return touch(p);
    return 3;
}}
int main(void) {{ return 0; }}
"
    );
    check_uninit_at("u1-k1-else-if", &src, "touch(p)");
}

// ---- B-2: assignments inside conditional expressions ----

const B2_HEAD: &str = "extern void *get_void(void);\nextern void *f(void);\nextern void *g(void);\nextern int touch(void *p);\n";

fn b2_src(body: &str) -> String {
    format!("{B2_HEAD}{body}\nint main(void) {{ return 0; }}\n")
}

#[test]
fn conditional_expression_assignment_leaks_report() {
    let cases: &[(&str, &str, &str)] = &[
        (
            "ternary",
            "void f1(int c) { void *p; c ? (p = get_void()) : 0; touch(p); }",
            "touch(p)",
        ),
        (
            "short_and",
            "void f1(int c) { void *p; if (c && (p = get_void())) { } touch(p); }",
            "touch(p)",
        ),
        (
            "ternary_to_x",
            "void f1(int c) { void *p; int x; x = c ? ((p = get_void()), 1) : 0; (void)x; touch(p); }",
            "touch(p)",
        ),
        (
            "nested_ternary",
            "void f1(int c) { void *p; c ? (c ? (p = get_void()) : 0) : 0; touch(p); }",
            "touch(p)",
        ),
        (
            "logical_or",
            "void f1(int c) { void *p; if (c || (p = get_void())) { } touch(p); }",
            "touch(p)",
        ),
        (
            "ternary_loop",
            "void f1(int c) { void *p; for (int i = 0; i < 1; i++) { c ? (p = get_void()) : 0; } touch(p); }",
            "touch(p)",
        ),
        (
            "ternary_switch",
            "void f1(int c, int k) { void *p; switch (k) { case 1: c ? (p = get_void()) : 0; break; default: break; } touch(p); }",
            "touch(p)",
        ),
        (
            "short_loop",
            "void f1(int c) { void *p; for (int i = 0; i < 1; i++) { if (c && (p = get_void())) { } } touch(p); }",
            "touch(p)",
        ),
        (
            "ternary_if_body",
            "void f1(int c, int d) { void *p; if (c) { d ? (p = get_void()) : 0; } touch(p); }",
            "touch(p)",
        ),
        (
            "ternary_else_arm",
            "void f1(int c) { void *p; int x = c ? 0 : ((p = get_void()), 1); (void)x; touch(p); }",
            "touch(p)",
        ),
        (
            "short_then_neg_cond",
            "void f1(int c) { void *p; if (c && (p = get_void())) { } if (!c) touch(p); }",
            "touch(p)",
        ),
        (
            "short_else_read",
            "void f1(int c) { void *p; if (c && (p = get_void())) { } else { touch(p); } }",
            "touch(p)",
        ),
        (
            "or_then_read",
            "void f1(int c) { void *p; if (c || (p = get_void())) { touch(p); } }",
            "touch(p)",
        ),
        (
            "or_ternary_yes_read",
            "void f1(int c) { void *p; (c || ((p = get_void()), 0)) ? touch(p) : 0; }",
            "touch(p)",
        ),
        (
            "bio_ternary",
            "struct bio { int x; };\nextern struct bio *alloc_bio(void);\nvoid f1(int n, int c) { struct bio *bio = 0; void *p; if (n <= 4) bio = alloc_bio(); if (!bio) { p = get_void(); if (p) bio = p; } c ? (p = get_void()) : 0; if (bio && n >= 4) touch(p); }",
            "touch(p)",
        ),
        (
            "bio_short_and",
            "struct bio { int x; };\nextern struct bio *alloc_bio(void);\nvoid f1(int n, int c) { struct bio *bio = 0; void *p; if (n <= 4) bio = alloc_bio(); if (!bio) { p = get_void(); if (p) bio = p; } if (c && (p = get_void())) { } if (bio && n >= 4) touch(p); }",
            "touch(p)",
        ),
    ];
    for (tag, body, needle) in cases {
        check_uninit_at(&format!("u1-b2-neg-{tag}"), &b2_src(body), needle);
    }
}

#[test]
fn conditional_expression_precision_cases_stay_accepted() {
    let cases: &[(&str, &str)] = &[
        (
            "assign_after_ternary",
            "void f1(int c) { void *p; p = c ? f() : g(); touch(p); }",
        ),
        (
            "both_arms_assign",
            "void f1(int c) { void *p; (void)(c ? (p = f()) : (p = g())); touch(p); }",
        ),
        (
            "and_cond_read_in_yes",
            "void f1(int c) { void *p; int r = (c && (p = f())) ? (touch(p), 1) : 0; (void)r; }",
        ),
        (
            "comma_assign",
            "void f1(int c) { void *p; (p = f(), 0); touch(p); }",
        ),
        (
            "if_cond_assign",
            "void f1(int c) { void *p; if ((p = f()) != 0) touch(p); }",
        ),
        (
            "and_cond_then_body",
            "void f1(int c) { void *p; if (c && (p = f())) { touch(p); } }",
        ),
        (
            "and_in_ternary_yes_multi",
            "void f1(int c) { void *p; (void)((c && (p = f())) ? (touch(p), 0) : (touch(g()), 0)); }",
        ),
    ];
    for (tag, body) in cases {
        check_clean(&format!("u1-b2-pos-{tag}"), &b2_src(body));
    }
}

// ---- B-3: shadow restore/merge by declaration (binding) identity ----

fn manifest_files_in(p: &TempProject, files: &[&str]) -> ProjectInput {
    let list = files
        .iter()
        .map(|f| format!("\"{f}\""))
        .collect::<Vec<_>>()
        .join(",");
    p.write(
        "project.json",
        &format!(
            "{{\"language_profile\":\"{NATIVE}\",\"target\":\"utiny-vm64-v2\",\"files\":[{list}],\"stdlib\":false}}"
        ),
    );
    ProjectInput::from_manifest_file(p.path().join("project.json")).expect("load manifest")
}

fn check_uninit_files(tag: &str, files: &[(&str, &str)], needle: &str) {
    let p = TempProject::new(tag);
    for (name, src) in files {
        p.write(name, src);
    }
    let names: Vec<&str> = files.iter().map(|(n, _)| *n).collect();
    let out = Session::new().check(&manifest_files_in(&p, &names));
    let main_src = files
        .iter()
        .find(|(n, _)| *n == "main.c")
        .map_or("", |(_, s)| *s);
    let expected_line = line_of(main_src, needle);
    let found = out.diagnostics.iter().any(|d| {
        if d.code != "E-CHECK-UNINIT-READ" {
            return false;
        }
        let Some(span) = d.primary.as_deref() else {
            return false;
        };
        let line = 1 + main_src[..span.start.min(main_src.len())]
            .matches('\n')
            .count();
        span.file == "main.c"
            && line == expected_line
            && main_src.get(span.start..span.end) == Some("p")
    });
    assert!(
        !out.ok && found,
        "{tag}: expected E-CHECK-UNINIT-READ on `p` at line {expected_line}, got {:?}",
        diags_of(&out)
    );
}

fn check_clean_files(tag: &str, files: &[(&str, &str)]) {
    let p = TempProject::new(tag);
    for (name, src) in files {
        p.write(name, src);
    }
    let names: Vec<&str> = files.iter().map(|(n, _)| *n).collect();
    let out = Session::new().check(&manifest_files_in(&p, &names));
    assert!(
        out.ok,
        "{tag}: check must accept the TU, got: {:?}",
        diags_of(&out)
    );
}

const B3_HEAD: &str = "extern void touch(void *p);\n";

#[test]
fn shadow_binding_identity_negatives_report() {
    let cases: &[(&str, &str)] = &[
        (
            "goto_sibling_shadow_init",
            r#"void f(void) {
    {
        void *p;
        p = (void *)1;
        goto L;
    }
    {
        void *p;
L:
        touch(p);
    }
}"#,
        ),
        (
            "goto_sibling_shadow_declinit",
            r#"void f(void) {
    {
        void *p = (void *)1;
        goto L;
    }
    {
        void *p = (void *)2;
L:
        touch(p);
    }
}"#,
        ),
        (
            "goto_into_block_past_uninit_decl",
            r#"void f1(int c) {
    if (c) goto L;
    {
        void *p = (void *)1;
L:
        touch(p);
    }
}"#,
        ),
        (
            "goto_into_block_past_uninit_assign",
            r#"void f1(int c) {
    if (c) goto L;
    {
        void *p;
        p = (void *)1;
L:
        touch(p);
    }
}"#,
        ),
        (
            "plain_block_redeclare",
            r#"void f1(void) {
    void *p;
    {
        void *p = (void *)1;
    }
    touch(p);
}"#,
        ),
        (
            "for_head_scope",
            r#"void f1(void) {
    void *p;
    for (void *p = (void *)1; ; ) { break; }
    touch(p);
}"#,
        ),
        (
            "switch_case_block",
            r#"void f1(int c) {
    void *p;
    switch (c) {
    case 1: { void *p = (void *)1; } break;
    default: break;
    }
    touch(p);
}"#,
        ),
        (
            "goto_out_of_block",
            r#"void f1(void) {
    void *p;
    {
        void *p = (void *)1;
        goto out;
    }
out:
    touch(p);
}"#,
        ),
        (
            "goto_sibling_outer_uninit",
            r#"void f1(void) {
    void *p;
    {
        goto L;
    }
    {
L:
        touch(p);
    }
}"#,
        ),
    ];
    for (tag, body) in cases {
        check_uninit_at(&format!("u1-b3-neg-{tag}"), &b3_src(body), "touch(p)");
    }
}

fn b3_src(body: &str) -> String {
    format!("{B3_HEAD}{body}\nint main(void) {{ return 0; }}\n")
}

#[test]
fn shadow_binding_identity_positives_stay_accepted() {
    let cases: &[(&str, &str)] = &[
        (
            "inner_init_used_inner",
            r#"void f1(void) {
    {
        void *p = (void *)1;
        touch(p);
    }
}"#,
        ),
        (
            "outer_init_before_inner",
            r#"void f1(void) {
    void *p = (void *)2;
    {
        void *p = (void *)1;
        touch(p);
    }
    touch(p);
}"#,
        ),
        (
            "goto_same_binding_after_init",
            r#"void f1(int c) {
    void *p;
    p = (void *)1;
    if (c) goto L;
    p = (void *)2;
L:
    touch(p);
}"#,
        ),
        (
            "goto_out_outer_initialized",
            r#"void f1(void) {
    void *p = (void *)2;
    {
        void *p = (void *)1;
        goto out;
    }
out:
    touch(p);
}"#,
        ),
        (
            "goto_sibling_outer_binding",
            r#"void f1(void) {
    void *p = (void *)2;
    {
        goto L;
    }
    {
L:
        touch(p);
    }
}"#,
        ),
    ];
    for (tag, body) in cases {
        check_clean(&format!("u1-b3-pos-{tag}"), &b3_src(body));
    }
}

#[test]
fn shadow_include_cases_follow_declaration_scope() {
    let decl = "void *p;\n";
    let negatives = [
        (
            "nested_include_outer_uninit",
            r#"extern void touch(void *p);
void f(void) {
#include "decl.h"
    {
#include "decl.h"
        p = (void *)1;
    }
    touch(p);
}
int main(void) { return 0; }
"#,
        ),
        (
            "include_inner_uninit_used_inner",
            r#"extern void touch(void *p);
void f(void) {
    void *p = (void *)2;
    {
#include "decl.h"
        touch(p);
    }
}
int main(void) { return 0; }
"#,
        ),
    ];
    for (tag, main) in negatives {
        check_uninit_files(
            &format!("u1-b3-inc-neg-{tag}"),
            &[("main.c", main), ("decl.h", decl)],
            "touch(p)",
        );
    }
    // Review controls: the outer `p` here is the file-scope tentative
    // definition (zero-initialized), so both reads are safe under C11.
    let controls = [
        (
            "review_ctrl_include_no_bio",
            r#"extern void touch(void *p);
#include "decl.h"
void f(void) {
    {
#include "decl.h"
        p = (void *)1;
    }
    touch(p);
}
int main(void) { return 0; }
"#,
        ),
        (
            "review_neg_include_inner_init",
            r#"struct bio { int x; };
extern void touch(void *p);
#include "decl.h"
void f(int c) {
    struct bio *bio = 0;
    {
#include "decl.h"
        p = (void *)1;
        bio = (struct bio *)(void *)1;
    }
    if (bio) touch(p);
}
int main(void) { return 0; }
"#,
        ),
    ];
    for (tag, main) in controls {
        check_clean_files(
            &format!("u1-b3-{tag}"),
            &[("main.c", main), ("decl.h", decl)],
        );
    }
}

// ---- B-4: check runs the same whole-program verifier for WholeProjectV2 ----

fn check_single_file(tag: &str, profile: &str, file: &str, src: &str) -> CheckOutcome {
    let p = TempProject::new(tag);
    p.write(file, src);
    p.write(
        "project.json",
        &format!(
            "{{\"language_profile\":\"{profile}\",\"target\":\"utiny-vm64-v2\",\"files\":[\"{file}\"]}}"
        ),
    );
    let input =
        ProjectInput::from_manifest_file(p.path().join("project.json")).expect("load manifest");
    Session::new().check(&input)
}

fn assert_ir_functions(tag: &str, out: &CheckOutcome, needle: &str) {
    let found = out.diagnostics.iter().any(|d| {
        d.code == "E-IR-FUNCTIONS"
            && d.message.contains("reserved synthetic globals initializer")
            && d.message.contains(needle)
    });
    assert!(
        !out.ok && found,
        "{tag}: expected E-IR-FUNCTIONS naming {needle}, got {:?}",
        diags_of(out)
    );
}

#[test]
fn go_whole_project_check_matches_build_ir_verification() {
    let reserved = "package main\n\nfunc __utiny_globals_init() int { return 7 }\n\nfunc main() {\n\t_ = __utiny_globals_init()\n}\n";
    let out = check_single_file("u1-d-go1-reserved", "go1/0.2", "main.go", reserved);
    assert_ir_functions("u1-d-go1-reserved", &out, "__utiny_globals_init");

    let prefixed = "package main\n\nfunc __m2___utiny_globals_init() int { return 7 }\n\nfunc main() {\n\t_ = __m2___utiny_globals_init()\n}\n";
    let out = check_single_file("u1-d-go1-prefixed", "go1/0.2", "main.go", prefixed);
    assert_ir_functions("u1-d-go1-prefixed", &out, "__m2___utiny_globals_init");

    let ordinary = "package main\n\nfunc helper(x int) int { return x + 1 }\n\nfunc main() {\n\t_ = helper(6)\n}\n";
    let out = check_single_file("u1-d-go1-ok", "go1/0.2", "main.go", ordinary);
    assert!(
        out.ok,
        "ordinary go1/0.2 check must stay green: {:?}",
        diags_of(&out)
    );

    let library = "package foo\n\nfunc Bar(x int) int { return x + 1 }\n";
    let out = check_single_file("u1-d-go1-lib", "go1/0.2", "main.go", library);
    assert!(
        out.ok,
        "library package check must stay green: {:?}",
        diags_of(&out)
    );
}

#[test]
fn python_reserved_name_check_stays_consistent() {
    let reserved = "def __utiny_globals_init():\n    return 7\n\ndef main():\n    assert __utiny_globals_init() == 7\n\nmain()\n";
    let out = check_single_file("u1-d-py-reserved", "py3/0.1", "main.py", reserved);
    assert!(
        out.ok,
        "python reserved-name check must stay green (build accepts it): {:?}",
        diags_of(&out)
    );
    let ordinary = "def main():\n    return 7\n";
    let out = check_single_file("u1-d-py-ok", "py3/0.1", "main.py", ordinary);
    assert!(
        out.ok,
        "ordinary python check must stay green: {:?}",
        diags_of(&out)
    );
}

#[test]
fn loop_condition_assignment_is_initialized_in_body_and_post() {
    let body = r#"extern void *get_void(void);
extern int nr;
extern void touch(void *p);
int f(int i) {
    void *hctx;
    for (i = 0; i < nr && ({ hctx = get_void(); 1; }); i++) {
        touch(hctx);
    }
    return 0;
}
int main(void) { return 0; }
"#;
    check_clean("u1-loop-cond-stmtexpr", body);
    let post = r#"extern void *get_void(void);
extern int nr;
extern void touch(void *p);
int f(int i) {
    void *hctx;
    for (i = 0; i < nr && (hctx = get_void(), 1); i++) {
        void *next = hctx;
        touch(next);
    }
    return 0;
}
int main(void) { return 0; }
"#;
    check_clean("u1-loop-cond-post", post);
}
