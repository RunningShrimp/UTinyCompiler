use super::*;

pub(super) fn register_local_fns(
    env: &mut ModuleEnv<'_>,
    local_fn_decls: Vec<(String, FnDecl)>,
) -> Vec<(usize, String, FnDecl)> {
    let mut accepted_fns: Vec<(usize, String, FnDecl)> = Vec::new();
    for (file, fd) in local_fn_decls {
        if env.local_fn_by_name.contains_key(&fd.name) {
            let mut diag = Diagnostic::user_source_with_span(
                "E-MINILANG-BIND",
                "bind",
                format!("duplicate function declaration `{}`", fd.name),
                SourceSpan {
                    file: file.clone(),
                    start: fd.name_span.start,
                    end: fd.name_span.end,
                },
                "rename or remove the duplicate function definition",
            );
            diag.anchor = Some(format!("fn:{}:dup", fd.name));
            env.push_diag(*diag);
            continue;
        }
        let mut seen_params = BTreeSet::new();
        let mut param_names = Vec::with_capacity(fd.params.len());
        let mut param_spans = Vec::with_capacity(fd.params.len());
        let mut param_tys = Vec::with_capacity(fd.params.len());
        for p in &fd.params {
            if !seen_params.insert(p.name.clone()) {
                let mut diag = Diagnostic::user_source_with_span(
                    "E-MINILANG-BIND",
                    "bind",
                    format!("duplicate parameter `{}` in function `{}`", p.name, fd.name),
                    SourceSpan {
                        file: file.clone(),
                        start: p.name_span.start,
                        end: p.name_span.end,
                    },
                    "give each parameter a distinct name",
                );
                diag.anchor = Some(format!("fn:{}/param:{}:dup", fd.name, p.name));
                env.push_diag(*diag);
            }
            let pty =
                env.resolve_type_ref(&file, &p.ty, &format!("fn:{}/param:{}", fd.name, p.name));
            param_names.push(p.name.clone());
            param_spans.push(p.name_span.clone());
            param_tys.push(pty);
        }
        let ret_ty = env.resolve_type_ref(&file, &fd.ret_ty, &format!("fn:{}/ret", fd.name));

        // Validate `main` signature against EntrySignaturePolicy::I32Return
        if fd.name == "main"
            && (!param_tys.is_empty() || (ret_ty != MiniType::I32 && ret_ty != MiniType::Error))
        {
            let mut diag = Diagnostic::user_source_with_span(
                "E-MINILANG-ENTRY",
                "bind",
                "invalid `main` function signature: `main` must take no parameters and return `i32`",
                SourceSpan {
                    file: file.clone(),
                    start: fd.name_span.start,
                    end: fd.name_span.end,
                },
                "declare `pub fn main() -> i32 { ... }` or `fn main() -> i32 { ... }`",
            );
            diag.expected = Some(Box::new(json!("fn() -> i32")));
            diag.actual = Some(Box::new(json!(format!(
                "fn({}) -> {}",
                param_tys
                    .iter()
                    .map(|&t| env.type_name(t))
                    .collect::<Vec<_>>()
                    .join(", "),
                env.type_name(ret_ty)
            ))));
            diag.anchor = Some("fn:main/entry".to_owned());
            diag.constraint_id = Some("entry.executable".to_owned());
            env.push_diag(*diag);
        }

        let canonical_name = if fd.name == "main" {
            "main".to_owned()
        } else {
            format!("{}::{}", env.module_id, fd.name)
        };
        let local_fn_idx = env.local_fns.len();
        if env.collect_facts {
            let param_strs: Vec<String> = param_tys.iter().map(|&t| env.type_name(t)).collect();
            let ret_str = env.type_name(ret_ty);
            let def_digest = digest_bytes(env.snippet(&file, &fd.span).as_bytes());
            env.facts.declare(
                &canonical_name,
                &file,
                &fd.name_span,
                EntityKind::FunctionV2 {
                    params: param_strs,
                    results: vec![ret_str],
                    definition_digest: Some(def_digest),
                },
            );
        }
        env.local_fns.push(LocalFnInfo {
            name: fd.name.clone(),
            canonical_name,
            is_pub: fd.is_pub || fd.name == "main",
            file: file.clone(),
            name_span: fd.name_span.clone(),
            param_names,
            param_spans,
            params: param_tys,
            ret_ty,
            local_fn_idx,
        });
        env.local_fn_by_name.insert(fd.name.clone(), local_fn_idx);
        accepted_fns.push((local_fn_idx, file, fd));
    }

    accepted_fns
}
