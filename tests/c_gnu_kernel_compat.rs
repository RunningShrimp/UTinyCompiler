//! GNU kernel-compat extensions accepted by the c11-native/0.5 profile:
//! empty structs (CONFIG-off member lists), zero-length arrays (GNU
//! precursor of flexible arrays, linux/sysinfo.h `char _f[20-...]`),
//! `__alignof__` and `__builtin_va_list` (linux/stdarg.h).

use std::fs;
use std::path::PathBuf;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, execute_v2_with_output};
use utiny_compiler::{BuildOutcome, CompiledProgram, Diagnostic, ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("utiny-gnu-kernel-{tag}-{}", std::process::id()));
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

fn build(p: &TempProject, profile: &str, src: &str) -> Result<String, String> {
    build_outcome(p, profile, src).map(|_| "built".to_owned())
}

/// Runs the build and returns the produced diagnostics (must fail).
fn check_error_diagnostics(p: &TempProject, profile: &str, src: &str) -> Vec<Diagnostic> {
    p.write("main.c", src);
    let manifest = format!(
        "{{\"language_profile\":\"{profile}\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":true}}"
    );
    p.write("project.json", &manifest);
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    let report = Session::new().build(&input).expect_err("must fail");
    report.diagnostics
}

/// The `E-TYPE-INCOMPLETE` diagnostic among the reported ones.
fn find_incomplete_diag(diags: &[Diagnostic]) -> &Diagnostic {
    diags
        .iter()
        .find(|d| d.code == "E-TYPE-INCOMPLETE")
        .expect("E-TYPE-INCOMPLETE diagnostic")
}

fn build_outcome(p: &TempProject, profile: &str, src: &str) -> Result<BuildOutcome, String> {
    p.write("main.c", src);
    let manifest = format!(
        "{{\"language_profile\":\"{profile}\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":true}}"
    );
    p.write("project.json", &manifest);
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    Session::new().build(&input).map_err(|e| format!("{e:?}"))
}

/// Builds the project, runs it in the VM and asserts the captured stdout.
fn run_native_expect_stdout(p: &TempProject, profile: &str, src: &str, expected: &str) {
    let outcome = build_outcome(p, profile, src).unwrap_or_else(|e| panic!("must build: {e}"));
    let verified = match &outcome.program {
        CompiledProgram::V2(v) => v,
        _ => panic!("expected a V2 program"),
    };
    let exec = execute_v2_with_output(verified, RunLimitsV2::default()).expect("VM must run");
    let stdout = String::from_utf8(exec.stdout).expect("stdout must be utf-8");
    assert_eq!(stdout, expected);
}

/// `__typeof(__builtin_choose_expr(__TYPE_IS_LL(t), 0LL, 0L))` —
/// linux/syscalls.h `__SC_LONG` widens every syscall argument through
/// this shape (GNU `__builtin_choose_expr` as a `typeof` operand).
#[test]
fn builtin_choose_expr_inside_typeof_selects_branch_type() {
    let p = TempProject::new("choose-expr-typeof");
    run_native_expect_stdout(
        &p,
        "c11-native/0.5",
        r#"#include <stdio.h>
#define __force
#define __same_type(a, b) __builtin_types_compatible_p(typeof(a), typeof(b))
#define __TYPE_AS(t, v) __same_type((__force t)0, v)
#define __TYPE_IS_LL(t) (__TYPE_AS(t, 0LL) || __TYPE_AS(t, 0ULL))
#define __SC_LONG(t) __typeof(__builtin_choose_expr(__TYPE_IS_LL(t), 0LL, 0L))
int main(void) {
    __SC_LONG(unsigned) widen = 0;
    printf("%d\n", (int)sizeof(widen));
    return 0;
}
"#,
        "8\n",
    );
}

