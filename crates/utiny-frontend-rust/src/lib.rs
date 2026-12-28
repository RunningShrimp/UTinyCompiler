//! Rust 2024 (`rust2024/0.1`) language frontend: lexer -> macro expansion -> parser ->
//! module/visibility resolution -> type/trait/exhaustiveness checking -> ownership & borrow
//! checking -> deterministic Drop/TaggedEnum/Rc/RefCell IR v2 lowering (`SPEC-RUST-001`).

use crate::ast::Visibility;
use utiny_base::source::digest_bytes;
use utiny_ir::v2::ExportFunc;
use utiny_ir::v2::ModuleIrV2;

pub mod ast;
pub mod borrowck;
pub mod exhaustiveness;
pub mod explain;
pub mod lexer;
pub mod lower;
pub mod macro_expand;
pub mod parser;
pub mod prelude;
pub mod sema;
pub mod types;

use sema::{CrateRoot, RustSourceFile, Sema};
use std::collections::{BTreeMap, BTreeSet};
use utiny_base::diagnostic::{Diagnostic, SourceSpan};
use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_base::diagnostic_explain::ExplainRule;
use utiny_base::workspace_model::{
    EntrySignaturePolicy, IrVersion, ProfileDescriptor, TARGET_NATIVE,
};
use utiny_base::workspace_model::{ModuleSnapshot, WorkspaceSnapshot};
use utiny_frontend_spi::facts::AnalysisFacts;
use utiny_frontend_spi::profiles::RUST2024_PROFILE;
use utiny_frontend_spi::spi::{
    CompilationMode, DiagnosticCatalog, FrontendDependencyGraph, FrontendGraphEdge,
    FrontendGraphNode, FrontendMetadata, FrontendProgram, FrontendProjectOutput,
    FrontendUnitOutput, LanguageFrontend, ProjectCompileContext, ProjectCompiler, UnitCacheInput,
    UnitCompileContext, UnitCompiler, UnitGranularity, WorkspaceDiscoverer,
};

// --- compile_rust_project_fn ---
// ============================================================================
// Whole-project compilation pipeline
// ============================================================================

/// Whole-project compilation pipeline (public for test harnesses).
pub fn compile_rust_project(ctx: &mut ProjectCompileContext<'_>) -> FrontendProjectOutput {
    let mut facts = AnalysisFacts::default();
    let mut bag = DiagnosticBag::new(ctx.limits);
    let empty = FrontendProjectOutput {
        program: FrontendProgram::None,
        facts: facts.clone(),
        diagnostics: DiagnosticBag::new(ctx.limits),
        package_interfaces: BTreeMap::new(),
    };

    // 1. Gather sources (sorted for determinism) + inject the virtual std prelude.
    let mut files: Vec<RustSourceFile> = ctx
        .workspace
        .snapshot
        .files
        .iter()
        .filter_map(|f| {
            std::str::from_utf8(&f.bytes).ok().map(|s| RustSourceFile {
                logical_path: f.logical_path.clone(),
                text: s.to_owned(),
            })
        })
        .collect();
    files.sort_by(|a, b| a.logical_path.cmp(&b.logical_path));
    if files.is_empty() {
        bag.push_boxed(Diagnostic::project_config(
            "E-PROJECT-EMPTY-MANIFEST",
            "project manifest contains no Rust source files",
            "list at least one `.rs` source file",
        ));
        return FrontendProjectOutput {
            diagnostics: bag,
            ..empty
        };
    }
    files.push(RustSourceFile {
        logical_path: "__prelude__/std.rs".to_owned(),
        text: prelude::RUST2024_PRELUDE_SRC.to_owned(),
    });

    // 2. Lex + macro expand + parse per crate.
    let module_ids: Vec<String> = ctx
        .workspace
        .modules
        .iter()
        .map(|m| m.module_id.clone())
        .collect();
    let mut crates = sema::plan_crates(&files[..files.len() - 1], &module_ids);
    crates.push(CrateRoot {
        name: sema::PRELUDE_MOD[0].to_owned(),
        root_file: "__prelude__/std.rs".to_owned(),
        src_dir: "__prelude__".to_owned(),
        is_lib: true,
    });
    let mut asts: BTreeMap<String, ast::CrateFile> = BTreeMap::new();
    for krate in &crates {
        let mut shared_macros = BTreeMap::new();
        let mut crate_files: Vec<&RustSourceFile> = files
            .iter()
            .filter(|f| sema::file_module_path(krate, &f.logical_path).is_some())
            .collect();
        crate_files.sort_by(|a, b| a.logical_path.cmp(&b.logical_path));
        // Root file first so `macro_rules!` in roots precede module files.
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
        return FrontendProjectOutput {
            diagnostics: bag,
            ..empty
        };
    }

    // 3. Module structure, declarations, use resolution.
    let mut sema = Sema::new(&mut bag, ctx.limits);
    sema.build_modules(&crates, asts);
    if sema.has_errors() {
        return FrontendProjectOutput {
            diagnostics: bag,
            ..empty
        };
    }

    // 4. Trait validation + body checks + borrow checking.
    sema.validate_traits();
    sema.check_all_bodies();
    if sema.has_errors() {
        return FrontendProjectOutput {
            diagnostics: bag,
            ..empty
        };
    }
    sema.borrowck_all();
    if sema.has_errors() {
        return FrontendProjectOutput {
            diagnostics: bag,
            ..empty
        };
    }

    // 5. Entry point requirement.
    if ctx.require_entry && sema.prog.main_fn.is_none() {
        sema.push_diag(err_entry_missing(&sema));
        return FrontendProjectOutput {
            diagnostics: bag,
            ..empty
        };
    }

    // 6. Lower to IR v2.
    let prog = std::mem::take(&mut sema.prog);
    let had_errors = sema.has_errors();
    drop(sema);
    let program = if had_errors {
        None
    } else {
        match lower::lower_program(
            &prog,
            ctx.target,
            ctx.snapshot_id,
            ctx.require_entry,
            &mut bag,
        ) {
            Ok(p) => Some(p),
            Err(d) => {
                bag.push_boxed(d);
                None
            }
        }
    };

    FrontendProjectOutput {
        program: program.map_or(FrontendProgram::None, FrontendProgram::V2),
        facts: std::mem::take(&mut facts),
        diagnostics: bag,
        package_interfaces: BTreeMap::new(),
    }
}

