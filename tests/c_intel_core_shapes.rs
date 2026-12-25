//! r18-c75: `arch/x86/events/intel/core.o` kernel walls. The huge
//! `intel_pmu_init` switch lowers hundreds of macro expansions (`static_call_update`,
//! `hybrid_var`, `hybrid`, `memcpy`) and temporaries into one function; the
//! frontend allocated a fresh slot per temporary/local and never reused slots
//! after their lifetime ended, exhausting the target's 1024-slot budget and
//! cascading into spurious `expected expression` / unknown `__F` diagnostics.
//! These tests pin the two fixes: sequential-scope locals and expression/
//! statement-expression temporaries reuse dead slots (same IR type, no dangling
//! refs) while truly simultaneous slots still report E-LOCAL-SLOT-LIMIT.

mod common;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, VmValue, execute_v2_with_output};
use utiny_compiler::{CompiledProgram, ProjectInput, Session};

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
        .map(|d| format!("[{}] {}: {}", d.code, d.stage, d.message))
        .collect();
    assert!(out.ok, "{tag}: check must accept the TU, got: {msgs:?}");
}

fn vm_run(tag: &str, src: &str) -> i32 {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let outcome = Session::new().build(&manifest_in(&p)).unwrap_or_else(|e| {
        panic!(
            "{tag} must build:\n{}",
            e.diagnostics
                .iter()
                .map(|d| format!("[{}] {}: {}", d.code, d.stage, d.message))
                .collect::<Vec<_>>()
                .join("\n")
        )
    });
    let CompiledProgram::V2(v) = &outcome.program else {
        panic!("{tag}: expected a V2 program");
    };
    let exec = execute_v2_with_output(v, RunLimitsV2::default()).expect("VM must run");
    match exec.values.first() {
        Some(VmValue::Int { bits, .. }) => *bits as i64 as i32,
        _ => 0,
    }
}

/// Sequential blocks declare >1024 locals over the function lifetime, but only
/// one block's locals are live at a time. Slots are reclaimed on scope exit
/// (type-keyed reuse keeps the IR slot type stable).
#[test]
fn sequential_scope_locals_beyond_1024_slots_check_and_run() {
    let mut src = String::from("int main(void)\n{\n\tint acc = 0;\n");
    let mut expected = 0i32;
    for i in 0..1100u32 {
        let v = (i % 7) as i32 + 1;
        if i % 2 == 0 {
            src.push_str(&format!("\t{{ int v{i:04} = {v}; acc += v{i:04}; }}\n"));
        } else {
            src.push_str(&format!(
                "\t{{ long w{i:04} = {v}L; acc += (int)w{i:04}; }}\n"
            ));
        }
        expected += v;
    }
    src.push_str(&format!("\treturn acc == {expected} ? 0 : 1;\n}}\n"));
    check_clean("intel-shapes-seq-scopes", &src);
    assert_eq!(vm_run("intel-shapes-seq-scopes-vm", &src), 0);
}

