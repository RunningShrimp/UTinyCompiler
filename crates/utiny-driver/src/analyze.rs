use std::collections::BTreeMap;

use crate::workspace::{
    validate_profile_target_pair_with_registry, validate_profile_with_registry,
};
use utiny_base::diagnostic::{Diagnostic, DiagnosticLimits};
use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_base::workspace_model::WorkspaceSnapshot;
use utiny_base::workspace_model::validate_target;
use utiny_frontends::registry::FrontendRegistry;
use utiny_frontends::spi::{CompilationMode, FrontendProgram, ProjectCompileContext};
use utiny_ir::ssa::{SsaModule, Verified};
use utiny_ir::v2::{ProgramIrV2, VerifiedModuleIrV2, link_modules_v2_bag};

use crate::cache::CacheAccess;
use crate::diagnostics;
use crate::outcomes::{AnalysisOutcome, AnalyzedProgram};
use crate::parallel::{self, SsaBuildConfig};

pub(crate) fn workspace_utf8_map(ws: &WorkspaceSnapshot) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for h in &ws.headers {
        if let Ok(text) = std::str::from_utf8(&h.bytes) {
            map.insert(h.logical_path.clone(), text.to_owned());
        }
    }
    for f in &ws.snapshot.files {
        if let Ok(text) = std::str::from_utf8(&f.bytes) {
            map.insert(f.logical_path.clone(), text.to_owned());
        }
    }
    map
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn analyze_workspace_bag(
    registry: &FrontendRegistry,
    profile: &str,
    target: &str,
    ws: &WorkspaceSnapshot,
    require_entry: bool,
    cache: &mut CacheAccess<'_>,
    limits: DiagnosticLimits,
    deny_warnings: bool,
    native_extern: bool,
    ssa_cfg: &SsaBuildConfig,
) -> AnalysisOutcome {
    let sources = workspace_utf8_map(ws);
    if let Err(err) = validate_profile_with_registry(profile, registry)
        .and_then(|()| validate_target(target))
        .and_then(|()| validate_profile_target_pair_with_registry(profile, target, registry))
    {
        let mut bag = DiagnosticBag::new(limits);
        bag.push_boxed(err);
        let finalized = bag.finalize_with_options(&sources, deny_warnings);
        return AnalysisOutcome {
            program: AnalyzedProgram::V2(None),
            finalized,
            sources,
            modules: Vec::new(),
            ssa_modules: Vec::new(),
        };
    }

    let Some(frontend) = registry.get(profile) else {
        let mut bag = DiagnosticBag::new(limits);
        let err = validate_profile_with_registry(profile, registry)
            .err()
            .unwrap_or_else(|| {
                Diagnostic::project_config(
                    "E-PROJECT-UNKNOWN-PROFILE",
                    format!("unsupported language profile: {profile}"),
                    "use a registered language profile",
                )
            });
        bag.push_boxed(err);
        let finalized = bag.finalize_with_options(&sources, deny_warnings);
        return AnalysisOutcome {
            program: AnalyzedProgram::V2(None),
            finalized,
            sources,
            modules: Vec::new(),
            ssa_modules: Vec::new(),
        };
    };

    let mut mode = frontend.compilation_mode();
    if mode == CompilationMode::ModularV2
        && !parallel::is_mixed_workspace(ws, profile)
        && !frontend.supports_modular_workspace(ws)
    {
        mode = CompilationMode::WholeProjectV2;
    }

    let (program, mut bag, modules, ssa_modules): (
        AnalyzedProgram,
        DiagnosticBag,
        Vec<VerifiedModuleIrV2>,
        Vec<SsaModule<Verified>>,
    ) = match mode {
        CompilationMode::WholeProjectV2 => {
            let Some(project_compiler) = frontend.as_project_compiler() else {
                let mut bag = DiagnosticBag::new(limits);
                bag.push_boxed(Diagnostic::project_config(
                    "E-SPI-MODE",
                    format!(
                        "frontend `{profile}` does not implement WholeProjectV2 project compilation"
                    ),
                    "implement `ProjectCompiler` and return `Some(self)` from `as_project_compiler()`",
                ));
                let finalized = bag.finalize_with_options(&sources, deny_warnings);
                return AnalysisOutcome {
                    program: AnalyzedProgram::V2(None),
                    finalized,
                    sources,
                    modules: Vec::new(),
                    ssa_modules: Vec::new(),
                };
            };
            let jobs = cache.jobs;
            let out = cache.with_bodies_v2(&ws.snapshot, |lex, bodies| {
                let mut ctx = ProjectCompileContext {
                    workspace: ws,
                    target,
                    snapshot_id: &ws.snapshot.id,
                    require_entry,
                    collect_facts: false,
                    jobs,
                    limits,
                    lex_cache: Some(lex),
                    body_cache_v2: Some(bodies),
                };
                let out = project_compiler.compile_project(&mut ctx);
                if out.diagnostics.has_errors() {
                    Err(Box::new(out))
                } else {
                    Ok(out)
                }
            });
            let out = match out {
                Ok(o) => o,
                Err(o) => *o,
            };
            if !out.package_interfaces.is_empty() {
                parallel::record_package_interfaces(profile, &out.package_interfaces, cache);
            }
            let prog = match out.program {
                FrontendProgram::V2(p) => AnalyzedProgram::V2(Some(p)),
                _ => AnalyzedProgram::V2(None),
            };
            (prog, out.diagnostics, Vec::new(), Vec::new())
        }
        CompilationMode::ModularSsaV3 => {
            let jobs = cache.jobs;
            let mixed = parallel::is_mixed_workspace(ws, profile);
            if mixed {
                let outcome = parallel::compile_mixed_modular_parallel(
                    registry, ws, profile, target, ssa_cfg, cache, jobs, limits, false,
                );
                let mut bag = outcome.diagnostics;
                let linked_v2 = link_v2_modules_if_ready(
                    registry,
                    ws,
                    frontend.as_ref(),
                    profile,
                    target,
                    &outcome.v2_modules,
                    &outcome.ssa_modules,
                    true,
                    true,
                    require_entry,
                    limits,
                    &mut bag,
                );
                if !bag.has_errors() {
                    check_mixed_v2_v3_signatures(
                        &outcome.v2_modules,
                        &outcome.ssa_modules,
                        &mut bag,
                    );
                    if ws.stdlib {
                        check_c_stdlib_decl_signatures(&outcome.ssa_modules, &mut bag);
                    }
                }
                let prog = if linked_v2.is_none() && !outcome.ssa_modules.is_empty() {
                    AnalyzedProgram::V3(outcome.ssa_modules.clone())
                } else {
                    AnalyzedProgram::Mixed {
                        v2: linked_v2,
                        v3: outcome.ssa_modules.clone(),
                    }
                };
                (prog, bag, outcome.v2_modules, outcome.ssa_modules)
            } else {
                if frontend.as_ssa_unit_compiler().is_none() {
                    let mut bag = DiagnosticBag::new(limits);
                    bag.push_boxed(Diagnostic::project_config(
                        "E-SPI-MODE",
                        format!(
                            "frontend `{profile}` declares ModularSsaV3 but does not implement SsaUnitCompiler"
                        ),
                        "implement `SsaUnitCompiler` and return `Some(self)` from `as_ssa_unit_compiler()`",
                    ));
                    let finalized = bag.finalize_with_options(&sources, deny_warnings);
                    return AnalysisOutcome {
                        program: AnalyzedProgram::V3(Vec::new()),
                        finalized,
                        sources,
                        modules: Vec::new(),
                        ssa_modules: Vec::new(),
                    };
                }
                let mut outcome = parallel::compile_modular_ssa_v3_parallel(
                    std::sync::Arc::clone(frontend),
                    ws,
                    &ws.snapshot,
                    profile,
                    ssa_cfg,
                    cache,
                    jobs,
                    limits,
                );
                if !outcome.diagnostics.has_errors() && ws.stdlib {
                    check_c_stdlib_decl_signatures(&outcome.modules, &mut outcome.diagnostics);
                }
                (
                    AnalyzedProgram::V3(outcome.modules.clone()),
                    outcome.diagnostics,
                    Vec::new(),
                    outcome.modules,
                )
            }
        }
        CompilationMode::ModularV2 => {
            let jobs = cache.jobs;
            let mixed = parallel::is_mixed_workspace(ws, profile);
            let (v2_modules, ssa_modules, mut bag) = if mixed {
                let outcome = parallel::compile_mixed_modular_parallel(
                    registry, ws, profile, target, ssa_cfg, cache, jobs, limits, false,
                );
                (outcome.v2_modules, outcome.ssa_modules, outcome.diagnostics)
            } else {
                let Some(unit_compiler) = frontend.as_unit_compiler() else {
                    let mut bag = DiagnosticBag::new(limits);
                    bag.push_boxed(Diagnostic::project_config(
                        "E-SPI-MODE",
                        format!(
                            "frontend `{profile}` declares ModularV2 but does not implement UnitCompiler"
                        ),
                        "implement `UnitCompiler` and return `Some(self)` from `as_unit_compiler()`",
                    ));
                    let finalized = bag.finalize_with_options(&sources, deny_warnings);
                    return AnalysisOutcome {
                        program: AnalyzedProgram::V2(None),
                        finalized,
                        sources,
                        modules: Vec::new(),
                        ssa_modules: Vec::new(),
                    };
                };
                let outcome = parallel::compile_modular_v2_parallel(
                    frontend.as_ref(),
                    unit_compiler,
                    ws,
                    &ws.snapshot,
                    profile,
                    target,
                    cache,
                    jobs,
                    limits,
                    false,
                );
                (outcome.modules, Vec::new(), outcome.diagnostics)
            };
            let is_mixed_v2v3 = !ssa_modules.is_empty();
            let linked_prog = link_v2_modules_if_ready(
                registry,
                ws,
                frontend.as_ref(),
                profile,
                target,
                &v2_modules,
                &ssa_modules,
                mixed,
                native_extern || is_mixed_v2v3,
                require_entry,
                limits,
                &mut bag,
            );
            if is_mixed_v2v3 && !bag.has_errors() {
                check_mixed_v2_v3_signatures(&v2_modules, &ssa_modules, &mut bag);
            }
            let prog = if is_mixed_v2v3 {
                AnalyzedProgram::Mixed {
                    v2: linked_prog,
                    v3: ssa_modules.clone(),
                }
            } else {
                AnalyzedProgram::V2(linked_prog)
            };
            (prog, bag, v2_modules, ssa_modules)
        }
    };

    if bag.is_empty() && !ws.snapshot.diagnostics.is_empty() {
        for d in &ws.snapshot.diagnostics {
            bag.push(d.clone());
        }
    }
    let mut finalized = bag.finalize_with_options(&sources, deny_warnings);
    diagnostics::enrich_diagnostics_for_profile(
        &mut finalized.diagnostics,
        &ws.snapshot,
        Some(profile),
        |d, s| frontend.build_suggestion(d, s),
    );
    AnalysisOutcome {
        program,
        finalized,
        sources,
        modules,
        ssa_modules,
    }
}

