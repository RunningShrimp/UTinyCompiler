//! r18-K1: pointer assignment origins plus condition-complement elimination
//! must prove `p` initialized in the `block/bio.o` `bio_alloc_bioset` shape,
//! without accepting truly uninitialized reads on any counterexample.
//!
//! Positive shapes mirror `block/bio.c:538-584`; negative shapes cover source
//! reassignment, guard-local writes, loops, pointer aliasing, goto, ternary /
//! short-circuit assignments and C signed/unsigned comparison-conversion
//! boundaries. Every C source below was checked with `clang -std=gnu11 -c`.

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

fn check_uninit_for(tag: &str, src: &str, var: &str) {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let out = Session::new().check(&manifest_in(&p));
    let needle = format!("`{var}`");
    let found = out
        .diagnostics
        .iter()
        .any(|d| d.code == "E-CHECK-UNINIT-READ" && d.message.contains(&needle));
    assert!(
        !out.ok && found,
        "{tag}: expected E-CHECK-UNINIT-READ for `{var}`, got {:?}",
        diags_of(&out)
    );
}

const RED_BIO_SRC: &str = r#"struct bio_set { int cache; int front_pad; };
struct bio { int x; };
extern void *kmem_cache_alloc(void *slab, int gfp);
extern void kmem_cache_free(void *slab, void *p);
extern struct bio *bio_alloc_percpu_cache(struct bio_set *bs);
struct bio *bio_alloc_bioset(int nr_vecs, int gfp, struct bio_set *bs)
{
    struct bio *bio = 0;
    void *p;
    if (bs->cache && nr_vecs <= 4) {
        bio = bio_alloc_percpu_cache(bs);
    }
    if (!bio) {
        p = kmem_cache_alloc(0, gfp);
        if (p)
            bio = (struct bio *)((char *)p + bs->front_pad);
    }
    if (bio && nr_vecs > 4) {
        void *bvecs = 0;
        if (!bvecs) {
            kmem_cache_free(0, p);
            bio = 0;
        }
    }
    return bio;
}
int main(void) { return 0; }
"#;

const BAD_BIO_SRC: &str = r#"struct bio { int x; };
extern void kmem_cache_free(void *slab, void *p);
extern struct bio *bio_alloc_percpu_cache(void *bs);
struct bio *bad(int nr_vecs, void *bs)
{
    struct bio *bio = 0;
    void *p;
    if (nr_vecs >= 4)
        bio = bio_alloc_percpu_cache(bs);
    if (bio && nr_vecs > 4) {
        kmem_cache_free(0, p);
        bio = 0;
    }
    return bio;
}
int main(void) { return 0; }
"#;

#[test]
fn red_bio_guard_origin_conflict_proves_p() {
    check_clean("k1-red-bio", RED_BIO_SRC);
}

#[test]
fn bad_bio_ge_vs_gt_is_not_complementary_and_still_reports() {
    check_uninit_for("k1-bad-bio", BAD_BIO_SRC, "p");
}

#[test]
fn unsigned_short_boundary_still_proves_p() {
    let src = r#"struct bio { int x; };
extern struct bio *alloc_bio(void);
extern void *get_void(void);
extern void touch(void *p);
void f(unsigned short nr_vecs)
{
    struct bio *bio = 0;
    void *p;
    if (nr_vecs <= 4)
        bio = alloc_bio();
    if (!bio) {
        p = get_void();
        if (p)
            bio = p;
    }
    if (bio && nr_vecs > 4)
        touch(p);
}
int main(void) { return 0; }
"#;
    check_clean("k1-unsigned-short", src);
}

#[test]
fn le4_vs_ge5_complement_proves_p() {
    let src = r#"struct bio { int x; };
extern struct bio *alloc_bio(void);
extern void *get_void(void);
extern void touch(void *p);
void f(int nr_vecs)
{
    struct bio *bio = 0;
    void *p;
    if (nr_vecs <= 4)
        bio = alloc_bio();
    if (!bio) {
        p = get_void();
        if (p)
            bio = p;
    }
    if (bio && nr_vecs >= 5)
        touch(p);
}
int main(void) { return 0; }
"#;
    check_clean("k1-le4-ge5", src);
}

