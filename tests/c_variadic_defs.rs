//! W13-A (VA-1 D, ABI-CC-07; the user ruled on 2026-12-19 that variadic
//! definitions are supported): variadic function DEFINITIONS.
//!
//! The kernel's `fs.h:2414` shape (`va_list args; va_start(args, fmt);
//! vsnprintf(..., args); va_end(args);`) and the definitions that consume the
//! tail through `__builtin_va_arg` are the widest wall of RP16 (525 TUs
//! contain it, 189 first). `__builtin_va_list` models the x86-64 SysV
//! `struct __va_list_tag[1]` (24 bytes, 8-aligned) as an array of a synthetic
//! record, so the ordinary array rules give `va_list ap;` storage, `ap`
//! decay, `&ap` and the `va_list` parameter adjustment. The four builtins
//! lower to `VaStart`/`VaEnd`/`VaCopy`/`VaArg`; the native c11-emit channel
//! renders them as the clang builtins (`*(__builtin_va_list *)vN`) and the
//! VM keeps refusing them with a diagnostic.

mod common;

use utiny_compiler::ir::v2::artifact::ArtifactV2;
use utiny_compiler::ir::v2::vm::{RunLimitsV2, VmValue, execute_v2_with_output};
use utiny_compiler::{CheckOutcome, CompiledProgram, Diagnostic, ProjectInput, Session};
use utiny_ir::v2::ProgramIrV2;

use common::lir_testkit::TempProject;
use common::native_testkit::{C11_BACKEND, LLVM_IR_BACKEND, NativeOutcome, expect_run, native_for};

const NATIVE: &str = "c11-native/0.5";

/// The kernel's `include/linux/stdarg.h` spellings.
const STDARG: &str = "typedef __builtin_va_list va_list;\n\
#define va_start(v, l) __builtin_va_start(v, l)\n\
#define va_end(v) __builtin_va_end(v)\n\
#define va_arg(v, T) __builtin_va_arg(v, T)\n\
#define va_copy(d, s) __builtin_va_copy(d, s)\n";

fn manifest_in(p: &TempProject, profile: &str, stdlib: bool) -> ProjectInput {
    p.write(
        "project.json",
        &format!(
            "{{\"language_profile\":\"{profile}\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":{stdlib}}}"
        ),
    );
    ProjectInput::from_manifest_file(p.path().join("project.json")).expect("load manifest")
}

fn codes(out: &CheckOutcome) -> Vec<String> {
    out.diagnostics.iter().map(|d| d.code.clone()).collect()
}

fn check_in(tag: &str, src: &str) -> (CheckOutcome, Vec<String>) {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let out = Session::new().check(&manifest_in(&p, NATIVE, false));
    let msgs = out
        .diagnostics
        .iter()
        .map(|d| format!("[{}] {}", d.code, d.message))
        .collect();
    (out, msgs)
}

/// Checks `src` with `--deny-warnings` (W-UNUSED-LOCAL and friends must not
/// fire on a va_list local that `va_start` consumes).
fn check_deny_warnings(tag: &str, src: &str) -> CheckOutcome {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    Session::new()
        .with_deny_warnings(true)
        .check(&manifest_in(&p, NATIVE, false))
}

/// Builds and runs `src` through the native c11-emit channel; returns the
/// binary's exit code.
fn native_exit(tag: &str, src: &str) -> i32 {
    let p = TempProject::new(tag);
    manifest_in(&p, NATIVE, false);
    p.write("main.c", src);
    let run = expect_run(native_for(&p, C11_BACKEND, 0, false, tag), tag);
    assert_eq!(
        run.stderr, "",
        "{tag}: the emitted C must compile and run cleanly"
    );
    run.exit_code
}

fn require<'a>(out: &'a CheckOutcome, code: &str) -> &'a Diagnostic {
    out.diagnostics
        .iter()
        .find(|d| d.code == code)
        .unwrap_or_else(|| panic!("expected {code}, got: {:?}", codes(out)))
}

