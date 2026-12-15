//! GNU comma elision: `, ##X` deletes the comma when the variadic
//! (named `X...` or `__VA_ARGS__`) expands to nothing. Kernel shape:
//! linux/args.h `COUNT_ARGS(X...) __COUNT_ARGS(, ##X, 15, ..., 0)` and
//! cleanup.h `DEFINE_LOCK_GUARD_1_COND(X...) CONCATENATE(..., COUNT_ARGS(X))(X)`.

use std::fs;
use std::path::PathBuf;

use utiny_compiler::{ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!("utiny-comma-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }

    fn write(&self, rel: &str, contents: &str) {
        fs::write(self.0.join(rel), contents).expect("write file");
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn build(p: &TempProject, profile: &str, src: &str) -> Result<(), String> {
    p.write("main.c", src);
    let manifest = format!(
        "{{\"language_profile\":\"{profile}\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":true}}"
    );
    p.write("project.json", &manifest);
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    Session::new()
        .build(&input)
        .map(|_| ())
        .map_err(|e| format!("{e:?}"))
}

const COUNT_ARGS_MACROS: &str = "#define __COUNT_ARGS(_0,_1,_2,_3,_4,_5,_6,_7,_8,_9,_10,_11,_12,_13,_14,_15,_n,X...) _n\n
#define COUNT_ARGS(X...) __COUNT_ARGS(, ##X, 15, 14, 13, 12, 11, 10, 9, 8, 7, 6, 5, 4, 3, 2, 1, 0)\n";

/// `, ##X` with an empty variadic deletes the comma: COUNT_ARGS() == 0.
#[test]
fn comma_elision_counts_empty_variadic_as_zero() {
    let p = TempProject::new("zero");
    let src = format!("{}\n", COUNT_ARGS_MACROS);
    let src = format!(
        "{src}_Static_assert(COUNT_ARGS() == 0, \"empty variadic must count as zero\");\nint main(void) {{ return 0; }}\n"
    );
    build(&p, "c11-native/0.5", &src).expect("comma before empty ## operand must be elided");
}

/// A non-empty variadic keeps the comma and yields the argument count.
#[test]
fn count_args_nonempty_still_counts() {
    let p = TempProject::new("three");
    let src = format!("{}\n", COUNT_ARGS_MACROS);
    let src = format!(
        "{src}_Static_assert(COUNT_ARGS(a, b, c) == 3, \"three args\");\nint main(void) {{ return 0; }}\n"
    );
    build(&p, "c11-native/0.5", &src).expect("COUNT_ARGS(a,b,c) must stay 3");
}

/// End-to-end kernel shape: cleanup.h `DEFINE_LOCK_GUARD_1_COND` dispatches
/// through `CONCATENATE(DEFINE_LOCK_GUARD_1_COND_, COUNT_ARGS(X))(X)` and
/// `EXTEND_CLASS_COND` takes a named variadic parameter list plus a
/// statement-expression argument containing commas inside braces.
#[test]
fn define_lock_guard_cond_chain_builds() {
    let p = TempProject::new("chain");
    let src = [
        COUNT_ARGS_MACROS,
        "#define __CONCAT(a, b) a ## b\n",
        "#define CONCATENATE(a, b) __CONCAT(a, b)\n",
        "#define MAX_ERRNO 4095\n",
        "#define __force\n",
        "#define __always_inline inline\n",
        "#define __maybe_unused\n",
        "#define ERR_PTR(x) ((void *)(long)(x))\n",
        "typedef int lock_raw_spinlock_t;\n",
        "typedef struct { lock_raw_spinlock_t *lock; } class_raw_spinlock_t;\n",
        "static inline int raw_spin_trylock(lock_raw_spinlock_t *l) { (void)l; return 1; }\n",
        "static inline void class_raw_spinlock_destructor(class_raw_spinlock_t *_T) { (void)_T; }\n",
        "#define __DEFINE_CLASS_IS_CONDITIONAL(_name, _is_cond) \\\n",
        "\tstatic __maybe_unused const int class_##_name##_is_conditional = _is_cond\n",
        "#define __GUARD_IS_ERR(_ptr) \\\n",
        "\t({ \\\n",
        "\t\tunsigned long _rc = (__force unsigned long)(_ptr); \\\n",
        "\t\t((_rc - 1) >= -MAX_ERRNO - 1); \\\n",
        "\t})\n",
        "#define EXTEND_CLASS_COND(_name, ext, _cond, _init, _init_args...) \\\n",
        "typedef lock_##_name##_t lock_##_name##ext##_t; \\\n",
        "typedef class_##_name##_t class_##_name##ext##_t; \\\n",
        "static __always_inline void class_##_name##ext##_destructor(class_##_name##_t *_T) \\\n",
        "{ if (_cond) return; class_##_name##_destructor(_T); } \\\n",
        "static __always_inline class_##_name##_t class_##_name##ext##_constructor(_init_args) \\\n",
        "{ class_##_name##_t t = _init; return t; }\n",
        "#define typeof_member(T, m) __typeof__(((T *)0)->m)\n",
        "#define DEFINE_LOCK_GUARD_1_COND_4(_name, _ext, _lock, _cond) \\\n",
        "\t__DEFINE_CLASS_IS_CONDITIONAL(_name##_ext, 1); \\\n",
        "\tEXTEND_CLASS_COND(_name, _ext, __GUARD_IS_ERR(_T->lock), \\\n",
        "\t     ({ class_##_name##_t _t = { .lock = l }, *_T = &_t;\\\n",
        "\t        int _RET = (_lock); \\\n",
        "\t        if (_T->lock && !(_cond)) _T->lock = ERR_PTR(_RET);\\\n",
        "\t\t_t; }), \\\n",
        "\t     typeof_member(class_##_name##_t, lock) l)\n",
        "#define DEFINE_LOCK_GUARD_1_COND_3(_name, _ext, _lock) \\\n",
        "\tDEFINE_LOCK_GUARD_1_COND_4(_name, _ext, _lock, _RET)\n",
        "#define DEFINE_LOCK_GUARD_1_COND(X...) CONCATENATE(DEFINE_LOCK_GUARD_1_COND_, COUNT_ARGS(X))(X)\n",
        "",
        "DEFINE_LOCK_GUARD_1_COND(raw_spinlock, _try, raw_spin_trylock(_T->lock))\n",
        "int main(void) { class_raw_spinlock_try_t *p = 0; (void)p; return 0; }\n",
    ].concat();
    build(&p, "c11-native/0.5", &src).expect("DEFINE_LOCK_GUARD_1_COND chain must build");
}
/// Paste-dispatch rescan: `CONCATENATE(M, COUNT_ARGS(X))(X)` — the pasted
/// function-like macro name must join with the following `(X)` tokens and
/// expand (linux/init.h, export.h, syscall linkage all dispatch this way).
#[test]
fn paste_dispatch_invokes_produced_macro() {
    let p = TempProject::new("dispatch");
    let src = [
        COUNT_ARGS_MACROS,
        "#define __CONCAT(a, b) a ## b\n",
        "#define CONCATENATE(a, b) __CONCAT(a, b)\n",
        "#define M3(_name, _ext, _lock) typedef int mk_##_name##_t;\n",
        "#define DISPATCH(X...) CONCATENATE(M, COUNT_ARGS(X))(X)\n",
        "DISPATCH(raw_spinlock, _try, raw_spin_trylock(_T->lock))\n",
        "int main(void) { mk_raw_spinlock_t v = 0; (void)v; return 0; }\n",
    ]
    .concat();
    build(&p, "c11-native/0.5", &src).expect("paste-dispatched macro must be invoked");
}

/// Kernel compiler_attributes.h:216 defines the `fallthrough` pseudo keyword
/// with a value that itself contains a comment:
/// `# define fallthrough do {} while (0) /* fallthrough */`.
/// pp_text_utils keeps comments containing "fallthrough" verbatim (the
/// strict-switch checker reads the marker), so macro expansion must never
/// scan inside a kept comment — otherwise the value's `*/` terminates the
/// enclosing comment and its tail leaks in as code (C11 5.1.1.2p3: comments
/// are replaced by whitespace before tokenization).
#[test]
fn fallthrough_macro_value_does_not_cut_kept_comment() {
    let p = TempProject::new("ftcm");
    let filler = " * filler text line";
    let src = [
        "#define fallthrough do {} while (0) /* fallthrough */",
        "/*",
        filler,
        filler,
        filler,
        filler,
        filler,
        filler,
        " * fallthrough marker in an opaque directory.",
        " */",
        "int g_var;",
        "int main(void) { return g_var - g_var; }",
    ]
    .join("\n");
    build(&p, "c11-native/0.5", &src)
        .expect("kept fallthrough comment must stay inert to macro expansion");
}
