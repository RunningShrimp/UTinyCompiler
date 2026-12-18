//! GNU `__auto_type` combined with cv qualifiers (W5-G, SPEC-STD-001
//! AC-STD-NATIVE-14 addendum): `const auto s0 = s;` behind
//! include/linux/compiler_types.h:30 (`# define auto __auto_type`) is the
//! first non-asm wall after asm goto in arch/x86/include/asm/string_64.h
//! (memset16/32/64, first error in 10 kernel TUs). clang -std=gnu11 is the
//! judge: the qualifier applies to the *top level of the deduced type*
//! (`const __auto_type s0 = s;` with `unsigned short *s` deduces
//! `unsigned short * const`, NOT `const unsigned short *`).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Output;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, execute_v2_with_output};
use utiny_compiler::{BuildOutcome, CompiledProgram, ProjectInput, Session};

fn utiny_bin() -> PathBuf {
    if let Some(p) = option_env!("CARGO_BIN_EXE_utiny") {
        return PathBuf::from(p);
    }
    let exe = std::env::current_exe().expect("current_exe");
    let profile_dir = exe
        .parent()
        .and_then(Path::parent)
        .expect("target profile dir");
    profile_dir.join("utiny")
}

fn run_cli(cwd: &Path, args: &[&str]) -> Output {
    std::process::Command::new(utiny_bin())
        .current_dir(cwd)
        .args(args)
        .output()
        .expect("spawn utiny")
}

fn err_of(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("utiny-gnu-auto-quals-{tag}-{}", std::process::id()));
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

fn build(p: &TempProject, src: &str) -> Result<BuildOutcome, String> {
    p.write("main.c", src);
    let manifest = "{\"language_profile\":\"c11-native/0.5\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":true}";
    p.write("project.json", manifest);
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    Session::new().build(&input).map_err(|e| format!("{e:?}"))
}

/// Builds the project, runs it in the VM and asserts the captured stdout.
fn run_expect_stdout(p: &TempProject, src: &str, expected: &str) {
    let outcome = build(p, src).expect("must build");
    let verified = match &outcome.program {
        CompiledProgram::V2(v) => v,
        _ => panic!("expected a V2 program"),
    };
    let exec = execute_v2_with_output(verified, RunLimitsV2::default()).expect("VM must run");
    let stdout = String::from_utf8(exec.stdout).expect("stdout must be utf-8");
    assert_eq!(stdout, expected);
}

fn assert_rejected(p: &TempProject, src: &str, code: &str, message_part: &str) {
    let err = match build(p, src) {
        Err(msg) => msg,
        Ok(_) => panic!("the program must be rejected"),
    };
    assert!(
        err.contains(code),
        "expected {code} in the diagnostic, got: {err}"
    );
    assert!(
        err.contains(message_part),
        "expected `{message_part}` in the diagnostic, got: {err}"
    );
    assert!(
        err.contains("\"main.c\""),
        "diagnostic must point into the TU file, got: {err}"
    );
    assert!(
        !err.contains("panicked at"),
        "the frontend must not panic, got: {err}"
    );
}

/// W5-G 1 — the memset16 shape from arch/x86/include/asm/string_64.h:34
/// (`const auto s0 = s;` behind compiler_types.h:30), rewritten without the
/// `rep stos` inline assembly (the VM's asm support is out of scope for this
/// task card; the real-TU probe covers the unmodified source context). The
/// write goes through the deduced pointer exactly like real kernel code
/// after the asm block would. clang -std=gnu11 -O0 host result: "1".
#[test]
fn kernel_memset16_shape_block_scope_ptr() {
    let p = TempProject::new("memset16");
    run_expect_stdout(
        &p,
        r#"#include <stdio.h>
#define auto __auto_type
static void *memset16(unsigned short *s, unsigned short c, unsigned long n)
{
	const auto s0 = s;
	unsigned long i;
	for (i = 0; i < n; i++)
		s0[i] = c;
	return (void *)s0;
}
int main(void)
{
	unsigned short buf[4];
	memset16(buf, 0xBEEF, 4);
	printf("%d\n", buf[0] == 0xBEEF && buf[3] == 0xBEEF);
	return 0;
}
"#,
        "1\n",
    );
}

