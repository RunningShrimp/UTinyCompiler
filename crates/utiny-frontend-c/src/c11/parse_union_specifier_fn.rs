use super::*;

pub(super) fn parse_union_specifier(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<C11Type> {
    let kw_span = tokens[*index].span.clone();
    *index += 1;
    let (tag_name, tag_span) = match tokens.get(*index) {
        Some(Token {
            kind: TokenKind::Ident(n),
            span,
        }) => {
            *index += 1;
            (n.clone(), span.clone())
        }
        _ => (
            format!("__anon_union_{}", env.unions.len()),
            kw_span.clone(),
        ),
    };
    if !matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "{") {
        let Some(&id) = env.union_by_name.get(&tag_name) else {
            return Err(c11_error(
                file,
                tag_span,
                "E-TYPE-INCOMPLETE",
                "type_check",
                format!("unknown union {tag_name}"),
            ));
        };
        return Ok(C11Type::Union(id));
    }
    *index += 1;

    let mut fields = Vec::new();
    let mut anon_flags = Vec::new();
    let mut ir_fields = Vec::new();
    let mut seen = BTreeSet::new();
    let mut max_size = 0_u64;
    let mut max_align = 1_u64;
    while !matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "}")
    {
        if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Keyword(k), .. }) if matches!(k.as_str(), "_Static_assert" | "static_assert"))
        {
            parse_static_assert_decl(tokens, index, file, source_len, env)?;
            continue;
        }
        let fstart = tokens[*index].span.clone();
        let (fbase, fquals) =
            parse_type_specifier_with_quals(tokens, index, file, source_len, env)?;
        let (fname, fty, fspan, is_anon) = if matches!(
            fbase,
            C11Type::Struct(_) | C11Type::Union(_)
        ) && matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == ";")
        {
            *index += 1;
            (
                format!("__anon_member_{}", fields.len()),
                fbase,
                fstart,
                true,
            )
        } else {
            let (fname, fty, _, fspan) =
                parse_declarator(fbase, fquals, tokens, index, file, source_len, env)?;
            expect_slice_sym(tokens, index, ";", file, source_len)?;
            if !seen.insert(fname.clone()) {
                return Err(c11_error(
                    file,
                    fspan,
                    "E-TYPE-STRUCT-FIELD",
                    "type_check",
                    format!("duplicate union member {fname}"),
                ));
            }
            (fname, fty, fspan, false)
        };
        let (fsz, fal) = env.size_and_align(&fty).ok_or_else(|| {
            c11_error(
                file,
                fspan,
                "E-TYPE-INCOMPLETE",
                "type_check",
                "union member has incomplete type",
            )
        })?;
        max_size = max_size.max(fsz);
        max_align = max_align.max(fal);
        let fir = env.intern_ir(&fty);
        ir_fields.push(UnionFieldDef {
            name: fname.clone(),
            ty: fir,
        });
        fields.push((fname, fty));
        anon_flags.push(is_anon);
    }
    *index += 1;
    if fields.is_empty() {
        return Err(c11_error(
            file,
            tag_span,
            "E-TYPE-EMPTY-STRUCT",
            "type_check",
            "C11 does not permit an empty union",
        ));
    }
    let size = align_up(max_size, max_align);
    if size > MAX_BY_VALUE_AGGREGATE_BYTES {
        return Err(c11_error(
            file,
            tag_span,
            "E-IR-AGGREGATE-SIZE",
            "type_check",
            "union exceeds 64 KiB by-value aggregate limit",
        ));
    }
    let def_digest =
        digest_bytes(format!("c11.union:{tag_name}:{ir_fields:?}:{size}:{max_align}").as_bytes());
    if let Some(&existing) = env.union_by_name.get(&tag_name) {
        if env.unions[existing].def_digest == def_digest {
            return Ok(C11Type::Union(existing));
        }
    }
    let ir_id = env.table.intern(TypeKind::Union {
        nominal_id: NominalId {
            profile: C11_PROFILE.to_owned(),
            file: file.to_owned(),
            name: tag_name.clone(),
            def_digest: def_digest.clone(),
        },
        fields: ir_fields,
        size,
        align: max_align,
    });
    let id = env.unions.len();
    env.unions.push(C11UnionDef {
        name: tag_name.clone(),
        fields,
        anon_flags,
        size,
        align: max_align,
        ir_id,
        def_digest,
    });
    env.union_by_name.insert(tag_name, id);
    Ok(C11Type::Union(id))
}