pub(crate) fn err_entry_missing(sema: &Sema) -> Box<Diagnostic> {
    let file = sema
        .crates
        .first()
        .map(|c| c.root_file.clone())
        .unwrap_or_else(|| "src/main.rs".to_owned());
    let mut d = Diagnostic::project_config(
        "E-RUST-BIND",
        "no `main` function found in the crate root",
        "define `fn main()` in `src/main.rs` or the crate root",
    );
    d.category = "user_source".to_owned();
    d.stage = "type_check".to_owned();
    d.primary = Some(Box::new(SourceSpan {
        file,
        start: 0,
        end: 0,
    }));
    d
}

// --- compile_rust_unit_fn ---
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
        let is_hidden = f.name.starts_with("__std_") || !utiny_abi::is_valid_c_symbol(&f.name);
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

    // 8. Assemble the module.
    let mut module_ir = ModuleIrV2 {
        module_id: ctx.module.module_id.clone(),
        language_profile: RUST2024_PROFILE.to_owned(),
        target: ctx.target.to_owned(),
        snapshot_id: ctx.snapshot_id.to_owned(),
        data_model_version: utiny_base::numerics::DATA_MODEL_VERSION.to_owned(),
        type_rules_version: utiny_base::numerics::TYPE_RULES_VERSION.to_owned(),
        numeric_semantics_version: utiny_base::numerics::NUMERIC_SEMANTICS_VERSION.to_owned(),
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

// --- compile_rust_unit_key ---
// ============================================================================
// ModularV2 unit cache key (P3.2c): content-addressed early cutoff inputs.
// ============================================================================

/// Deterministic unit cache key: module id + sorted per-file digests + the
/// interface digests of every direct dependency (Early Cutoff, using a
/// rust-specific domain tag).
pub fn prepare_rust_unit_key(
    ws: &utiny_base::workspace_model::WorkspaceSnapshot,
    module: &ModuleSnapshot,
    dep_interfaces: &BTreeMap<String, String>,
) -> Result<UnitCacheInput, DiagnosticBag> {
    let mut key_buf = Vec::new();
    key_buf.extend_from_slice(b"utiny.rust2024.v01.unit.key.v1\0");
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

// --- rust2024_frontend ---
/// Rust 2024 language frontend (`ModularV2`, mixed-language C ABI).
pub struct RustFrontend;
pub type Rust2024Frontend = RustFrontend;

impl FrontendMetadata for RustFrontend {
    fn descriptor(&self) -> ProfileDescriptor {
        ProfileDescriptor {
            profile: utiny_frontend_spi::profiles::LANG_RUST.to_owned(),
            language_family: utiny_frontend_spi::profiles::LANG_RUST.to_owned(),
            target: TARGET_NATIVE.to_owned(),
            ir_version: IrVersion::V2,
            supports_workspace_manifest: true,
            allow_inserted_lex_spans: false,
            header_extensions: Vec::new(),
            source_extensions: vec![".rs".to_owned()],
            entry_policy: EntrySignaturePolicy::UnitReturn,
            supports_stdlib: true,
            supports_parallel_modules: false,
            supports_multi_error_recovery: true,
        }
    }

    fn compilation_mode(&self) -> CompilationMode {
        CompilationMode::ModularV2
    }

    fn unit_granularity(&self) -> UnitGranularity {
        UnitGranularity::PerModule
    }
}

impl WorkspaceDiscoverer for RustFrontend {
    fn extract_dependencies(
        &self,
        ws: &WorkspaceSnapshot,
    ) -> Result<FrontendDependencyGraph, DiagnosticBag> {
        extract_rust_dependencies(ws)
    }
}

impl ProjectCompiler for RustFrontend {
    fn compile_project(&self, ctx: &mut ProjectCompileContext<'_>) -> FrontendProjectOutput {
        compile_rust_project(ctx)
    }
}

impl UnitCompiler for RustFrontend {
    fn prepare_unit_key(
        &self,
        ws: &WorkspaceSnapshot,
        module: &ModuleSnapshot,
        dep_interfaces: &BTreeMap<String, String>,
    ) -> Result<UnitCacheInput, DiagnosticBag> {
        prepare_rust_unit_key(ws, module, dep_interfaces)
    }

    fn compile_unit(&self, ctx: &UnitCompileContext<'_>) -> FrontendUnitOutput {
        compile_rust_unit(ctx)
    }
}

impl DiagnosticCatalog for RustFrontend {
    fn explain_rules(&self) -> Vec<ExplainRule> {
        explain::rust2024_explain_rules()
    }
}

impl LanguageFrontend for RustFrontend {
    fn as_unit_compiler(&self) -> Option<&dyn UnitCompiler> {
        Some(self)
    }

    fn as_project_compiler(&self) -> Option<&dyn ProjectCompiler> {
        Some(self)
    }
}

// ============================================================================
// Dependency extraction for `utiny graph`
// ============================================================================

pub(crate) fn extract_rust_dependencies(
    ws: &WorkspaceSnapshot,
) -> Result<FrontendDependencyGraph, DiagnosticBag> {
    let mut node_set: BTreeSet<FrontendGraphNode> = BTreeSet::new();
    let mut edge_set: BTreeSet<FrontendGraphEdge> = BTreeSet::new();
    let mut module_deps: BTreeMap<String, Vec<String>> = BTreeMap::new();

    let files: Vec<RustSourceFile> = ws
        .snapshot
        .files
        .iter()
        .filter_map(|f| {
            std::str::from_utf8(&f.bytes).ok().map(|s| RustSourceFile {
                logical_path: f.logical_path.clone(),
                text: s.to_owned(),
            })
        })
        .collect();
    let module_ids: Vec<String> = ws.modules.iter().map(|m| m.module_id.clone()).collect();
    let crates = sema::plan_crates(&files, &module_ids);

    let mut bag = DiagnosticBag::new(utiny_base::diagnostic::DiagnosticLimits::default());
    for krate in &crates {
        let mut shared_macros = BTreeMap::new();
        let mut crate_files: Vec<&RustSourceFile> = files
            .iter()
            .filter(|f| sema::file_module_path(krate, &f.logical_path).is_some())
            .collect();
        crate_files.sort_by(|a, b| a.logical_path.cmp(&b.logical_path));
        node_set.insert(FrontendGraphNode {
            id: krate.name.clone(),
            kind: "module",
            label: krate.name.clone(),
            path: Some(krate.root_file.clone()),
            module_id: Some(krate.name.clone()),
        });
        for f in crate_files {
            node_set.insert(FrontendGraphNode {
                id: format!("file:{}", f.logical_path),
                kind: "file",
                label: f.logical_path.clone(),
                path: Some(f.logical_path.clone()),
                module_id: Some(krate.name.clone()),
            });
            let tokens = lexer::lex_file(&f.logical_path, &f.text, &mut bag);
            let expanded = macro_expand::expand_macros(tokens, &mut shared_macros, &mut bag);
            // Lightweight edge scan over use/mod declarations (no full parse needed: parse and
            // recover silently for graph purposes).
            let ast = parser::parse_file(
                &f.logical_path,
                expanded,
                utiny_base::diagnostic::DiagnosticLimits::default(),
                &mut DiagnosticBag::new(utiny_base::diagnostic::DiagnosticLimits::default()),
            );
            for item in &ast.items {
                match &item.kind {
                    ast::ItemKind::Mod { name, items } => {
                        if items.is_none() {
                            for cand in [
                                format!("{}/{name}.rs", krate.src_dir),
                                format!("{}/{name}/mod.rs", krate.src_dir),
                            ] {
                                if files.iter().any(|x| x.logical_path == cand) {
                                    edge_set.insert(FrontendGraphEdge {
                                        from: format!("file:{}", f.logical_path),
                                        to: format!("file:{cand}"),
                                        kind: "imports",
                                        source: Some(item.span.clone()),
                                    });
                                }
                            }
                        }
                    }
                    ast::ItemKind::Use(tree) => {
                        let first = tree.prefix.first().cloned().unwrap_or_default();
                        if utiny_stdlib::rust2024_stdlib::is_virtual_std_root(&first) {
                            let sid = format!("stdlib:{first}");
                            node_set.insert(FrontendGraphNode {
                                id: sid.clone(),
                                kind: "stdlib",
                                label: first.clone(),
                                path: None,
                                module_id: None,
                            });
                            edge_set.insert(FrontendGraphEdge {
                                from: format!("file:{}", f.logical_path),
                                to: sid,
                                kind: "links_stdlib",
                                source: Some(tree.span.clone()),
                            });
                        } else if first != "crate" && first != "self" && first != "super" {
                            for other in &crates {
                                // FIX-03: `use <own crate name> ...` (e.g.
                                // rust-anyhow/src/lib.rs:286 `pub use anyhow as
                                // format_err;`) is a legal Rust-2018 self-reference,
                                // not a cross-crate import; a self edge here makes
                                // find_cycles report a bogus E-DEP-CYCLE.
                                if other.name == first && other.name != krate.name {
                                    edge_set.insert(FrontendGraphEdge {
                                        from: krate.name.clone(),
                                        to: other.name.clone(),
                                        kind: "imports",
                                        source: Some(tree.span.clone()),
                                    });
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        module_deps.entry(krate.name.clone()).or_default();
    }
    // Cross-crate deps from crate name references.
    let mut sorted_deps: Vec<String> = edge_set
        .iter()
        .filter(|e| e.kind == "imports" && !e.from.starts_with("file:"))
        .map(|e| e.to.clone())
        .collect();
    sorted_deps.sort();
    sorted_deps.dedup();
    for e in &edge_set {
        if e.kind == "imports" && !e.from.starts_with("file:") {
            module_deps
                .entry(e.from.clone())
                .or_default()
                .push(e.to.clone());
        }
    }
    for deps in module_deps.values_mut() {
        deps.sort();
        deps.dedup();
    }

    Ok(FrontendDependencyGraph {
        extra_nodes: node_set.into_iter().collect(),
        extra_edges: edge_set.into_iter().collect(),
        module_deps,
    })
}

#[cfg(test)]
mod rust2024_frontend_depgraph_test {
    //! Regression tests for FIX-03: a `use` whose first path segment names the
    //! crate itself (`pub use anyhow as format_err;`, `rust-anyhow/src/lib.rs:286`)
    //! is a legal Rust-2018 self-reference, not a cross-crate import. The module
    //! dependency graph must not turn it into a `crate -> crate` self edge, or the
    //! driver reports a bogus `E-DEP-CYCLE`.

    use crate::RUST2024_PROFILE;
    use crate::extract_rust_dependencies;
    use std::collections::{BTreeMap, BTreeSet};
    use utiny_base::source::{CapturedFile, Snapshot};
    use utiny_base::workspace_model::{DiscoveryMode, ModuleSnapshot, WorkspaceSnapshot};
    use utiny_frontend_spi::graph::find_cycles;
    use utiny_frontend_spi::spi::FrontendDependencyGraph;

    /// Builds a workspace snapshot; each entry is (module id, [(file path, text)]).
    fn ws_with_modules(entries: &[(&str, &[(&str, &str)])]) -> WorkspaceSnapshot {
        let mut files = Vec::new();
        let mut modules = Vec::new();
        for (id, crate_files) in entries {
            let mut paths = Vec::new();
            for (path, text) in *crate_files {
                files.push(CapturedFile {
                    logical_path: (*path).to_owned(),
                    bytes: text.as_bytes().to_vec(),
                    digest: String::new(),
                });
                paths.push((*path).to_owned());
            }
            modules.push(ModuleSnapshot {
                module_id: (*id).to_owned(),
                language_profile: RUST2024_PROFILE.to_owned(),
                dir: None,
                files: paths,
                include_dirs: Vec::new(),
                defines: BTreeMap::new(),
            });
        }
        WorkspaceSnapshot {
            snapshot: Snapshot {
                id: "test".to_owned(),
                files,
                diagnostics: Vec::new(),
            },
            discovery: DiscoveryMode::Explicit,
            module_path: None,
            modules,
            headers: Vec::new(),
            include_dirs: Vec::new(),
            defines: BTreeMap::new(),
            stdlib: false,
            entry_module: None,
            forced_includes: Vec::new(),
            language_standard: None,
            freestanding: false,
            unsigned_char: false,
            short_wchar: false,
            undefs: Vec::new(),
            codegen_flags: Vec::new(),
        }
    }

    fn cycles_of(graph: &FrontendDependencyGraph) -> Vec<Vec<String>> {
        let nodes: BTreeSet<String> = graph.module_deps.keys().cloned().collect();
        find_cycles(&nodes, &graph.module_deps)
    }

    #[test]
    fn fix03_self_referencing_use_is_not_a_dep_cycle() {
        let ws = ws_with_modules(&[(
            "anyhow",
            &[
                ("src/lib.rs", "pub use anyhow as format_err;\n"),
                ("src/macros.rs", "macro_rules! anyhow { () => {}; }\n"),
            ],
        )]);
        let graph = extract_rust_dependencies(&ws).expect("dependency graph");
        let self_edges = graph
            .module_deps
            .get("anyhow")
            .map(|deps| deps.iter().filter(|dep| *dep == "anyhow").count())
            .unwrap_or(0);
        assert_eq!(self_edges, 0, "`use <own crate>` must not add a self edge");
        assert!(
            cycles_of(&graph).is_empty(),
            "a crate referring to itself by name is not a circular dependency"
        );
    }

    #[test]
    fn fix03_real_cross_crate_cycle_is_still_detected() {
        // Two distinct crates importing each other: alpha -> beta -> alpha stays a
        // genuine cycle — excluding self edges must not hide it.
        let ws = ws_with_modules(&[
            ("alpha", &[("alpha/src/lib.rs", "use beta::thing;\n")]),
            ("beta", &[("beta/src/lib.rs", "use alpha::thing;\n")]),
        ]);
        let graph = extract_rust_dependencies(&ws).expect("dependency graph");
        assert!(
            !cycles_of(&graph).is_empty(),
            "alpha -> beta -> alpha is a real circular dependency"
        );
    }

    #[test]
    fn fix03_cross_crate_import_edge_is_kept() {
        // A plain cross-crate import must still produce the module dep edge.
        let ws = ws_with_modules(&[
            ("alpha", &[("alpha/src/lib.rs", "use beta::thing;\n")]),
            ("beta", &[("beta/src/lib.rs", "pub fn thing() {}\n")]),
        ]);
        let graph = extract_rust_dependencies(&ws).expect("dependency graph");
        assert_eq!(
            graph.module_deps.get("alpha").map(Vec::as_slice),
            Some(&["beta".to_owned()][..]),
            "alpha -> beta import edge must survive"
        );
    }
}