/// W5-G 2 — const and volatile, block scope, leading and trailing
/// spellings, plus a write through the deduced pointer (legal C: the
/// qualifier is on the pointer itself, not on the pointee). clang
/// -std=gnu11 -O0 host result: "7\n30\n4\n5\n2\n".
#[test]
fn cv_qualifiers_block_scope_semantics() {
    let p = TempProject::new("cvblock");
    run_expect_stdout(
        &p,
        r#"#include <stdio.h>
int main(void)
{
	unsigned short arr[2] = {1, 2};
	unsigned short *s = arr;
	const __auto_type s0 = s;
	volatile __auto_type v = 3;
	__auto_type const c2 = 4;
	const volatile __auto_type cvv = 5;
	v = 30;
	*s0 = 7;
	printf("%d\n", arr[0]);
	printf("%d\n", v);
	printf("%d\n", c2);
	printf("%d\n", cvv);
	printf("%d\n", arr[1]);
	return 0;
}
"#,
        "7\n30\n4\n5\n2\n",
    );
}

/// W5-G 3 — behavior-level type assertions pinning WHERE the qualifier
/// landed: writing through the deduced pointer must succeed, while
/// assigning to the pointer itself must fail (separate rejection tests).
/// A `_Static_assert(!__builtin_types_compatible_p(...))` variant was
/// dropped: utiny's `__builtin_types_compatible_p` ignores ALL qualifiers
/// (GCC/clang only ignore top-level ones) — a pre-existing semantic
/// difference out of scope for this card. clang -std=gnu11 -O0 host
/// result: "7\n2\n".
#[test]
fn deduced_top_level_const_type_asserts() {
    let p = TempProject::new("asserts");
    run_expect_stdout(
        &p,
        r#"#include <stdio.h>
int main(void)
{
	unsigned short arr[2] = {1, 2};
	unsigned short *s = arr;
	const __auto_type s0 = s;
	*s0 = 7;
	printf("%d\n", arr[0]);
	printf("%d\n", arr[1]);
	return 0;
}
"#,
        "7\n2\n",
    );
}

/// W5-G 4 — const and volatile at FILE scope, leading and trailing
/// spellings; the volatile global is mutable, reads see the writes.
/// clang -std=gnu11 -O0 host result: "2\n7\n3\n".
#[test]
fn file_scope_qualifiers() {
    let p = TempProject::new("filecv");
    run_expect_stdout(
        &p,
        r#"#include <stdio.h>
volatile __auto_type g = 1;
const __auto_type gs = 7;
__auto_type volatile g2 = 3;
int main(void)
{
	g = 2;
	printf("%d\n", g);
	printf("%d\n", gs);
	printf("%d\n", g2);
	return 0;
}
"#,
        "2\n7\n3\n",
    );
}

/// W5-G control — the PLAIN spelling must take the same path as the
/// deduced spelling (clang gnu11 judge): `p = 0` rejected
/// (E-TYPE-CONST-WRITE, clang "read-only variable is not assignable"),
/// `*p = 7` accepted with the write visible.
#[test]
fn plain_spelling_const_ptr_parallel_path() {
    let p = TempProject::new("plain-rej");
    assert_rejected(
        &p,
        r#"int main(void)
{
	unsigned short a[4];
	unsigned short * const p = a;
	p = 0;
	return 0;
}
"#,
        "E-TYPE-CONST-WRITE",
        "const-qualified",
    );
    let p2 = TempProject::new("plain-ok");
    run_expect_stdout(
        &p2,
        r#"#include <stdio.h>
int main(void)
{
	unsigned short a[4] = {1, 2, 3, 4};
	unsigned short * const p = a;
	*p = 7;
	printf("%d\n", a[0]);
	printf("%d\n", a[1]);
	return 0;
}
"#,
        "7\n2\n",
    );
}

/// W5-G 5a — assigning to a deduced top-level-const pointer must be
/// rejected (clang: "read-only variable is not assignable", rc=1): this is
/// the assertion that catches an implementation that silently drops the
/// qualifier.
#[test]
fn reject_assign_to_deduced_const_pointer() {
    let p = TempProject::new("assign-ptr");
    assert_rejected(
        &p,
        r#"int main(void)
{
	unsigned short arr[2];
	unsigned short *s = arr;
	const __auto_type s0 = s;
	s0 = 0;
	return 0;
}
"#,
        "E-TYPE-CONST-WRITE",
        "const-qualified",
    );
}