/// `typeof(struct Opaque)` (hrtimer.h:172 DECLARE_PER_CPU) — the tag is
/// entirely new inside the typeof operand; GCC registers an incomplete
/// record, and the later body definition fills the same slot (sizeof
/// then sees the complete layout, not the placeholder).
#[test]
fn typeof_undeclared_struct_tag_resolves_and_completes() {
    let p = TempProject::new("typeof-new-tag");
    run_native_expect_stdout(
        &p,
        "c11-native/0.5",
        r#"#include <stdio.h>
extern __typeof__(struct Opaque) tick_cpu_device;
struct Opaque { int v; };
int main(void) {
    printf("%d\n", (int)sizeof(struct Opaque));
    return 0;
}
"#,
        "4\n",
    );
}

/// `enum landlock_rule_type;` (linux/syscalls.h:74) — GNU tag forward
/// declaration: prototypes reference the enum before its body appears,
/// and the later body definition fills the same slot (GCC semantics).
#[test]
fn enum_forward_declaration_resolves_before_body() {
    let p = TempProject::new("enum-forward");
    run_native_expect_stdout(
        &p,
        "c11-native/0.5",
        r#"#include <stdio.h>
enum landlock_rule_type;
static int probe(enum landlock_rule_type v) { return (int)v; }
enum landlock_rule_type { LANDLOCK_RULE_PATH_BENEATH = 1, LANDLOCK_RULE_NET_PORT };
int main(void) {
    printf("%d\n", probe(LANDLOCK_RULE_NET_PORT));
    return 0;
}
"#,
        "2\n",
    );
}

/// `struct K {};` — CONFIG-off member lists leave empty struct bodies
/// (linux/types.h kcov_common_handle_id); GCC accepts them with size 0.
#[test]
fn empty_struct_allowed_in_native() {
    let p = TempProject::new("empty");
    let src = [
        "#include <stdio.h>",
        "struct K {};",
        "int main(void) { printf(\"%d\\n\", (int)(sizeof(struct K) == 0 ? 7 : 1)); return 0; }",
    ]
    .join("\n");
    assert_eq!(
        build(&p, "c11-native/0.5", &src).expect("must build"),
        "built"
    );
}

/// The strict C11 profiles still reject an empty struct by design.
#[test]
fn empty_struct_still_rejected_in_c11() {
    let p = TempProject::new("strict");
    let src = [
        "#include <stdio.h>",
        "struct K {};",
        "int main(void) { printf(\"%d\\n\", 7); return 0; }",
    ]
    .join("\n");
    let err = build(&p, "c11/0.3", &src).expect_err("must fail");
    assert!(err.contains("E-TYPE-EMPTY-STRUCT"), "unexpected: {err}");
}

/// `char _f[20 - 2*sizeof(long) - sizeof(int)];` — expression array
/// lengths may evaluate to zero (linux/uapi sysinfo.h padding).
#[test]
fn zero_length_array_allowed_in_native() {
    let p = TempProject::new("zeroarr");
    let src = [
        "#include <stdio.h>",
        "struct SysInfo { int x; char _f[20 - 2 * sizeof(long) - sizeof(int)]; };",
        "int main(void) { struct SysInfo s; s.x = 1; printf(\"%d\\n\", (int)(sizeof(struct SysInfo) == 4 ? 7 : 1)); return 0; }",
    ]
    .join("\n");
    assert_eq!(
        build(&p, "c11-native/0.5", &src).expect("must build"),
        "built"
    );
}

/// `__alignof__(T)` is a GNU spelling of `_Alignof(T)`.
#[test]
fn alignof_gnu_spelling_native() {
    let p = TempProject::new("alignof");
    let src = [
        "#include <stdio.h>",
        "int main(void) { printf(\"%d\\n\", (int)(__alignof__(long long) == 8 ? 7 : 1)); return 0; }",
    ]
    .join("\n");
    assert_eq!(
        build(&p, "c11-native/0.5", &src).expect("must build"),
        "built"
    );
}

/// `typedef __builtin_va_list va_list;` (linux/stdarg.h) must resolve
/// so kernel prototypes taking `va_list` parameters parse.
#[test]
fn builtin_va_list_typedef_native() {
    let p = TempProject::new("valist");
    let src = [
        "#include <stdio.h>",
        "typedef __builtin_va_list va_list;",
        "int vprintk(const char *s, va_list args);",
        "int main(void) { printf(\"%d\\n\", 7); return 0; }",
    ]
    .join("\n");
    assert_eq!(
        build(&p, "c11-native/0.5", &src).expect("must build"),
        "built"
    );
}