/// The kernel's statement-expression macros in one large function: each
/// `static_call_update`, `hybrid_var` and `hybrid` expands to a statement
/// expression with a `typeof(&...)` local (`__F`/`__Fp`) plus branch temps.
/// Across the function these allocate >1024 slots on c74, but every temporary
/// lifetime ends at its statement/case boundary.
fn macro_shapes_source(reps: usize) -> (String, i32, i32) {
    let mut src = String::from(
        r#"typedef void (*sc_fn)(int);
static int calls;
static int __SCK__hook;
static void __SCT__hook(int x) { (void)x; }
static void hook_impl(int x) { calls += x; }
static void __static_call_update(int *key, void *tramp, void *fn)
{
	(void)tramp;
	(void)fn;
	calls += *key + 1;
}
#define static_call_update(name, func) \
	({ typeof(&__SCT__##name) __F = (func); \
	   __static_call_update(&__SCK__##name, &__SCT__##name, __F); })

struct x86_hybrid_pmu {
	int hw_cache_extra_regs;
	int num_topdown_events;
};
struct x86_pmu {
	int num_topdown_events;
};
static struct x86_pmu x86_pmu;
static int hw_cache_extra_regs;
static struct x86_hybrid_pmu *hybrid_pmu(struct x86_hybrid_pmu *pmu) { return pmu; }
static int is_hybrid(void) { return 0; }
#define hybrid_var(_pmu, _var) \
	(*({ typeof(&_var) __Fp = &_var; \
	    if (is_hybrid() && (_pmu)) __Fp = &hybrid_pmu(_pmu)->_var; \
	    __Fp; }))
#define hybrid(_pmu, _field) \
	(*({ typeof(&x86_pmu._field) __Fp = &x86_pmu._field; \
	    if (is_hybrid() && (_pmu)) __Fp = &hybrid_pmu(_pmu)->_field; \
	    __Fp; }))

int main(void)
{
	struct x86_hybrid_pmu h;
	struct x86_hybrid_pmu *hp = &h;
	int total = 0;
	h.hw_cache_extra_regs = 4;
	h.num_topdown_events = 6;
	hw_cache_extra_regs = 2;
	x86_pmu.num_topdown_events = 3;
	__SCK__hook = 0;
"#,
    );
    for i in 0..reps {
        src.push_str(&format!(
            "\tstatic_call_update(hook, &hook_impl);\n\
             \ttotal += hybrid_var(hp, hw_cache_extra_regs) + {i} * 0;\n\
             \ttotal += hybrid(hp, num_topdown_events);\n"
        ));
    }
    let calls = reps as i32;
    let total = (reps as i32) * (2 + 3);
    src.push_str(&format!(
        "\treturn (calls == {calls} && total == {total}) ? 0 : 1;\n}}\n"
    ));
    (src, calls, total)
}

#[test]
fn macro_statement_expressions_beyond_1024_slots_check_and_run() {
    let (src, _, _) = macro_shapes_source(250);
    check_clean("intel-shapes-macros", &src);
    assert_eq!(vm_run("intel-shapes-macros-vm", &src), 0);
}

/// Small exact-shape probe: the static_call `extern typeof(fn)` declaration and
/// `typeof(&__SCT__name)` statement expression must type-check even without
/// the surrounding huge function.
#[test]
fn static_call_extern_tramp_typeof_shape_checks() {
    let src = r#"typedef void (*sc_fn)(int);
void hook_impl(int x);
extern typeof(hook_impl) __SCT__hook;
extern int __SCK__hook;
void __static_call_update(void *key, void *tramp, void *fn);
#define static_call_update(name, func) \
	({ typeof(&__SCT__##name) __F = (func); \
	   __static_call_update(&__SCK__##name, &__SCT__##name, __F); })
int main(void)
{
	static_call_update(hook, &hook_impl);
	return 0;
}
"#;
    check_clean("intel-shapes-sc-typeof", src);
}

/// A large switch lowers one runtime test per `case`; each case-label
/// expression's temporaries end at the case boundary instead of accumulating
/// across the whole switch body (intel_pmu_init's shape).
#[test]
fn switch_case_expression_temporaries_beyond_1024_slots_check_and_run() {
    let mut src =
        String::from("int main(void)\n{\n\tint x = 137;\n\tint acc = 0;\n\tswitch (x) {\n");
    for i in 0..600u32 {
        src.push_str(&format!("\tcase {i}: acc += (({i}u << 1) >> 1); break;\n"));
    }
    src.push_str("\tdefault: acc = -1; break;\n\t}\n\treturn acc == 137 ? 0 : 1;\n}\n");
    check_clean("intel-shapes-switch-cases", &src);
    assert_eq!(vm_run("intel-shapes-switch-cases-vm", &src), 0);
}

/// Soundness guard: recycling a scope-local slot must not hide an
/// uninitialized read in the next block (source-level init state is per
/// declaration, independent of the underlying slot number).
#[test]
fn reused_scope_slot_still_reports_uninitialized_read() {
    let src = "int main(void)\n{\n\t{ int a = 7; a += 1; }\n\t{ int b; return b; }\n}\n";
    let p = TempProject::new("intel-shapes-uninit-guard");
    p.write("main.c", src);
    let out = Session::new().check(&manifest_in(&p));
    assert!(
        !out.ok,
        "uninitialized read after scope reuse must be rejected"
    );
    assert!(
        out.diagnostics
            .iter()
            .any(|d| d.code == "E-CHECK-UNINIT-READ"),
        "expected E-CHECK-UNINIT-READ, got: {:?}",
        out.diagnostics
            .iter()
            .map(|d| format!("{}: {}", d.code, d.message))
            .collect::<Vec<_>>()
    );
}

/// Negative guard: locals simultaneously live in one scope still exceed the
/// target budget and must keep E-LOCAL-SLOT-LIMIT (do not silently raise the
/// limit or hide the diagnostic).
#[test]
fn simultaneously_live_locals_beyond_1024_still_report_slot_limit() {
    let mut src = String::from("int main(void)\n{\n");
    for i in 0..1025u32 {
        src.push_str(&format!("\tint x{i:04} = 0;\n"));
    }
    src.push_str("\treturn x1024;\n}\n");
    let p = TempProject::new("intel-shapes-limit-neg");
    p.write("main.c", &src);
    let out = Session::new().check(&manifest_in(&p));
    assert!(!out.ok, "1025 simultaneous locals must be rejected");
    assert!(
        out.diagnostics
            .iter()
            .any(|d| d.code == "E-LOCAL-SLOT-LIMIT"),
        "expected E-LOCAL-SLOT-LIMIT, got: {:?}",
        out.diagnostics
            .iter()
            .map(|d| d.code.clone())
            .collect::<Vec<_>>()
    );
}
