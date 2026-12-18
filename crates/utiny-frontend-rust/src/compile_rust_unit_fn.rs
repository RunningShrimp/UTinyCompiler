use super::*;

use super::compile_rust_unit_key::failed_out;
use crate::ast::Visibility;
use crate::compile_rust_project_fn::err_entry_missing;
use utiny_core::source::digest_bytes;
use utiny_frontend_spi::spi::{FrontendUnitOutput, UnitCompileContext};
use utiny_ir::v2::{ExportFunc, ModuleIrV2};

// ============================================================================
// ModularV2 unit pipeline (P3.2c): one self-contained rust crate per module.
// ============================================================================

/// Compiles one workspace module as a self-contained rust crate and lowers it
/// into a utiny.abi.v1 module (P3.2c). Cross-crate references into other
/// workspace modules are out of scope: the crate must be self-contained
/// (SPEC-ABI-001 11.2 promises only module-local pub fns as C ABI exports).
pub fn compile_rust_unit(ctx: &UnitCompileContext<'_>) -> FrontendUnitOutput {
    let facts = AnalysisFacts::default();
    let mut bag = DiagnosticBag::new(ctx.limits);

    // 1. Gather this module's sources (sorted for determinism).
    let mut sorted_files = ctx.module.files.clone();
    sorted_files.sort();
    let mut sources: BTreeMap<String, String> = BTreeMap::new();
    let mut file_digests = Vec::with_capacity(sorted_files.len());
    let mut digest_buf = Vec::new();
    digest_buf.extend_from_slice(b"utiny.rust2024.v01.unit.sources.v1\0");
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
            "module contains no Rust source files",
            "list at least one .rs source file in the module",
        ));
        return failed_out(&ctx.module.module_id, bag, &facts);
    }

    // 2. Plan crates: exactly this module plus the virtual std prelude.
    let mut files: Vec<RustSourceFile> = sources
        .into_iter()
        .map(|(logical_path, text)| RustSourceFile { logical_path, text })
        .collect();
    files.push(RustSourceFile {
        logical_path: "__prelude__/std.rs".to_owned(),
        text: prelude::RUST2024_PRELUDE_SRC.to_owned(),
    });
    let module_ids = vec![ctx.module.module_id.clone()];
    let mut crates = sema::plan_crates(&files[..files.len() - 1], &module_ids);
    crates.push(CrateRoot {
        name: sema::PRELUDE_MOD[0].to_owned(),
        root_file: "__prelude__/std.rs".to_owned(),
        src_dir: "__prelude__".to_owned(),
        is_lib: true,
    });

    // 3. Lex + macro expand + parse per crate (root file first).
    let mut asts: BTreeMap<String, ast::CrateFile> = BTreeMap::new();
    for krate in &crates {
        let mut shared_macros = BTreeMap::new();
        let mut crate_files: Vec<&RustSourceFile> = files
            .iter()
            .filter(|f| sema::file_module_path(krate, &f.logical_path).is_some())
            .collect();
        crate_files.sort_by(|a, b| a.logical_path.cmp(&b.logical_path));
        crate_files.sort_by_key(|f| usize::from(f.logical_path != krate.root_file));
        for f in crate_files {
            if asts.contains_key(&f.logical_path) {
                continue;
            }
            let tokens = lexer::lex_file(&f.logical_path, &f.text, &mut bag);
            let expanded = macro_expand::expand_macros(tokens, &mut shared_macros, &mut bag);
            let ast = parser::parse_file(&f.logical_path, expanded, ctx.limits, &mut bag);
            asts.insert(f.logical_path.clone(), ast);
        }
    }
    if bag.has_errors() {
        return failed_out(&ctx.module.module_id, bag, &facts);
    }

    // 4. Module structure, traits, bodies, borrow checking.
    let mut sema = Sema::new(&mut bag, ctx.limits);
    sema.build_modules(&crates, asts);
    if sema.has_errors() {
        return failed_out(&ctx.module.module_id, bag, &facts);
    }
    sema.validate_traits();
    sema.check_all_bodies();
    if sema.has_errors() {
        return failed_out(&ctx.module.module_id, bag, &facts);
    }
    sema.borrowck_all();
    if sema.has_errors() {
        return failed_out(&ctx.module.module_id, bag, &facts);
    }

    // 5. Entry requirement applies only to the workspace entry module, so a
    // pure-rust workspace keeps its whole-project diagnostics unchanged.
    let is_entry = ctx.workspace.entry_module.as_deref() == Some(ctx.module.module_id.as_str());
    if is_entry && sema.prog.main_fn.is_none() {
        sema.push_diag(err_entry_missing(&sema));
        return failed_out(&ctx.module.module_id, bag, &facts);
    }

    // 6. Lower to IR v2 (module compilation never requires an entry point).
    let prog = std::mem::take(&mut sema.prog);
    if sema.has_errors() {
        return failed_out(&ctx.module.module_id, bag, &facts);
    }
    drop(sema);
    let mut program =
        match lower::lower_program(&prog, ctx.target, ctx.snapshot_id, false, &mut bag) {
            Ok(p) => p,
            Err(d) => {
                bag.push_boxed(d);
                return failed_out(&ctx.module.module_id, bag, &facts);
            }
        };

    // 7. Public free non-generic fns become C ABI exports under their plain
    // name (SPEC-ABI-001 11.2). The IR function is renamed to the plain symbol
    // so codegen define/declare and the export table agree; internal callers
    // are index-based and unaffected.
    let mut exports: Vec<ExportFunc> = Vec::new();
    // The entry fn is exported under its canonical "main" symbol (the lowering
    // pass renames it), which is how the linker resolves the workspace entry.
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
    for f in &prog.fns {
        if f.vis != Visibility::Pub
            || f.owner_impl.is_some()
            || !f.type_params.is_empty()
            || f.name == "main"
        {
            continue;
        }
        let Some(idx) = program
            .functions
            .iter()
            .position(|ir| ir.name == f.qualified_name)
        else {
            continue;
        };
        // std prelude helpers (__std_*) are compiler-internal: they stay on
        // the module link surface as hidden exports and never cross the C ABI
        // (verify_exports exempts hidden exports, mirroring cpp20 c_linkage).
        let is_hidden =
            f.name.starts_with("__std_") || !utiny_core::abi::is_valid_c_symbol(&f.name);
        exports.push(ExportFunc {
            symbol: f.name.clone(),
            local_fn_idx: idx,
            params: program.functions[idx].params.clone(),
            results: program.functions[idx].results.clone(),
            is_public: true,
            is_hidden,
            source: Some(f.span.clone()),
        });
    }
    for export in &exports {
        program.functions[export.local_fn_idx].name = export.symbol.clone();
    }

    // 8. Assemble the module (field order mirrors the minilang assembler).
    let mut module_ir = ModuleIrV2 {
        module_id: ctx.module.module_id.clone(),
        language_profile: RUST2024_PROFILE.to_owned(),
        target: ctx.target.to_owned(),
        snapshot_id: ctx.snapshot_id.to_owned(),
        data_model_version: utiny_core::numerics::DATA_MODEL_VERSION.to_owned(),
        type_rules_version: utiny_core::numerics::TYPE_RULES_VERSION.to_owned(),
        numeric_semantics_version: utiny_core::numerics::NUMERIC_SEMANTICS_VERSION.to_owned(),
        interface_digest: String::new(),
        local_type_table: program.type_table,
        exports,
        imports: Vec::new(),
        functions: program.functions,
        init_functions: Vec::new(),
        itables: program.itables,
        data_exports: Vec::new(),
        asm_units: Vec::new(),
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