#[test]
fn lt5_vs_ge5_complement_proves_p() {
    let src = r#"struct bio { int x; };
extern struct bio *alloc_bio(void);
extern void *get_void(void);
extern void touch(void *p);
void f(int nr_vecs)
{
    struct bio *bio = 0;
    void *p;
    if (nr_vecs < 5)
        bio = alloc_bio();
    if (!bio) {
        p = get_void();
        if (p)
            bio = p;
    }
    if (bio && nr_vecs >= 5)
        touch(p);
}
int main(void) { return 0; }
"#;
    check_clean("k1-lt5-ge5", src);
}

#[test]
fn lt4_vs_ge5_gap_is_not_complementary_and_still_reports() {
    let src = r#"struct bio { int x; };
extern struct bio *alloc_bio(void);
extern void *get_void(void);
extern void touch(void *p);
void f(int nr_vecs)
{
    struct bio *bio = 0;
    void *p;
    if (nr_vecs < 4)
        bio = alloc_bio();
    if (!bio) {
        p = get_void();
        if (p)
            bio = p;
    }
    if (bio && nr_vecs >= 5)
        touch(p);
}
int main(void) { return 0; }
"#;
    check_uninit_for("k1-lt4-ge5-gap", src, "p");
}

#[test]
fn le4_vs_ge4_overlap_is_not_complementary_and_still_reports() {
    let src = r#"struct bio { int x; };
extern struct bio *alloc_bio(void);
extern void *get_void(void);
extern void touch(void *p);
void f(int nr_vecs)
{
    struct bio *bio = 0;
    void *p;
    if (nr_vecs <= 4)
        bio = alloc_bio();
    if (!bio) {
        p = get_void();
        if (p)
            bio = p;
    }
    if (bio && nr_vecs >= 4)
        touch(p);
}
int main(void) { return 0; }
"#;
    check_uninit_for("k1-le4-ge4-overlap", src, "p");
}

#[test]
fn reassigned_source_pointer_still_reports() {
    let src = r#"struct bio { int x; };
extern struct bio *alloc_bio(void);
extern struct bio *other_bio(void);
extern void *get_void(void);
extern void touch(void *p);
void f(int nr_vecs, int c)
{
    struct bio *bio = 0;
    void *p;
    if (nr_vecs <= 4)
        bio = alloc_bio();
    if (c)
        p = get_void();
    bio = other_bio();
    if (bio && nr_vecs > 4)
        touch(p);
}
int main(void) { return 0; }
"#;
    check_uninit_for("k1-reassigned-source", src, "p");
}

#[test]
fn guard_local_written_after_assignment_still_reports() {
    let src = r#"struct bio { int x; };
extern struct bio *alloc_bio(void);
extern void *get_void(void);
extern void touch(void *p);
void f(int nr_vecs)
{
    struct bio *bio = 0;
    void *p;
    if (nr_vecs <= 4)
        bio = alloc_bio();
    if (nr_vecs == 7) {
        p = get_void();
        bio = alloc_bio();
    }
    nr_vecs = 9;
    if (bio && nr_vecs > 4)
        touch(p);
}
int main(void) { return 0; }
"#;
    check_uninit_for("k1-guard-local-written", src, "p");
}

#[test]
fn loop_assignment_still_reports() {
    let src = r#"struct bio { int x; };
extern struct bio *alloc_bio(void);
extern void *get_void(void);
extern void touch(void *p);
void f(int nr_vecs, int n)
{
    struct bio *bio = 0;
    void *p;
    if (nr_vecs == 7)
        p = get_void();
    for (int i = 0; i < n; i++) {
        if (nr_vecs >= 4)
            bio = alloc_bio();
    }
    if (bio && nr_vecs > 4)
        touch(p);
}
int main(void) { return 0; }
"#;
    check_uninit_for("k1-loop-assignment", src, "p");
}

#[test]
fn alias_modified_source_still_reports() {
    let src = r#"struct bio { int x; };
extern struct bio *alloc_bio(void);
extern void *get_void(void);
extern void touch(void *p);
void f(int nr_vecs)
{
    struct bio *bio = 0;
    void *p;
    if (nr_vecs <= 4)
        p = get_void();
    struct bio *other = alloc_bio();
    struct bio **pp = &bio;
    *pp = other;
    if (bio && nr_vecs > 4)
        touch(p);
}
int main(void) { return 0; }
"#;
    check_uninit_for("k1-alias-modified-source", src, "p");
}

