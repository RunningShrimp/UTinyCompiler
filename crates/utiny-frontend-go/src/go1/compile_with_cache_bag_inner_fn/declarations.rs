use super::*;

pub(super) fn eval_package_consts(
    raw_consts: &[RawConstDecl<'_>],
    env: &mut GoTypeEnv,
    facts: &mut Option<&mut AnalysisFacts>,
    bag: &mut DiagnosticBag,
) -> BTreeMap<String, ConstDef> {
    let mut pkg_consts: BTreeMap<String, ConstDef> = BTreeMap::new();
    for raw in raw_consts {
        if let Some(prev) = pkg_consts.get(raw.name.text) {
            let mut err = go1_error(
                raw.file,
                raw.name.span.clone(),
                "E-GO1-BIND",
                "bind",
                format!("duplicate constant {:?}", raw.name.text),
            );
            err.anchor = Some(format!("const:{}", raw.name.text));
            err.related.push(RelatedSpan::new(
                prev.file.clone(),
                prev.span.start,
                prev.span.end,
                "first declared here",
            ));
            bag.push_boxed(err);
            continue;
        }
        let annotated_ty = if let Some(ty_toks) = raw.ty_tokens {
            let end = ty_toks.last().map_or(raw.name.span.end, |t| t.span.end);
            let mut c = Cursor::new(ty_toks, raw.file, end);
            match c.expect_type(env) {
                Ok(t) => Some(t),
                Err(err) => {
                    bag.push_boxed(err);
                    continue;
                }
            }
        } else {
            None
        };
        match body::eval_const_tokens(
            raw.file,
            raw.expr_tokens,
            annotated_ty,
            raw.iota,
            &pkg_consts,
            env,
            raw.name.span.clone(),
        ) {
            Ok(evaluated) => {
                if let Some(facts) = facts.as_deref_mut() {
                    let ty_name = env.display_name(
                        evaluated
                            .ty
                            .as_ref()
                            .unwrap_or(&evaluated.value.default_go_type()),
                    );
                    facts.declare(
                        raw.name.text,
                        raw.file,
                        &raw.name.span,
                        EntityKind::ConstantV2(ty_name),
                    );
                }
                pkg_consts.insert(raw.name.text.to_owned(), evaluated);
            }
            Err(mut err) => {
                if err.anchor.is_none() {
                    err.anchor = Some(format!("const:{}", raw.name.text));
                }
                bag.push_boxed(err);
            }
        }
    }
    pkg_consts
}

pub(super) fn parse_function_declarations<'a>(
    raw_funcs: &'a [RawFuncTokens<'a>],
    env: &mut GoTypeEnv,
    templates: &mut GenericTemplates<'a>,
    facts: &mut Option<&mut AnalysisFacts>,
    bag: &mut DiagnosticBag,
) -> BTreeMap<String, FunctionDecl<'a>> {
    let mut definitions: BTreeMap<String, FunctionDecl<'a>> = BTreeMap::new();
    for raw in raw_funcs {
        let end = raw.all_tokens.last().map_or(0, |t| t.span.end);
        let mut cursor = Cursor::new(raw.all_tokens, raw.file, end);
        match try_parse_generic_func_or_method(&mut cursor, templates) {
            Ok(true) => continue,
            Ok(false) => {}
            Err(err) => {
                bag.push_boxed(err);
                continue;
            }
        }
        let mut cursor = Cursor::new(raw.all_tokens, raw.file, end);
        match FunctionDecl::parse(&mut cursor, env, templates) {
            Ok(func) => {
                if let Some(prev) = definitions.get(&func.canonical_name) {
                    let mut err = func.duplicate(prev);
                    err.anchor = Some(format!("fn:{}", func.canonical_name));
                    bag.push_boxed(err);
                    continue;
                }
                if let Some(facts) = facts.as_deref_mut() {
                    let start = func.body[0].span.start;
                    let end = func.body.last().expect("body").span.end;
                    facts.declare(
                        &func.canonical_name,
                        raw.file,
                        &func.name.span,
                        EntityKind::FunctionV2 {
                            params: func
                                .params
                                .iter()
                                .map(|p| env.display_name(&p.ty))
                                .collect(),
                            results: func.results.iter().map(|t| env.display_name(t)).collect(),
                            definition_digest: Some(digest_bytes(&raw.file_bytes[start..end])),
                        },
                    );
                }
                definitions.insert(func.canonical_name.clone(), func);
            }
            Err(err) => {
                bag.push_boxed(err);
            }
        }
    }
    definitions
}

pub(super) fn synthesize_pkg_var_getters<'a>(
    raw_vars: &[RawVarDecl<'a>],
    definitions: &mut BTreeMap<String, FunctionDecl<'a>>,
    pkg_consts: &BTreeMap<String, ConstDef>,
    templates: &GenericTemplates<'a>,
    env: &mut GoTypeEnv,
    bag: &mut DiagnosticBag,
) {
    for rv in raw_vars {
        if rv.name.text == "_" {
            continue;
        }
        let var_ty = if let Some(ty_toks) = rv.ty_tokens {
            let end = ty_toks.last().map_or(rv.name.span.end, |t| t.span.end);
            let mut c = Cursor::new(ty_toks, rv.file, end);
            match c.expect_type(env) {
                Ok(t) => t,
                Err(err) => {
                    bag.push_boxed(err);
                    GoType::Error
                }
            }
        } else if let Some(init_toks) = rv.init_tokens {
            match body::infer_pkg_var_type(
                rv.file,
                init_toks,
                definitions,
                pkg_consts,
                templates,
                env,
                rv.name.span.clone(),
            ) {
                Ok(t) => t,
                Err(err) => {
                    bag.push_boxed(err);
                    GoType::Error
                }
            }
        } else {
            bag.push_boxed(go1_error(
                rv.file,
                rv.name.span.clone(),
                "E-GO1-SYNTAX",
                "parse",
                "package-level var requires a type or initializer",
            ));
            GoType::Error
        };
        let getter_name = format!("__utiny_pkgvar_{}", rv.name.text);
        let init_slice = rv.init_tokens.unwrap_or(&[]);
        definitions.insert(
            getter_name.clone(),
            FunctionDecl {
                file: rv.file,
                canonical_name: getter_name,
                name: rv.name,
                receiver: None,
                params: Vec::new(),
                results: vec![var_ty],
                result_names: vec![None],
                body: init_slice,
                synth_init: Some(init_slice),
                variadic: false,
            },
        );
    }
}
