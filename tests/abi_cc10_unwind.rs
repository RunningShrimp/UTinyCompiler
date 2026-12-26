//! P3.1aa — ABI-CC-10: unwinding must not cross a C ABI export boundary.
//!
//! SPEC-ABI-001 7.6 (ABI-CC-10): an exception that statically escapes a
//! public export must be rejected with E-ABI-UNWIND-UNSUPPORTED — at module
//! verify/link time for mixed modular workspaces (check face) and at
//! whole-program link time (link face). The compiler's own rethrow tail for
//! unmatched catch types is NOT statically decidable at the IR level (the
//! thrown payload type is erased into the exception box), so a bare rethrow
//! inside an active handler stays accepted and is pinned by test 04; the
//! unmatched-catch escape remains on the SPEC runtime-guard TODO path.

use std::fs;
use std::path::PathBuf;
use std::sync::Once;
use std::sync::atomic::{AtomicU64, Ordering};

use utiny_compiler::ProjectInput;
use utiny_core::diagnostic::{DiagnosticLimits, SourceSpan};
use utiny_core::diagnostic_bag::DiagnosticBag;
use utiny_core::numerics::{DATA_MODEL_VERSION, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION};
use utiny_core::project::{
    EntrySignaturePolicy, IrVersion, ProfileDescriptor, TARGET_NATIVE, register_profile_descriptor,
};
use utiny_driver::Session;
use utiny_ir::v2::{
    BlockIrV2, ExportFunc, FunctionIrV2, InstructionV2, ModuleIrV2, TerminatorV2, TypeTable,
    VerifiedModuleIrV2, link_modules_v2_bag_extern, verify_module_ir_v2,
};

// ---------------------------------------------------------------------------
// Program face: a hand-built synthetic/0.1 module whose probe function throws.
// The module face rejects the exported thrower at verify; the link face keeps
// the same rule for archive-sourced exports. Red today: the exported thrower
// passes module verify and links silently.
// ---------------------------------------------------------------------------

const PROGRAM_PROFILE: &str = "synthetic/0.1";

fn register_synthetic() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        register_profile_descriptor(ProfileDescriptor {
            profile: PROGRAM_PROFILE.to_owned(),
            language_family: "synthetic".to_owned(),
            target: TARGET_NATIVE.to_owned(),
            ir_version: IrVersion::V2,
            supports_workspace_manifest: true,
            allow_inserted_lex_spans: false,
            header_extensions: Vec::new(),
            source_extensions: vec![".syn".to_owned()],
            entry_policy: EntrySignaturePolicy::I32Return,
            supports_stdlib: false,
            supports_parallel_modules: true,
            supports_multi_error_recovery: true,
        });
    });
}

fn span() -> SourceSpan {
    SourceSpan {
        file: "emit.mlang".to_owned(),
        start: 0,
        end: 16,
    }
}

fn i32_fn(name: &str, table: &TypeTable, body: Vec<InstructionV2>) -> FunctionIrV2 {
    FunctionIrV2 {
        name: name.to_owned(),
        params: Vec::new(),
        results: vec![table.i32_id()],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: body,
            terminator: TerminatorV2::Return { count: 1 },
        }],
    }
}

