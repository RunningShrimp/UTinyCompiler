//! r18 card 56: label-merge init guards derived from scalar value facts
//! (zero / nonzero / exact constant) and comparison condition keys.

mod common;

use common::lir_testkit::TempProject;
use utiny_compiler::{CheckOutcome, ProjectInput, Session};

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
        "{tag}: check must reject with E-CHECK-UNINIT-READ, got {diags:?}"
    );
}

fn check_error(tag: &str, src: &str) {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let out = Session::new().check(&manifest_in(&p));
    let diags = diags_of(&out);
    assert!(!out.ok, "{tag}: check must reject the TU, got clean");
    assert!(
        !diags.is_empty(),
        "{tag}: rejected TU must carry a diagnostic"
    );
}

// 1. kernel_read_file shape: uninitialized `copied` paths all have ret != 0.

#[test]
fn kernel_read_file_simplified_exact_sentinel_is_clean() {
    let src = "\
int f(int c)
{
    int k;
    int ret;
    if (c) {
        ret = -1;
        goto out;
    }
    k = 2;
    ret = 0;
out:
    return ret == 0 ? k : ret;
}
int main(void) { return f(0); }
";
    check_clean("lv-krf-simple", src);
}

#[test]
fn kernel_read_file_multi_goto_and_truthy_branch_is_clean() {
    let src = "\
int sec(int);
int f(int c, int d)
{
    int copied;
    int ret;
    ret = sec(c);
    if (ret)
        return ret;
    if (d == 1) { ret = -22; goto out; }
    if (d == 2) { ret = -27; goto out; }
    if (d == 3) { ret = -12; goto out; }
    if (d == 4) {
        ret = sec(c);
        if (ret)
            goto out;
    }
    copied = 0;
    while (copied < c)
        copied += 1;
out:
    return ret == 0 ? copied : ret;
}
int main(void) { return f(0, 0); }
";
    check_clean("lv-krf-multi", src);
}

// 2. kernel_read_file counterexamples.

#[test]
fn kernel_read_file_goto_ret_zero_must_report() {
    let src = "\
int f(int c)
{
    int k;
    int ret;
    if (c) { ret = 0; goto out; }
    k = 2;
    ret = 0;
out:
    return ret == 0 ? k : ret;
}
int main(void) { return f(1); }
";
    check_uninit("lv-krf-ret-zero", src);
}

#[test]
fn kernel_read_file_goto_ret_uninitialized_must_report() {
    let src = "\
int f(int c)
{
    int k;
    int ret;
    if (c)
        goto out;
    k = 2;
    ret = 0;
out:
    return ret == 0 ? k : ret;
}
int main(void) { return f(1); }
";
    check_error("lv-krf-ret-uninit", src);
}

#[test]
fn kernel_read_file_fallthrough_without_copied_must_report() {
    let src = "\
int f(int c)
{
    int k;
    int ret;
    if (c) { ret = -1; goto out; }
    ret = 0;
out:
    return ret == 0 ? k : ret;
}
int main(void) { return f(1); }
";
    check_uninit("lv-krf-no-ft-init", src);
}

#[test]
fn kernel_read_file_wrong_polarity_must_report() {
    let src = "\
int f(int c)
{
    int k;
    int ret;
    if (c) { ret = -1; goto out; }
    k = 2;
    ret = 0;
out:
    return ret != 0 ? k : ret;
}
int main(void) { return f(1); }
";
    check_uninit("lv-krf-polarity", src);
}

#[test]
fn kernel_read_file_ret_written_after_label_must_report() {
    let src = "\
int f(int c)
{
    int k;
    int ret;
    if (c) { ret = -1; goto out; }
    k = 2;
    ret = 0;
out:
    ret = 0;
    return ret == 0 ? k : ret;
}
int main(void) { return f(1); }
";
    check_uninit("lv-krf-write-after-label", src);
}

#[test]
fn kernel_read_file_addressed_ret_must_report() {
    let src = "\
int f(int c)
{
    int k;
    int ret;
    if (c) { ret = -1; goto out; }
    k = 2;
    ret = 0;
out:
    {
        int *p = &ret;
        (void)p;
    }
    return ret == 0 ? k : ret;
}
int main(void) { return f(1); }
";
    check_uninit("lv-krf-addressed", src);
}

// 3. mm/memory.c do_numa_page shape: nr_pages uninitialized only when nid == -1.

#[test]
fn memory_numa_simplified_is_clean() {
    let src = "\
int foo(void);
int f(int c)
{
    int nr;
    int nid = -1;
    if (c)
        goto out;
    nid = foo();
    nr = 5;
out:
    if (nid != -1)
        return nr;
    return 0;
}
int main(void) { return f(0); }
";
    check_clean("lv-numa-simple", src);
}

#[test]
fn memory_numa_folio_shape_is_clean() {
    let src = "\
struct folio { int x; };
int folio_nid(struct folio *);
int folio_nr_pages(struct folio *);
int folio_is_zone_device(struct folio *);
int migrate_check(struct folio *);
int use_nr(int, int);
int do_numa(struct folio *folio, int flags)
{
    int nid = -1;
    int nr_pages;
    if (!folio || folio_is_zone_device(folio))
        goto out_map;
    nid = folio_nid(folio);
    nr_pages = folio_nr_pages(folio);
    if (migrate_check(folio) == -1)
        goto out_map;
out_map:
    if (nid != -1)
        return use_nr(nr_pages, flags);
    return 0;
}
int main(void) { return do_numa(0, 0); }
";
    check_clean("lv-numa-folio", src);
}

// 4. mm/memory.c counterexamples.

