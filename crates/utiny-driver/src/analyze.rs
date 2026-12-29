use std::collections::BTreeMap;

use crate::workspace::{
    validate_profile_target_pair_with_registry, validate_profile_with_registry,
};
use utiny_base::diagnostic::{Diagnostic, DiagnosticLimits};
use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_base::workspace_model::WorkspaceSnapshot;
use utiny_base::workspace_model::validate_target;
use utiny_frontends::registry::FrontendRegistry;
use utiny_frontends::spi::CompilationMode;
use utiny_ir::ssa::{SsaModule, Verified};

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
    cache: &mut CacheAccess<'_>,
    limits: DiagnosticLimits,
    deny_warnings: bool,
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
            program: AnalyzedProgram::V3(Vec::new()),
            finalized,
            sources,
            ssa_modules: Vec::new(),
            abi_surfaces: Vec::new(),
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
            program: AnalyzedProgram::V3(Vec::new()),
            finalized,
            sources,
            ssa_modules: Vec::new(),
            abi_surfaces: Vec::new(),
        };
    };

    let (program, mut bag, ssa_modules, abi_surfaces): (
        AnalyzedProgram,
        DiagnosticBag,
        Vec<SsaModule<Verified>>,
        Vec<utiny_frontends::spi::BridgeAbiSurface>,
    ) = match frontend.compilation_mode() {
        CompilationMode::ModularSsaV3 => {
            let jobs = cache.jobs;
            if parallel::is_mixed_workspace(ws, profile) {
                let outcome = parallel::compile_mixed_modular_parallel(
                    registry, ws, profile, ssa_cfg, cache, jobs, limits,
                );
                let mut bag = outcome.diagnostics;
                let surfaces: Vec<_> = outcome
                    .bridge_outputs
                    .iter()
                    .map(|b| b.abi_surface.clone())
                    .collect();
                if !outcome.bridge_outputs.is_empty() {
                    if !bag.has_errors() {
                        check_bridge_abi_contract(&outcome.ssa_modules, &surfaces, &mut bag);
                        if ws.stdlib && !outcome.ssa_modules.is_empty() {
                            check_c_stdlib_decl_signatures(&outcome.ssa_modules, &mut bag);
                        }
                    }
                    let prog = AnalyzedProgram::Bridge {
                        ssa: outcome.ssa_modules.clone(),
                        bridges: outcome.bridge_outputs,
                    };
                    (prog, bag, outcome.ssa_modules, surfaces)
                } else {
                    if !bag.has_errors() && ws.stdlib {
                        check_c_stdlib_decl_signatures(&outcome.ssa_modules, &mut bag);
                    }
                    (
                        AnalyzedProgram::V3(outcome.ssa_modules.clone()),
                        bag,
                        outcome.ssa_modules,
                        surfaces,
                    )
                }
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
                        ssa_modules: Vec::new(),
                        abi_surfaces: Vec::new(),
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
                    outcome.modules,
                    Vec::new(),
                )
            }
        }
        CompilationMode::NativeBridge => {
            let jobs = cache.jobs;
            let (ssa_mods, bridge_outputs, mut bag) = if parallel::is_mixed_workspace(ws, profile) {
                let outcome = parallel::compile_mixed_modular_parallel(
                    registry, ws, profile, ssa_cfg, cache, jobs, limits,
                );
                (
                    outcome.ssa_modules,
                    outcome.bridge_outputs,
                    outcome.diagnostics,
                )
            } else {
                parallel::compile_native_bridge_group(
                    frontend.as_ref(),
                    ws,
                    profile,
                    ssa_cfg,
                    cache,
                    jobs,
                    false,
                    limits,
                )
            };
            let surfaces: Vec<_> = bridge_outputs
                .iter()
                .map(|b| b.abi_surface.clone())
                .collect();
            if !bag.has_errors() {
                check_bridge_abi_contract(&ssa_mods, &surfaces, &mut bag);
                if ws.stdlib && !ssa_mods.is_empty() {
                    check_c_stdlib_decl_signatures(&ssa_mods, &mut bag);
                }
            }
            let prog = AnalyzedProgram::Bridge {
                ssa: ssa_mods.clone(),
                bridges: bridge_outputs,
            };
            (prog, bag, ssa_mods, surfaces)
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
        ssa_modules,
        abi_surfaces,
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

fn check_bridge_abi_contract(
    ssa_modules: &[SsaModule<Verified>],
    abi_surfaces: &[utiny_frontends::spi::BridgeAbiSurface],
    bag: &mut DiagnosticBag,
) {
    use std::collections::BTreeSet;
    use utiny_base::diagnostic::{RelatedSpan, SourceSpan};
    use utiny_ir::ssa::{Linkage, SsaFunction, SsaModuleData, SymbolRef, SymbolVisibility};

    struct PublicDef<'a> {
        module_id: &'a str,
        source: Option<&'a SourceSpan>,
        is_weak: bool,
    }

    struct SigInfo<'a> {
        module_id: &'a str,
        params: Vec<String>,
        ret: Option<String>,
        source: Option<&'a SourceSpan>,
    }

    fn resolve_alias_func(data: &SsaModuleData, target: SymbolRef) -> Option<&SsaFunction> {
        let mut cur = target;
        let mut visited = BTreeSet::new();
        loop {
            match cur {
                SymbolRef::Global(_) => return None,
                SymbolRef::Func(fid) => {
                    let func = data.function(fid)?;
                    if !func.is_declaration {
                        return Some(func);
                    }
                    let alias = data.aliases.iter().find(|a| a.name == func.name)?;
                    if !visited.insert(alias.name.as_str()) {
                        return None;
                    }
                    cur = alias.target;
                }
            }
        }
    }

    fn should_replace_ssa_def(prev: Option<&PublicDef<'_>>, new_is_weak: bool) -> bool {
        match prev {
            None => true,
            Some(existing) => existing.is_weak && !new_is_weak,
        }
    }

    let normalize_ret = |ret: Option<&str>| -> Option<String> {
        match ret.map(str::trim) {
            None | Some("") | Some("void") => None,
            Some(k) => Some(k.to_owned()),
        }
    };
    let span_or_default = |span: Option<&SourceSpan>, fallback_file: &str| -> SourceSpan {
        span.cloned().unwrap_or_else(|| SourceSpan {
            file: fallback_file.to_owned(),
            start: 0,
            end: 0,
        })
    };

    // Seed public definitions from verified SSA modules (functions, globals, and aliases, excluding Hidden).
    let mut public_defs: BTreeMap<&str, PublicDef<'_>> = BTreeMap::new();
    let mut ssa_func_defs: BTreeMap<&str, SigInfo<'_>> = BTreeMap::new();
    for sm in ssa_modules {
        let data = sm.data();
        let tt = &data.types;
        for (raw_id, func) in data.functions.iter() {
            if func.is_declaration || !matches!(func.linkage, Linkage::External | Linkage::Weak) {
                continue;
            }
            if data.symbol_visibility(SymbolRef::Func(utiny_ir::ssa::FuncId(raw_id)))
                == SymbolVisibility::Hidden
            {
                continue;
            }
            let is_weak = func.linkage == Linkage::Weak;
            if should_replace_ssa_def(public_defs.get(func.name.as_str()), is_weak) {
                let params: Vec<String> = func
                    .params
                    .iter()
                    .map(|p| crate::abi_manifest::ssa_type_key(tt, p.ty))
                    .collect();
                let ret = normalize_ret(Some(
                    crate::abi_manifest::ssa_type_key(tt, func.ret_ty).as_str(),
                ));
                public_defs.insert(
                    func.name.as_str(),
                    PublicDef {
                        module_id: data.module_id.as_str(),
                        source: func.span.as_ref(),
                        is_weak,
                    },
                );
                ssa_func_defs.insert(
                    func.name.as_str(),
                    SigInfo {
                        module_id: data.module_id.as_str(),
                        params,
                        ret,
                        source: func.span.as_ref(),
                    },
                );
            }
        }
        for (raw_id, global) in data.globals.iter() {
            if matches!(global.init, utiny_ir::ssa::GlobalInit::Extern)
                || !matches!(global.linkage, Linkage::External | Linkage::Weak)
            {
                continue;
            }
            if data.symbol_visibility(SymbolRef::Global(utiny_ir::ssa::GlobalId(raw_id)))
                == SymbolVisibility::Hidden
            {
                continue;
            }
            let is_weak = global.linkage == Linkage::Weak;
            if should_replace_ssa_def(public_defs.get(global.name.as_str()), is_weak) {
                public_defs.insert(
                    global.name.as_str(),
                    PublicDef {
                        module_id: data.module_id.as_str(),
                        source: global.span.as_ref(),
                        is_weak,
                    },
                );
                ssa_func_defs.remove(global.name.as_str());
            }
        }
        for alias in &data.aliases {
            if !matches!(alias.linkage, Linkage::External | Linkage::Weak) {
                continue;
            }
            if data.alias_visibility(&alias.name) == SymbolVisibility::Hidden {
                continue;
            }
            let is_weak = alias.linkage == Linkage::Weak;
            if should_replace_ssa_def(public_defs.get(alias.name.as_str()), is_weak) {
                public_defs.insert(
                    alias.name.as_str(),
                    PublicDef {
                        module_id: data.module_id.as_str(),
                        source: alias.span.as_ref(),
                        is_weak,
                    },
                );
                if let Some(target_fn) = resolve_alias_func(data, alias.target) {
                    let params: Vec<String> = target_fn
                        .params
                        .iter()
                        .map(|p| crate::abi_manifest::ssa_type_key(tt, p.ty))
                        .collect();
                    let ret = normalize_ret(Some(
                        crate::abi_manifest::ssa_type_key(tt, target_fn.ret_ty).as_str(),
                    ));
                    ssa_func_defs.insert(
                        alias.name.as_str(),
                        SigInfo {
                            module_id: data.module_id.as_str(),
                            params,
                            ret,
                            source: alias.span.as_ref().or(target_fn.span.as_ref()),
                        },
                    );
                } else {
                    ssa_func_defs.remove(alias.name.as_str());
                }
            }
        }
    }

    // Validate BridgeAbiSurface public exports (skipping non-exported and hidden symbols).
    let mut bridge_exports: BTreeMap<&str, SigInfo<'_>> = BTreeMap::new();
    for surface in abi_surfaces {
        for exp in &surface.exports {
            if !exp.is_exported || exp.is_hidden {
                continue;
            }
            let primary = span_or_default(exp.source.as_ref(), &surface.module_id);
            if !utiny_abi::is_valid_c_symbol(&exp.symbol) {
                bag.push_boxed(Diagnostic::user_source_with_span(
                    "E-ABI-SYMBOL-INVALID",
                    "link",
                    format!(
                        "exported symbol {:?} in module {:?} is not a valid C identifier (ABI-SYM-01)",
                        exp.symbol, surface.module_id
                    ),
                    primary,
                    "rename the public export to match [A-Za-z_][A-Za-z0-9_]{0,254}",
                ));
                continue;
            }
            if let Some(prefix) = utiny_abi::reserved_export_prefix(&exp.symbol) {
                let mut diag = Diagnostic::project_config(
                    "E-ABI-SYMBOL-RESERVED",
                    format!(
                        "exported symbol {:?} in module {:?} uses reserved prefix {:?} (ABI-SYM-02)",
                        exp.symbol, surface.module_id, prefix
                    ),
                    "rename the export or mark internal compiler helpers hidden",
                );
                diag.stage = "link".to_owned();
                diag.primary = exp.source.clone().map(Box::new);
                bag.push_boxed(diag);
                continue;
            }
            if let Some(prev) = public_defs.get(exp.symbol.as_str()) {
                match (prev.is_weak, exp.is_weak) {
                    (false, false) => {
                        let mut diag = Diagnostic::project_config(
                            "E-ABI-SYMBOL-COLLISION",
                            format!(
                                "public export symbol {:?} is defined in both module {:?} and module {:?} (ABI-SYM-06)",
                                exp.symbol, prev.module_id, surface.module_id
                            ),
                            "ensure every default-visible C ABI export is defined exactly once",
                        );
                        diag.stage = "link".to_owned();
                        diag.primary = Some(Box::new(primary));
                        if let Some(src) = prev.source {
                            diag.related.push(RelatedSpan::new(
                                src.file.clone(),
                                src.start,
                                src.end,
                                format!(
                                    "previous definition of {:?} in module {:?}",
                                    exp.symbol, prev.module_id
                                ),
                            ));
                        }
                        bag.push_boxed(diag);
                        continue;
                    }
                    // Strong existing winner or weak+weak coexistence: keep existing entry.
                    (false, true) | (true, true) => continue,
                    // Strong bridge export overrides previous weak definition.
                    (true, false) => {}
                }
            }
            public_defs.insert(
                exp.symbol.as_str(),
                PublicDef {
                    module_id: surface.module_id.as_str(),
                    source: exp.source.as_ref(),
                    is_weak: exp.is_weak,
                },
            );
            ssa_func_defs.remove(exp.symbol.as_str());
            bridge_exports.insert(
                exp.symbol.as_str(),
                SigInfo {
                    module_id: surface.module_id.as_str(),
                    params: exp.params.iter().map(|p| p.key.trim().to_owned()).collect(),
                    ret: normalize_ret(exp.ret.as_ref().map(|r| r.key.as_str())),
                    source: exp.source.as_ref(),
                },
            );
        }
    }

    // Check SSA extern declarations against BridgeAbiSurface public exports.
    for sm in ssa_modules {
        let data = sm.data();
        let tt = &data.types;
        let fallback_file = data
            .source_file
            .as_deref()
            .unwrap_or(data.module_id.as_str());
        for (_, func) in data.functions.iter() {
            if !func.is_declaration
                || !matches!(func.linkage, Linkage::ExternDecl | Linkage::ExternWeak)
            {
                continue;
            }
            let Some(exp) = bridge_exports.get(func.name.as_str()).or_else(|| {
                ssa_func_defs
                    .get(func.name.as_str())
                    .filter(|def| def.module_id != data.module_id)
            }) else {
                continue;
            };
            let decl_params: Vec<String> = func
                .params
                .iter()
                .map(|p| crate::abi_manifest::ssa_type_key(tt, p.ty))
                .collect();
            let decl_ret = normalize_ret(Some(
                crate::abi_manifest::ssa_type_key(tt, func.ret_ty).as_str(),
            ));
            if decl_params != exp.params || decl_ret != exp.ret {
                let mut diag = Diagnostic::user_source_with_span(
                    "E-ABI-SIGNATURE-MISMATCH",
                    "link",
                    format!(
                        "signature mismatch for external symbol {:?}: module {:?} declares ({}) -> {} but module {:?} exports ({}) -> {} (ABI-BOUND-01)",
                        func.name,
                        data.module_id,
                        decl_params.join(", "),
                        decl_ret.as_deref().unwrap_or("void"),
                        exp.module_id,
                        exp.params.join(", "),
                        exp.ret.as_deref().unwrap_or("void"),
                    ),
                    span_or_default(func.span.as_ref(), fallback_file),
                    "declare the shared ABI symbol with matching parameter count, types, and return type on both sides",
                );
                if let Some(src) = exp.source {
                    diag.related.push(RelatedSpan::new(
                        src.file.clone(),
                        src.start,
                        src.end,
                        format!("export of {:?} declared here", func.name),
                    ));
                }
                bag.push_boxed(diag);
            }
        }
    }

    // Check BridgeAbiSurface imports against BridgeAbiSurface exports and SSA public defs.
    for surface in abi_surfaces {
        for imp in &surface.imports {
            let Some(def) = bridge_exports
                .get(imp.symbol.as_str())
                .or_else(|| ssa_func_defs.get(imp.symbol.as_str()))
            else {
                continue;
            };
            let imp_params: Vec<String> =
                imp.params.iter().map(|p| p.key.trim().to_owned()).collect();
            let imp_ret = normalize_ret(imp.ret.as_ref().map(|r| r.key.as_str()));
            if imp_params != def.params || imp_ret != def.ret {
                let mut diag = Diagnostic::user_source_with_span(
                    "E-ABI-SIGNATURE-MISMATCH",
                    "link",
                    format!(
                        "signature mismatch for external symbol {:?}: module {:?} imports ({}) -> {} but module {:?} exports ({}) -> {} (ABI-BOUND-01)",
                        imp.symbol,
                        surface.module_id,
                        imp_params.join(", "),
                        imp_ret.as_deref().unwrap_or("void"),
                        def.module_id,
                        def.params.join(", "),
                        def.ret.as_deref().unwrap_or("void"),
                    ),
                    span_or_default(imp.source.as_ref(), &surface.module_id),
                    "declare the shared ABI symbol with matching parameter count, types, and return type on both sides",
                );
                if let Some(src) = def.source {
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
