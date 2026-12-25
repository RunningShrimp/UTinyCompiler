use super::*;

impl LanguageFrontend for C11V2Frontend {
    fn descriptor(&self) -> ProfileDescriptor {
        ProfileDescriptor {
            profile: C11_PROFILE.to_owned(),
            language_family: "c".to_owned(),
            target: TARGET_VM64_V2.to_owned(),
            ir_version: IrVersion::V2,
            supports_workspace_manifest: false,
            allow_inserted_lex_spans: false,
            header_extensions: Vec::new(),
            source_extensions: vec![".c".to_owned()],
            entry_policy: EntrySignaturePolicy::I32Return,
            supports_stdlib: false,
            supports_parallel_modules: false,
            supports_multi_error_recovery: true,
        }
    }

    fn compilation_mode(&self) -> CompilationMode {
        CompilationMode::WholeProjectV2
    }

    fn extract_dependencies(
        &self,
        ws: &WorkspaceSnapshot,
    ) -> Result<FrontendDependencyGraph, DiagnosticBag> {
        extract_c11_dependencies(ws)
    }

    fn compile_project(&self, ctx: &mut ProjectCompileContext<'_>) -> FrontendProjectOutput {
        let mut facts = AnalysisFacts::default();
        let (prog, bag) = c11::compile_with_cache_bag(
            &ctx.workspace.snapshot.files,
            ctx.target,
            ctx.snapshot_id,
            ctx.require_entry,
            ctx.collect_facts.then_some(&mut facts),
            ctx.lex_cache
                .as_mut()
                .map(|c| &mut **c as &mut dyn LexCache),
            ctx.body_cache_v2
                .as_mut()
                .map(|c| &mut **c as &mut dyn BodyCacheV2),
            ctx.limits,
        );
        FrontendProjectOutput {
            program: prog.map_or(FrontendProgram::None, FrontendProgram::V2),
            facts,
            diagnostics: bag,
            package_interfaces: BTreeMap::new(),
        }
    }

    fn explain_rules(&self) -> Vec<ExplainRule> {
        c11_explain_rules(C11_PROFILE)
    }

    fn build_suggestion(
        &self,
        diagnostic: &Diagnostic,
        snapshot: &Snapshot,
    ) -> Option<DiagnosticSuggestion> {
        build_c_semicolon_suggestion(diagnostic, snapshot)
    }
}

