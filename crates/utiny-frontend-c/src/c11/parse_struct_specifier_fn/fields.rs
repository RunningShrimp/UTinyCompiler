use super::*;

/// One member as written, before layout assigns its byte offset.
pub(super) struct ParsedField {
    pub(super) name: Option<String>,
    pub(super) ty: C11Type,
    pub(super) bf_width: Option<u32>,
    pub(super) span: Range<usize>,
    pub(super) is_flex: bool,
    pub(super) is_anon: bool,
}

/// Parses the member declarations up to the closing brace. Returns the members
/// in source order and whether a flexible array member was seen.
pub(super) fn parse_struct_fields(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
    kw_span: &Range<usize>,
) -> C11Result<(Vec<ParsedField>, bool)> {
    let mut parsed_fields: Vec<ParsedField> = Vec::new();
    let mut seen_names = BTreeSet::new();
    let mut saw_flex = false;
    // C11 6.7.2.1p1: after a `,` the next declarator shares the previous base
    // type instead of introducing a new one ("unsigned char buf[8], *p;").
    let mut extra_declarator: Option<(C11Type, Qualifiers)> = None;
    while !matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "}")
    {
        if *index >= tokens.len() {
            return Err(c11_error(
                file,
                kw_span.clone(),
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
        let (fbase, fquals) = match extra_declarator.take() {
            Some((base, quals)) => (base, quals),
            None => parse_type_specifier_with_quals(tokens, index, file, source_len, env)?,
        };
        // Kept alive for a following `, declarator;` which shares this base type.
        let shared_base = (fbase.clone(), fquals);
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
        // C11 6.7.2.1p1: a struct-declaration may declare several declarators
        // separated by commas ("unsigned char buf[8], *p;"). Each subsequent
        // declarator restarts at the top of the loop, where its own pointer
        // stars are parsed against the shared base type.
        if matches!(fty, C11Type::Struct(id) if env.structs[id].has_flex_array) {
            return Err(c11_error(
                file,
                fspan,
                "E-TYPE-FLEX-ARRAY",
                "type_check",
                "struct with flexible array member cannot be nested by value",
            ));
        }
        parsed_fields.push(ParsedField {
            name: Some(fname),
            ty: fty,
            bf_width: None,
            span: fspan,
            is_flex: false,
            is_anon: false,
        });
        // C11 6.7.2.1p1: a `,` instead of `;` continues the declaration with
        // further declarators sharing this base type ("uint64_t v0, v1;").
        // The next loop iteration consumes them via `extra_declarator`.
        if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == ",")
        {
            extra_declarator = Some(shared_base);
            *index += 1;
            continue;
        }
        expect_slice_sym(tokens, index, ";", file, source_len)?;
    }
    *index += 1;
    Ok((parsed_fields, saw_flex))
}
