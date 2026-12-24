use super::*;

pub(super) fn parse_enum_specifier(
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
        _ => (format!("__anon_enum_{}", env.enums.len()), kw_span.clone()),
    };

    // ISO C23 §6.7.2.2: optional fixed underlying type `enum Tag : uint8_t { ... }`
    let explicit_underlying = if env.mode.is_c23()
        && matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == ":")
    {
        *index += 1;
        let (ut, _) = parse_type_specifier_with_quals(tokens, index, file, source_len, env)?;
        if !ut.is_integer() || matches!(ut, C11Type::Enum(_)) {
            return Err(c11_error(
                file,
                tag_span.clone(),
                "E-TYPE-ENUM",
                "type_check",
                "enum underlying type must be an integer type",
            ));
        }
        Some(ut)
    } else {
        None
    };

    if !matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "{") {
        let Some(&id) = env.enum_by_name.get(&tag_name) else {
            // GNU/C23 tag forward reference (`enum Tag;` or a prototype
            // use before the body — linux/syscalls.h:74): register an
            // incomplete enum so later uses resolve; the body definition
            // supersedes the mapping.
            if !(env.mode.is_c23() || env.mode == CStandardMode::C11Native) {
                return Err(c11_error(
                    file,
                    tag_span,
                    "E-TYPE-ENUM",
                    "type_check",
                    format!("unknown enum {tag_name}"),
                ));
            }
            let int_ir = env.intern_ir(&C11Type::Int);
            let def_digest = digest_bytes(format!("c11.enum:{tag_name}:incomplete").as_bytes());
            let ir_id = env.table.intern(TypeKind::Enum {
                nominal_id: NominalId {
                    profile: C11_PROFILE.to_owned(),
                    file: file.to_owned(),
                    name: tag_name.clone(),
                    def_digest,
                },
                underlying: int_ir,
                variants: Vec::new(),
            });
            let id = env.enums.len();
            env.enums.push(C11EnumDef {
                name: tag_name.clone(),
                underlying: C11Type::Int,
                variants: Vec::new(),
                ir_id,
            });
            env.enum_by_name.insert(tag_name.clone(), id);
            return Ok(C11Type::Enum(id));
        };
        return Ok(C11Type::Enum(id));
    }
    *index += 1;

    let local_scope = env.parsing_local_decl && !env.local_enum_scopes.is_empty();
    let mut variants = Vec::new();
    let mut next_val: i128 = 0;
    let mut min_val: i128 = 0;
    let mut max_val: i128 = 0;
    while !matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "}")
    {
        let (vname, vspan) = match tokens.get(*index) {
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
                    kw_span,
                    "E-C11-SYNTAX",
                    "parse",
                    "expected enumerator identifier",
                ));
            }
        };
        reject_reserved_init_name(file, &vname, vspan.clone())?;
        if !env.parsing_local_decl && env.lookup_enum_const(&vname).is_some() {
            return Err(c11_error(
                file,
                vspan,
                "E-TYPE-ENUM",
                "type_check",
                format!("duplicate enumerator {vname}"),
            ));
        }
        let val = if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "=")
        {
            *index += 1;
            parse_const_i128(tokens, index, file, source_len, env)?
        } else {
            next_val
        };
        if variants.is_empty() {
            min_val = val;
            max_val = val;
        } else {
            min_val = min_val.min(val);
            max_val = max_val.max(val);
        }
        variants.push((vname.clone(), val));
        if local_scope {
            if let Some(scope) = env.local_enum_scopes.last_mut() {
                scope.insert(vname, (C11Type::Int, val, vspan.start));
            }
        } else {
            env.enum_consts.insert(vname, (C11Type::Int, val));
        }
        next_val = val + 1;
        if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == ",")
        {
            *index += 1;
        } else {
            break;
        }
    }
    expect_slice_sym(tokens, index, "}", file, source_len)?;
    // GNU packed attribute trailing the enum body (`} __packed;`): a packed
    // enum is stored in the smallest integer type that fits its value range
    // (asm/cpuid/types.h `static_assert(sizeof(enum ...) == 1)`).
    let mut packed = false;
    while is_declaration_attribute_start(tokens, *index) {
        let start = *index;
        consume_declaration_attribute(tokens, index, file, source_len)?;
        packed = packed
            || tokens[start..*index].iter().any(|t| {
                matches!(
                    &t.kind,
                    TokenKind::Ident(n) if matches!(n.as_str(), "packed" | "__packed__")
                )
            });
    }
    if variants.is_empty() {
        return Err(c11_error(
            file,
            tag_span,
            "E-TYPE-ENUM",
            "type_check",
            "C11 enum must declare at least one enumerator",
        ));
    }

    let packed_fits = |lo: i128, hi: i128| min_val >= lo && max_val <= hi;
    let underlying = if let Some(ut) = explicit_underlying {
        ut
    } else if packed && packed_fits(i128::from(i8::MIN), i128::from(i8::MAX)) {
        C11Type::SChar
    } else if packed && min_val >= 0 && max_val <= i128::from(u8::MAX) {
        C11Type::UChar
    } else if packed && packed_fits(i128::from(i16::MIN), i128::from(i16::MAX)) {
        C11Type::Short
    } else if packed && min_val >= 0 && max_val <= i128::from(u16::MAX) {
        C11Type::UShort
    } else if min_val >= i128::from(i32::MIN) && max_val <= i128::from(i32::MAX) {
        C11Type::Int
    } else if min_val >= 0 && max_val <= i128::from(u32::MAX) {
        C11Type::UInt
    } else if min_val >= i128::from(i64::MIN) && max_val <= i128::from(i64::MAX) {
        C11Type::Long
    } else {
        C11Type::ULong
    };
    for (vname, _) in &variants {
        if local_scope {
            if let Some(scope) = env.local_enum_scopes.last_mut()
                && let Some(entry) = scope.get_mut(vname)
            {
                entry.0 = underlying.clone();
            }
        } else if let Some(entry) = env.enum_consts.get_mut(vname) {
            entry.0 = underlying.clone();
        }
    }
    let underlying_ir = env.intern_ir(&underlying);
    let def_digest = digest_bytes(format!("c11.enum:{tag_name}:{variants:?}").as_bytes());
    let enum_kind = TypeKind::Enum {
        nominal_id: NominalId {
            profile: C11_PROFILE.to_owned(),
            file: file.to_owned(),
            name: tag_name.clone(),
            def_digest,
        },
        underlying: underlying_ir,
        variants: variants.clone(),
    };
    let placeholder = env
        .enum_by_name
        .get(&tag_name)
        .copied()
        .filter(|&id| env.enums[id].variants.is_empty());
    let (id, ir_id) = match placeholder {
        Some(id) => {
            let ir_id = env.enums[id].ir_id;
            env.table.set_entry(ir_id, enum_kind);
            (id, ir_id)
        }
        None => (env.enums.len(), env.table.intern(enum_kind)),
    };
    let def = C11EnumDef {
        name: tag_name.clone(),
        underlying,
        variants,
        ir_id,
    };
    if id == env.enums.len() {
        env.enums.push(def);
    } else {
        env.enums[id] = def;
    }
    env.enum_by_name.insert(tag_name, id);
    Ok(C11Type::Enum(id))
}

pub(super) fn expect_slice_sym(
    tokens: &[Token],
    index: &mut usize,
    sym: &str,
    file: &str,
    source_len: usize,
) -> C11Result<Range<usize>> {
    if let Some(Token {
        kind: TokenKind::Symbol(s),
        span,
    }) = tokens.get(*index)
    {
        if s == sym {
            *index += 1;
            return Ok(span.clone());
        }
    }
    let span = tokens
        .get(*index)
        .map(|t| t.span.clone())
        .unwrap_or(source_len..source_len);
    Err(c11_error(
        file,
        span,
        "E-C11-SYNTAX",
        "parse",
        format!("expected symbol {sym}"),
    ))
}

pub(super) fn align_up(offset: u64, align: u64) -> u64 {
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