#[allow(clippy::too_many_arguments)]
fn link_v2_modules_if_ready(
    registry: &FrontendRegistry,
    ws: &WorkspaceSnapshot,
    frontend: &dyn utiny_frontends::spi::LanguageFrontend,
    profile: &str,
    target: &str,
    v2_modules: &[VerifiedModuleIrV2],
    ssa_modules: &[SsaModule<Verified>],
    mixed: bool,
    native_extern: bool,
    require_entry: bool,
    limits: DiagnosticLimits,
    bag: &mut DiagnosticBag,
) -> Option<ProgramIrV2> {
    if bag.has_errors() || v2_modules.is_empty() {
        return None;
    }
    let entry_sym = frontend.entry_symbol();
    let stdlib_libs = if mixed {
        parallel::mixed_stdlib_archives(registry, ws, profile)
    } else {
        frontend.stdlib_archives(ws)
    };
    let has_entry = v2_modules
        .iter()
        .any(|m| m.module().exports.iter().any(|e| e.symbol == entry_sym));
    let v3_has_entry = ssa_modules.iter().any(|m| {
        m.functions()
            .iter()
            .any(|(_, f)| !f.is_declaration && f.name == entry_sym)
    });
    let effective_entry = if has_entry {
        entry_sym
    } else if v3_has_entry {
        v2_modules.iter().find_map(|m| {
            m.module()
                .exports
                .iter()
                .find(|e| e.is_public)
                .map(|e| e.symbol.as_str())
        })?
    } else {
        entry_sym
    };
    if !(require_entry || has_entry) {
        return None;
    }
    let link_result = if native_extern || !require_entry {
        utiny_ir::v2::link_modules_v2_bag_extern(
            profile,
            target,
            &ws.snapshot.id,
            effective_entry,
            v2_modules,
            &stdlib_libs,
            limits,
            true,
        )
    } else {
        link_modules_v2_bag(
            profile,
            target,
            &ws.snapshot.id,
            effective_entry,
            v2_modules,
            &stdlib_libs,
            limits,
        )
    };
    match link_result {
        Ok(verified) => require_entry.then(|| verified.program().clone()),
        Err(link_bag) => {
            bag.merge(link_bag);
            None
        }
    }
}

