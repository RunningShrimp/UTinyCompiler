use super::*;

pub(super) fn capture_type_until<'a>(cursor: &mut Cursor<'a>, stops: &[&str]) -> &'a [Token<'a>] {
    let start = cursor.tokens.as_slice();
    let mut depth = 0_usize;
    let mut consumed = 0_usize;
    while let Some(tok) = cursor.peek() {
        if depth == 0 && stops.contains(&tok.text) {
            break;
        }
        match tok.text {
            "(" | "[" | "{" => depth += 1,
            ")" | "]" | "}" => depth = depth.saturating_sub(1),
            _ => {}
        }
        cursor.tokens.next();
        consumed += 1;
    }
    &start[..consumed]
}

#[allow(dead_code)]
pub(crate) fn instantiate_generic_type_struct(
    name: &str,
    tpl: &GenericTypeTemplate<'_>,
    env: &mut GoTypeEnv,
) -> Go1Result<GoType> {
    instantiate_generic_type_struct_with_templates(name, tpl, env, None)
}

pub(crate) fn instantiate_generic_type_struct_with_templates(
    name: &str,
    tpl: &GenericTypeTemplate<'_>,
    env: &mut GoTypeEnv,
    templates: Option<&GenericTemplates<'_>>,
) -> Go1Result<GoType> {
    let empty_raw: [RawTypeDecl<'_>; 0] = [];
    let empty_by = BTreeMap::new();
    let mut empty_state = Vec::new();
    let end = tpl.rhs_tokens.last().map_or(tpl.span.end, |t| t.span.end);
    let mut cursor = Cursor::new(tpl.rhs_tokens, tpl.file, end);
    if !tpl.is_alias && cursor.peek().is_some_and(|t| t.text == "struct") {
        parse_named_struct_type_with_templates(
            &mut cursor,
            name,
            tpl.file,
            tpl.span.clone(),
            &empty_raw,
            &empty_by,
            &mut empty_state,
            env,
            templates,
        )
    } else if !tpl.is_alias && cursor.peek().is_some_and(|t| t.text == "interface") {
        parse_interface_type(
            &mut cursor,
            Some(name),
            tpl.file,
            &empty_raw,
            &empty_by,
            &mut empty_state,
            env,
        )
    } else {
        let underlying = parse_type_with_resolver_and_templates(
            &mut cursor,
            &empty_raw,
            &empty_by,
            &mut empty_state,
            env,
            templates,
        )?;
        if tpl.is_alias {
            Ok(underlying)
        } else {
            let under_ir = env.intern_ir(&underlying);
            let def_digest = digest_bytes(format!("go1.named:{name}:{}", under_ir.0).as_bytes());
            let ir_id = env.table.intern(TypeKind::Named {
                nominal_id: NominalId {
                    profile: GO1_PROFILE.to_owned(),
                    file: tpl.file.to_owned(),
                    name: name.to_owned(),
                    def_digest: def_digest.clone(),
                },
                underlying: under_ir,
            });
            let nid = env.named.len();
            env.named.push(GoNamedDef {
                name: name.to_owned(),
                file: tpl.file.to_owned(),
                span: tpl.span.clone(),
                underlying,
                ir_id,
                def_digest,
            });
            Ok(GoType::Named(nid))
        }
    }
}

pub(super) fn capture_type_expr_tokens<'a>(cursor: &mut Cursor<'a>) -> Go1Result<&'a [Token<'a>]> {
    let start_slice = cursor.tokens.as_slice();
    let mut depth = 0_usize;
    let mut consumed = 0_usize;
    while let Some(tok) = cursor.peek() {
        if depth == 0 && tok.text == ";" {
            break;
        }
        match tok.text {
            "{" | "[" | "(" => depth += 1,
            "}" | "]" | ")" => {
                depth = depth.saturating_sub(1);
                cursor.tokens.next();
                consumed += 1;
                if depth == 0 && tok.text == "}" {
                    break;
                }
                continue;
            }
            _ => {}
        }
        cursor.tokens.next();
        consumed += 1;
    }
    if consumed == 0 {
        return Err(cursor.error("expected type expression"));
    }
    Ok(&start_slice[..consumed])
}

pub(super) fn resolve_one_type(
    idx: usize,
    raw: &[RawTypeDecl<'_>],
    by_name: &BTreeMap<&str, usize>,
    state: &mut [u8],
    env: &mut GoTypeEnv,
) -> Go1Result<GoType> {
    let decl = &raw[idx];
    if state[idx] == 2 {
        return Ok(env.by_name[decl.name.text].clone());
    }
    if state[idx] == 1 {
        return Err(go1_error(
            decl.file,
            decl.name.span.clone(),
            "E-TYPE-STRUCT-FIELD",
            "type_check",
            format!("invalid recursive type {:?}", decl.name.text),
        ));
    }
    state[idx] = 1;
    let end = decl
        .rhs_tokens
        .last()
        .map_or(decl.name.span.end, |t| t.span.end);
    let mut cursor = Cursor::new(decl.rhs_tokens, decl.file, end);
    let resolved = if !decl.is_alias && cursor.peek().is_some_and(|t| t.text == "struct") {
        parse_named_struct_type(
            &mut cursor,
            decl.name.text,
            decl.file,
            decl.name.span.clone(),
            raw,
            by_name,
            state,
            env,
        )?
    } else if !decl.is_alias && cursor.peek().is_some_and(|t| t.text == "interface") {
        parse_interface_type(
            &mut cursor,
            Some(decl.name.text),
            decl.file,
            raw,
            by_name,
            state,
            env,
        )?
    } else {
        let underlying = parse_type_with_resolver(&mut cursor, raw, by_name, state, env)?;
        if decl.is_alias {
            underlying
        } else {
            let under_ir = env.intern_ir(&underlying);
            let def_digest =
                digest_bytes(format!("go1.named:{}:{}", decl.name.text, under_ir.0).as_bytes());
            let ir_id = env.table.intern(TypeKind::Named {
                nominal_id: NominalId {
                    profile: GO1_PROFILE.to_owned(),
                    file: decl.file.to_owned(),
                    name: decl.name.text.to_owned(),
                    def_digest: def_digest.clone(),
                },
                underlying: under_ir,
            });
            let nid = env.named.len();
            env.named.push(GoNamedDef {
                name: decl.name.text.to_owned(),
                file: decl.file.to_owned(),
                span: decl.name.span.clone(),
                underlying,
                ir_id,
                def_digest,
            });
            GoType::Named(nid)
        }
    };
    state[idx] = 2;
    env.by_name
        .insert(decl.name.text.to_owned(), resolved.clone());
    Ok(resolved)
}

pub(super) fn strip_pkg_mangle_prefix(name: &str) -> &str {
    // nested let-chains (stable in 1.88) are avoided so the rust:1.85 container
    // gate can compile this file; logic is identical to a chained form.
    if let Some(rest) = name.strip_prefix("__utpkg") {
        if let Some(pos) = rest.find('_') {
            if pos > 0 && rest[..pos].bytes().all(|b| b.is_ascii_digit()) {
                return &rest[pos + 1..];
            }
        }
    }
    name
}

#[allow(clippy::too_many_arguments)]
pub(super) fn parse_named_struct_type(
    cursor: &mut Cursor<'_>,
    name: &str,
    file: &str,
    span: Range<usize>,
    raw: &[RawTypeDecl<'_>],
    by_name: &BTreeMap<&str, usize>,
    state: &mut [u8],
    env: &mut GoTypeEnv,
) -> Go1Result<GoType> {
    parse_named_struct_type_with_templates(cursor, name, file, span, raw, by_name, state, env, None)
}
