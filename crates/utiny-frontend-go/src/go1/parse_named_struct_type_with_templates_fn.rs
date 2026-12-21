use super::*;

#[allow(clippy::too_many_arguments)]
pub(super) fn parse_named_struct_type_with_templates(
    cursor: &mut Cursor<'_>,
    name: &str,
    file: &str,
    span: Range<usize>,
    raw: &[RawTypeDecl<'_>],
    by_name: &BTreeMap<&str, usize>,
    state: &mut [u8],
    env: &mut GoTypeEnv,
    templates: Option<&GenericTemplates<'_>>,
) -> Go1Result<GoType> {
    cursor.expect("struct")?;
    cursor.expect("{")?;
    // Reserve placeholder struct entry so self-referential pointer fields `next *Node` resolve cleanly
    let placeholder_ir = env.table.push_raw(TypeKind::Unit);
    let sid = env.structs.len();
    env.structs.push(GoStructDef {
        name: name.to_owned(),
        file: file.to_owned(),
        span: span.clone(),
        fields: Vec::new(),
        size: 0,
        align: 1,
        ir_id: placeholder_ir,
        def_digest: "__in_progress__".to_owned(),
    });
    let prev_binding = env.by_name.insert(name.to_owned(), GoType::Struct(sid));
    let mut fields = Vec::new();
    let mut ir_fields = Vec::new();
    let mut seen = BTreeSet::new();
    let mut offset = 0_u64;
    let mut max_align = 1_u64;

    while !cursor.consume("}") {
        if cursor.consume(";") {
            continue;
        }
        // Check embedded field: single type identifier followed by `;` or `}`
        let slice = cursor.tokens.as_slice();
        let is_embedded = match slice {
            [first, next, ..] if is_identifier(first.text) && matches!(next.text, ";" | "}") => {
                true
            }
            [first] if is_identifier(first.text) => true,
            _ => false,
        };
        if is_embedded {
            let emb_tok = cursor.expect_identifier()?;
            let emb_ty = resolve_type_name(emb_tok, file, raw, by_name, state, env)?;
            if matches!(emb_ty, GoType::Struct(id) if id == sid) {
                return Err(go1_error(
                    file,
                    emb_tok.span.clone(),
                    "E-TYPE-STRUCT-FIELD",
                    "type_check",
                    format!("invalid recursive type {:?}", name),
                ));
            }
            let emb_field_name = strip_pkg_mangle_prefix(emb_tok.text).to_owned();
            if !seen.insert(emb_field_name.clone()) {
                return Err(go1_error(
                    file,
                    emb_tok.span.clone(),
                    "E-TYPE-STRUCT-FIELD",
                    "type_check",
                    format!("duplicate embedded field {:?}", emb_field_name),
                ));
            }
            let (fsize, falign) = env.size_and_align(&emb_ty).unwrap_or((0, 1));
            offset = align_up(offset, falign);
            let byte_offset = offset;
            offset += fsize;
            max_align = max_align.max(falign);
            let fir = env.intern_ir(&emb_ty);
            ir_fields.push(StructFieldDef {
                name: emb_field_name.clone(),
                ty: fir,
                byte_offset,
                bitfield: None,
                embedded: true,
            });
            fields.push(GoStructField {
                name: emb_field_name,
                ty: emb_ty,
                embedded: true,
                byte_offset,
            });
            let _ = cursor.consume(";");
            continue;
        }

        let mut names = vec![cursor.expect_identifier()?];
        while cursor.consume(",") {
            names.push(cursor.expect_identifier()?);
        }
        let fty =
            parse_type_with_resolver_and_templates(cursor, raw, by_name, state, env, templates)?;
        // Reject direct by-value self-recursion `type S struct { x S }` while permitting `x *S` / `[]S`
        if matches!(fty, GoType::Struct(id) if id == sid) {
            return Err(go1_error(
                file,
                names[0].span.clone(),
                "E-TYPE-STRUCT-FIELD",
                "type_check",
                format!("invalid recursive type {:?}", name),
            ));
        }
        let (fsize, falign) = env.size_and_align(&fty).unwrap_or((0, 1));
        let fir = env.intern_ir(&fty);
        for ftok in names {
            if !seen.insert(ftok.text.to_owned()) {
                return Err(go1_error(
                    file,
                    ftok.span.clone(),
                    "E-TYPE-STRUCT-FIELD",
                    "type_check",
                    format!("duplicate struct field {:?}", ftok.text),
                ));
            }
            offset = align_up(offset, falign);
            let byte_offset = offset;
            offset += fsize;
            max_align = max_align.max(falign);
            ir_fields.push(StructFieldDef {
                name: ftok.text.to_owned(),
                ty: fir,
                byte_offset,
                bitfield: None,
                embedded: false,
            });
            fields.push(GoStructField {
                name: ftok.text.to_owned(),
                ty: fty.clone(),
                embedded: false,
                byte_offset,
            });
        }
        let _ = cursor.consume(";");
    }

    let size = if fields.is_empty() {
        0
    } else {
        align_up(offset, max_align)
    };
    if size > MAX_BY_VALUE_AGGREGATE_BYTES {
        let mut diag = go1_error(
            file,
            span,
            "E-IR-AGGREGATE-SIZE",
            "type_check",
            "struct exceeds the 16 MiB by-value aggregate limit",
        );
        diag.help = Box::new(vec![
            utiny_ir::v2::types::OVERSIZE_AGGREGATE_HELP.to_owned(),
        ]);
        return Err(diag);
    }
    let def_digest =
        digest_bytes(format!("go1.struct:{name}:{ir_fields:?}:{size}:{max_align}").as_bytes());
    env.table.set_entry(
        placeholder_ir,
        TypeKind::Struct {
            nominal_id: NominalId {
                profile: GO1_PROFILE.to_owned(),
                file: file.to_owned(),
                name: name.to_owned(),
                def_digest: def_digest.clone(),
            },
            fields: ir_fields,
            size,
            align: max_align,
            has_flex_array: false,
            flex_member: None,
        },
    );
    env.structs[sid] = GoStructDef {
        name: name.to_owned(),
        file: file.to_owned(),
        span,
        fields,
        size,
        align: max_align,
        ir_id: placeholder_ir,
        def_digest,
    };
    if let Some(prev) = prev_binding {
        if name.starts_with("__anon_struct_") {
            env.by_name.insert(name.to_owned(), prev);
        }
    } else if name.starts_with("__anon_struct_") {
        env.by_name.remove(name);
    }
    Ok(GoType::Struct(sid))
}

pub(super) fn parse_type_with_resolver(
    cursor: &mut Cursor<'_>,
    raw: &[RawTypeDecl<'_>],
    by_name: &BTreeMap<&str, usize>,
    state: &mut [u8],
    env: &mut GoTypeEnv,
) -> Go1Result<GoType> {
    parse_type_with_resolver_and_templates(cursor, raw, by_name, state, env, None)
}
