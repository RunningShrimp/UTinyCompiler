//! r15 card 14: `typeof(call(...))` must accept GNU builtin calls in the
//! argument list (unevaluated). Kernel `kmalloc` expands
//! `alloc_hooks_tag` to `typeof(_kmalloc_noprof(size, flags,
//! (unsigned long)__builtin_return_address(0), token)) _res;`; without a
//! result type for `__builtin_return_address` the typeof parse failed and
//! the subsequent `_res` uses reported unknown local `_res`.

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
fn typeof_call_accepts_builtin_call_arguments() {
    let src = "\
typedef unsigned long size_t;
typedef unsigned long ulong;
extern void *_kmalloc_noprof(size_t size, int flags, ulong caller, int token);
extern void *__builtin_memcpy(void *, const void *, size_t);
extern size_t __builtin_strlen(const char *);
struct alloc_tag { int x; };
extern int mem_alloc_profiling_enabled(void);
extern struct alloc_tag *alloc_tag_save(struct alloc_tag *);
extern void alloc_tag_restore(struct alloc_tag *, struct alloc_tag *);
#define __kmalloc_token(...) 0
#define kmalloc_noprof(...) \
    _kmalloc_noprof(__VA_ARGS__, (ulong)__builtin_return_address(0), __kmalloc_token(__VA_ARGS__))
#define alloc_hooks_tag(_tag, _do_alloc) \
({ \
    typeof(_do_alloc) _res; \
    if (mem_alloc_profiling_enabled()) { \
        struct alloc_tag *_old = alloc_tag_save(_tag); \
        _res = _do_alloc; \
        alloc_tag_restore(_tag, _old); \
    } else \
        _res = _do_alloc; \
    _res; \
})
#define alloc_hooks(_do_alloc) \
({ \
    struct alloc_tag _alloc_tag; \
    alloc_hooks_tag(&_alloc_tag, _do_alloc); \
})
void *run(size_t n)
{
    void *p = alloc_hooks(kmalloc_noprof(n + 1, 0));
    typeof(__builtin_memcpy(p, p, n)) q = p;
    typeof(__builtin_strlen((const char *)p)) len = 0;
    return q ? q : (void *)(len + 0);
}
int main(void) { return run(4) != 0; }
";
    check_clean("typeof-builtin-call-args", src);
}

#[test]
fn typeof_operand_accepts_postfix_increment() {
    let src = "\
struct file { int x; };
struct file *next_file(struct file **fds)
{
    struct file *f = ({ typeof(*fds++) tmp = 0; tmp; });
    return f;
}
int main(void) { return 0; }
";
    check_clean("typeof-postfix-inc", src);
}

/// r16 card 16: kernel FIELD_PREP's __unsigned_scalar_typeof expands to a
/// typeof(_Generic(...)) whose default arm repeats a nested mask expression;
/// 19 nested parentheses exceeded the old depth cap of 16.
#[test]
fn typeof_nested_generic_mask_expression() {
    let src = "\
#define U(x) typeof(_Generic((x), char: (unsigned char)0, default: (x)))
int main(void) {
    unsigned long m = 1;
    U(((((((((((((((((((m))))))))))))))))))) v = 0;
    return v == 0 ? 0 : 1;
}
";
    check_clean("typeof-deep-parens", src);
}
