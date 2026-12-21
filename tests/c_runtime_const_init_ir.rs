//! r18-c25: the kernel `runtime_const_init(type, sym)` macro declares
//! block-scope `extern s32 __start_runtime_<type>_<sym>[];` /
//! `__stop_runtime_<type>_<sym>[];` and passes them to
//! `runtime_const_fixup(..., s32 *start, s32 *end)`. The block-scope
//! declarations have incomplete-array type; as call arguments they must decay
//! to `s32 *` (C11 6.3.2.1p3) and keep the IR operand type consistent.
//!
//! Baseline fails verification with E-IR-TYPE (a loaded i32 where the call
//! expects a pointer) because the stack-cell read of an incomplete-array
//! binding went through LoadPtrAt instead of exposing the element address.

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

const RUNTIME_CONST_PREFIX: &str = "\
typedef int s32;
struct kmem_cache;
static struct kmem_cache *sample_cache;
static unsigned int sample_shift;
static unsigned long sample_val;
static int sample_array[4];

static inline void __runtime_fixup_ptr(void *where, unsigned long val)
{
    *(unsigned long *)where = val;
}

static inline void __runtime_fixup_shift(void *where, unsigned long val)
{
    *(unsigned char *)where = val;
}

static inline void runtime_const_fixup(void (*fn)(void *, unsigned long),
    unsigned long val, s32 *start, s32 *end)
{
    while (start < end) {
        fn(*start + (void *)start, val);
        start++;
    }
}

#define runtime_const_init(type, sym) do { \
    extern s32 __start_runtime_##type##_##sym[]; \
    extern s32 __stop_runtime_##type##_##sym[]; \
    runtime_const_fixup(__runtime_fixup_##type, \
        (unsigned long)(sym), \
        __start_runtime_##type##_##sym, \
        __stop_runtime_##type##_##sym); \
} while (0)
";

#[test]
fn runtime_const_init_block_extern_incomplete_arrays_check_clean() {
    let src = format!(
        "{RUNTIME_CONST_PREFIX}
static int setup(void)
{{
    unsigned long local_val = 0;
    runtime_const_init(ptr, sample_cache);
    runtime_const_init(shift, sample_shift);
    runtime_const_init(ptr, sample_val);
    runtime_const_init(ptr, sample_array);
    runtime_const_init(ptr, local_val);
    return 0;
}}
int main(void) {{ return setup(); }}
"
    );
    check_clean("runtime-const-init", &src);
}