/// Builds a whole-program artifact and returns its verified IR program.
fn program_of(p: &TempProject) -> ProgramIrV2 {
    let out = p.path().join("app.utir");
    let input = manifest_in(p, NATIVE, false);
    utiny_driver::Session::new()
        .build_project_artifact(&input, &out)
        .unwrap_or_else(|err| panic!("the project must build: {err:?}"));
    let bytes = std::fs::read(&out).expect("read the artifact");
    let artifact = ArtifactV2::decode_and_verify(&bytes).expect("the artifact verifies");
    artifact.verified().program().clone()
}

/// The serde `kind` tags and payloads of every instruction of `name`.
/// Going through serde keeps this test compiling on a compiler that lacks the
/// va_list variants (its red state is an assertion, not a compile error).
fn instruction_tags(program: &ProgramIrV2, name: &str) -> Vec<serde_json::Value> {
    let f = program
        .functions
        .iter()
        .find(|f| f.name == name || f.name.ends_with(&format!("_{name}")))
        .unwrap_or_else(|| panic!("no function {name}"));
    f.blocks
        .iter()
        .flat_map(|b| b.instructions.iter())
        .map(|i| serde_json::to_value(i).expect("an instruction serializes"))
        .collect()
}

/// VA-DEF-01 (va_03): the kernel va_list definition shape checks cleanly, also
/// under `--deny-warnings` (no W-UNUSED-LOCAL on `ap`), and its native build
/// computes the sum through the real variadic ABI.
#[test]
fn va_start_va_arg_and_va_end_check_and_run_natively() {
    let src = format!(
        "{STDARG}\
int sum(int n, ...) {{
    va_list ap;
    va_start(ap, n);
    int total = 0;
    for (int i = 0; i < n; i++) total += va_arg(ap, int);
    va_end(ap);
    return total;
}}
int main(void) {{
    if (sum(3, 1, 2, 3) != 6) return 1;
    if (sum(0) != 0) return 2;
    return 0;
}}
"
    );
    let (out, msgs) = check_in("def01-check", &src);
    assert!(out.ok, "a variadic definition must check: {msgs:?}");
    let strict = check_deny_warnings("def01-deny", &src);
    assert!(
        strict.ok,
        "--deny-warnings must stay clean (no W-UNUSED-LOCAL on the va_list local): {:?}",
        strict
            .diagnostics
            .iter()
            .map(|d| format!("[{}] {}", d.code, d.message))
            .collect::<Vec<_>>()
    );
    assert_eq!(
        native_exit("def01-native", &src),
        0,
        "sum(3, 1, 2, 3) must be 6 and sum(0) must be 0"
    );
}

/// The IR of a variadic definition carries the signature marker and the four
/// va_list builtins with the last named parameter index.
#[test]
fn variadic_definition_lowers_to_the_va_instructions() {
    let p = TempProject::new("def-ir");
    p.write(
        "main.c",
        &format!(
            "{STDARG}\
int sum(int n, ...) {{
    va_list ap;
    va_start(ap, n);
    int total = 0;
    for (int i = 0; i < n; i++) total += va_arg(ap, int);
    va_end(ap);
    return total;
}}
int main(void) {{ return sum(2, 4, 5) == 9 ? 0 : 1; }}
"
        ),
    );
    let program = program_of(&p);
    let insts = instruction_tags(&program, "sum");
    let kinds: Vec<&str> = insts
        .iter()
        .filter_map(|i| i.get("kind").and_then(|k| k.as_str()))
        .collect();
    assert!(
        kinds.contains(&"mark_variadic"),
        "a variadic definition must carry the MarkVariadic marker: {kinds:?}"
    );
    assert!(
        insts.iter().any(|i| {
            i.get("kind").and_then(|k| k.as_str()) == Some("va_start")
                && i.pointer("/value/last_param").and_then(|v| v.as_u64()) == Some(0)
        }),
        "va_start(ap, n) names the first (and only named) parameter: {insts:?}"
    );
    assert!(
        kinds.contains(&"va_arg"),
        "va_arg lowers to VaArg: {kinds:?}"
    );
    assert!(
        kinds.contains(&"va_end"),
        "va_end lowers to VaEnd: {kinds:?}"
    );
}

