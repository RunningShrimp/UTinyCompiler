//! Go frontends: the `go1/0.2`, `go1/0.3` and `go1.27/0.4` compilers ([`go1`]);
//! [`adapters`] holds their `LanguageFrontend` implementations
//! (`SPEC-SPI-001`, `ADR-019`).

use crate::go1::GoStandardMode;
use crate::go1::Token;
use crate::go1::compile_unit_package_bag;
use crate::go1::is_identifier;
use crate::go1::packages::prepare_multi_package_go1_bag;
use crate::go1::packages::remap_diagnostic_spans;
use crate::go1::tokenize;
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use utiny_base::diagnostic::Diagnostic;
use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_base::numerics::DATA_MODEL_VERSION;
use utiny_base::numerics::NUMERIC_SEMANTICS_VERSION;
use utiny_base::numerics::TYPE_RULES_VERSION;
use utiny_base::source::digest_bytes;
use utiny_base::workspace_model::ModuleSnapshot;
use utiny_base::workspace_model::WorkspaceSnapshot;
use utiny_frontend_spi::facts::AnalysisFacts;
use utiny_frontend_spi::profiles::GO1_V3_PROFILE;
use utiny_frontend_spi::spi::FrontendUnitOutput;
use utiny_frontend_spi::spi::UnitCacheInput;
use utiny_frontend_spi::spi::UnitCompileContext;
use utiny_ir::v2::ExportFunc;
use utiny_ir::v2::ModuleIrV2;

pub mod adapters;
pub mod go1;

// --- compile_go_unit_fn ---
// ============================================================================
// ModularV2 unit pipeline (P3.2d): one self-contained Go package per module.
// ============================================================================