#[test]
fn memory_numa_goto_nid_zero_must_report() {
    let src = "\
int foo(void);
int f(int c)
{
    int nr;
    int nid = -1;
    if (c) { nid = 0; goto out; }
    nid = foo();
    nr = 5;
out:
    if (nid != -1)
        return nr;
    return 0;
}
int main(void) { return f(1); }
";
    check_uninit("lv-numa-nid-zero", src);
}

#[test]
fn memory_numa_goto_nid_unknown_must_report() {
    let src = "\
int bar(void);
int foo(void);
int f(int c)
{
    int nr;
    int nid = bar();
    if (c)
        goto out;
    nid = foo();
    nr = 5;
out:
    if (nid != -1)
        return nr;
    return 0;
}
int main(void) { return f(1); }
";
    check_uninit("lv-numa-nid-unknown", src);
}

#[test]
fn memory_numa_other_constant_or_polarity_must_report() {
    let other = "\
int foo(void);
int f(int c)
{
    int nr;
    int nid = -1;
    if (c) goto out;
    nid = foo();
    nr = 5;
out:
    if (nid != -2)
        return nr;
    return 0;
}
int main(void) { return f(1); }
";
    check_uninit("lv-numa-other-const", other);
    let polarity = "\
int foo(void);
int f(int c)
{
    int nr;
    int nid = -1;
    if (c) goto out;
    nid = foo();
    nr = 5;
out:
    if (nid == -1)
        return nr;
    return 0;
}
int main(void) { return f(1); }
";
    check_uninit("lv-numa-polarity", polarity);
}

#[test]
fn memory_numa_nid_written_after_label_must_report() {
    let src = "\
int foo(void);
int f(int c)
{
    int nr;
    int nid = -1;
    if (c) goto out;
    nid = foo();
    nr = 5;
out:
    nid = 0;
    if (nid != -1)
        return nr;
    return 0;
}
int main(void) { return f(1); }
";
    check_uninit("lv-numa-write-after-label", src);
}

#[test]
fn memory_numa_addressed_nid_must_report() {
    let src = "\
int foo(void);
int f(int c)
{
    int nr;
    int nid = -1;
    if (c) goto out;
    nid = foo();
    nr = 5;
out:
    {
        int *p = &nid;
        (void)p;
    }
    if (nid != -1)
        return nr;
    return 0;
}
int main(void) { return f(1); }
";
    check_uninit("lv-numa-nid-addressed", src);
}

// 5. Value-fact soundness: joins, loop/switch snapshots, mutation clearing.

#[test]
fn different_nonzero_constants_allow_zero_guard_only() {
    let src = "\
int f(int c, int d)
{
    int k;
    int ret;
    if (c) { ret = -1; goto out; }
    if (d) { ret = -2; goto out; }
    k = 2;
    ret = 0;
out:
    return ret == 0 ? k : ret;
}
int main(void) { return f(0, 0); }
";
    check_clean("lv-multi-exact-zero-read", src);
    let src = "\
int f(int c, int d)
{
    int k;
    int ret;
    if (c) { ret = -1; goto out; }
    if (d) { ret = -2; goto out; }
    k = 2;
    ret = 0;
out:
    return ret != -1 ? k : ret;
}
int main(void) { return f(0, 0); }
";
    check_uninit("lv-multi-exact-sentinel-read", src);
}

#[test]
fn mixed_unknown_fact_must_not_generate_guard() {
    let src = "\
int other(void);
int f(int c, int d)
{
    int k;
    int ret;
    if (c) { ret = -1; goto out; }
    if (d) { ret = other(); goto out; }
    k = 2;
    ret = 0;
out:
    return ret == 0 ? k : ret;
}
int main(void) { return f(0, 0); }
";
    check_uninit("lv-mixed-unknown", src);
}

#[test]
fn branch_merge_unknown_fact_must_not_generate_guard() {
    let src = "\
int other(void);
int f(int c)
{
    int k;
    int ret;
    if (c)
        ret = -1;
    else
        ret = other();
    if (c)
        goto out;
    k = 2;
    ret = 0;
out:
    return ret == 0 ? k : ret;
}
int main(void) { return f(0); }
";
    check_uninit("lv-branch-merge-unknown", src);
}

#[test]
fn loop_snapshot_must_not_reuse_pre_loop_fact() {
    let src = "\
int next(void);
int f(int c)
{
    int k;
    int ret = -1;
    while (c) {
        if (c == 1)
            goto out;
        ret = next();
    }
    k = 2;
    ret = 0;
out:
    return ret == 0 ? k : ret;
}
int main(void) { return f(1); }
";
    check_uninit("lv-loop-stale", src);
}

#[test]
fn switch_snapshot_must_not_reuse_other_case_fact() {
    let src = "\
int f(int c)
{
    int k;
    int ret = -1;
    switch (c) {
    default:
        ret = 0;
        break;
    case 2:
        goto out;
    }
    k = 2;
    ret = 0;
out:
    return ret != 0 ? k : ret;
}
int main(void) { return f(2); }
";
    check_uninit("lv-switch-stale", src);
}

#[test]
fn compound_and_incdec_clear_value_facts() {
    let compound = "\
int f(int c)
{
    int k;
    int ret = -1;
    ret += 1;
    if (c) goto out;
    k = 2;
    ret = 0;
out:
    return ret == 0 ? k : ret;
}
int main(void) { return f(1); }
";
    check_uninit("lv-mutate-compound", compound);
    let incdec = "\
int f(int c)
{
    int k;
    int ret = -1;
    ret++;
    if (c) goto out;
    k = 2;
    ret = 0;
out:
    return ret == 0 ? k : ret;
}
int main(void) { return f(1); }
";
    check_uninit("lv-mutate-incdec", incdec);
}