/// VA-DEF-02 (va_04): `va_copy` copies the va_list position. The program
/// reads the first tail value from `ap`, copies, then reads from both: both
/// cursors stand on the second value, so the result is 1*100 + 2*10 + 2 = 122.
/// A lowering that turned va_copy into a second va_start would read the first
/// tail value again and return 112.
#[test]
fn va_copy_copies_the_position_not_the_tail_start() {
    let src = format!(
        "{STDARG}\
int f(int n, ...) {{
    va_list ap, aq;
    va_start(ap, n);
    int first = va_arg(ap, int);
    va_copy(aq, ap);
    int second = va_arg(aq, int);
    int third = va_arg(ap, int);
    va_end(ap);
    va_end(aq);
    return first * 100 + second * 10 + third;
}}
int main(void) {{
    if (f(3, 1, 2, 3) != 122) return 1;
    return 0;
}}
"
    );
    let (out, msgs) = check_in("def02-check", &src);
    assert!(out.ok, "va_copy must check: {msgs:?}");
    assert_eq!(
        native_exit("def02-native", &src),
        0,
        "va_copy copies the position: expect 122"
    );
}

/// VA-DEF-03 (va_09 + mixed tail types): a `va_list` parameter adjusts to a
/// pointer to the storage (C11 6.7.6.3p7), a wrapper forwards its own
/// `va_list` to it, and `__builtin_va_arg` reads double, long and pointer
/// tail values through the real ABI.
#[test]
fn va_list_arguments_and_mixed_tail_types_run_natively() {
    let src = format!(
        "{STDARG}\
int vsum(int n, va_list ap) {{
    int total = 0;
    for (int i = 0; i < n; i++) total += va_arg(ap, int);
    return total;
}}
int wrap(int n, ...) {{
    va_list args;
    va_start(args, n);
    int r = vsum(n, args);
    va_end(args);
    return r;
}}
int mixed(int n, ...) {{
    va_list ap;
    va_start(ap, n);
    double d = va_arg(ap, double);
    long l = va_arg(ap, long);
    const char *s = va_arg(ap, const char *);
    va_end(ap);
    return (d == 2.5) && (l == 5000000000L) && (s[0] == 'a') && (s[3] == 0);
}}
int main(void) {{
    if (wrap(3, 4, 5, 6) != 15) return 1;
    if (mixed(3, 2.5, 5000000000L, \"abc\") != 1) return 2;
    return 0;
}}
"
    );
    let (out, msgs) = check_in("def03-check", &src);
    assert!(out.ok, "a forwarded va_list must check: {msgs:?}");
    assert!(
        !codes(&out).contains(&"E-CHECK-UNINIT-READ".to_owned()),
        "va_start initializes the va_list local: {msgs:?}"
    );
    assert_eq!(
        native_exit("def03-native", &src),
        0,
        "forwarding and mixed tail types must run like clang"
    );
}

/// VA-DEF-04 (va_11): `__builtin_va_start(&ap, n)` is accepted (clang warns
/// `-Wincompatible-pointer-types` but builds and runs it).
#[test]
fn va_start_accepts_the_address_of_form() {
    let src = format!(
        "{STDARG}\
int first_of(int n, ...) {{
    va_list ap;
    __builtin_va_start(&ap, n);
    int v = va_arg(ap, int);
    __builtin_va_end(&ap);
    return v;
}}
int main(void) {{
    if (first_of(2, 7, 8) != 7) return 1;
    return 0;
}}
"
    );
    let (out, msgs) = check_in("def04-check", &src);
    assert!(out.ok, "the &ap form must check: {msgs:?}");
    assert_eq!(native_exit("def04-native", &src), 0, "&ap form runs");
}