/// Compiles one workspace module as a self-contained Go package and lowers it
/// into a utiny.abi.v1 module (P3.2d). Cross-package references into other
/// workspace modules are out of scope: the package must be self-contained
/// (SPEC-ABI-001 11.2 promises only module-local exported funcs as C ABI
/// exports).
pub fn compile_go_unit(ctx: &UnitCompileContext<'_>) -> FrontendUnitOutput {
    let facts = AnalysisFacts::default();
    let mut bag = DiagnosticBag::new(ctx.limits);

    // 1. Gather this module's sources (sorted for determinism).
    let mut sorted_files = ctx.module.files.clone();
    sorted_files.sort();
    let mut sources: BTreeMap<String, String> = BTreeMap::new();
    let mut file_digests = Vec::with_capacity(sorted_files.len());
    let mut digest_buf = Vec::new();
    digest_buf.extend_from_slice(b"utiny.go1.v03.unit.sources.v1\0");
    digest_buf.extend_from_slice(ctx.module.module_id.as_bytes());
    digest_buf.push(0);
    for fpath in &sorted_files {
        let Some(cf) = ctx
            .workspace
            .snapshot
            .files
            .iter()
            .find(|f| &f.logical_path == fpath)
        else {
            bag.push_boxed(Diagnostic::project_config(
                "E-PROJECT-MISSING-FILE",
                format!("module file missing from workspace snapshot: {fpath}"),
                "ensure all module files are captured in workspace snapshot",
            ));
            continue;
        };
        let Ok(src) = std::str::from_utf8(&cf.bytes) else {
            bag.push_boxed(Diagnostic::project_config(
                "E-INPUT-UTF8",
                format!("source file is not valid UTF-8: {fpath}"),
                "save source files as UTF-8",
            ));
            continue;
        };
        sources.insert(fpath.clone(), src.to_owned());
        digest_buf.extend_from_slice(b"file:");
        digest_buf.extend_from_slice(fpath.as_bytes());
        digest_buf.push(b'=');
        digest_buf.extend_from_slice(cf.digest.as_bytes());
        digest_buf.push(b'\n');
        file_digests.push(cf.digest.clone());
    }
    if bag.has_errors() {
        return failed_out(&ctx.module.module_id, bag, &facts);
    }
    let source_digest = if file_digests.len() == 1 {
        file_digests.remove(0)
    } else {
        digest_bytes(&digest_buf)
    };
    if sources.is_empty() {
        bag.push_boxed(Diagnostic::project_config(
            "E-PROJECT-EMPTY-MANIFEST",
            "module contains no Go source files",
            "list at least one .go source file in the module",
        ));
        return failed_out(&ctx.module.module_id, bag, &facts);
    }

    // 2. Collect this module's top-level func names with a token scan, so the
    //    export surface below only ever picks user-declared funcs and never
    //    the virtual stdlib helpers that the go1 pipeline also emits.
    let mut declared: BTreeSet<String> = BTreeSet::new();
    for (fpath, text) in &sources {
        let Ok(toks) = tokenize(text, fpath) else {
            continue;
        };
        collect_top_level_funcs(&toks, &mut declared);
    }

    // 3. Compile a self-contained sub-workspace holding exactly this module's
    //    files. compile_unit_package_bag produces a program without the
    //    workspace-entry requirement, so library packages (not named main)
    //    lower like entry packages do.
    let mut sub = ctx.workspace.clone();
    sub.snapshot
        .files
        .retain(|f| sources.contains_key(&f.logical_path));
    sub.modules.retain(|m| m.module_id == ctx.module.module_id);
    let (plan_opt, plan_bag) = prepare_multi_package_go1_bag(&sub, sub.stdlib, ctx.limits);
    bag.merge(plan_bag);
    let Some(plan) = plan_opt else {
        return failed_out(&ctx.module.module_id, bag, &facts);
    };
    let (prog, mut compile_bag) = compile_unit_package_bag(
        &plan.merged_files,
        ctx.target,
        ctx.snapshot_id,
        None,
        None,
        None,
        GoStandardMode::Go1_22,
        ctx.limits,
    );
    if !plan.span_maps.is_empty() {
        compile_bag.map_diagnostics(|d| {
            remap_diagnostic_spans(d, &plan.span_maps);
        });
    }
    bag.merge(compile_bag);
    let Some(mut program) = prog else {
        return failed_out(&ctx.module.module_id, bag, &facts);
    };

    // 4. Exports: exported (capitalized) user-declared top-level funcs become
    //    public C ABI exports under their plain name (SPEC-ABI-001 11.2).
    //    Package-private (lowercase) funcs, methods and stdlib helpers stay
    //    off the ABI surface. The IR function is renamed to the plain symbol
    //    so codegen define/declare and the export table agree; internal
    //    callers are index-based and unaffected.
    let mut exports: Vec<ExportFunc> = Vec::new();
    // The entry fn is exported under its canonical "main" symbol, which is how
    // the linker resolves the workspace entry.
    if let Some(idx) = program.functions.iter().position(|ir| ir.name == "main") {
        exports.push(ExportFunc {
            symbol: "main".to_owned(),
            local_fn_idx: idx,
            params: program.functions[idx].params.clone(),
            results: program.functions[idx].results.clone(),
            is_public: true,
            is_hidden: false,
            source: None,
        });
    }
    for name in &declared {
        if name == "main" || !is_exported_name(name) {
            continue;
        }
        // The multi-package plan prefixes non-main package symbols with
        // __utpkg{idx}_ for cross-package disambiguation; accept both the
        // plain name and the prefixed form when locating the IR function.
        let Some(idx) = program
            .functions
            .iter()
            .position(|ir| &ir.name == name || plain_go_name(&ir.name) == Some(name.as_str()))
        else {
            continue;
        };
        // Go exported identifiers are always valid C symbols ([A-Za-z_]\w*).
        exports.push(ExportFunc {
            symbol: name.clone(),
            local_fn_idx: idx,
            params: program.functions[idx].params.clone(),
            results: program.functions[idx].results.clone(),
            is_public: true,
            is_hidden: false,
            source: None,
        });
        program.functions[idx].name = name.clone();
    }

    // 5. Assemble the module (field order mirrors the rust assembler).
    let mut module_ir = ModuleIrV2 {
        module_id: ctx.module.module_id.clone(),
        language_profile: GO1_V3_PROFILE.to_owned(),
        target: ctx.target.to_owned(),
        snapshot_id: ctx.snapshot_id.to_owned(),
        data_model_version: DATA_MODEL_VERSION.to_owned(),
        type_rules_version: TYPE_RULES_VERSION.to_owned(),
        numeric_semantics_version: NUMERIC_SEMANTICS_VERSION.to_owned(),
        interface_digest: String::new(),
        local_type_table: program.type_table,
        exports,
        imports: Vec::new(),
        functions: program.functions,
        init_functions: Vec::new(),
        itables: program.itables,
    };
    let interface_digest = module_ir.compute_interface_digest();
    module_ir.interface_digest = interface_digest.clone();

    FrontendUnitOutput {
        module_id: ctx.module.module_id.clone(),
        source_digest,
        interface_digest,
        module_ir: Some(module_ir),
        facts,
        diagnostics: bag,
    }
}

/// Go export rule: an exported top-level identifier starts with an ASCII
/// uppercase letter (mirrors go1::packages::is_exported).
fn is_exported_name(name: &str) -> bool {
    name.as_bytes().first().is_some_and(u8::is_ascii_uppercase)
}

