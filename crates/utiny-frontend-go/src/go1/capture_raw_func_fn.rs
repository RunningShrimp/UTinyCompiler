use super::*;

pub(super) fn capture_raw_func<'a>(
    cursor: &mut Cursor<'a>,
    file_bytes: &'a [u8],
) -> Go1Result<RawFuncTokens<'a>> {
    let start_slice = cursor.tokens.as_slice();
    cursor.expect("func")?;
    // Optional method receiver `(r T)` or `(r *T)`
    if cursor.consume("(") {
        let mut pdepth = 1_usize;
        while pdepth > 0 {
            match cursor
                .tokens
                .next()
                .ok_or_else(|| cursor.error("unterminated method receiver"))?
                .text
            {
                "(" => pdepth += 1,
                ")" => pdepth -= 1,
                _ => {}
            }
        }
    }
    // Scan until matching function body `{ ... }`, skipping `{ ... }` after `struct`/`interface`
    let mut saw_body = false;
    let mut brace_depth = 0_usize;
    let mut paren_depth = 0_usize;
    let mut prev_text = "";
    for tok in cursor.tokens.by_ref() {
        match tok.text {
            "(" => paren_depth += 1,
            ")" => paren_depth = paren_depth.saturating_sub(1),
            "{" if paren_depth == 0
                && !saw_body
                && !matches!(prev_text, "interface" | "struct") =>
            {
                saw_body = true;
                brace_depth += 1;
            }
            "{" => brace_depth += 1,
            "}" => {
                brace_depth = brace_depth.saturating_sub(1);
                if saw_body && brace_depth == 0 {
                    break;
                }
            }
            _ => {}
        }
        prev_text = tok.text;
    }
    if !saw_body || brace_depth != 0 {
        return Err(cursor.error("unterminated function body"));
    }
    let consumed = start_slice.len() - cursor.tokens.len();
    let _ = cursor.consume(";");
    Ok(RawFuncTokens {
        file: cursor.file,
        file_bytes,
        all_tokens: &start_slice[..consumed],
    })
}

pub(super) fn declaration_environment(
    package: &str,
    functions: &[&FunctionDecl<'_>],
    consts: &BTreeMap<String, ConstDef>,
    env: &GoTypeEnv,
) -> Vec<u8> {
    fn write_str(buf: &mut Vec<u8>, s: &str) {
        buf.extend_from_slice(&(s.len() as u64).to_le_bytes());
        buf.extend_from_slice(s.as_bytes());
    }
    let mut bytes = b"utiny.go1.declarations.v2".to_vec();
    write_str(&mut bytes, DATA_MODEL_VERSION);
    write_str(&mut bytes, NUMERIC_SEMANTICS_VERSION);
    write_str(&mut bytes, TYPE_RULES_VERSION);
    write_str(&mut bytes, &env.table.digest());
    write_str(&mut bytes, &env.table.aggregate_layout_digest());
    write_str(&mut bytes, package);
    for s in &env.structs {
        write_str(&mut bytes, &s.name);
        write_str(&mut bytes, &s.def_digest);
    }
    for n in &env.named {
        write_str(&mut bytes, &n.name);
        write_str(&mut bytes, &n.def_digest);
    }
    for iface in &env.interfaces {
        write_str(&mut bytes, iface.name.as_deref().unwrap_or(""));
        write_str(&mut bytes, &iface.def_digest);
    }
    for ((tn, mn), m) in &env.methods {
        write_str(&mut bytes, tn);
        write_str(&mut bytes, mn);
        write_str(&mut bytes, &m.canonical_name);
    }
    for (name, ty) in &env.by_name {
        write_str(&mut bytes, name);
        write_str(&mut bytes, &env.display_name(ty));
    }
    for (name, cdef) in consts {
        write_str(&mut bytes, name);
        write_str(&mut bytes, &format!("{:?}:{:?}", cdef.ty, cdef.value));
    }
    for func in functions {
        write_str(&mut bytes, func.file);
        write_str(&mut bytes, &func.canonical_name);
        bytes.extend_from_slice(&(func.params.len() as u64).to_le_bytes());
        for p in &func.params {
            write_str(&mut bytes, &env.display_name(&p.ty));
        }
        bytes.extend_from_slice(&(func.results.len() as u64).to_le_bytes());
        for r in &func.results {
            write_str(&mut bytes, &env.display_name(r));
        }
    }
    bytes
}

pub(super) struct ParsedFile<'a> {
    pub(super) file: &'a str,
    pub(super) bytes: &'a [u8],
    pub(super) len: usize,
    pub(super) tokens: Vec<Token<'a>>,
}

