//! Kernel declarations that only fail *after* macro expansion (L1 gap
//! G-L1-04). Each test reproduces the post-expansion token stream with the
//! kernel macro names kept, under the `c11-native/0.5` probe profile.

use std::fs;
use std::path::PathBuf;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, execute_v2_with_output};
use utiny_compiler::{BuildOutcome, CompiledProgram, ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("utiny-macro-decl-{tag}-{}", std::process::id()));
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

/// Builds the project, runs it in the VM and asserts the captured stdout.
fn run_native_expect_stdout(p: &TempProject, src: &str, expected: &str) {
    p.write("main.c", src);
    let manifest = "{\"language_profile\":\"c11-native/0.5\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":true}";
    p.write("project.json", manifest);
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    let outcome: BuildOutcome = Session::new()
        .build(&input)
        .unwrap_or_else(|e| panic!("must build: {e:?}"));
    let verified = match &outcome.program {
        CompiledProgram::V2(v) => v,
        _ => panic!("expected a V2 program"),
    };
    let exec = execute_v2_with_output(verified, RunLimitsV2::default()).expect("VM must run");
    let stdout = String::from_utf8(exec.stdout).expect("stdout must be utf-8");
    assert_eq!(stdout, expected);
}

/// TEST-C-MACRODECL-01 — `arch/x86/include/asm/atomic.h:23`
/// (`return __READ_ONCE((v)->counter);`, kernel/range.c first error).
/// `__READ_ONCE` expands to
/// `(*(const volatile __unqual_scalar_typeof(x) *)&(x))` whose
/// `__unqual_scalar_typeof` is the GNU spelling `__typeof_unqual__(x)`:
/// the double-underscore spelling must tokenize as the `typeof_unqual`
/// keyword and keep the operand's type (member-expression form).
#[test]
fn typeof_unqual_gnu_spelling_read_once_member_expr() {
    let p = TempProject::new("typeof-unqual-member");
    run_native_expect_stdout(
        &p,
        r#"#include <stdio.h>
struct A { int counter; };
#define __unqual_scalar_typeof(x) __typeof_unqual__(x)
#define __READ_ONCE(x) (*(const volatile __unqual_scalar_typeof(x) *)&(x))
int main(void) {
	struct A a;
	a.counter = 5;
	int r = __READ_ONCE((a).counter);
	printf("%d\n", r);
	return 0;
}
"#,
        "5\n",
    );
}

/// TEST-C-MACRODECL-02 — `include/asm-generic/rwonce.h:65` (first error of
/// arch/x86/boot/cpuflags.c, arch/x86/boot/string.c,
/// kernel/module_signature.c, kernel/time/timecounter.c): the full
/// `static __no_sanitize_or_inline` specifier chain over the
/// `__READ_ONCE(*(unsigned long *)addr)` body (deref-expression form).
#[test]
fn read_once_word_nocheck_specifier_chain_and_body() {
    let p = TempProject::new("rwonce-nocheck");
    run_native_expect_stdout(
        &p,
        r#"#include <stdio.h>
#define notrace __attribute__((__no_instrument_function__))
#define __maybe_unused __attribute__((__unused__))
#define __always_inline inline __attribute__((__always_inline__))
#define __no_kasan_or_inline __always_inline
#define __no_sanitize_or_inline __no_kasan_or_inline
#define __unqual_scalar_typeof(x) __typeof_unqual__(x)
#define __READ_ONCE(x) (*(const volatile __unqual_scalar_typeof(x) *)&(x))
static __no_sanitize_or_inline
unsigned long __read_once_word_nocheck(const void *addr)
{
	return __READ_ONCE(*(unsigned long *)addr);
}
unsigned long g = 7;
int main(void) {
	printf("%lu\n", __read_once_word_nocheck(&g));
	return 0;
}
"#,
        "7\n",
    );
}

/// TEST-C-MACRODECL-03 — `arch/x86/include/asm/segment.h:255:31`
/// (kernel/sys_ni.c first error, `E-C11-SYNTAX: expected symbol (`).
/// The kernel's `alternative_io` macro expands `asm_inline` to
/// `asm __inline volatile(...)`; the GNU `__inline` spelling inside an
/// asm statement must behave exactly like `asm inline`. Check-only (the
/// probe runs `utiny check`): the portable VM cannot execute real
/// instructions, so the assertion is the parse/type-check gate.
#[test]
fn asm_inline_macro_expands_to_gnu_inline_qualifier() {
    let p = TempProject::new("asm-inline-qual");
    p.write(
        "main.c",
        r#"#define asm_inline asm __inline
static unsigned long probe(void)
{
	unsigned long p;
	asm_inline volatile("movl $7, %k[p]" : [p] "=r" (p) : "i" (0));
	return p;
}
int main(void) {
	(void)probe();
	return 0;
}
"#,
    );
    p.write(
        "project.json",
        "{\"language_profile\":\"c11-native/0.5\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":true}",
    );
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    Session::new()
        .build(&input)
        .unwrap_or_else(|e| panic!("asm __inline qualifier must build: {e:?}"));
}