/// Strips the __utpkg{idx}_ cross-package disambiguation prefix that the
/// multi-package go1 plan puts on non-main package symbols, returning the
/// declared plain name.
fn plain_go_name(ir_name: &str) -> Option<&str> {
    let rest = ir_name.strip_prefix("__utpkg")?;
    let idx_end = rest.find('_')?;
    let digits = &rest[..idx_end];
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(&rest[idx_end + 1..])
}

/// Collects top-level `func name(...)` declarations (methods and init funcs
/// excluded) with a depth-tracked token scan, mirroring
/// go1::packages::collect_top_level_decls.
fn collect_top_level_funcs(toks: &[Token], out: &mut BTreeSet<String>) {
    let mut depth = 0_usize;
    let mut i = 0_usize;
    while i < toks.len() {
        match toks[i].text {
            "{" => depth += 1,
            "}" => depth = depth.saturating_sub(1),
            "func" if depth == 0 => {
                if let Some(n) = toks.get(i + 1) {
                    if n.text != "(" && n.text != "init" && is_identifier(n.text) {
                        out.insert(n.text.to_owned());
                    }
                }
            }
            _ => {}
        }
        i += 1;
    }
}

// --- compile_go_unit_key ---
// ============================================================================
// ModularV2 unit cache key (P3.2d): content-addressed early cutoff inputs.
// ============================================================================

/// Deterministic unit cache key: module id + sorted per-file digests + the
/// interface digests of every direct dependency (Early Cutoff, using a
/// go-specific domain tag).
pub fn prepare_go_unit_key(
    ws: &WorkspaceSnapshot,
    module: &ModuleSnapshot,
    dep_interfaces: &BTreeMap<String, String>,
) -> Result<UnitCacheInput, DiagnosticBag> {
    let mut key_buf = Vec::new();
    key_buf.extend_from_slice(b"utiny.go1.v03.unit.key.v1\0");
    key_buf.extend_from_slice(module.module_id.as_bytes());
    key_buf.push(0);
    key_buf.extend_from_slice(if ws.stdlib {
        b"stdlib=1\n"
    } else {
        b"stdlib=0\n"
    });
    if let Some(mp) = &ws.module_path {
        key_buf.extend_from_slice(b"modpath:");
        key_buf.extend_from_slice(mp.as_bytes());
        key_buf.push(b'\n');
    }

    let mut sorted_files = module.files.clone();
    sorted_files.sort();

    let mut file_digests = Vec::with_capacity(sorted_files.len());
    let mut bag = DiagnosticBag::default();
    for fpath in &sorted_files {
        let Some(cf) = ws.snapshot.files.iter().find(|f| &f.logical_path == fpath) else {
            bag.push_boxed(Diagnostic::project_config(
                "E-PROJECT-MISSING-FILE",
                format!("module file missing from workspace snapshot: {fpath}"),
                "ensure all module files are captured in workspace snapshot",
            ));
            continue;
        };
        if std::str::from_utf8(&cf.bytes).is_err() {
            bag.push_boxed(Diagnostic::project_config(
                "E-INPUT-UTF8",
                format!("source file is not valid UTF-8: {fpath}"),
                "save source files as UTF-8",
            ));
            continue;
        }
        key_buf.extend_from_slice(b"file:");
        key_buf.extend_from_slice(fpath.as_bytes());
        key_buf.push(b'=');
        key_buf.extend_from_slice(cf.digest.as_bytes());
        key_buf.push(b'\n');
        file_digests.push(cf.digest.clone());
    }
    if bag.has_errors() {
        return Err(bag);
    }

    let source_digest = if file_digests.len() == 1 {
        file_digests.remove(0)
    } else {
        digest_bytes(&key_buf)
    };

    for (dep_id, dep_iface) in dep_interfaces {
        key_buf.extend_from_slice(b"dep:");
        key_buf.extend_from_slice(dep_id.as_bytes());
        key_buf.push(b'=');
        key_buf.extend_from_slice(dep_iface.as_bytes());
        key_buf.push(b'\n');
    }

    Ok(UnitCacheInput {
        source_digest,
        cache_key_material: key_buf,
    })
}

/// Failure output: no module IR, but the collected diagnostics must still
/// reach the workspace surface (dropping them would let broken programs pass).
pub(crate) fn failed_out(
    module_id: &str,
    bag: DiagnosticBag,
    facts: &AnalysisFacts,
) -> FrontendUnitOutput {
    FrontendUnitOutput {
        module_id: module_id.to_owned(),
        source_digest: String::new(),
        interface_digest: String::new(),
        module_ir: None,
        facts: facts.clone(),
        diagnostics: bag,
    }
}
