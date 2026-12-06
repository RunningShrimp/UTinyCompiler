use super::*;

mod assembly;
mod functions;
mod imports;
mod sources;
mod structs;

use assembly::assemble_module;
use functions::register_local_fns;
use imports::apply_imports;
use sources::load_sources;
use structs::layout_local_structs;

pub fn compile_module(ctx: &UnitCompileContext<'_>) -> FrontendUnitOutput {
    let mut bag = DiagnosticBag::new(ctx.limits);
    let mut sorted_files = ctx.module.files.clone();
    sorted_files.sort();

    let (sources, source_digest) = load_sources(ctx, &sorted_files, &mut bag);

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

    // Pass 1: Parse every file in this module with multi-error recovery
    let mut parsed_files: Vec<FileAst> = Vec::with_capacity(sorted_files.len());
    for fpath in &sorted_files {
        if let Some(&src) = sources.get(fpath.as_str()) {
            parsed_files.push(parse_file(fpath, src, &mut bag));
        }
    }

    let mut env = ModuleEnv {
        module_id: ctx.module.module_id.clone(),
        sources,
        table: TypeTable::new_v2(),
        structs: Vec::new(),
        local_struct_by_name: BTreeMap::new(),
        imported_struct_by_key: BTreeMap::new(),
        private_imported_structs: BTreeSet::new(),
        local_fns: Vec::new(),
        local_fn_by_name: BTreeMap::new(),
        imported_modules: BTreeSet::new(),
        imported_fns: BTreeMap::new(),
        imports_ir: Vec::new(),
        import_idx_by_sym: BTreeMap::new(),
        facts: AnalysisFacts::default(),
        collect_facts: ctx.collect_facts,
        bag,
    };

    // Pass 2: Validate imports & populate imported symbols/structs from `ctx.dep_exports`
    apply_imports(ctx, &parsed_files, &mut env);

    // Pass 3: Collect and layout local structs (with cycle detection)
    let local_fn_decls = layout_local_structs(&parsed_files, &mut env);

    // Pass 4: Register all local function signatures
    let accepted_fns = register_local_fns(&mut env, local_fn_decls);

    // Pass 5: Type-check and lower all function bodies (continuing across errors!)
    let mut lowered_fns: Vec<Option<FunctionIrV2>> = vec![None; env.local_fns.len()];
    for (fn_idx, file, fd) in &accepted_fns {
        let ir_fn = check_and_lower_fn(&mut env, *fn_idx, file, fd);
        lowered_fns[*fn_idx] = ir_fn;
    }

    if env.bag.has_errors() {
        return FrontendUnitOutput {
            module_id: env.module_id,
            source_digest,
            interface_digest: String::new(),
            module_ir: None,
            facts: env.facts,
            diagnostics: env.bag,
        };
    }

    // Pass 6: Assemble verified `ModuleIrV2`
    assemble_module(env, source_digest, lowered_fns, ctx)
}
