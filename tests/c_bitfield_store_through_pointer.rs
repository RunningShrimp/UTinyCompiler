//! W9L-C1: a bit-field store whose leaf sits behind `.` on a container that
//! lives in memory (kernel device.h:1009/1019/1025/1038
//! `dev->kobj.uevent_suppress = v`, desc.h:84-91 `gate->bits.p = 1`),
//! 2026-12-19. Root cause: `lower_assignment` sent only the direct
//! `ptr->leaf` shape through the read-modify-write lowering;
//! `base->mid.leaf = v` took the generic mem-store branch, whose
//! `lower_addr_of` reaches `lower_field_ptr_from_ptr` and reports
//! `E-TYPE-BITFIELD: cannot take address of a bit-field` (reading the same
//! member was already correct). The read-modify-write lowering now takes
//! the address of the container before the last `.`, loads it, edits the
//! field and stores the container back.
//!
//! Reference: clang 21.1.8 `-std=gnu11 -Wall -Wextra` x86_64 (probe
//! 2026-12-19): the program below compiles with two warnings and exits 0.
//! `utiny` r10 (3a57d52) reported `cannot take address of a bit-field` at
//! every store through `->` followed by `.`.
//!
//! The native lane (`c11-emit`): the C frontend lowers these stores now,
//! but LIR does not model bit-field struct fields yet
//! (`E-LIR-UNSUPPORTED-TYPE`, `crates/utiny-lir/src/lower/types.rs`), so
//! the binary is still refused there. That is a wall of its own; the
//! native test below accepts exactly that diagnostic and turns into the
//! positive assertion as soon as the wall falls.

mod common;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, VmValue, execute_v2_with_output};
use utiny_compiler::{CompiledProgram, ProjectInput, Session};

use common::lir_testkit::TempProject;
use common::native_testkit::{C11_BACKEND, NativeOutcome, native_for};

const NATIVE: &str = "c11-native/0.5";

/// The k08 shapes (five functions as in the kernel) plus the further
/// lvalue shapes of the same leaf: compound `|=`, `(*p).`, `arr[i]`. A
/// nonzero return bit marks a wrong read-back.
const PROGRAM: &str = r#"struct kobject {
	const char *name;
	unsigned int state_initialized:1;
	unsigned int state_in_sysfs:1;
	unsigned int uevent_suppress:1;
};
struct device { struct kobject kobj; int power; };
struct gate_bits { unsigned int p:1; unsigned int dpl:2; unsigned int zero:1; unsigned int type:5; unsigned int ist:3; };
struct gate_desc { unsigned int offset_low; struct gate_bits bits; unsigned int offset_middle; };

static inline void dev_set_uevent_suppress(struct device *dev, int val)
{
	dev->kobj.uevent_suppress = val;
}
static inline unsigned int dev_get_uevent_suppress(const struct device *dev)
{
	return dev->kobj.uevent_suppress;
}
static inline int device_is_registered(struct device *dev)
{
	return dev->kobj.state_in_sysfs;
}
static inline void pack_gate(struct gate_desc *gate, unsigned int type, unsigned long func)
{
	gate->offset_low = (unsigned short)func;
	gate->bits.p = 1;
	gate->bits.dpl = 3;
	gate->bits.zero = 0;
	gate->bits.type = type;
	gate->offset_middle = (unsigned short)(func >> 16);
}
static inline unsigned int read_local(struct device *d)
{
	struct kobject k = d->kobj;
	return k.uevent_suppress + k.state_in_sysfs;
}

static void register_device(struct device *dev)
{
	dev->kobj.state_in_sysfs |= 1;
}
static void set_through_deref(struct device *p, unsigned int v)
{
	(*p).kobj.uevent_suppress = v;
}
static void toggle_registered(struct gate_desc *table, int i)
{
	table[i].bits.p ^= 1;
}

int main(void)
{
	int r = 0;
	struct device dev = { { 0 } };
	struct gate_desc gate = { 0 };
	struct gate_desc table[2] = { { 0 }, { 0 } };
	struct gate_desc *gp = &gate;

	dev_set_uevent_suppress(&dev, 1);
	r += dev.kobj.uevent_suppress != 1;
	r += dev_get_uevent_suppress(&dev) != 1;
	r += device_is_registered(&dev) != 0;
	r += dev.kobj.state_initialized != 0;
	dev_set_uevent_suppress(&dev, 2);
	r += dev.kobj.uevent_suppress != 0;
	r += dev.kobj.state_initialized != 0;
	r += device_is_registered(&dev) != 0;
	dev_set_uevent_suppress(&dev, 1);
	dev_set_uevent_suppress(&dev, 0);
	r += dev.kobj.uevent_suppress != 0;
	dev.kobj.state_in_sysfs = 1;
	r += device_is_registered(&dev) != 1;
	r += read_local(&dev) != 1;

	pack_gate(&gate, 19, 0x12345678ul);
	r += gate.bits.p != 1;
	r += gate.bits.dpl != 3;
	r += gate.bits.zero != 0;
	r += gate.bits.type != 19;
	r += gate.bits.ist != 0;
	r += gate.offset_low != 0x5678;
	r += gate.offset_middle != 0x1234;
	gp->bits.dpl = 7;
	r += gp->bits.dpl != 3;
	gp->bits.p = 0;
	r += gate.bits.p != 0;
	r += gate.bits.dpl != 3;
	r += gate.bits.type != 19;

	set_through_deref(&dev, 1);
	r += dev.kobj.uevent_suppress != 1;
	register_device(&dev);
	r += dev.kobj.state_in_sysfs != 1;

	table[1].bits.p = 1;
	toggle_registered(table, 1);
	r += table[1].bits.p != 0;
	toggle_registered(table, 1);
	r += table[1].bits.p != 1;
	r += table[0].bits.p != 0;
	return r;
}
"#;