/// `__typeof__(T)` (GNU spelling of C23 typeof) in declarations —
/// DECLARE_PER_CPU expands to `extern __typeof__(type) name`.
#[test]
fn typeof_gnu_spelling_decl() {
    let p = TempProject::new("typeof");
    let src = [
        "#include <stdio.h>",
        "typedef unsigned long ulong_t;",
        "extern __typeof__(ulong_t) percpu_counter;",
        "int main(void) { ulong_t x = 8; printf(\"%d\\n\", (int)(sizeof(__typeof__(x)) == 8 ? 7 : 1)); return 0; }",
    ]
    .join("\n");
    assert_eq!(
        build(&p, "c11-native/0.5", &src).expect("must build"),
        "built"
    );
}

/// Trailing `__attribute__` after a file-scope variable declarator
/// (linux/debug_locks.h `extern int debug_locks __read_mostly;`).
#[test]
fn trailing_attribute_on_variable() {
    let p = TempProject::new("trailingvar");
    let src = [
        "#include <stdio.h>",
        "extern int debug_locks __attribute__((section(\".data..read_mostly\")));",
        "int main(void) { printf(\"%d\\n\", 7); return 0; }",
    ]
    .join("\n");
    assert_eq!(
        build(&p, "c11-native/0.5", &src).expect("must build"),
        "built"
    );
}

/// Trailing `__attribute__((aligned(...)))` after a typedef alias —
/// include/linux/smp.h `typedef struct __call_single_data call_single_data_t
/// __aligned(sizeof(struct __call_single_data));`.
#[test]
fn trailing_attribute_on_typedef() {
    let p = TempProject::new("trailingtypedef");
    let src = [
        "#include <stdio.h>",
        "typedef struct CSD { int a; } csd_t __attribute__((aligned(sizeof(struct CSD))));",
        "int main(void) { printf(\"%d\\n\", (int)(sizeof(csd_t) == 4 ? 7 : 1)); return 0; }",
    ]
    .join("\n");
    assert_eq!(
        build(&p, "c11-native/0.5", &src).expect("must build"),
        "built"
    );
}

/// GNU statement expression `({ stmt; value; })` with local declarations —
/// used by cmpxchg/BUILD_BUG_ON/wait_event macro families.
#[test]
fn statement_expression_with_local_decl() {
    let p = TempProject::new("stmtexpr");
    let src = [
        "#include <stdio.h>",
        "static int f(int x) { return x * 2; }",
        "int main(void) {",
        "    int r = ({ int t = f(3); t + f(4); });",
        "    int r2 = ({ f(5); });",
        "    printf(\"%d\\n\", (r == 14 && r2 == 10) ? 7 : 1);",
        "    return 0;",
        "}",
    ]
    .join("\n");
    assert_eq!(
        build(&p, "c11-native/0.5", &src).expect("must build"),
        "built"
    );
}

/// Parenthesized function declarator `typedef int (F)(int);`
/// (linux/percpu.h pcpu_fc_cpu_to_node_fn_t family).
#[test]
fn function_typedef_parenthesized() {
    let p = TempProject::new("fntypedef");
    let src = [
        "#include <stdio.h>",
        "typedef int (callback_fn)(int cpu);",
        "typedef int other_fn(int);",
        "static int job(int cpu) { return cpu + 1; }",
        "int main(void) { callback_fn *fn = job; printf(\"%d\\n\", fn(1) == 2 ? 7 : 1); return 0; }",
    ]
    .join("\n");
    assert_eq!(
        build(&p, "c11-native/0.5", &src).expect("must build"),
        "built"
    );
}

/// GNU asm label on a register variable
/// (arch/x86/include/asm/asm.h `register unsigned long current_stack_pointer asm(_ASM_SP);`).
#[test]
fn register_variable_asm_label() {
    let p = TempProject::new("asmlabel");
    let src = [
        "#include <stdio.h>",
        "#define _ASM_SP \"rsp\"",
        "register unsigned long current_stack_pointer asm(_ASM_SP);",
        "int main(void) { printf(\"%d\\n\", 7); return 0; }",
    ]
    .join("\n");
    assert_eq!(
        build(&p, "c11-native/0.5", &src).expect("must build"),
        "built"
    );
}