/// W5-G 5b — assigning to a deduced const arithmetic object must be
/// rejected (clang rc=1, same message).
#[test]
fn reject_assign_to_deduced_const_arith() {
    let p = TempProject::new("assign-arith");
    assert_rejected(
        &p,
        "int main(void) { const __auto_type c = 1; c = 2; return c; }\n",
        "E-TYPE-CONST-WRITE",
        "const-qualified",
    );
}

/// W5-G 6 — guard rails: widening the combination support must not loosen
/// the pre-existing rejections. `const int __auto_type` still combines a
/// *declaration specifier* (clang: "cannot combine with previous 'int'
/// declaration specifier", rc=1); return/parameter positions stay rejected
/// (clang rc=1); `static const __auto_type` stays rejected by decision 27
/// (KNOWN DIFFERENCE vs clang, pending user decision).
#[test]
fn still_rejects_disallowed_positions() {
    let p = TempProject::new("combine");
    assert_rejected(
        &p,
        "int main(void) { const int __auto_type x = 1; return x; }\n",
        "E-C11-SYNTAX",
        "'__auto_type' cannot be combined",
    );
    let p2 = TempProject::new("ret");
    assert_rejected(
        &p2,
        "const __auto_type f(void) { return 1; }\nint main(void) { return f() - 1; }\n",
        "E-C11-SYNTAX",
        "'__auto_type' cannot be combined",
    );
    let p3 = TempProject::new("param");
    assert_rejected(
        &p3,
        "int f(const __auto_type x) { return (int)x; }\nint main(void) { return f(1); }\n",
        "E-C11-SYNTAX",
        "'__auto_type' cannot be combined",
    );
    let p4 = TempProject::new("static");
    assert_rejected(
        &p4,
        "int main(void) { static const __auto_type s = 1; return s; }\n",
        "E-C11-SYNTAX",
        "'__auto_type' cannot be combined",
    );
}

/// W5-G 7 — the object channel: a TU with qualified deduced globals and
/// locals lowers through `--backend c11-emit` into a valid ELF object, and
/// no `__auto_type` text leaks into the emitted C. The deduced pointer
/// dereference channel is deliberately avoided here: a const-qualified
/// deduced POINTER lowered through c11-emit currently trips a pre-existing
/// `E-IR-TYPE` carrier mismatch (same as the plain `T * const` spelling —
/// see the task report UNKNOWN list), so this test pins the arithmetic
/// const channel.
#[test]
fn c11_emit_channel_qualifiers() {
    let p = TempProject::new("emit");
    p.write(
        "tu.c",
        r#"const __auto_type g_deduced = 7;
volatile __auto_type g_vol = 3;
int f(int x)
{
	const __auto_type s0 = x;
	return s0 + 1;
}
"#,
    );
    p.write(
        "project.json",
        r#"{"language_profile":"c11-native/0.5","target":"utiny-vm64-v2","modules":[{"id":"tu.c","files":["tu.c"]}]}"#,
    );
    let obj = run_cli(
        &p.0,
        &[
            "build",
            "--manifest",
            "project.json",
            "--target",
            "native",
            "--out",
            "tu.o",
            "--backend",
            "c11-emit",
            "--emit",
            "obj",
        ],
    );
    assert!(
        obj.status.success(),
        "entry-less --backend c11-emit --emit obj must succeed: {}",
        err_of(&obj)
    );
    let bytes = fs::read(p.0.join("tu.o")).expect("read tu.o");
    assert_eq!(&bytes[0..4], b"\x7fELF", "ELF object magic");
    let text_out = run_cli(
        &p.0,
        &[
            "build",
            "--manifest",
            "project.json",
            "--target",
            "native",
            "--out",
            "tu_gen.c",
            "--backend",
            "c11-emit",
            "--emit",
            "c11",
        ],
    );
    assert!(
        text_out.status.success(),
        "entry-less --backend c11-emit --emit c11 must succeed: {}",
        err_of(&text_out)
    );
    let text = fs::read_to_string(p.0.join("tu_gen.c")).expect("read emitted C");
    assert!(
        !text.contains("__auto_type"),
        "emitted C must not contain __auto_type:\n{text}"
    );
}