/// A `va_list *` member (the kernel `struct va_format { const char *fmt;
/// va_list *va; }` shape): `&args` stores the storage address, and
/// `va_arg(ap, T)` reads through a forwarded `va_list` pointer.
#[test]
fn va_format_struct_member_round_trips_the_va_list_pointer() {
    let src = format!(
        "{STDARG}\
struct va_format {{ const char *fmt; va_list *va; }};
int read_first(va_list ap) {{ return va_arg(ap, int); }}
int wrap(int n, ...) {{
    va_list args;
    va_start(args, n);
    struct va_format vaf = {{ \"x\", &args }};
    int r = read_first(*vaf.va);
    va_end(args);
    return r;
}}
int main(void) {{
    if (wrap(2, 7, 8) != 7) return 1;
    return 0;
}}
"
    );
    let (out, msgs) = check_in("vaformat-check", &src);
    assert!(out.ok, "the va_format shape must check: {msgs:?}");
    assert_eq!(native_exit("vaformat-native", &src), 0, "va_format runs");
}

/// The va_list type has the x86-64 SysV layout clang gives
/// `__builtin_va_list` (24 bytes, 8-aligned), and `sizeof(__builtin_va_arg)`
/// is the type argument's size.
#[test]
fn va_list_layout_and_va_arg_result_type() {
    let src = format!(
        "{STDARG}\
_Static_assert(sizeof(va_list) == 24, \"va_list is 24 bytes\");
_Static_assert(_Alignof(va_list) == 8, \"va_list aligns to 8\");
int f(int n, ...) {{
    va_list ap;
    va_start(ap, n);
    int a = sizeof(va_arg(ap, long));
    int b = sizeof(va_arg(ap, double));
    int c = sizeof(va_arg(ap, const char *));
    va_end(ap);
    return a + b + c + sizeof(ap);
}}
int main(void) {{ return f(0); }}
"
    );
    let (out, msgs) = check_in("layout-check", &src);
    assert!(out.ok, "layout and sizeof(va_arg) must hold: {msgs:?}");
}

/// An aggregate `va_arg` has no variadic ABI here: the frontend reports
/// `E-ABI-VARARGS-UNSUPPORTED` naming the type, before any lowering.
#[test]
fn va_arg_aggregate_type_is_rejected_with_a_clear_diagnostic() {
    let src = format!(
        "{STDARG}\
struct Pair {{ int a; int b; }};
int f(int n, ...) {{
    va_list ap;
    va_start(ap, n);
    struct Pair p = va_arg(ap, struct Pair);
    va_end(ap);
    return p.a;
}}
int main(void) {{ return 0; }}
"
    );
    let (out, msgs) = check_in("agg-reject", &src);
    assert!(!out.ok, "an aggregate va_arg must be rejected");
    let d = require(&out, "E-ABI-VARARGS-UNSUPPORTED");
    assert!(
        d.message.contains("struct Pair"),
        "the diagnostic names the type: {}",
        d.message
    );
    assert!(
        !codes(&out).contains(&"E-IR-TYPE".to_owned())
            && !codes(&out).contains(&"E-IR-SHAPE".to_owned()),
        "no verifier diagnostic may appear: {msgs:?}"
    );
}

/// `va_start` needs a variadic function and the name of its last parameter.
#[test]
fn va_start_validates_the_function_and_the_last_parameter() {
    let fixed = format!(
        "{STDARG}\
int f(int a) {{
    va_list ap;
    va_start(ap, a);
    va_end(ap);
    return a;
}}
int main(void) {{ return f(1); }}
"
    );
    let (out, msgs) = check_in("fixed-fn", &fixed);
    assert!(
        !out.ok,
        "va_start in a fixed-arity function must be rejected: {msgs:?}"
    );

    let not_last = format!(
        "{STDARG}\
int g(int a, int b, ...) {{
    va_list ap;
    va_start(ap, a);
    va_end(ap);
    return a;
}}
int main(void) {{ return g(1, 2); }}
"
    );
    let (out, msgs) = check_in("not-last", &not_last);
    assert!(
        !out.ok,
        "va_start with a non-last parameter must be rejected: {msgs:?}"
    );

    let not_a_param = format!(
        "{STDARG}\
int h(int a, ...) {{
    va_list ap;
    va_start(ap, 1);
    va_end(ap);
    return a;
}}
int main(void) {{ return h(1); }}
"
    );
    let (out, msgs) = check_in("not-param", &not_a_param);
    assert!(
        !out.ok,
        "va_start with a non-identifier second argument must be rejected: {msgs:?}"
    );
}