/// Statement expression wrapping a do-while(0) block (the BUILD_BUG_ON
/// idiom: `({ BUILD_BUG_ON(cond); expr; })` with the macro expanding to
/// `do { ... } while (0)`). Nested blocks must not leak values onto the
/// statement-expression result stack.
#[test]
fn statement_expression_with_dowhile_block() {
    let p = TempProject::new("stmtexprdowhile");
    let src = [
        "#include <stdio.h>",
        "static int checked(int *p) {",
        "    return ({ do { if (p == 0) printf(\"bad\\n\"); } while (0); *p; });",
        "}",
        "int main(void) { int v = 6; printf(\"%d\\n\", checked(&v) == 6 ? 7 : 1); return 0; }",
    ]
    .join("\n");
    assert_eq!(
        build(&p, "c11-native/0.5", &src).expect("must build"),
        "built"
    );
}

/// Struct bodies may contain stray semicolons: DEFINE_LOCK_GUARD_1
/// expands `__VA_ARGS__;` to a lone `; ` when the guard has no extra
/// fields (linux/cleanup.h lock guard structs).
#[test]
fn struct_body_stray_semicolon_native() {
    let p = TempProject::new("straysemi");
    let src = [
        "#include <stdio.h>",
        "typedef struct { int *lock; ; } lock_mutex_t;",
        "int main(void) { printf(\"%d\\n\", (int)(sizeof(lock_mutex_t) == 8 ? 7 : 1)); return 0; }",
    ]
    .join("\n");
    assert_eq!(
        build(&p, "c11-native/0.5", &src).expect("must build"),
        "built"
    );
}

/// GNU 128-bit integers: `typedef __int128 u128;` (linux/types.h u128),
/// size 16 and alignment 16 on x86-64.
#[test]
fn int128_type_native() {
    let p = TempProject::new("int128");
    let src = [
        "#include <stdio.h>",
        "typedef __int128 s128;",
        "typedef unsigned __int128 u128;",
        "int main(void) { printf(\"%d\\n\", (int)((sizeof(s128) == 16 && sizeof(u128) == 16) ? 7 : 1)); return 0; }",
    ]
    .join("\n");
    assert_eq!(
        build(&p, "c11-native/0.5", &src).expect("must build"),
        "built"
    );
}

/// GNU `__COUNTER__` must expand even next to `##` (`__UNIQUE_ID` in
/// linux/compiler.h feeds `__DEFINE_CLASS_IS_CONDITIONAL`).
#[test]
fn counter_builtin_expands_in_paste_operands() {
    let p = TempProject::new("counter");
    let src = [
        "#include <stdio.h>",
        "#define ___PASTE(a, b) a##b",
        "#define __PASTE(a, b) ___PASTE(a, b)",
        "#define __UNIQUE_ID(name) __PASTE(__PASTE(__UNIQUE_ID_, name), __PASTE(_, __COUNTER__))",
        "enum { __UNIQUE_ID(is_cond) = 0, __UNIQUE_ID(is_cond) = 1 };",
        "int main(void) { printf(\"%d\\n\", 7); return 0; }",
    ]
    .join("\n");
    assert_eq!(
        build(&p, "c11-native/0.5", &src).expect("must build"),
        "built"
    );
}

/// `__same_type(a, b)` = `__builtin_types_compatible_p(typeof(a),
/// typeof(b))` inside a static_assert (linux/bitops.h); the constant
/// evaluator must resolve both typeof operands to the same type id.
#[test]
fn builtin_types_compatible_p_static_assert() {
    let p = TempProject::new("same-type");
    let src = [
        "#include <stdio.h>",
        "#define __same_type(a, b) __builtin_types_compatible_p(typeof(a), typeof(b))",
        "unsigned long arch_val;",
        "unsigned long generic_val;",
        "_Static_assert(__same_type(arch_val, generic_val));",
        "int main(void) { printf(\"%d\\n\", 7); return 0; }",
    ]
    .join("\n");
    assert_eq!(
        build(&p, "c11-native/0.5", &src).expect("must build"),
        "built"
    );
}

