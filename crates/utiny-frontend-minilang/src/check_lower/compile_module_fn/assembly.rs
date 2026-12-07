use super::*;
use utiny_core::abi::is_valid_c_symbol;
use utiny_core::diagnostic::SourceSpan;

pub(super) fn assemble_module(
    env: ModuleEnv<'_>,
    source_digest: String,
    lowered_fns: Vec<Option<FunctionIrV2>>,
    ctx: &UnitCompileContext<'_>,
) -> FrontendUnitOutput {
    let mut functions = Vec::with_capacity(lowered_fns.len());
    for f_opt in lowered_fns {
        let Some(f) = f_opt else {
            return FrontendUnitOutput {
                module_id: env.module_id,
                source_digest,
                interface_digest: String::new(),
                module_ir: None,
                facts: env.facts,
                diagnostics: env.bag,
            };
        };
        functions.push(f);
    }

    let mut exports = Vec::with_capacity(env.local_fns.len());
    for finfo in &env.local_fns {
        let params: Vec<TypeId> = finfo
            .params
            .iter()
            .filter_map(|&t| env.ir_type(t))
            .collect();
        let results: Vec<TypeId> = env.ir_type(finfo.ret_ty).into_iter().collect();
        exports.push(ExportFunc {
            symbol: finfo.canonical_name.clone(),
            local_fn_idx: finfo.local_fn_idx,
            params,
            results,
            is_public: finfo.is_pub,
            // Module-qualified canonical names ("util::dot") are internal linkage:
            // they link across modules but are not part of the program C ABI surface.
            is_hidden: !is_valid_c_symbol(&finfo.canonical_name),
            source: Some(SourceSpan {
                file: finfo.file.clone(),
                start: finfo.name_span.start,
                end: finfo.name_span.end,
            }),
        });
    }

    let mut module_ir = ModuleIrV2 {
        module_id: env.module_id.clone(),
        language_profile: MINILANG_PROFILE.to_owned(),
        target: ctx.target.to_owned(),
        snapshot_id: ctx.snapshot_id.to_owned(),
        data_model_version: DATA_MODEL_VERSION.to_owned(),
        type_rules_version: TYPE_RULES_VERSION.to_owned(),
        numeric_semantics_version: NUMERIC_SEMANTICS_VERSION.to_owned(),
        interface_digest: String::new(),
        local_type_table: env.table,
        exports,
        imports: env.imports_ir,
        functions,
        init_functions: Vec::new(),
        itables: Vec::new(),
    };
    let interface_digest = module_ir.compute_interface_digest();
    module_ir.interface_digest = interface_digest.clone();

    FrontendUnitOutput {
        module_id: env.module_id,
        source_digest,
        interface_digest,
        module_ir: Some(module_ir),
        facts: env.facts,
        diagnostics: env.bag,
    }
}
