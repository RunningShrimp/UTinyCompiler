//! Phase 2 P2-1h red/green tests: the IR v2 interface family lowers.
//!
//! Strict TDD (AGENTS.md R2): before this unit a program that dispatches a
//! virtual method or asserts an interface type stopped at
//! E-LIR-UNSUPPORTED-INST for MakeInterface / CallInterfaceAt / TypeAssertAt.
//! The interface handle is opaque Ptr in LIR; the C++ virtual-dispatch case must
//! also agree with the VM oracle through the test LIR interpreter.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use utiny_compiler::{BuildOutcome, CompiledProgram, ProjectInput, Session};
use utiny_core::project::{CPP20_PROFILE, GO1_V3_PROFILE, TARGET_VM64_V2};
use utiny_lir::lower::lower_program_to_lir;
use utiny_lir::{LirFunction, verify_lir_ssa};

#[path = "common/lir_interp.rs"]
mod lir_interp;
#[path = "common/lir_testkit.rs"]
#[allow(dead_code)]
mod lir_testkit;

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let dir = std::env::temp_dir().join(format!(
            "utiny-lir-p21h-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("src")).expect("create temp dir");
        Self(dir)
    }

    fn write(&self, rel: &str, contents: &str) {
        let path = self.0.join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create source parent");
        }
        fs::write(path, contents).expect("write project file");
    }

    fn build(&self) -> BuildOutcome {
        // The registry must be initialized before the manifest is validated:
        // frontends register their workspace-manifest capability on first use.
        let session = Session::new();
        let input = ProjectInput::from_manifest_file(self.0.join("project.json"))
            .expect("project manifest must load");
        session.build(&input).expect("frontend build must succeed")
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn build_cpp(tag: &str, src: &str) -> (TempProject, BuildOutcome) {
    let p = TempProject::new(tag);
    p.write("main.cpp", src);
    p.write(
        "project.json",
        &format!(
            "{{\"language_profile\":\"{CPP20_PROFILE}\",\"target\":\"{TARGET_VM64_V2}\",\"files\":[\"main.cpp\"],\"stdlib\":true}}"
        ),
    );
    let outcome = p.build();
    (p, outcome)
}

fn build_go(tag: &str, src: &str) -> (TempProject, BuildOutcome) {
    let p = TempProject::new(tag);
    p.write("main.go", src);
    p.write(
        "project.json",
        &format!(
            "{{\"language_profile\":\"{GO1_V3_PROFILE}\",\"target\":\"{TARGET_VM64_V2}\",\"stdlib\":false,\"modules\":[{{\"id\":\"main\",\"files\":[\"main.go\"]}}]}}"
        ),
    );
    let outcome = p.build();
    (p, outcome)
}

fn lower_verified(outcome: &BuildOutcome) -> Vec<LirFunction> {
    let verified = match &outcome.program {
        CompiledProgram::V2(v) => v,
        CompiledProgram::V1(_) => panic!("expected an IR v2 program"),
    };
    let funcs = lower_program_to_lir(verified).expect("program must lower to LIR");
    assert!(!funcs.is_empty(), "lowering produced no functions");
    for f in &funcs {
        verify_lir_ssa(f)
            .unwrap_or_else(|e| panic!("lowered function {} must be valid SSA: {e:?}", f.name));
    }
    funcs
}

fn has_interface_op(funcs: &[LirFunction], fragment: &str) -> bool {
    funcs
        .iter()
        .flat_map(|f| &f.blocks)
        .flat_map(|b| &b.insts)
        .any(|i| {
            let text = format!("{i:?}");
            text.contains("Interface") && text.contains(fragment)
        })
}

// P2-1h-01: a C++ virtual call is dynamic dispatch: object construction
// installs an interface handle (MakeInterface) and b.f() becomes an interface
// call (CallInterfaceAt). Before this unit the program stopped at MakeInterface.
#[test]
fn test_lir_p2_1h_01_cpp_virtual_dispatch_lowers_and_matches_vm() {
    let src = r#"
class Base {
public:
    virtual int f() const { return 1; }
};

class Der : public Base {
public:
    int f() const override { return 7; }
};

int call(Base& b) { return b.f(); }

int main() {
    Der d;
    return call(d);
}
"#;
    let (_p, outcome) = build_cpp("cpp-virtual", src);
    let funcs = lower_verified(&outcome);
    assert!(
        has_interface_op(&funcs, "Make"),
        "expected a MakeInterface lowering, functions: {:?}",
        funcs.iter().map(|f| &f.name).collect::<Vec<_>>()
    );
    assert!(
        has_interface_op(&funcs, "Call"),
        "expected a CallInterfaceAt lowering"
    );
    lir_testkit::assert_matches_vm(&outcome, &funcs, "cpp-virtual");
}

// P2-1h-02: a Go interface value carried through `any` (WidenInterface),
// re-asserted to its interface (TypeAssertAt checked) and called
// (CallInterfaceAt) lowers and verifies.
#[test]
fn test_lir_p2_1h_02_go_interface_widen_assert_and_call_lower() {
    let src = r#"
package main

type N interface {
    V() int
}

type T struct {
    X int
}

func (t T) V() int { return t.X }

func use(n N) int { return n.V() }

func main() {
    var n N = T{X: 7}
    var a any = n
    if v, ok := a.(N); ok {
        n = v
    }
    _ = use(n)
}
"#;
    let (_p, outcome) = build_go("go-iface", src);
    let funcs = lower_verified(&outcome);
    assert!(has_interface_op(&funcs, "Make"), "expected MakeInterface");
    assert!(has_interface_op(&funcs, "Widen"), "expected WidenInterface");
    assert!(has_interface_op(&funcs, "Assert"), "expected TypeAssertAt");
    assert!(
        has_interface_op(&funcs, "Has"),
        "expected the comma-ok bool"
    );
    assert!(has_interface_op(&funcs, "Call"), "expected CallInterfaceAt");
}