/// Mismatched operand types trip E-C11-STATIC-ASSERT, not a syntax error.
#[test]
fn builtin_types_compatible_p_mismatch_fails_assert() {
    let p = TempProject::new("same-type-bad");
    let src = [
        "#define __same_type(a, b) __builtin_types_compatible_p(typeof(a), typeof(b))",
        "unsigned long wide;",
        "unsigned int narrow;",
        "_Static_assert(__same_type(wide, narrow));",
        "int main(void) { return 0; }",
    ]
    .join("\n");
    let err = build(&p, "c11-native/0.5", &src)
        .expect_err("mismatched compatible_p must fail the assertion");
    assert!(
        err.contains("E-C11-STATIC-ASSERT"),
        "unexpected error: {err}"
    );
}
/// `typeof` of a general expression — member dereference through a null
/// pointer cast (`typeof(((Box*)0)->m)`, kernel typeof_member) and a
/// dereferenced cast expression (`typeof(*(unsigned long *)addr)`,
/// asm-generic/rwonce.h READ_ONCE). The declared types must match the
/// referenced members exactly (observable through sizeof).
#[test]
fn typeof_general_expression_types() {
    let p = TempProject::new("typeof-expr");
    let src = [
        "#include <stdio.h>",
        "struct box { unsigned long m; int arr[4]; };",
        "typedef struct box Box;",
        "typeof(((Box*)0)->m) g1 = 8;",
        "typeof(*(unsigned long *)0) g2 = 9;",
        "typeof(&g1) g3 = 0;",
        "typeof(g1) g4 = 10;",
        "int main(void) { printf(\"%lu\\n\", (unsigned long)sizeof(g1)); printf(\"%lu\\n\", (unsigned long)sizeof(g2)); printf(\"%lu\\n\", (unsigned long)sizeof(g3[0])); printf(\"%lu\\n\", (unsigned long)sizeof(g4)); return 0; }",
    ]
    .join("\n");
    run_native_expect_stdout(&p, "c11-native/0.5", &src, "8\n8\n8\n8\n");
}

/// `__builtin_expect(!!(x), 0)` — the kernel's unlikely() macro
/// (include/linux/compiler.h, used across err.h and cleanup.h). The
/// c11-native profile declares the builtin and folds the call to its
/// first operand, so the branch still executes the programmer's test.
#[test]
fn builtin_expect_folds_to_first_operand() {
    let p = TempProject::new("expect");
    let src = [
        "#include <stdio.h>",
        "static inline int hot(int x) { if (__builtin_expect(!!(x), 0)) return 3; return 5; }",
        "int main(void) { printf(\"%d\\n\", hot(0)); printf(\"%d\\n\", hot(7)); return 0; }",
    ]
    .join("\n");
    run_native_expect_stdout(
        &p,
        "c11-native/0.5",
        &src,
        "5
3\n",
    );
}

/// `const void *` arguments convert to `const volatile void *` parameters
/// (linux/asm-generic/rwonce.h: kasan_check_read(addr, 1) inside
/// read_word_at_a_time). Qualifier-widening pointer conversions must
/// retype the IR operand; treating the pair as "compatible" leaves the
/// callee parameter type mismatched on the IR operand stack.
#[test]
fn volatile_widened_pointer_argument_converts() {
    let p = TempProject::new("volatile-qual-arg");
    let src = "\
static inline void kasan_check_read(const volatile void *p, unsigned int size) { }
static unsigned long read_word_at_a_time(const void *addr)
{
\tkasan_check_read(addr, 1);
\treturn 0;
}
int main(void) { return (int) read_word_at_a_time(0); }
";
    build(&p, "c11-native/0.5", src)
        .unwrap_or_else(|e| panic!("qualifier-widened pointer argument must convert: {e}"));
}
/// `extern struct Fwd root;` with only a forward declaration is an
/// interface declaration (C11 6.9.2/6.7.2.3): the type stays incomplete in
/// this TU (linux/init.h: `extern struct file_system_type rootfs_fs_type;`).
/// It must not materialize a data slot, or the globals lowering emits a
/// unit-typed slot and IR verification fails.
#[test]
fn extern_incomplete_struct_global_is_interface() {
    let p = TempProject::new("extern-opaque");
    let src = [
        "struct file_system_type;\n",
        "extern struct file_system_type rootfs_fs_type;\n",
        "int main(void) { return 0; }\n",
    ]
    .concat();
    build(&p, "c11-native/0.5", &src)
        .expect("extern incomplete-struct global must stay an interface");
}