pub(super) fn check_package(
    name: &Token<'_>,
    file: &str,
    previous: &Token<'_>,
    original_file: &str,
) -> Go1Result<()> {
    let same_dir = Path::new(file).parent() == Path::new(original_file).parent();
    if name.text == previous.text && same_dir {
        return Ok(());
    }
    let msg = if same_dir {
        format!(
            "expected package {:?}, found {:?}",
            previous.text, name.text
        )
    } else {
        "all Go1 source files must be in the same directory".to_owned()
    };
    let mut err = go1_error(file, name.span.clone(), "E-GO1-PACKAGE", "bind", msg);
    err.related.push(RelatedSpan::new(
        original_file,
        previous.span.start,
        previous.span.end,
        "package established here",
    ));
    Err(err)
}

pub(super) fn require_main(
    package: Option<(&Token<'_>, &str)>,
    main_fn: Option<&FunctionDecl<'_>>,
) -> Go1Result<()> {
    let Some((name, file)) = package else {
        return Err(Diagnostic::project_config(
            "E-GO1-ENTRY",
            "Go1 build has no source package",
            "list a package main containing func main()",
        ));
    };
    let (file, span, msg) = match main_fn {
        _ if name.text != "main" => (file, &name.span, "executable package must be named main"),
        None => (file, &name.span, "package main must declare func main()"),
        Some(f) if f.params.is_empty() && f.results.is_empty() => return Ok(()),
        Some(f) => (
            f.file,
            &f.name.span,
            "main must have no parameters or results",
        ),
    };
    Err(go1_error(file, span.clone(), "E-GO1-ENTRY", "bind", msg))
}

pub(super) struct RawConstDecl<'a> {
    pub(super) file: &'a str,
    pub(super) name: &'a Token<'a>,
    pub(super) ty_tokens: Option<&'a [Token<'a>]>,
    pub(super) expr_tokens: &'a [Token<'a>],
    pub(super) iota: i64,
}

pub(super) struct RawVarDecl<'a> {
    pub(super) file: &'a str,
    pub(super) name: &'a Token<'a>,
    pub(super) ty_tokens: Option<&'a [Token<'a>]>,
    pub(super) init_tokens: Option<&'a [Token<'a>]>,
}

pub(super) fn expect_var_name<'a>(cursor: &mut Cursor<'a>) -> Go1Result<&'a Token<'a>> {
    if cursor.peek().is_some_and(|t| t.text == "_") {
        Ok(cursor.tokens.next().expect("peeked"))
    } else {
        cursor.expect_identifier()
    }
}

pub(super) fn parse_var_decl<'a>(
    cursor: &mut Cursor<'a>,
    out: &mut Vec<RawVarDecl<'a>>,
) -> Go1Result<()> {
    cursor.expect("var")?;
    if cursor.consume("(") {
        while !cursor.consume(")") {
            if cursor.consume(";") {
                continue;
            }
            let name = expect_var_name(cursor)?;
            let ty_tokens = capture_optional_const_type(cursor);
            let init_tokens = if cursor.consume("=") {
                Some(consume_until_semicolon_or_rparen(cursor))
            } else {
                None
            };
            let _ = cursor.consume(";");
            out.push(RawVarDecl {
                file: cursor.file,
                name,
                ty_tokens,
                init_tokens,
            });
        }
        let _ = cursor.consume(";");
    } else {
        let name = expect_var_name(cursor)?;
        let ty_tokens = capture_optional_const_type(cursor);
        let init_tokens = if cursor.consume("=") {
            Some(consume_until_semicolon_or_rparen(cursor))
        } else {
            None
        };
        let _ = cursor.consume(";");
        out.push(RawVarDecl {
            file: cursor.file,
            name,
            ty_tokens,
            init_tokens,
        });
    }
    Ok(())
}