/// The VM does not execute a function that consumes its variadic tail: the
/// whole-program build still succeeds, and the VM reports
/// `E-UNSUPPORTED-FEATURE` instead of panicking. A variadic definition that
/// never touches the tail stays VM-executable.
#[test]
fn vm_reports_a_variadic_definition_but_runs_a_fixed_stub() {
    let p = TempProject::new("vm-def");
    p.write(
        "main.c",
        &format!(
            "{STDARG}\
int sum(int n, ...) {{
    va_list ap;
    va_start(ap, n);
    int t = va_arg(ap, int);
    va_end(ap);
    return t;
}}
int main(void) {{ return sum(1, 7); }}
"
        ),
    );
    let out = Session::new()
        .build(&manifest_in(&p, NATIVE, true))
        .unwrap_or_else(|e| panic!("the program must build: {e:?}"));
    let CompiledProgram::V2(v) = &out.program else {
        panic!("expected a V2 program");
    };
    let err =
        execute_v2_with_output(v, RunLimitsV2::default()).expect_err("the VM must refuse va_start");
    assert_eq!(err.code, "E-UNSUPPORTED-FEATURE");
    assert!(
        err.message.contains("variadic"),
        "the message names the variadic feature: {}",
        err.message
    );

    // A stub that never consumes the tail runs in the VM (the marker is metadata).
    let p2 = TempProject::new("vm-stub");
    p2.write(
        "main.c",
        "int stub(int n, ...) { return n + 1; }\nint main(void) { return stub(41); }\n",
    );
    let out2 = Session::new()
        .build(&manifest_in(&p2, NATIVE, true))
        .unwrap_or_else(|e| panic!("the stub must build: {e:?}"));
    let CompiledProgram::V2(v2) = &out2.program else {
        panic!("expected a V2 program");
    };
    let exec = execute_v2_with_output(v2, RunLimitsV2::default()).expect("the stub runs in the VM");
    match exec.values.first() {
        Some(VmValue::Int { bits, .. }) => assert_eq!(*bits as i32, 42),
        other => panic!("expected the i32 result 42, got {other:?}"),
    }
}

/// The llvm-ir backend keeps refusing variadic definitions with a diagnostic
/// (a variadic call or va_list builtin is never lowered there).
#[test]
fn llvm_ir_backend_reports_variadic_definitions() {
    let p = TempProject::new("llvm-def");
    manifest_in(&p, NATIVE, false);
    p.write(
        "main.c",
        &format!(
            "{STDARG}\
int sum(int n, ...) {{
    va_list ap;
    va_start(ap, n);
    int t = va_arg(ap, int);
    va_end(ap);
    return t;
}}
int main(void) {{ return sum(1, 7); }}
"
        ),
    );
    match native_for(&p, LLVM_IR_BACKEND, 0, false, "llvm-def") {
        NativeOutcome::Failed(diag) => {
            assert_eq!(diag.code, "E-NATIVE-UNSUPPORTED-INST");
            assert!(
                diag.message.contains("variadic"),
                "the diagnostic names variadic: {}",
                diag.message
            );
        }
        NativeOutcome::Run(run) => panic!("llvm-ir must refuse variadic definitions: {run:?}"),
    }
}