fn check_mixed_v2_v3_signatures(
    v2_modules: &[VerifiedModuleIrV2],
    ssa_modules: &[SsaModule<Verified>],
    bag: &mut DiagnosticBag,
) {
    use utiny_base::diagnostic::{RelatedSpan, SourceSpan};

    struct V2Export<'a> {
        module_id: &'a str,
        profile: &'a str,
        param_count: usize,
        source: Option<&'a SourceSpan>,
    }

    let mut v2_exports: BTreeMap<&str, V2Export<'_>> = BTreeMap::new();
    for vm in v2_modules {
        let m = vm.module();
        for exp in &m.exports {
            if exp.is_public && !exp.is_hidden {
                v2_exports.insert(
                    exp.symbol.as_str(),
                    V2Export {
                        module_id: m.module_id.as_str(),
                        profile: m.language_profile.as_str(),
                        param_count: exp.params.len(),
                        source: exp.source.as_ref(),
                    },
                );
            }
        }
    }

    for sm in ssa_modules {
        let data = sm.data();
        for (_, func) in data.functions.iter() {
            if !func.is_declaration {
                continue;
            }
            if let Some(exp) = v2_exports.get(func.name.as_str()) {
                if func.params.len() != exp.param_count {
                    let primary = func.span.clone().unwrap_or_else(|| SourceSpan {
                        file: data
                            .source_file
                            .clone()
                            .unwrap_or_else(|| data.module_id.clone()),
                        start: 0,
                        end: 0,
                    });
                    let mut diag = Diagnostic::user_source_with_span(
                        "E-ABI-SIGNATURE-MISMATCH",
                        "link",
                        format!(
                            "signature mismatch for external symbol {:?}: module {:?} imports {} parameter(s) but module {:?} ({}) defines {} parameter(s) (ABI-BOUND-01)",
                            func.name,
                            data.module_id,
                            func.params.len(),
                            exp.module_id,
                            exp.profile,
                            exp.param_count,
                        ),
                        primary,
                        "declare the shared ABI symbol with matching parameter count and types on both sides (SPEC-ABI-001 7.2)",
                    );
                    if let Some(src) = exp.source {
                        diag.related.push(RelatedSpan::new(
                            src.file.clone(),
                            src.start,
                            src.end,
                            format!("definition of {:?} exported here", func.name),
                        ));
                    }
                    bag.push_boxed(diag);
                }
            }
        }
    }

    let mut v3_defs: BTreeMap<&str, (&str, usize, Option<&SourceSpan>)> = BTreeMap::new();
    for sm in ssa_modules {
        let data = sm.data();
        for (_, func) in data.functions.iter() {
            if !func.is_declaration {
                v3_defs.insert(
                    func.name.as_str(),
                    (
                        data.module_id.as_str(),
                        func.params.len(),
                        func.span.as_ref(),
                    ),
                );
            }
        }
    }
    for vm in v2_modules {
        let m = vm.module();
        for imp in &m.imports {
            if let Some(&(def_mod, def_params, def_span)) = v3_defs.get(imp.symbol.as_str()) {
                if imp.params.len() != def_params {
                    let mut diag = Diagnostic::user_source_with_span(
                        "E-ABI-SIGNATURE-MISMATCH",
                        "link",
                        format!(
                            "signature mismatch for external symbol {:?}: module {:?} ({}) imports {} parameter(s) but module {:?} defines {} parameter(s) (ABI-BOUND-01)",
                            imp.symbol,
                            m.module_id,
                            m.language_profile,
                            imp.params.len(),
                            def_mod,
                            def_params,
                        ),
                        imp.source.clone(),
                        "declare the shared ABI symbol with matching parameter count and types on both sides (SPEC-ABI-001 7.2)",
                    );
                    if let Some(src) = def_span {
                        diag.related.push(RelatedSpan::new(
                            src.file.clone(),
                            src.start,
                            src.end,
                            format!("definition of {:?} exported here", imp.symbol),
                        ));
                    }
                    bag.push_boxed(diag);
                }
            }
        }
    }
}

