use super::*;

pub(super) fn parse_type_with_resolver_and_templates(
    cursor: &mut Cursor<'_>,
    raw: &[RawTypeDecl<'_>],
    by_name: &BTreeMap<&str, usize>,
    state: &mut [u8],
    env: &mut GoTypeEnv,
    templates: Option<&GenericTemplates<'_>>,
) -> Go1Result<GoType> {
    let Some(tok) = cursor.peek() else {
        return Err(cursor.error("expected Go type"));
    };
    if tok.text == "*" {
        cursor.tokens.next();
        let target =
            parse_type_with_resolver_and_templates(cursor, raw, by_name, state, env, templates)?;
        let ptr = GoType::Pointer(Box::new(target));
        env.intern_ir(&ptr);
        return Ok(ptr);
    }
    if tok.text == "[" {
        let open_span = tok.span.clone();
        cursor.tokens.next();
        if cursor.consume("]") {
            let elem = parse_type_with_resolver_and_templates(
                cursor, raw, by_name, state, env, templates,
            )?;
            let slice = GoType::Slice(Box::new(elem));
            env.intern_ir(&slice);
            return Ok(slice);
        }
        let len_tok = cursor
            .tokens
            .next()
            .ok_or_else(|| cursor.error("expected array length"))?;
        let len = parse_go_array_len(len_tok, cursor.file)?;
        cursor.expect("]")?;
        let elem =
            parse_type_with_resolver_and_templates(cursor, raw, by_name, state, env, templates)?;
        let arr = GoType::Array(Box::new(elem), len);
        let (sz, _) = env.size_and_align(&arr).ok_or_else(|| {
            go1_error(
                cursor.file,
                open_span.clone(),
                "E-IR-AGGREGATE-SIZE",
                "type_check",
                "array size overflow",
            )
        })?;
        if sz > MAX_BY_VALUE_AGGREGATE_BYTES {
            let mut diag = go1_error(
                cursor.file,
                open_span,
                "E-IR-AGGREGATE-SIZE",
                "type_check",
                "fixed array exceeds the 16 MiB aggregate limit",
            );
            diag.help = Box::new(vec![
                utiny_ir::v2::types::OVERSIZE_AGGREGATE_HELP.to_owned(),
            ]);
            return Err(diag);
        }
        env.intern_ir(&arr);
        return Ok(arr);
    }
    if tok.text == "struct" {
        let name = format!("__anon_struct_{}", env.structs.len());
        return parse_named_struct_type_with_templates(
            cursor,
            &name,
            cursor.file,
            tok.span.clone(),
            raw,
            by_name,
            state,
            env,
            templates,
        );
    }
    if tok.text == "interface" {
        return parse_interface_type(cursor, None, cursor.file, raw, by_name, state, env);
    }
    if tok.text == "map" {
        let mspan = tok.span.clone();
        cursor.tokens.next();
        cursor.expect("[")?;
        let key =
            parse_type_with_resolver_and_templates(cursor, raw, by_name, state, env, templates)?;
        cursor.expect("]")?;
        if !env.is_comparable(&key) {
            return Err(go1_error(
                cursor.file,
                mspan,
                "E-TYPE-MAP-KEY",
                "type_check",
                format!(
                    "invalid map key type {} (not comparable)",
                    env.display_name(&key)
                ),
            ));
        }
        let val =
            parse_type_with_resolver_and_templates(cursor, raw, by_name, state, env, templates)?;
        let mt = GoType::Map(Box::new(key), Box::new(val));
        env.intern_ir(&mt);
        return Ok(mt);
    }
    if tok.text == "func" {
        cursor.tokens.next();
        let (params, results) =
            parse_func_type_sig_with_resolver(cursor, raw, by_name, state, env)?;
        let ft = GoType::Func { params, results };
        env.intern_ir(&ft);
        return Ok(ft);
    }
    if tok.text == "chan" {
        cursor.tokens.next();
        let dir = if cursor.consume("<-") {
            ChanDir::SendOnly
        } else {
            ChanDir::Both
        };
        let elem =
            parse_type_with_resolver_and_templates(cursor, raw, by_name, state, env, templates)?;
        let ct = GoType::Chan(Box::new(elem), dir);
        env.intern_ir(&ct);
        return Ok(ct);
    }
    if tok.text == "<-" {
        cursor.tokens.next();
        cursor.expect("chan")?;
        let elem =
            parse_type_with_resolver_and_templates(cursor, raw, by_name, state, env, templates)?;
        let ct = GoType::Chan(Box::new(elem), ChanDir::RecvOnly);
        env.intern_ir(&ct);
        return Ok(ct);
    }
    if let Some(ty) = GoType::from_builtin_name(tok.text) {
        cursor.tokens.next();
        return Ok(ty);
    }
    if is_identifier(tok.text) {
        let id_tok = cursor.tokens.next().unwrap();
        if let Some(tpls) = templates {
            if let Some(tpl) = tpls.types.get(id_tok.text) {
                if cursor.consume("[") {
                    let mut type_args = Vec::new();
                    while !cursor.consume("]") {
                        type_args.push(parse_type_with_resolver_and_templates(
                            cursor, raw, by_name, state, env, templates,
                        )?);
                        if cursor.consume("]") {
                            break;
                        }
                        cursor.expect(",")?;
                    }
                    if type_args.len() != tpl.type_params.len() {
                        return Err(go1_error(
                            cursor.file,
                            id_tok.span.clone(),
                            "E-TYPE-GENERIC-ARITY",
                            "type_check",
                            format!(
                                "generic type {} expects {} type arguments, found {}",
                                id_tok.text,
                                tpl.type_params.len(),
                                type_args.len()
                            ),
                        ));
                    }
                    for (arg, param) in type_args.iter().zip(&tpl.type_params) {
                        env.check_generic_constraint_with_templates(
                            arg,
                            &param.constraint,
                            Some(tpls),
                            cursor.file,
                            id_tok.span.clone(),
                        )?;
                    }
                    let mangled = format!(
                        "{}${}",
                        id_tok.text,
                        type_args
                            .iter()
                            .map(|t| env.display_name(t))
                            .collect::<Vec<_>>()
                            .join("$")
                    );
                    if let Some(existing) = env.instantiated_types.get(&mangled).cloned() {
                        return Ok(existing);
                    }
                    let mut saved = Vec::new();
                    for (param, arg) in tpl.type_params.iter().zip(&type_args) {
                        let prev = env.by_name.insert(param.name.clone(), arg.clone());
                        saved.push((param.name.clone(), prev));
                    }
                    let concrete = instantiate_generic_type_struct_with_templates(
                        &mangled,
                        tpl,
                        env,
                        Some(tpls),
                    );
                    for (pname, prev) in saved {
                        if let Some(p) = prev {
                            env.by_name.insert(pname, p);
                        } else {
                            env.by_name.remove(&pname);
                        }
                    }
                    let concrete = concrete?;
                    env.instantiated_types.insert(mangled, concrete.clone());
                    return Ok(concrete);
                }
            }
        }
        return resolve_type_name(id_tok, cursor.file, raw, by_name, state, env);
    }
    cursor.expect_type(env)
}

pub(super) fn resolve_type_name(
    tok: &Token<'_>,
    file: &str,
    raw: &[RawTypeDecl<'_>],
    by_name: &BTreeMap<&str, usize>,
    state: &mut [u8],
    env: &mut GoTypeEnv,
) -> Go1Result<GoType> {
    if let Some(ty) = env.lookup_type(tok.text) {
        return Ok(ty);
    }
    if let Some(&idx) = by_name.get(tok.text) {
        return resolve_one_type(idx, raw, by_name, state, env);
    }
    Err(go1_error(
        file,
        tok.span.clone(),
        "E-GO1-BIND",
        "bind",
        format!("unknown type {:?}", tok.text),
    ))
}

pub(crate) fn parse_go_array_len(tok: &Token<'_>, file: &str) -> Go1Result<u64> {
    let clean: String = tok.text.chars().filter(|&c| c != '_').collect();
    clean.parse::<u64>().map_err(|_| {
        go1_error(
            file,
            tok.span.clone(),
            "E-TYPE-ARRAY-LENGTH",
            "type_check",
            format!("invalid array length {:?}", tok.text),
        )
    })
}

pub(crate) fn align_up(offset: u64, align: u64) -> u64 {
    if align <= 1 {
        return offset;
    }
    let rem = offset % align;
    if rem == 0 {
        offset
    } else {
        offset + (align - rem)
    }
}

pub(super) struct RawFuncTokens<'a> {
    pub(super) file: &'a str,
    pub(super) file_bytes: &'a [u8],
    pub(super) all_tokens: &'a [Token<'a>],
}