#[test]
fn alias_written_guard_local_still_reports() {
    let src = r#"struct bio { int x; };
extern struct bio *alloc_bio(void);
extern void *get_void(void);
extern void touch(void *p);
void f(int nr_vecs)
{
    struct bio *bio = 0;
    void *p;
    if (nr_vecs <= 4)
        bio = alloc_bio();
    if (nr_vecs == 7) {
        p = get_void();
        bio = alloc_bio();
    }
    int *q = &nr_vecs;
    *q = 9;
    if (bio && nr_vecs > 4)
        touch(p);
}
int main(void) { return 0; }
"#;
    check_uninit_for("k1-alias-written-guard", src, "p");
}

#[test]
fn goto_into_branch_still_reports() {
    let src = r#"struct bio { int x; };
extern struct bio *alloc_bio(void);
extern void *get_void(void);
extern void touch(void *p);
void f(int nr_vecs, int c)
{
    struct bio *bio = 0;
    void *p;
    if (nr_vecs <= 4)
        bio = alloc_bio();
    if (!bio) {
        p = get_void();
        if (p)
            bio = p;
    }
    if (c)
        goto done;
    if (bio && nr_vecs > 4)
        touch(p);
done:
    return;
}
int main(void) { return 0; }
"#;
    check_uninit_for("k1-goto-into-branch", src, "p");
}

#[test]
fn ternary_assignment_still_reports() {
    let src = r#"struct bio { int x; };
extern struct bio *alloc_bio(void);
extern void *get_void(void);
extern void touch(void *p);
void f(int nr_vecs, int c)
{
    struct bio *bio = 0;
    void *p;
    if (nr_vecs == 7)
        p = get_void();
    if (nr_vecs >= 4) {
        c ? (bio = alloc_bio()) : 0;
    }
    if (bio && nr_vecs > 4)
        touch(p);
}
int main(void) { return 0; }
"#;
    check_uninit_for("k1-ternary-assignment", src, "p");
}

#[test]
fn short_circuit_assignment_still_reports() {
    let src = r#"struct bio { int x; };
extern struct bio *alloc_bio(void);
extern void *get_void(void);
extern void touch(void *p);
void f(int nr_vecs, int c)
{
    struct bio *bio = 0;
    void *p;
    if (nr_vecs == 7)
        p = get_void();
    if (nr_vecs >= 4 && c)
        bio = alloc_bio();
    if (bio && nr_vecs > 4)
        touch(p);
}
int main(void) { return 0; }
"#;
    check_uninit_for("k1-short-circuit-assignment", src, "p");
}

#[test]
fn ternary_conditional_init_not_in_implied_still_reports() {
    let src = r#"struct bio { int x; };
extern struct bio *alloc_bio(void);
extern void *get_void(void);
extern void touch(void *p);
void f(int nr_vecs, int cond)
{
    struct bio *bio = 0;
    void *p;
    if (nr_vecs >= 4) {
        cond ? (p = get_void()) : 0;
        bio = alloc_bio();
    }
    if (bio != 0 && nr_vecs > 4)
        touch(p);
}
int main(void) { return 0; }
"#;
    check_uninit_for("k1-ternary-conditional-init", src, "p");
}

#[test]
fn short_circuit_conditional_init_not_in_implied_still_reports() {
    let src = r#"struct bio { int x; };
extern struct bio *alloc_bio(void);
extern void *get_void(void);
extern void touch(void *p);
void f(int nr_vecs, int cond)
{
    struct bio *bio = 0;
    void *p;
    if (nr_vecs >= 4) {
        cond && (p = get_void());
        bio = alloc_bio();
    }
    if (bio != 0 && nr_vecs > 4)
        touch(p);
}
int main(void) { return 0; }
"#;
    check_uninit_for("k1-short-circuit-conditional-init", src, "p");
}

#[test]
fn mixed_unsigned_constant_on_signed_local_still_reports() {
    let src = r#"struct bio { int x; };
extern struct bio *alloc_bio(void);
extern void *get_void(void);
extern void touch(void *p);
void f(int nr_vecs)
{
    struct bio *bio = 0;
    void *p;
    if (nr_vecs <= 4)
        bio = alloc_bio();
    if (!bio) {
        p = get_void();
        if (p)
            bio = p;
    }
    if (bio && nr_vecs > 4u)
        touch(p);
}
int main(void) { return 0; }
"#;
    check_uninit_for("k1-mixed-sign-constant", src, "p");
}