/// A variadic definition's forward declaration and definition both end in
/// `...` in the emitted C text, and the va_list builtins are rendered as the
/// clang builtins on the storage pointer.
#[test]
fn emitted_c_keeps_the_variadic_signature_and_the_va_operators() {
    let p = TempProject::new("emit-c");
    manifest_in(&p, NATIVE, false);
    p.write(
        "main.c",
        &format!(
            "{STDARG}\
int sum(int n, ...) {{
    va_list ap;
    va_start(ap, n);
    int t = va_arg(ap, int);
    va_end(ap);
    return t;
}}
int main(void) {{ return sum(1, 7); }}
"
        ),
    );
    let input = manifest_in(&p, NATIVE, false);
    let out_c = p.path().join("emit.c");
    let req = utiny_driver::artifact_io::NativeBuildRequest {
        backend: C11_BACKEND.to_owned(),
        emit: utiny_backend::spi::EmitKind::C11,
        ..utiny_driver::artifact_io::NativeBuildRequest::default()
    };
    utiny_driver::Session::new()
        .build_native_artifact(&input, &out_c, &req)
        .unwrap_or_else(|e| panic!("c11-emit --emit c must succeed: {e:?}"));
    let text = std::fs::read_to_string(&out_c).expect("read the emitted C");
    assert!(
        text.contains("__builtin_va_start("),
        "the emitted C uses __builtin_va_start:\n{text}"
    );
    assert!(
        text.contains("__builtin_va_arg("),
        "the emitted C uses __builtin_va_arg:\n{text}"
    );
    assert!(
        text.contains("__builtin_va_list"),
        "the emitted C casts the storage to __builtin_va_list:\n{text}"
    );
}

/// RP17 regression (kernel dev_set_name/logfc/add_uevent_var shape): an
/// earlier parameter whose address is taken (`&s->x`, `&dev->kobj`) is
/// spilled to a stack cell with a slot above every parameter slot; that must
/// not make `va_start(ap, n)` look like a non-last parameter. The check names
/// the last declared parameter, not the highest slot.
#[test]
fn va_start_accepts_the_last_named_parameter_when_an_earlier_one_is_addressed() {
    let src = format!(
        "{STDARG}\
struct S {{ int x; }};
int f(struct S *s, int n, ...) {{
    va_list ap;
    int *q = &s->x;
    va_start(ap, n);
    int v = va_arg(ap, int);
    va_end(ap);
    return v + (q != 0) + n;
}}
int main(void) {{
    struct S s = {{ 1 }};
    return f(&s, 10, 7) - 18;
}}
"
    );
    let out = check_deny_warnings("va-earlier-addressed", &src);
    assert!(
        out.ok,
        "an addressed earlier parameter must not reject va_start: {:?}",
        out.diagnostics
            .iter()
            .map(|d| format!("[{}] {}", d.code, d.message))
            .collect::<Vec<_>>()
    );
    assert_eq!(native_exit("va-earlier-addressed", &src), 0);
}

/// RP17 regression: the last named parameter itself may have its address
/// taken (`int *pn = &n;`). `va_start(ap, n)` still names parameter index 0,
/// not the stack-cell slot the spill gives it (that slot would be out of
/// bounds for the IR verifier and the wrong register for c11-emit).
#[test]
fn va_start_accepts_an_addressed_last_parameter() {
    let src = format!(
        "{STDARG}\
int f(int n, ...) {{
    va_list ap;
    int *pn = &n;
    va_start(ap, n);
    int v = va_arg(ap, int);
    va_end(ap);
    return v + *pn;
}}
int main(void) {{
    return f(10, 7) - 17;
}}
"
    );
    let out = check_deny_warnings("va-last-addressed", &src);
    assert!(
        out.ok,
        "an addressed last named parameter must keep va_start valid: {:?}",
        out.diagnostics
            .iter()
            .map(|d| format!("[{}] {}", d.code, d.message))
            .collect::<Vec<_>>()
    );
    assert_eq!(native_exit("va-last-addressed", &src), 0);
}