/// `extern __typeof__(foo) foo;` — the kernel EXPORT_SYMBOL idiom
/// (include/linux/export.h): the redeclaration must keep the function
/// type so later calls still resolve.
#[test]
fn typeof_function_extern_redeclaration_stays_callable() {
    let p = TempProject::new("tyfn");
    let src = [
        "#include <stdio.h>",
        "static int foo(int x) { return x + 1; }",
        "extern __typeof__(foo) foo;",
        "int main(void) { printf(\"%d\\n\", foo(41)); return 0; }",
    ]
    .join("\n");
    assert_eq!(
        build(&p, "c11-native/0.5", &src).expect("must build"),
        "built"
    );
}

/// `typeof(&fn)` must yield the function-pointer type itself: in this
/// model `FuncPtr` *is* pointer-to-function, so the kernel init.h
/// `static_assert(__same_type(initcall_t, &fn))` idiom holds.
#[test]
fn typeof_address_of_function_matches_initcall_t() {
    let p = TempProject::new("tyamp");
    let src = [
        "#include <stdio.h>",
        "typedef int (*initcall_t)(void);",
        "static int aio_setup(void) { return 1; }",
        "_Static_assert(__builtin_types_compatible_p(typeof(initcall_t), typeof(&aio_setup)), \"same\");",
        "int main(void) { printf(\"%d\\n\", aio_setup()); return 0; }",
    ]
    .join("\n");
    assert_eq!(
        build(&p, "c11-native/0.5", &src).expect("must build"),
        "built"
    );
}

/// `size_t (size)` — the kernel slab.h DECL_TOKEN_PARAMS idiom wraps
/// parameter names in parentheses (a parenthesized declarator); the
/// wrapping parens must be unwrapped and the name bound normally.
#[test]
fn parenthesized_parameter_names_are_accepted() {
    let p = TempProject::new("parendecl");
    let src = [
        "#include <stdio.h>",
        "typedef unsigned long size_t;",
        "static long grab(size_t (n), int (flags)) { return (long)(n + flags); }",
        "int main(void) { printf(\"%ld\\n\", grab(2, 3)); return 0; }",
    ]
    .join("\n");
    run_native_expect_stdout(&p, "c11-native/0.5", &src, "5\n");
}

#[test]
fn union_pointer_prototype_forwards_unknown_tag() {
    let src = [
        "long sys_bpf(int cmd, union bpf_attr *uattr, unsigned int size) { return cmd; }",
        "int main(void) { return 0; }",
    ]
    .join("\n");
    let p = TempProject::new("union-fwd");
    let outcome = build(&p, "c11-native/0.5", &src);
    assert!(
        outcome.is_ok(),
        "union forward reference in prototype should parse: {:?}",
        outcome.err(),
    );
}

// --- Incomplete-record tentative definitions (C11 6.9.2) ---
//
// A file-scope object declaration without `extern` and without an
// initializer (a tentative definition) needs the record body only by the
// END of the translation unit (C11 6.9.2p3): `struct Foo x; struct Foo {
// int a; };` is a complete definition of `x`. The later body definition
// fills the same record slot, so the global lowers against the finished
// layout. An initializer, in contrast, needs the storage size immediately.