fn build_program_module(export_probe: bool) -> ModuleIrV2 {
    register_synthetic();
    let table = TypeTable::new_v2();
    let i32_ty = table.i32_id();
    let main = i32_fn(
        "main",
        &table,
        vec![InstructionV2::ConstInt {
            ty: i32_ty,
            bits: 0,
        }],
    );
    let probe = i32_fn(
        "escape_probe",
        &table,
        vec![
            InstructionV2::ConstInt {
                ty: i32_ty,
                bits: 0,
            },
            InstructionV2::ThrowAt {
                exc_ty: i32_ty,
                source: span(),
            },
            InstructionV2::ConstInt {
                ty: i32_ty,
                bits: 0,
            },
        ],
    );
    let mut exports = vec![ExportFunc {
        symbol: "main".to_owned(),
        local_fn_idx: 0,
        params: Vec::new(),
        results: vec![i32_ty],
        is_public: true,
        is_hidden: false,
        source: None,
    }];
    if export_probe {
        exports.push(ExportFunc {
            symbol: "escape_probe".to_owned(),
            local_fn_idx: 1,
            params: Vec::new(),
            results: vec![i32_ty],
            is_public: true,
            is_hidden: false,
            source: Some(span()),
        });
    }
    let mut module = ModuleIrV2 {
        module_id: "main".to_owned(),
        language_profile: PROGRAM_PROFILE.to_owned(),
        target: TARGET_NATIVE.to_owned(),
        snapshot_id: "sha256:abi".to_owned(),
        data_model_version: DATA_MODEL_VERSION.to_owned(),
        type_rules_version: TYPE_RULES_VERSION.to_owned(),
        numeric_semantics_version: NUMERIC_SEMANTICS_VERSION.to_owned(),
        interface_digest: String::new(),
        local_type_table: table,
        exports,
        imports: Vec::new(),
        functions: vec![main, probe],
        init_functions: Vec::new(),
        itables: Vec::new(),
    };
    module.interface_digest = module.compute_interface_digest();
    module
}

fn link_program(export_probe: bool) -> Result<utiny_ir::v2::VerifiedIrV2, DiagnosticBag> {
    let module = build_program_module(export_probe);
    let verified: VerifiedModuleIrV2 =
        verify_module_ir_v2(module).expect("fixture module must verify");
    link_modules_v2_bag_extern(
        PROGRAM_PROFILE,
        TARGET_NATIVE,
        "sha256:abi",
        "main",
        &[verified],
        &[],
        DiagnosticLimits::default(),
        true,
    )
}

#[test]
fn test_abi_cc10_05_module_verify_rejects_exported_throw_at_depth_zero() {
    // The module face fires first: an exported thrower cannot pass module
    // verify, so the defect is rejected before it can reach the linker. The
    // linker face keeps the same rule as defense in depth for exports that
    // arrive from pre-verified library archives.
    let error = verify_module_ir_v2(build_program_module(true)).expect_err(
        "an exported function that throws at handler depth 0 must be rejected at module verify",
    );
    assert_eq!(error.code, "E-ABI-UNWIND-UNSUPPORTED");
    assert_eq!(error.stage, "link");
    assert!(
        error.message.contains("ABI-CC-10"),
        "message must cite ABI-CC-10: {}",
        error.message
    );
    assert!(
        error.message.contains("escape_probe"),
        "message must name the offending export: {}",
        error.message
    );
}

#[test]
fn test_abi_cc10_06_program_face_internal_throw_links() {
    // The same throwing function, not exported: unwinding that stays inside
    // the program is not a C ABI boundary violation.
    link_program(false).expect("an internal thrower that is not exported must link");
}

// ---------------------------------------------------------------------------
// Module face: a real c11/0.3 + cpp20/0.1 mixed workspace (schema_version 2)
// checked through the driver. Red today: a C++ export that throws verifies
// and links silently.
// ---------------------------------------------------------------------------

const E2E_MODULES: &str = r#"[{"id":"app","language_profile":"c11/0.3","files":["src/main.c"]},{"id":"plugin","language_profile":"cpp20/0.1","files":["src/impl.cpp"]}]"#;

const HOST_TRIPLE: &str = match (cfg!(target_os = "macos"), cfg!(target_arch = "aarch64")) {
    (true, true) => "arm64-apple-darwin",
    (true, false) => "x86_64-apple-darwin",
    (false, true) => "aarch64-unknown-linux-gnu",
    (false, false) => "x86_64-unknown-linux-gnu",
};

fn e2e_manifest() -> String {
    format!(
        r#"{{"schema_version":2,"abi":"utiny.abi.v1","language_profile":"c11/0.3","target":"native","target_triple":"{HOST_TRIPLE}","entry_module":"app","include_dirs":["include"],"stdlib":true,"modules":{}}}"#,
        E2E_MODULES
    )
}