fn check_c_stdlib_decl_signatures(ssa_modules: &[SsaModule<Verified>], bag: &mut DiagnosticBag) {
    use std::collections::BTreeSet;
    use utiny_base::diagnostic::{RelatedSpan, SourceSpan};
    use utiny_ir::ssa::SsaType;

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum SigTy {
        Void,
        Ptr,
        I32,
        I64,
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum SigSlot {
        Void,
        Ptr,
        I32,
        SizeT,
    }

    impl SigSlot {
        fn resolve(self, size_ty: SigTy) -> SigTy {
            match self {
                Self::Void => SigTy::Void,
                Self::Ptr => SigTy::Ptr,
                Self::I32 => SigTy::I32,
                Self::SizeT => size_ty,
            }
        }
    }

    fn classify_ssa(ty: &SsaType) -> Option<SigTy> {
        match ty {
            SsaType::Void => Some(SigTy::Void),
            SsaType::Ptr => Some(SigTy::Ptr),
            SsaType::Int { bits: 32 } => Some(SigTy::I32),
            SsaType::Int { bits: 64 } => Some(SigTy::I64),
            _ => None,
        }
    }

    fn expected_libc_sig(name: &str) -> Option<(&'static [SigSlot], SigSlot, &'static str)> {
        match name {
            "malloc" => Some((
                &[SigSlot::SizeT],
                SigSlot::Ptr,
                "<stdlib.h>: void *malloc(size_t)",
            )),
            "free" => Some((
                &[SigSlot::Ptr],
                SigSlot::Void,
                "<stdlib.h>: void free(void *)",
            )),
            "calloc" => Some((
                &[SigSlot::SizeT, SigSlot::SizeT],
                SigSlot::Ptr,
                "<stdlib.h>: void *calloc(size_t, size_t)",
            )),
            "realloc" => Some((
                &[SigSlot::Ptr, SigSlot::SizeT],
                SigSlot::Ptr,
                "<stdlib.h>: void *realloc(void *, size_t)",
            )),
            "memcpy" | "memmove" => Some((
                &[SigSlot::Ptr, SigSlot::Ptr, SigSlot::SizeT],
                SigSlot::Ptr,
                "<string.h>: void *(void *, const void *, size_t)",
            )),
            "memset" => Some((
                &[SigSlot::Ptr, SigSlot::I32, SigSlot::SizeT],
                SigSlot::Ptr,
                "<string.h>: void *memset(void *, int, size_t)",
            )),
            "memcmp" => Some((
                &[SigSlot::Ptr, SigSlot::Ptr, SigSlot::SizeT],
                SigSlot::I32,
                "<string.h>: int memcmp(const void *, const void *, size_t)",
            )),
            "strlen" => Some((
                &[SigSlot::Ptr],
                SigSlot::SizeT,
                "<string.h>: size_t strlen(const char *)",
            )),
            _ => None,
        }
    }

    let mut defined: BTreeSet<&str> = BTreeSet::new();
    for sm in ssa_modules {
        for (_, f) in sm.data().functions.iter() {
            if !f.is_declaration {
                defined.insert(f.name.as_str());
            }
        }
    }

    for sm in ssa_modules {
        let size_ty =
            match utiny_abi::TargetSpec::from_triple(sm.target_triple()).map(|t| t.pointer_width) {
                Some(4) => SigTy::I32,
                _ => SigTy::I64,
            };
        let data = sm.data();
        for (_, func) in data.functions.iter() {
            if !func.is_declaration || defined.contains(func.name.as_str()) {
                continue;
            }
            let Some((exp_params, exp_ret, header_desc)) = expected_libc_sig(&func.name) else {
                continue;
            };
            let ret_ok = data.types.get(func.ret_ty).and_then(classify_ssa)
                == Some(exp_ret.resolve(size_ty));
            let params_ok = func.params.len() == exp_params.len()
                && func.params.iter().zip(exp_params.iter()).all(|(p, &et)| {
                    data.types.get(p.ty).and_then(classify_ssa) == Some(et.resolve(size_ty))
                });
            if !ret_ok || !params_ok {
                let primary = func.span.clone().unwrap_or_else(|| SourceSpan {
                    file: data
                        .source_file
                        .clone()
                        .unwrap_or_else(|| data.module_id.clone()),
                    start: 0,
                    end: 0,
                });
                let mut diag = Diagnostic::user_source_with_span(
                    "E-LINK-SIGNATURE-MISMATCH",
                    "link",
                    format!(
                        "signature mismatch for standard library symbol {:?}: declared incompatible with ISO C11 {header_desc}",
                        func.name,
                    ),
                    primary,
                    format!("declare `{}` matching ISO C11 {header_desc}", func.name),
                );
                diag.related.push(RelatedSpan::new(
                    header_desc.to_owned(),
                    0,
                    0,
                    format!("canonical ISO C11 signature for {:?}", func.name),
                ));
                bag.push_boxed(diag);
            }
        }
    }
}