/// Case a: the tentative definition precedes the body definition and the
/// object is still usable (`x.a = 1` after the body is known).
#[test]
fn tentative_definition_completed_later_in_tu_is_accepted() {
    let p = TempProject::new("tentative-later");
    let src = [
        "struct Foo;",
        "struct Foo x;",
        "struct Foo { int a; };",
        "int main(void) { x.a = 1; return x.a - 1; }",
    ]
    .join("\n");
    run_native_expect_stdout(&p, "c11-native/0.5", &src, "");
}

/// Case c: a `static` tentative definition follows the same rule as the
/// clang default (`-std=c11 -Wall` accepts it; C11 6.9.2p4 makes it a
/// constraint violation, so `-pedantic-errors` rejects it).
#[test]
fn static_tentative_definition_completed_later_in_tu_is_accepted() {
    let p = TempProject::new("tentative-static-later");
    let src = [
        "struct Foo;",
        "static struct Foo x;",
        "struct Foo { int a; };",
        "int main(void) { return 0; }",
    ]
    .join("\n");
    assert_eq!(
        build(&p, "c11-native/0.5", &src).expect("must build"),
        "built"
    );
}

/// Case b: a record that is never completed in the TU is still an error
/// (C11 6.9.2p3: the type is still incomplete at the end of the TU),
/// reported at the tentative definition — not at the end of the file.
#[test]
fn tentative_definition_never_completed_is_rejected() {
    let p = TempProject::new("tentative-never");
    let src = [
        "struct Foo;",
        "struct Foo x;",
        "int main(void) { return 0; }",
    ]
    .join("\n");
    let diags = check_error_diagnostics(&p, "c11-native/0.5", &src);
    let diag = find_incomplete_diag(&diags);
    let decl_x = src.find("struct Foo x;").expect("declaration") + "struct Foo ".len();
    let primary = diag.primary.as_ref().expect("primary span");
    assert_eq!(primary.start, decl_x, "span {:?}", *primary);
}

/// Case g: a later `extern` re-declaration is an interface, not a
/// definition (C11 6.9.2p3); the tentative definition stays an error and
/// the diagnostic is anchored at its own declaration.
#[test]
fn tentative_definition_stays_rejected_when_only_extern_follows() {
    let p = TempProject::new("tentative-extern-only");
    let src = [
        "struct Foo;",
        "struct Foo x;",
        "extern struct Foo x;",
        "int main(void) { return 0; }",
    ]
    .join("\n");
    let diags = check_error_diagnostics(&p, "c11-native/0.5", &src);
    let diag = find_incomplete_diag(&diags);
    let decl_x = src.find("struct Foo x;").expect("declaration") + "struct Foo ".len();
    let primary = diag.primary.as_ref().expect("primary span");
    assert_eq!(primary.start, decl_x, "span {:?}", *primary);
    let extern_x = src.find("extern struct Foo x;").expect("extern line");
    assert!(primary.start < extern_x, "span {:?}", *primary);
}

/// Case e: an initializer needs the record body immediately (clang:
/// "variable has incomplete type" in place) — the later body definition
/// does not rescue it.
#[test]
fn initialized_incomplete_record_is_rejected() {
    let p = TempProject::new("tentative-init");
    let src = [
        "struct Foo;",
        "struct Foo x = { 0 };",
        "struct Foo { int a; };",
        "int main(void) { return 0; }",
    ]
    .join("\n");
    let diags = check_error_diagnostics(&p, "c11-native/0.5", &src);
    let diag = find_incomplete_diag(&diags);
    let decl_x = src.find("struct Foo x =").expect("declaration") + "struct Foo ".len();
    let primary = diag.primary.as_ref().expect("primary span");
    assert_eq!(primary.start, decl_x, "span {:?}", *primary);
}

/// Case d: an `extern` declaration of an incomplete record is an
/// interface (no storage, C11 6.7.2.3), accepted regardless of the body.
#[test]
fn extern_declaration_of_incomplete_record_is_accepted() {
    let p = TempProject::new("extern-incomplete");
    let src = [
        "struct Foo;",
        "extern struct Foo x;",
        "struct Foo { int a; };",
        "int main(void) { return 0; }",
    ]
    .join("\n");
    assert_eq!(
        build(&p, "c11-native/0.5", &src).expect("must build"),
        "built"
    );
}