const MAIN_C: &str = r#"extern int plugin_op(void);

int main(void) {
    return plugin_op();
}
"#;

const IMPL_BARE_THROW: &str = r#"extern "C" int plugin_op(void) {
    throw 42;
    return 0;
}
"#;

const IMPL_TRY_CATCH: &str = r#"extern "C" int plugin_op(void) {
    try {
        throw 42;
    } catch (int) {
        return 7;
    }
    return 0;
}
"#;

const IMPL_INTERNAL_THROW: &str = r#"static int hidden_thrower(void) {
    throw 42;
}

extern "C" int plugin_op(void) {
    try {
        (void)hidden_thrower();
    } catch (...) {
        return 7;
    }
    return 0;
}
"#;

const IMPL_UNMATCHED_CATCH: &str = r#"extern "C" int plugin_op(void) {
    try {
        throw 42;
    } catch (long) {
        return 7;
    }
    return 0;
}
"#;

fn ensure_profiles() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let _ = utiny_frontends::registry::FrontendRegistry::builtin();
    });
}

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str, impl_cpp: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let root = std::env::temp_dir().join(format!(
            "utiny-abi-cc10-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("src")).expect("create src dir");
        fs::write(root.join("src/main.c"), MAIN_C).expect("write main.c");
        fs::write(root.join("src/impl.cpp"), impl_cpp).expect("write impl.cpp");
        fs::write(root.join("project.json"), e2e_manifest()).expect("write project.json");
        Self(root)
    }

    fn load(&self) -> ProjectInput {
        ProjectInput::from_manifest_file(self.0.join("project.json")).expect("manifest must load")
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn check_workspace(tag: &str, impl_cpp: &str) -> utiny_driver::CheckOutcome {
    ensure_profiles();
    let project = TempProject::new(tag, impl_cpp);
    let input = project.load();
    Session::new().check(&input)
}

#[test]
fn test_abi_cc10_01_exported_bare_throw_is_rejected() {
    let out = check_workspace("01", IMPL_BARE_THROW);
    assert!(
        !out.ok,
        "an export that throws across the C ABI must fail check"
    );
    let diagnostic = out
        .diagnostics
        .iter()
        .find(|d| d.code == "E-ABI-UNWIND-UNSUPPORTED")
        .expect("ABI-CC-10 must reject the exported thrower");
    assert_eq!(diagnostic.stage, "link");
    assert!(
        diagnostic.message.contains("ABI-CC-10"),
        "message must cite ABI-CC-10: {}",
        diagnostic.message
    );
}

#[test]
fn test_abi_cc10_02_exported_try_catch_links() {
    let out = check_workspace("02", IMPL_TRY_CATCH);
    assert!(
        out.ok,
        "a try/catch that keeps every throw inside its own handler must check clean: {:?}",
        out.diagnostics
    );
    assert!(
        !out.diagnostics
            .iter()
            .any(|d| d.code == "E-ABI-UNWIND-UNSUPPORTED"),
        "no unwind diagnostic may fire for a contained try/catch"
    );
}

#[test]
fn test_abi_cc10_03_internal_throw_with_clean_export_links() {
    let out = check_workspace("03", IMPL_INTERNAL_THROW);
    assert!(
        out.ok,
        "an internal thrower behind a clean export must check clean: {:?}",
        out.diagnostics
    );
}

#[test]
fn test_abi_cc10_04_unmatched_catch_rethrow_tail_is_conservative_gap() {
    // The rethrow tail for an unmatched catch is emitted inside an active
    // handler (depth >= 1), and catch-match reachability is not statically
    // decidable at the IR level. Pinned: the static check accepts it and the
    // runtime guard remains the SPEC TODO.
    let out = check_workspace("04", IMPL_UNMATCHED_CATCH);
    assert!(
        out.ok,
        "the conservative static gap must stay accepted until the runtime guard lands: {:?}",
        out.diagnostics
    );
}