fn manifest_in(p: &TempProject, profile: &str, stdlib: bool) -> ProjectInput {
    p.write(
        "project.json",
        &format!(
            "{{\"language_profile\":\"{profile}\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":{stdlib}}}"
        ),
    );
    ProjectInput::from_manifest_file(p.path().join("project.json")).expect("load manifest")
}

fn check_in(tag: &str, src: &str) -> (bool, Vec<String>) {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let res = Session::new().check(&manifest_in(&p, NATIVE, false));
    (
        res.ok,
        res.diagnostics
            .iter()
            .map(|d| format!("[{}] {}", d.code, d.message))
            .collect(),
    )
}

fn vm_run_in(tag: &str, src: &str) -> i32 {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let outcome = Session::new()
        .build(&manifest_in(&p, NATIVE, true))
        .unwrap_or_else(|e| {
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

/// Every store behind a `.` lands (set, clear, truncate to the width) and
/// the other bit-fields of the same storage unit survive.
#[test]
fn bitfield_stores_behind_a_dot_run_in_the_vm() {
    assert_eq!(
        vm_run_in("w9lc1_vm", PROGRAM),
        0,
        "VM: a nonzero bit marks a wrong read-back"
    );
}

/// Through the `c11-emit` lane: the program runs and exits 0 once LIR
/// lowers bit-field struct fields; until then the build stops at exactly
/// that LIR diagnostic — never again at the frontend's bit-field address
/// error.
#[test]
fn bitfield_stores_behind_a_dot_pass_the_c_frontend_natively() {
    let p = TempProject::new("w9lc1_native");
    p.write("main.c", PROGRAM);
    let _ = manifest_in(&p, NATIVE, true);
    match native_for(&p, C11_BACKEND, 0, true, "w9lc1_native") {
        NativeOutcome::Run(run) => assert_eq!(run.exit_code, 0, "native: {run:?}"),
        NativeOutcome::Failed(diag) => {
            assert_eq!(diag.code, "E-LIR-UNSUPPORTED-TYPE", "{}", diag.message);
            assert!(
                diag.message.contains("bitfield struct fields"),
                "unexpected native diagnostic: {}",
                diag.message
            );
        }
    }
}

/// The stores pass `check` without a diagnostic.
#[test]
fn bitfield_stores_behind_a_dot_pass_check() {
    let (ok, diags) = check_in("w9lc1_check", PROGRAM);
    assert!(ok, "check must pass:\n{}", diags.join("\n"));
    assert!(
        !diags.iter().any(|d| d.contains("bit-field")),
        "no bit-field diagnostic is expected:\n{}",
        diags.join("\n")
    );
}

/// A const-qualified container is still refused, now with the const
/// diagnostic (it used to surface as the bit-field address error).
#[test]
fn const_qualified_container_is_still_refused() {
    let (ok, diags) = check_in(
        "w9lc1_const",
        "struct kobject { unsigned int uevent_suppress:1; };\n\
         struct device { struct kobject kobj; int power; };\n\
         static void init(const struct device *dev)\n\
         {\n\
         \tdev->kobj.uevent_suppress = 1;\n\
         }\n\
         int main(void) { return 0; }\n",
    );
    assert!(!ok, "check must fail");
    assert!(
        diags
            .iter()
            .any(|d| d.starts_with("[E-TYPE-CONST-WRITE]") && d.contains("const-qualified")),
        "expected E-TYPE-CONST-WRITE; got:\n{}",
        diags.join("\n")
    );
}

/// The address of the bit-field member itself is still not an lvalue
/// (C11 6.5.3.2p1): the fix routes stores around the address, it does not
/// make `&dev->kobj.uevent_suppress` valid.
#[test]
fn address_of_the_bit_field_member_is_still_refused() {
    let (ok, diags) = check_in(
        "w9lc1_addr",
        "struct kobject { unsigned int uevent_suppress:1; };\n\
         struct device { struct kobject kobj; int power; };\n\
         int main(void)\n\
         {\n\
         \tstruct device dev = { { 0 } };\n\
         \tunsigned int *p = &dev.kobj.uevent_suppress;\n\
         \treturn (int)(unsigned long)p;\n\
         }\n",
    );
    assert!(!ok, "check must fail");
    assert!(
        diags.iter().any(|d| d.starts_with("[E-TYPE-BITFIELD]")),
        "expected E-TYPE-BITFIELD; got:\n{}",
        diags.join("\n")
    );
}
