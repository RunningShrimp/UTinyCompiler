use super::*;

pub(super) fn parse_interface_type(
    cursor: &mut Cursor<'_>,
    name: Option<&str>,
    file: &str,
    raw: &[RawTypeDecl<'_>],
    by_name: &BTreeMap<&str, usize>,
    state: &mut [u8],
    env: &mut GoTypeEnv,
) -> Go1Result<GoType> {
    let iface_span = cursor.peek().map_or(0..0, |t| t.span.clone());
    cursor.expect("interface")?;
    cursor.expect("{")?;
    // Reserve placeholder interface entry so self-referential interfaces like `type Item interface { Less(Item) bool }` resolve cleanly
    let reserved = name.map(|n| {
        let placeholder_ir = env.table.push_raw(TypeKind::Interface {
            nominal_id: None,
            methods: Vec::new(),
        });
        let id = env.interfaces.len();
        env.interfaces.push(GoInterfaceDef {
            name: Some(n.to_owned()),
            decl_file: file.to_owned(),
            decl_span: iface_span.clone(),
            methods: Vec::new(),
            type_terms: Vec::new(),
            ir_id: placeholder_ir,
            def_digest: "__in_progress__".to_owned(),
        });
        env.by_name.insert(n.to_owned(), GoType::Interface(id));
        (id, placeholder_ir)
    });
    let mut methods: Vec<GoInterfaceMethod> = Vec::new();
    let mut type_terms: Vec<(bool, GoType)> = Vec::new();
    while !cursor.consume("}") {
        if cursor.consume(";") {
            continue;
        }
        // Check for type-set union element (`~T | ...` or `T | ...` where not followed by `(` or generic `[`)
        let is_generic_method_attempt = {
            let slice = cursor.tokens.as_slice();
            if slice.len() >= 3 && is_identifier(slice[0].text) && slice[1].text == "[" {
                let mut depth = 1usize;
                let mut pos = 2usize;
                while pos < slice.len() && depth > 0 {
                    match slice[pos].text {
                        "[" => depth += 1,
                        "]" => depth -= 1,
                        _ => {}
                    }
                    pos += 1;
                }
                slice.get(pos).is_some_and(|t| t.text == "(")
            } else {
                false
            }
        };
        let is_type_term = !is_generic_method_attempt
            && (cursor.peek().is_some_and(|t| t.text == "~")
                || !matches!(cursor.tokens.as_slice(), [id, lp, ..] if is_identifier(id.text) && lp.text == "("));
        if is_type_term {
            loop {
                let tilde = cursor.consume("~");
                let term_ty = parse_type_with_resolver(cursor, raw, by_name, state, env)?;
                type_terms.push((tilde, term_ty));
                if !cursor.consume("|") {
                    break;
                }
            }
            let _ = cursor.consume(";");
            continue;
        }
        let mtok = cursor.expect_identifier()?;
        if cursor.peek().is_some_and(|t| t.text == "[") {
            return Err(go1_error(
                file,
                mtok.span.clone(),
                "E-TYPE-GENERIC-METHOD-IFACE",
                "type_check",
                format!(
                    "interface method {:?} cannot declare type parameters (prohibited by Go 1.27 specification)",
                    mtok.text
                ),
            ));
        }
        let (params, results) =
            parse_func_type_sig_with_resolver(cursor, raw, by_name, state, env)?;
        if methods.iter().any(|m| m.name == mtok.text) {
            return Err(go1_error(
                file,
                mtok.span.clone(),
                "E-GO1-BIND",
                "bind",
                format!("duplicate interface method {:?}", mtok.text),
            ));
        }
        methods.push(GoInterfaceMethod {
            name: mtok.text.to_owned(),
            params,
            results,
        });
        let _ = cursor.consume(";");
    }
    if methods.is_empty() && type_terms.is_empty() && name.is_none() {
        return Ok(GoType::Interface(0));
    }
    methods.sort_by(|a, b| a.name.cmp(&b.name));
    let mut ir_methods = Vec::with_capacity(methods.len());
    for m in &methods {
        ir_methods.push(InterfaceMethodSig {
            name: m.name.clone(),
            params: m.params.iter().map(|p| env.intern_ir(p)).collect(),
            results: m.results.iter().map(|r| env.intern_ir(r)).collect(),
        });
    }
    let def_digest =
        digest_bytes(format!("go1.interface:{name:?}:{ir_methods:?}:{type_terms:?}").as_bytes());
    let nominal_id = name.map(|n| NominalId {
        profile: GO1_PROFILE.to_owned(),
        file: file.to_owned(),
        name: n.to_owned(),
        def_digest: def_digest.clone(),
    });
    if let Some((id, placeholder_ir)) = reserved {
        env.table.set_entry(
            placeholder_ir,
            TypeKind::Interface {
                nominal_id,
                methods: ir_methods,
            },
        );
        env.interfaces[id] = GoInterfaceDef {
            name: name.map(ToOwned::to_owned),
            decl_file: file.to_owned(),
            decl_span: iface_span,
            methods,
            type_terms,
            ir_id: placeholder_ir,
            def_digest,
        };
        return Ok(GoType::Interface(id));
    }
    let ir_id = env.table.intern(TypeKind::Interface {
        nominal_id,
        methods: ir_methods,
    });
    let id = env.interfaces.len();
    env.interfaces.push(GoInterfaceDef {
        name: name.map(ToOwned::to_owned),
        decl_file: file.to_owned(),
        decl_span: iface_span,
        methods,
        type_terms,
        ir_id,
        def_digest,
    });
    Ok(GoType::Interface(id))
}

pub(super) fn parse_func_type_sig_with_resolver(
    cursor: &mut Cursor<'_>,
    raw: &[RawTypeDecl<'_>],
    by_name: &BTreeMap<&str, usize>,
    state: &mut [u8],
    env: &mut GoTypeEnv,
) -> Go1Result<(Vec<GoType>, Vec<GoType>)> {
    cursor.expect("(")?;
    let mut params = Vec::new();
    while !cursor.consume(")") {
        // Check if named param(s) `a, b T` or unnamed type `T`
        let is_named = {
            let mut probe = Cursor {
                tokens: cursor.tokens.clone(),
                file: cursor.file,
                source_len: cursor.source_len,
            };
            if let Some(first) = probe.peek() {
                if is_identifier(first.text)
                    && env.lookup_type(first.text).is_none()
                    && !by_name.contains_key(first.text)
                {
                    true
                } else if is_identifier(first.text) {
                    probe.tokens.next();
                    probe
                        .peek()
                        .is_some_and(|next| !matches!(next.text, "," | ")"))
                } else {
                    false
                }
            } else {
                false
            }
        };
        if is_named {
            let mut count = 1_usize;
            let _ = cursor.expect_identifier()?;
            while cursor.consume(",") {
                let _ = cursor.expect_identifier()?;
                count += 1;
            }
            let ty = parse_type_with_resolver(cursor, raw, by_name, state, env)?;
            for _ in 0..count {
                params.push(ty.clone());
            }
        } else {
            params.push(parse_type_with_resolver(cursor, raw, by_name, state, env)?);
        }
        if cursor.consume(")") {
            break;
        }
        cursor.expect(",")?;
    }
    let mut results = Vec::new();
    if cursor.consume("(") {
        while !cursor.consume(")") {
            let is_named = {
                let mut probe = Cursor {
                    tokens: cursor.tokens.clone(),
                    file: cursor.file,
                    source_len: cursor.source_len,
                };
                if let Some(first) = probe.peek() {
                    if is_identifier(first.text)
                        && env.lookup_type(first.text).is_none()
                        && !by_name.contains_key(first.text)
                    {
                        true
                    } else if is_identifier(first.text) {
                        probe.tokens.next();
                        probe
                            .peek()
                            .is_some_and(|next| !matches!(next.text, "," | ")"))
                    } else {
                        false
                    }
                } else {
                    false
                }
            };
            if is_named {
                let mut count = 1_usize;
                let _ = cursor.expect_identifier()?;
                while cursor.consume(",") {
                    let _ = cursor.expect_identifier()?;
                    count += 1;
                }
                let ty = parse_type_with_resolver(cursor, raw, by_name, state, env)?;
                for _ in 0..count {
                    results.push(ty.clone());
                }
            } else {
                results.push(parse_type_with_resolver(cursor, raw, by_name, state, env)?);
            }
            if cursor.consume(")") {
                break;
            }
            cursor.expect(",")?;
        }
    } else if cursor
        .peek()
        .is_some_and(|t| !matches!(t.text, ";" | "}" | ")" | "," | "{"))
    {
        results.push(parse_type_with_resolver(cursor, raw, by_name, state, env)?);
    }
    Ok((params, results))
}
