//! r15 card 8: GNU `__alignof__(expression)` must work in function bodies and
//! inside `typeof(call(...))` operands. Kernel `alloc_percpu(struct S)`
//! expands to `typeof(pcpu_alloc_noprof(sizeof(struct S), __alignof__(struct
//! S), ...))` and `crypto.h` uses `__alignof__(tfm->__crt_ctx)`.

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

#[test]
fn alignof_expression_and_type_forms() {
    let src = "\
struct tfm { long __crt_ctx[4]; int flags; };
int f(struct tfm *tfm) {
    struct tfm local;
    return (int)__alignof__(tfm->__crt_ctx) + (int)__alignof__(local.flags)
        + (int)__alignof__(struct tfm);
}
int main(void) { return f(0); }
";
    check_clean("alignof-expr", src);
}

#[test]
fn alignof_inside_typeof_call_operand() {
    let src = "\
struct bts_ctx { long handle[2]; int state; };
struct alloc_tag { int x; };
extern int mem_alloc_profiling_enabled(void);
extern struct alloc_tag *alloc_tag_save(struct alloc_tag *);
extern void alloc_tag_restore(struct alloc_tag *, struct alloc_tag *);
extern void *pcpu_alloc_noprof(unsigned long size, unsigned long align,
                               int reserved, unsigned int gfp);
#define GFP_KERNEL 0
#define ALLOC_PERCPU(type) ((typeof(type) *)pcpu_alloc_noprof(sizeof(type), \
                           __alignof__(type), 0, GFP_KERNEL))
#define ALLOC_HOOKS(_do_alloc) \
({ \
    typeof(_do_alloc) _res; \
    if (mem_alloc_profiling_enabled()) { \
        struct alloc_tag *_old = alloc_tag_save(0); \
        _res = _do_alloc; \
        alloc_tag_restore(0, _old); \
    } else \
        _res = _do_alloc; \
    _res; \
})
void *make_ctx(void) {
    void *p = ALLOC_PERCPU(struct bts_ctx);
    void *q = ALLOC_HOOKS(pcpu_alloc_noprof(sizeof(struct bts_ctx), __alignof__(struct bts_ctx), 0, GFP_KERNEL));
    return p ? p : q;
}
int main(void) { return make_ctx() != 0; }
";
    check_clean("alignof-typeof-call", src);
}
