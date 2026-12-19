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
    // GNU attributes may sit between the keyword and the tag (mirrors the
    // struct specifier rule); facts merge with the trailing capture below.
    let mut facts = capture_type_attr_facts(tokens, index, file, source_len, env)?;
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
            let next_is_ident = matches!(
                tokens.get(*index),
                Some(Token {
                    kind: TokenKind::Ident(_),
                    ..
                })
            );
            // Pointer (`union Tag *p`), extern interface, declarator and typeof
            // `)` positions all reference the union before its body; the
            // declaration site decides storage vs interface (hrtimer.h:172
            // DECLARE_PER_CPU family; mirrors the struct tag rule).
            let next_is_ref = matches!(
                tokens.get(*index),
                Some(Token { kind: TokenKind::Symbol(s), .. })
                    if s == "*" || s == ";" || s == ")"
            ) || next_is_ident;
            if next_is_ref {
                // C11 6.7.2.3: `typedef union Tag Alias;` forwards the union
                // tag so the alias resolves before the definition appears.
                let placeholder_ir = incomplete_record_ir_fn::opaque_union(&tag_name, file, env);
                let id = env.unions.len();
                env.unions.push(C11UnionDef {
                    name: tag_name.clone(),
                    fields: Vec::new(),
                    anon_flags: Vec::new(),
                    size: 0,
                    align: 1,
                    ir_id: placeholder_ir,
                    def_digest: "__incomplete__".to_owned(),
                    transparent: false,
                });
                env.union_by_name.insert(tag_name, id);
                return Ok(C11Type::Union(id));
            }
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
        let base_fn_type = env.specifier_is_fn_type; // W9M-4b, restored at the declarator
        // Member-position GNU attributes feed this member's placement facts
        // (`int x __attribute__((packed));`); nested-record trailing
        // attributes are consumed by the nested specifier itself.
        let mut ffacts = capture_field_align(tokens, index, file, source_len, env)?;
        // ISO C11 §6.7.2.1: an unnamed bit-field as a direct union member
        // (`__u64 :64;` in `__bpf_md_ptr`, include/uapi/linux/bpf.h:6419).
        // It is padding only: gcc/clang keep union size/align driven by the
        // named members alone (measured on x86_64: `union { char c;
        // long long :7; }` is size 1, align 1), so it contributes no field.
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
            let Some((unit_bytes, _)) = env.size_and_align(&fbase) else {
                return Err(c11_error(
                    file,
                    fstart,
                    "E-TYPE-INCOMPLETE",
                    "type_check",
                    "union member has incomplete type",
                ));
            };
            if !fbase.is_integer() {
                return Err(c11_error(
                    file,
                    fstart,
                    "E-TYPE-BITFIELD",
                    "type_check",
                    "bit-field must have an integer or _Bool type",
                ));
            }
            let unit_bits = u32::from(unit_bytes as u8) * 8;
            if width > i128::from(unit_bits) {
                return Err(c11_error(
                    file,
                    colon_span,
                    "E-TYPE-BITFIELD",
                    "type_check",
                    format!("bit-field width {width} exceeds type width {unit_bits}"),
                ));
            }
            expect_slice_sym(tokens, index, ";", file, source_len)?;
            continue;
        }
        let (fname, fty, fspan, is_anon, ffacts) = if matches!(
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
                ffacts,
            )
        } else {
            env.specifier_is_fn_type = base_fn_type;
            let (fname, fty, _, fspan) =
                parse_declarator(fbase, fquals, tokens, index, file, source_len, env)?;
            if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == ":")
            {
                // A named bit-field as a direct union member has no union-IR
                // semantics yet; report it instead of derailing the parse.
                return Err(c11_error(
                    file,
                    fspan,
                    "E-TYPE-BITFIELD",
                    "type_check",
                    "named bit-field as a direct union member is not supported",
                ));
            }
            ffacts.merge(capture_field_align(tokens, index, file, source_len, env)?);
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
            (fname, fty, fspan, false, ffacts)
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
        let fal = if ffacts.packed {
            ffacts.aligned.unwrap_or(1)
        } else {
            fal
        };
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
    // `} __attribute__((packed))` / `aligned(N)` trailing the union body:
    // packed drops the alignment to 1, aligned(N) raises it (clang rules).
    facts.merge(capture_type_attr_facts(
        tokens, index, file, source_len, env,
    )?);
    let union_align = if facts.packed { 1 } else { max_align };
    let union_align = union_align.max(facts.aligned.unwrap_or(1));
    if fields.is_empty() && env.mode != CStandardMode::C11Native {
        return Err(c11_error(
            file,
            tag_span,
            "E-TYPE-EMPTY-STRUCT",
            "type_check",
            "C11 does not permit an empty union",
        ));
    }
    // GNU extension (c11-native): an empty union is a complete record with
    // size 0 and alignment 1 (CONFIG-off member lists, mm/slab.h
    // slabobj_ext), mirroring the empty-struct rule in
    // parse_struct_specifier_fn/layout.rs. The IR side represents it
    // like an empty struct; visit_aggregate no longer demands
    // non-empty unions.
    let size = align_up(max_size, union_align);
    if size > MAX_BY_VALUE_AGGREGATE_BYTES {
        let mut diag = c11_error(
            file,
            tag_span,
            "E-IR-AGGREGATE-SIZE",
            "type_check",
            "union exceeds the 16 MiB by-value aggregate limit",
        );
        diag.help = Box::new(vec![
            utiny_ir::v2::types::OVERSIZE_AGGREGATE_HELP.to_owned(),
        ]);
        return Err(diag);
    }
    let def_digest =
        digest_bytes(format!("c11.union:{tag_name}:{ir_fields:?}:{size}:{union_align}").as_bytes());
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
        align: union_align,
    });
    let id = match env.union_by_name.get(&tag_name) {
        // Reuse the slot of a forwarded incomplete union so earlier
        // `typedef union Tag Alias;` aliases keep pointing at the real
        // definition once it arrives.
        Some(&existing) if env.unions[existing].def_digest == "__incomplete__" => existing,
        _ => env.unions.len(),
    };
    if id == env.unions.len() {
        env.unions.push(C11UnionDef {
            name: tag_name.clone(),
            fields,
            anon_flags,
            size,
            align: union_align,
            ir_id,
            def_digest,
            transparent: facts.transparent_union,
        });
    } else {
        env.unions[id] = C11UnionDef {
            name: tag_name.clone(),
            fields,
            anon_flags,
            size,
            align: union_align,
            ir_id,
            def_digest,
            transparent: facts.transparent_union,
        };
    }
    env.union_by_name.insert(tag_name, id);
    Ok(C11Type::Union(id))
}
