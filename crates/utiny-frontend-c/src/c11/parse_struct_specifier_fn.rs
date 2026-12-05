use super::*;

pub(super) fn parse_struct_specifier(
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
            format!("__anon_struct_{}", env.structs.len()),
            kw_span.clone(),
        ),
    };

    if !matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "{") {
        if let Some(&id) = env.struct_by_name.get(&tag_name) {
            return Ok(C11Type::Struct(id));
        }
        // Allow ISO C11 forward declaration (`struct Foo;` or `struct Foo *p;` / `typedef struct Foo *Bar;`)
        let is_forward_ref = matches!(
            tokens.get(*index),
            Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "*" || s == ";"
        );
        if is_forward_ref {
            let placeholder_ir = env.table.push_raw(TypeKind::Unit);
            let id = env.structs.len();
            env.structs.push(C11StructDef {
                name: tag_name.clone(),
                file: file.to_owned(),
                span: tag_span.clone(),
                fields: Vec::new(),
                size: 0,
                align: 0,
                has_flex_array: false,
                flex_member: None,
                ir_id: placeholder_ir,
                def_digest: "__incomplete__".to_owned(),
                complete: false,
            });
            env.struct_by_name.insert(tag_name, id);
            return Ok(C11Type::Struct(id));
        }
        return Err(c11_error(
            file,
            tag_span,
            "E-TYPE-STRUCT-FIELD",
            "type_check",
            format!("incomplete or recursive struct {tag_name}"),
        ));
    }
    *index += 1;

    // Pre-reserve an incomplete placeholder (or reuse an existing forward-declared incomplete placeholder)
    // so self-referential pointer fields (`struct Node *next`) and forward typedefs resolve cleanly.
    let reserved_id: Option<(usize, TypeId)> =
        if let Some(&existing_id) = env.struct_by_name.get(&tag_name) {
            if !env.structs[existing_id].complete {
                Some((existing_id, env.structs[existing_id].ir_id))
            } else {
                None
            }
        } else {
            let placeholder_ir = env.table.push_raw(TypeKind::Unit);
            let id = env.structs.len();
            env.structs.push(C11StructDef {
                name: tag_name.clone(),
                file: file.to_owned(),
                span: tag_span.clone(),
                fields: Vec::new(),
                size: 0,
                align: 0,
                has_flex_array: false,
                flex_member: None,
                ir_id: placeholder_ir,
                def_digest: "__incomplete__".to_owned(),
                complete: false,
            });
            env.struct_by_name.insert(tag_name.clone(), id);
            Some((id, placeholder_ir))
        };

    struct ParsedField {
        name: Option<String>,
        ty: C11Type,
        bf_width: Option<u32>,
        span: Range<usize>,
        is_flex: bool,
        is_anon: bool,
    }
    let mut parsed_fields: Vec<ParsedField> = Vec::new();
    let mut seen_names = BTreeSet::new();
    let mut saw_flex = false;
    while !matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "}")
    {
        if *index >= tokens.len() {
            return Err(c11_error(
                file,
                kw_span,
                "E-C11-SYNTAX",
                "parse",
                "unterminated struct definition",
            ));
        }
        if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Keyword(k), .. }) if matches!(k.as_str(), "_Static_assert" | "static_assert"))
        {
            parse_static_assert_decl(tokens, index, file, source_len, env)?;
            continue;
        }
        if saw_flex {
            return Err(c11_error(
                file,
                tokens[*index].span.clone(),
                "E-TYPE-FLEX-ARRAY",
                "type_check",
                "flexible array member must be the last member of a struct",
            ));
        }
        let field_start_span = tokens[*index].span.clone();
        let (fbase, fquals) =
            parse_type_specifier_with_quals(tokens, index, file, source_len, env)?;
        // ISO C11 §6.7.2.1p13: anonymous struct/union member `struct { ... };` / `union { ... };`
        if matches!(fbase, C11Type::Struct(_) | C11Type::Union(_))
            && matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == ";")
        {
            *index += 1;
            let anon_name = format!("__anon_member_{}", parsed_fields.len());
            parsed_fields.push(ParsedField {
                name: Some(anon_name),
                ty: fbase,
                bf_width: None,
                span: field_start_span,
                is_flex: false,
                is_anon: true,
            });
            continue;
        }
        if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == ":")
        {
            let colon_span = tokens[*index].span.clone();
            *index += 1;
            let width = parse_const_i128(tokens, index, file, source_len, env)?;
            if width < 0 {
                return Err(c11_error(
                    file,
                    colon_span,
                    "E-TYPE-BITFIELD",
                    "type_check",
                    "bit-field width cannot be negative",
                ));
            }
            expect_slice_sym(tokens, index, ";", file, source_len)?;
            parsed_fields.push(ParsedField {
                name: None,
                ty: fbase,
                bf_width: Some(width as u32),
                span: colon_span,
                is_flex: false,
                is_anon: false,
            });
            continue;
        }
        let (fbase_ptr, fptr_quals) = parse_pointer_stars(fbase, fquals, tokens, index, file, env)?;
        if matches!(
            (tokens.get(*index), tokens.get(*index + 1)),
            (
                Some(Token { kind: TokenKind::Symbol(a), .. }),
                Some(Token { kind: TokenKind::Symbol(b), .. })
            ) if a == "(" && b == "*"
        ) {
            let (fname, fty, _, fspan) =
                parse_declarator(fbase_ptr, fptr_quals, tokens, index, file, source_len, env)?;
            if !seen_names.insert(fname.clone()) {
                return Err(c11_error(
                    file,
                    fspan,
                    "E-TYPE-STRUCT-FIELD",
                    "type_check",
                    format!("duplicate struct member {fname}"),
                ));
            }
            expect_slice_sym(tokens, index, ";", file, source_len)?;
            parsed_fields.push(ParsedField {
                name: Some(fname),
                ty: fty,
                bf_width: None,
                span: fspan,
                is_flex: false,
                is_anon: false,
            });
            continue;
        }
        if fbase_ptr == C11Type::Void {
            return Err(c11_error(
                file,
                tokens[index.saturating_sub(1)].span.clone(),
                "E-TYPE-INCOMPLETE",
                "type_check",
                "struct member cannot have type void",
            ));
        }
        let (fname, fspan) = match tokens.get(*index) {
            Some(Token {
                kind: TokenKind::Ident(n),
                span,
            }) => {
                *index += 1;
                (n.clone(), span.clone())
            }
            _ => {
                return Err(c11_error(
                    file,
                    tokens
                        .get(*index)
                        .map(|t| t.span.clone())
                        .unwrap_or(source_len..source_len),
                    "E-C11-SYNTAX",
                    "parse",
                    "expected struct member name",
                ));
            }
        };
        if !seen_names.insert(fname.clone()) {
            return Err(c11_error(
                file,
                fspan,
                "E-TYPE-STRUCT-FIELD",
                "type_check",
                format!("duplicate struct member {fname}"),
            ));
        }
        if matches!(
            (tokens.get(*index), tokens.get(*index + 1)),
            (
                Some(Token { kind: TokenKind::Symbol(a), .. }),
                Some(Token { kind: TokenKind::Symbol(b), .. })
            ) if a == "[" && b == "]"
        ) {
            *index += 2;
            expect_slice_sym(tokens, index, ";", file, source_len)?;
            if parsed_fields.iter().all(|f| f.name.is_none()) {
                return Err(c11_error(
                    file,
                    fspan,
                    "E-TYPE-FLEX-ARRAY",
                    "type_check",
                    "flexible array member cannot be the sole member of a struct",
                ));
            }
            saw_flex = true;
            parsed_fields.push(ParsedField {
                name: Some(fname),
                ty: fbase_ptr,
                bf_width: None,
                span: fspan,
                is_flex: true,
                is_anon: false,
            });
            continue;
        }
        if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == ":")
        {
            *index += 1;
            let width = parse_const_i128(tokens, index, file, source_len, env)?;
            if width <= 0 {
                return Err(c11_error(
                    file,
                    fspan,
                    "E-TYPE-BITFIELD",
                    "type_check",
                    "named bit-field width must be positive",
                ));
            }
            expect_slice_sym(tokens, index, ";", file, source_len)?;
            parsed_fields.push(ParsedField {
                name: Some(fname),
                ty: fbase_ptr,
                bf_width: Some(width as u32),
                span: fspan,
                is_flex: false,
                is_anon: false,
            });
            continue;
        }
        let fty = parse_array_suffixes(fbase_ptr, tokens, index, file, source_len, env)?;
        if matches!(fty, C11Type::Struct(id) if env.structs[id].has_flex_array) {
            return Err(c11_error(
                file,
                fspan,
                "E-TYPE-FLEX-ARRAY",
                "type_check",
                "struct with flexible array member cannot be nested by value",
            ));
        }
        expect_slice_sym(tokens, index, ";", file, source_len)?;
        parsed_fields.push(ParsedField {
            name: Some(fname),
            ty: fty,
            bf_width: None,
            span: fspan,
            is_flex: false,
            is_anon: false,
        });
    }
    *index += 1;

    if parsed_fields.is_empty() {
        return Err(c11_error(
            file,
            tag_span,
            "E-TYPE-EMPTY-STRUCT",
            "type_check",
            "C11 does not permit an empty struct",
        ));
    }

    let mut offset = 0_u64;
    let mut max_align = 1_u64;
    let mut active_bf: Option<(u64, u8, u32)> = None;
    let mut fields = Vec::new();
    let mut ir_fields = Vec::new();
    let mut flex_member: Option<(String, C11Type, u64)> = None;

    for ParsedField {
        name: opt_name,
        ty: fty,
        bf_width: opt_bf_width,
        span: fspan,
        is_flex,
        is_anon,
    } in parsed_fields
    {
        if is_flex {
            active_bf = None;
            let fa = env.size_and_align(&fty).map_or(1, |(_, a)| a);
            let flex_off = align_up(offset, fa);
            max_align = max_align.max(fa);
            if let Some(fname) = opt_name {
                flex_member = Some((fname, fty, flex_off));
            }
            continue;
        }
        if let Some(bf_width) = opt_bf_width {
            if !fty.is_integer() {
                return Err(c11_error(
                    file,
                    fspan,
                    "E-TYPE-BITFIELD",
                    "type_check",
                    "bit-field must have an integer or _Bool type",
                ));
            }
            let (unit_bytes_u64, unit_align) = env.size_and_align(&fty).expect("int size");
            let unit_bytes = unit_bytes_u64 as u8;
            let unit_bits = u32::from(unit_bytes) * 8;
            if bf_width > unit_bits {
                return Err(c11_error(
                    file,
                    fspan,
                    "E-TYPE-BITFIELD",
                    "type_check",
                    format!("bit-field width {bf_width} exceeds type width {unit_bits}"),
                ));
            }
            if bf_width == 0 {
                active_bf = None;
                offset = align_up(offset, unit_align);
                max_align = max_align.max(unit_align);
                continue;
            }
            max_align = max_align.max(unit_align);
            let (unit_offset, bit_offset) = match active_bf {
                Some((uoff, ubytes, used))
                    if ubytes == unit_bytes && used + bf_width <= unit_bits =>
                {
                    active_bf = Some((uoff, ubytes, used + bf_width));
                    (uoff, used)
                }
                _ => {
                    offset = align_up(offset, unit_align);
                    let uoff = offset;
                    offset += unit_bytes_u64;
                    active_bf = Some((uoff, unit_bytes, bf_width));
                    (uoff, 0)
                }
            };
            if let Some(name) = opt_name {
                let signed = fty != C11Type::Bool && fty.int_info(env).is_some_and(|(_, s)| s);
                let bf_spec = BitFieldSpec {
                    bit_offset,
                    bit_width: bf_width,
                    storage_unit_offset: unit_offset,
                    storage_unit_bytes: unit_bytes,
                    signed,
                };
                let ir_ty = env.intern_ir(&fty);
                ir_fields.push(StructFieldDef {
                    name: name.clone(),
                    ty: ir_ty,
                    byte_offset: unit_offset,
                    bitfield: Some(bf_spec),
                    embedded: false,
                });
                fields.push(C11Field {
                    name,
                    ty: fty,
                    byte_offset: unit_offset,
                    bitfield: Some(bf_spec),
                    is_anonymous: false,
                });
            }
            continue;
        }
        active_bf = None;
        let (fsize, falign) = env.size_and_align(&fty).ok_or_else(|| {
            let code = if matches!(fty, C11Type::Struct(id) if !env.structs[id].complete) {
                "E-TYPE-STRUCT-FIELD"
            } else {
                "E-TYPE-INCOMPLETE"
            };
            c11_error(
                file,
                fspan.clone(),
                code,
                "type_check",
                "struct member has incomplete or recursive type",
            )
        })?;
        offset = align_up(offset, falign);
        let byte_offset = offset;
        offset = offset.checked_add(fsize).ok_or_else(|| {
            c11_error(
                file,
                fspan,
                "E-IR-AGGREGATE-SIZE",
                "type_check",
                "struct size overflow",
            )
        })?;
        max_align = max_align.max(falign);
        let name = opt_name.expect("regular field has name");
        let ir_ty = env.intern_ir(&fty);
        ir_fields.push(StructFieldDef {
            name: name.clone(),
            ty: ir_ty,
            byte_offset,
            bitfield: None,
            embedded: false,
        });
        fields.push(C11Field {
            name,
            ty: fty,
            byte_offset,
            bitfield: None,
            is_anonymous: is_anon,
        });
    }

    let size = align_up(offset, max_align);
    if size > MAX_BY_VALUE_AGGREGATE_BYTES {
        return Err(c11_error(
            file,
            tag_span,
            "E-IR-AGGREGATE-SIZE",
            "type_check",
            "struct exceeds 64 KiB by-value aggregate limit",
        ));
    }
    let def_digest = digest_bytes(
        format!("c11.struct:{tag_name}:{ir_fields:?}:{size}:{max_align}:{saw_flex}").as_bytes(),
    );

    if let Some((id, placeholder_ir)) = reserved_id {
        env.table.set_entry(
            placeholder_ir,
            TypeKind::Struct {
                nominal_id: NominalId {
                    profile: C11_PROFILE.to_owned(),
                    file: file.to_owned(),
                    name: tag_name.clone(),
                    def_digest: def_digest.clone(),
                },
                fields: ir_fields,
                size,
                align: max_align,
                has_flex_array: saw_flex,
            },
        );
        env.structs[id] = C11StructDef {
            name: tag_name,
            file: file.to_owned(),
            span: tag_span,
            fields,
            size,
            align: max_align,
            has_flex_array: saw_flex,
            flex_member,
            ir_id: placeholder_ir,
            def_digest,
            complete: true,
        };
        return Ok(C11Type::Struct(id));
    }

    if let Some(&existing_id) = env.struct_by_name.get(&tag_name) {
        if env.structs[existing_id].def_digest == def_digest {
            return Ok(C11Type::Struct(existing_id));
        }
        return Err(c11_error(
            file,
            tag_span,
            "E-TYPE-STRUCT-FIELD",
            "type_check",
            format!("conflicting redefinition of struct {tag_name}"),
        ));
    }

    let ir_id = env.table.intern(TypeKind::Struct {
        nominal_id: NominalId {
            profile: C11_PROFILE.to_owned(),
            file: file.to_owned(),
            name: tag_name.clone(),
            def_digest: def_digest.clone(),
        },
        fields: ir_fields,
        size,
        align: max_align,
        has_flex_array: saw_flex,
    });
    let id = env.structs.len();
    env.structs.push(C11StructDef {
        name: tag_name.clone(),
        file: file.to_owned(),
        span: tag_span,
        fields,
        size,
        align: max_align,
        has_flex_array: saw_flex,
        flex_member,
        ir_id,
        def_digest,
        complete: true,
    });
    env.struct_by_name.insert(tag_name, id);
    Ok(C11Type::Struct(id))
}