pub(super) fn prepare_c_unit_key(
    ws: &WorkspaceSnapshot,
    module: &ModuleSnapshot,
    dep_interfaces: &BTreeMap<String, String>,
    mode: utiny_frontend_cpreproc::CStandardMode,
    key_prefix: &[u8],
) -> Result<UnitCacheInput, DiagnosticBag> {
    let (_, header_map) = c11_header_map(ws);
    let mut inc_dirs = ws.include_dirs.clone();
    inc_dirs.extend(module.include_dirs.iter().cloned());
    let mut defs = ws.defines.clone();
    defs.extend(module.defines.clone());

    let mut expanded_digests = Vec::with_capacity(module.files.len());
    let mut key_buf = Vec::new();
    key_buf.extend_from_slice(key_prefix);
    key_buf.extend_from_slice(module.module_id.as_bytes());
    key_buf.push(0);

    let mut bag = DiagnosticBag::default();
    for fpath in &module.files {
        let Some(cf) = ws.snapshot.files.iter().find(|f| f.logical_path == *fpath) else {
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
        let (unit_opt, ubag) = utiny_frontend_cpreproc::preprocess_unit_bag_with_mode_and_forced(
            fpath,
            src,
            &header_map,
            &inc_dirs,
            &defs,
            mode,
            &ws.forced_includes,
            Default::default(),
        );
        bag.merge(ubag);
        if let Some(unit) = unit_opt {
            let d = digest_bytes(unit.expanded.as_bytes());
            key_buf.extend_from_slice(fpath.as_bytes());
            key_buf.push(b':');
            key_buf.extend_from_slice(d.as_bytes());
            key_buf.push(b'\n');
            expanded_digests.push(d);
        }
    }
    if bag.has_errors() {
        return Err(bag);
    }
    for (dep_id, dep_iface) in dep_interfaces {
        key_buf.extend_from_slice(b"dep:");
        key_buf.extend_from_slice(dep_id.as_bytes());
        key_buf.push(b'=');
        key_buf.extend_from_slice(dep_iface.as_bytes());
        key_buf.push(b'\n');
    }
    let source_digest = if expanded_digests.len() == 1 {
        expanded_digests.remove(0)
    } else {
        digest_bytes(&key_buf)
    };
    Ok(UnitCacheInput {
        source_digest,
        cache_key_material: key_buf,
    })
}

pub(super) fn compile_c_unit(
    ctx: &UnitCompileContext<'_>,
    mode: utiny_frontend_cpreproc::CStandardMode,
    profile: &str,
) -> FrontendUnitOutput {
    let (_, header_map) = c11_header_map(ctx.workspace);
    let mut inc_dirs = ctx.workspace.include_dirs.clone();
    inc_dirs.extend(ctx.module.include_dirs.iter().cloned());
    let mut defs = ctx.workspace.defines.clone();
    defs.extend(ctx.module.defines.clone());

    let mut bag = DiagnosticBag::new(ctx.limits);

    // Single-translation-unit idiom pass: a module file pulled into a sibling
    // unit via `#include "impl.c"` is inline text there, not a standalone
    // translation unit (ISO C semantics; expat's build excludes such files
    // from its object list for the same reason). Detect them through the
    // preprocessor's include set and skip their standalone compilation.
    // UnitGranularity is PerFile, so ctx.module.files names only the current
    // file; the sibling scan below therefore runs over the full module file
    // list from the workspace snapshot. A quoted `#include "x.c"` makes x.c
    // inline text of that sibling unit (single-translation-unit idiom, e.g.
    // expat's xmltok.c), so it must not compile standalone.
    let inlined_units = c11_unit_inlining_fn::collect_inlined_units(
        ctx.workspace,
        ctx.module.language_profile.as_str(),
    );
    let mut preprocessed_units = Vec::with_capacity(ctx.module.files.len());
    let mut expanded_pairs: Vec<(String, String)> = Vec::with_capacity(ctx.module.files.len());
    let mut macro_ranges: BTreeMap<String, Vec<std::ops::Range<usize>>> = BTreeMap::new();
    let mut digest_material = Vec::new();
    let mut single_digest: Option<String> = None;

    for fpath in &ctx.module.files {
        if inlined_units.contains(fpath) {
            continue;
        }
        let Some(cf) = ctx
            .workspace
            .snapshot
            .files
            .iter()
            .find(|f| f.logical_path == *fpath)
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
        let (unit_opt, ubag) = utiny_frontend_cpreproc::preprocess_unit_bag_with_mode_and_forced(
            fpath,
            src,
            &header_map,
            &inc_dirs,
            &defs,
            mode,
            &ctx.workspace.forced_includes,
            ctx.limits,
        );
        bag.merge(ubag);
        if let Some(unit) = unit_opt {
            let d = digest_bytes(unit.expanded.as_bytes());
            digest_material.extend_from_slice(fpath.as_bytes());
            digest_material.push(b':');
            digest_material.extend_from_slice(d.as_bytes());
            digest_material.push(b'\n');
            if ctx.module.files.len() == 1 {
                single_digest = Some(d);
            }
            macro_ranges.insert(
                fpath.clone(),
                unit.expansion_sites
                    .iter()
                    .map(|site| site.expanded_range.clone())
                    .collect(),
            );
            expanded_pairs.push((fpath.clone(), unit.expanded.clone()));
            preprocessed_units.push((fpath.clone(), unit));
        }
    }

    let source_digest = single_digest.unwrap_or_else(|| digest_bytes(&digest_material));
    if bag.has_errors() {
        return FrontendUnitOutput {
            module_id: ctx.module.module_id.clone(),
            source_digest,
            interface_digest: String::new(),
            module_ir: None,
            facts: AnalysisFacts::default(),
            diagnostics: bag,
        };
    }

    let mut facts = AnalysisFacts::default();
    let (mod_opt, mut compile_bag) = c11::compile_tu_module_with_mode_bag(
        &ctx.module.module_id,
        &expanded_pairs,
        ctx.target,
        ctx.snapshot_id,
        ctx.collect_facts.then_some(&mut facts),
        ctx.limits,
        mode,
        profile,
        ctx.workspace.stdlib,
        &macro_ranges,
    );
    compile_bag.map_diagnostics(|d| {
        if let Some(ref primary) = d.primary {
            if let Some((_, unit)) = preprocessed_units.iter().find(|(p, _)| p == &primary.file) {
                utiny_frontend_cpreproc::attach_preproc_provenance(d, unit);
            }
        }
    });
    bag.merge(compile_bag);

    let interface_digest = mod_opt
        .as_ref()
        .map(|m| m.interface_digest.clone())
        .unwrap_or_default();

    FrontendUnitOutput {
        module_id: ctx.module.module_id.clone(),
        source_digest,
        interface_digest,
        module_ir: mod_opt,
        facts,
        diagnostics: bag,
    }
}

// ============================================================================
// 5. C11V3Frontend (`c11/0.3`)
// ============================================================================

pub struct C11V3Frontend;
