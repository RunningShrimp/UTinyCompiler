use super::*;

pub(super) fn layout_local_structs(
    parsed_files: &[FileAst],
    env: &mut ModuleEnv<'_>,
) -> Vec<(String, FnDecl)> {
    let mut local_struct_decls: Vec<(String, StructDecl)> = Vec::new();
    let mut local_fn_decls: Vec<(String, FnDecl)> = Vec::new();
    for ast in parsed_files {
        for item in &ast.items {
            match item {
                Item::Struct(sd) => {
                    if env.local_struct_by_name.contains_key(&sd.name) {
                        let mut diag = Diagnostic::user_source_with_span(
                            "E-MINILANG-BIND",
                            "bind",
                            format!("duplicate struct declaration `{}`", sd.name),
                            SourceSpan {
                                file: ast.file.clone(),
                                start: sd.name_span.start,
                                end: sd.name_span.end,
                            },
                            "rename or remove the duplicate struct declaration",
                        );
                        diag.anchor = Some(format!("struct:{}:dup", sd.name));
                        env.push_diag(*diag);
                        continue;
                    }
                    let sidx = env.structs.len();
                    env.structs.push(StructInfo {
                        display_name: sd.name.clone(),
                        fields: Vec::new(),
                        ir_id: None,
                    });
                    env.local_struct_by_name.insert(sd.name.clone(), sidx);
                    local_struct_decls.push((ast.file.clone(), sd.clone()));
                }
                Item::Function(fd) => {
                    local_fn_decls.push((ast.file.clone(), fd.clone()));
                }
            }
        }
    }

    let mut struct_state: BTreeMap<usize, u8> = BTreeMap::new();
    let decl_by_sidx: BTreeMap<usize, (String, StructDecl)> = local_struct_decls
        .into_iter()
        .map(|(f, sd)| (env.local_struct_by_name[&sd.name], (f, sd)))
        .collect();
    let sidx_list: Vec<usize> = decl_by_sidx.keys().copied().collect();
    for sidx in sidx_list {
        resolve_local_struct(&mut *env, sidx, &decl_by_sidx, &mut struct_state);
    }

    local_fn_decls
}
