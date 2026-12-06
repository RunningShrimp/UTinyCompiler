use super::*;

pub(super) fn apply_imports(
    ctx: &UnitCompileContext<'_>,
    parsed_files: &[FileAst],
    env: &mut ModuleEnv<'_>,
) {
    let known_ws_mods: BTreeSet<&str> = ctx
        .workspace
        .modules
        .iter()
        .map(|m| m.module_id.as_str())
        .collect();
    for ast in parsed_files {
        for imp in &ast.imports {
            if !known_ws_mods.contains(imp.module_name.as_str()) {
                let mut diag = Diagnostic::user_source_with_span(
                    "E-MINILANG-IMPORT",
                    "import",
                    format!(
                        "imported module `{}` not found in workspace",
                        imp.module_name
                    ),
                    SourceSpan {
                        file: ast.file.clone(),
                        start: imp.name_span.start,
                        end: imp.name_span.end,
                    },
                    "add the module to the workspace manifest or check the module name",
                );
                diag.anchor = Some(format!("mod:{}/import:{}", env.module_id, imp.module_name));
                env.push_diag(*diag);
                continue;
            }
            if env.imported_modules.insert(imp.module_name.clone()) {
                if let Some(dep_vmod) = ctx.dep_exports.get(&imp.module_name) {
                    env.import_dep_module(&imp.module_name, dep_vmod);
                }
            }
        }
    }
}
