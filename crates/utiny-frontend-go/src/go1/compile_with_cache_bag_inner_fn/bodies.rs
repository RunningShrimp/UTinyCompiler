use super::*;

#[allow(clippy::too_many_arguments)]
pub(super) fn lower_bodies<'a>(
    functions: &[&'a FunctionDecl<'a>],
    definitions: &BTreeMap<String, FunctionDecl<'a>>,
    indices: &BTreeMap<String, usize>,
    pkg_consts: &BTreeMap<String, ConstDef>,
    templates: &GenericTemplates<'a>,
    env: &mut GoTypeEnv,
    require_entry: bool,
    produce_program: bool,
    facts: &mut Option<&mut AnalysisFacts>,
    body_cache: &mut Option<&mut dyn BodyCacheV2>,
    bag: &mut DiagnosticBag,
    recovery_steps: &mut usize,
) -> Vec<FunctionIrV2> {
    let mut lowered = Vec::new();
    for func in functions {
        // P3.2d: unit compilation (library packages) also emits bodies, so the
        // emit gate is "producing a program at all", not "is the entry package".
        let emit_this = (require_entry || produce_program) && !bag.has_errors();
        if !bag.has_errors() {
            let has_closure_or_generics = func
                .body
                .iter()
                .any(|t| matches!(t.text, "func" | "defer" | "range"))
                || !templates.funcs.is_empty()
                || !templates.types.is_empty()
                || !templates.generic_methods.is_empty();
            if !has_closure_or_generics {
                if let Some(cache) = body_cache.as_deref_mut() {
                    let collect_facts = facts.is_some();
                    if let Some(cached) =
                        cache.load_body(func.file, &func.canonical_name, emit_this, collect_facts)
                    {
                        if cached_v2_valid_for_env(&cached, env) {
                            if let Some(facts_ref) = facts.as_deref_mut() {
                                facts_ref.entities.extend(cached.facts.entities);
                                facts_ref.references.extend(cached.facts.references);
                            }
                            for w in cached.warnings {
                                bag.push(w);
                            }
                            if let Some(ir) = cached.ir {
                                lowered.push(ir);
                            }
                            continue;
                        }
                    }
                }
            }
        }
        let pre_diag_len = bag.len();
        let pre_err_count = bag.error_count();
        let pre_table_len = env.table.len();
        let pre_itables_len = env.itables.len();
        let pre_extra_fns = env.extra_functions.len();
        let pre_inst_types = env.instantiated_types.len();
        let pre_inst_funcs = env.instantiated_funcs.len();
        let collect_facts = facts.is_some();
        let mut local_facts = AnalysisFacts::default();
        let ir = body::lower_function_bag(
            func,
            definitions,
            indices,
            pkg_consts,
            templates,
            env,
            emit_this,
            collect_facts.then_some(&mut local_facts),
            bag,
            recovery_steps,
        );
        if bag.error_count() == pre_err_count && !bag.has_errors() {
            let body_warnings: Vec<Diagnostic> = bag.items()[pre_diag_len..]
                .iter()
                .filter(|d| d.is_warning())
                .cloned()
                .collect();
            let has_closure_or_generics = func.body.iter().any(|t| t.text == "func")
                || !templates.funcs.is_empty()
                || !templates.types.is_empty();
            let pure_body = !has_closure_or_generics
                && env.table.len() == pre_table_len
                && env.itables.len() == pre_itables_len
                && env.extra_functions.len() == pre_extra_fns
                && env.instantiated_types.len() == pre_inst_types
                && env.instantiated_funcs.len() == pre_inst_funcs;
            if pure_body {
                if let Some(cache) = body_cache.as_deref_mut() {
                    cache.store_body(
                        func.file,
                        &func.canonical_name,
                        emit_this,
                        collect_facts,
                        CachedBodyV2 {
                            ir: ir.clone(),
                            facts: local_facts.clone(),
                            warnings: body_warnings,
                        },
                    );
                }
            }
            if let Some(ir_fn) = ir {
                lowered.push(ir_fn);
            }
        }
        if let Some(facts_ref) = facts.as_deref_mut() {
            facts_ref.entities.extend(local_facts.entities);
            facts_ref.references.extend(local_facts.references);
        }
    }
    lowered
}
