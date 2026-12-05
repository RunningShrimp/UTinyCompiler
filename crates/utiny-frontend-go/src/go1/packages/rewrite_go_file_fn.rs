use super::*;

#[allow(clippy::too_many_arguments)]
pub(super) fn rewrite_go_file(
    file: &str,
    original_source: &str,
    toks: &[Token<'_>],
    is_main_pkg: bool,
    my_prefix: &str,
    my_syms: &BTreeSet<String>,
    headers: &BTreeMap<String, PackageHeader>,
    mod_prefix: &BTreeMap<String, String>,
    pkg_decls: &BTreeMap<String, BTreeSet<String>>,
    init_counter: &mut usize,
    main_inits: &[String],
) -> DiagnosticResult<(String, SpanMap)> {
    // Parse imports for THIS file specifically so alias/dot scopes are file-local per Go spec
    let (_, file_imports) = parse_pkg_and_imports(toks, file)?;
    let has_init_fn = toks
        .windows(2)
        .any(|w| w[0].text == "func" && w[1].text == "init");
    if is_main_pkg && file_imports.is_empty() && main_inits.is_empty() && !has_init_fn {
        return Ok((original_source.to_owned(), Vec::new()));
    }
    let mut span_map: Vec<(Range<usize>, Range<usize>)> = Vec::new();
    let mut alias_to_mod: BTreeMap<String, String> = BTreeMap::new();
    let mut dot_mods: Vec<String> = Vec::new();
    let mut used_aliases: BTreeSet<String> = BTreeSet::new();
    let mut used_dot_mods: BTreeSet<String> = BTreeSet::new();
    for imp in &file_imports {
        if !headers.contains_key(&imp.path) {
            continue;
        }
        match imp.alias.as_deref() {
            Some("_") => {}
            Some(".") => dot_mods.push(imp.path.clone()),
            Some(a) => {
                alias_to_mod.insert(a.to_owned(), imp.path.clone());
            }
            None => {
                alias_to_mod.insert(headers[&imp.path].package_name.clone(), imp.path.clone());
            }
        }
    }

    // Advance past `package <name>;` and all `import ...;` declarations
    let mut i = 0;
    while i < toks.len() && toks[i].text == ";" {
        i += 1;
    }
    if toks.get(i).map(|t| t.text) == Some("package") {
        i += 2;
        if toks.get(i).map(|t| t.text) == Some(";") {
            i += 1;
        }
    }
    while i < toks.len() {
        if toks[i].text == ";" {
            i += 1;
            continue;
        }
        if toks[i].text != "import" {
            break;
        }
        i += 1;
        if toks.get(i).map(|t| t.text) == Some("(") {
            i += 1;
            while i < toks.len() && toks[i].text != ")" {
                i += 1;
            }
            if toks.get(i).map(|t| t.text) == Some(")") {
                i += 1;
            }
        } else {
            // optional alias + path
            if toks
                .get(i)
                .is_some_and(|t| !t.text.starts_with('"') && !t.text.starts_with('`'))
            {
                i += 1;
            }
            if i < toks.len() {
                i += 1;
            }
        }
        if toks.get(i).map(|t| t.text) == Some(";") {
            i += 1;
        }
    }

    let mut out = String::from("package main\n");
    let mut brace_depth = 0_usize;
    let mut prev_text = "";
    let mut in_main_header = false;
    let mut in_case_clause = false;

    while i < toks.len() {
        let tok = &toks[i];
        if tok.text == ";" {
            if tok.span.start < tok.span.end {
                out.push_str("; ");
            } else {
                out.push('\n');
            }
            prev_text = ";";
            i += 1;
            continue;
        }

        // Handle `pkg_alias . Symbol` cross-package references
        if let Some(target_mod) = alias_to_mod.get(tok.text) {
            if toks.get(i + 1).map(|t| t.text) == Some(".") {
                if let Some(sym_tok) = toks.get(i + 2) {
                    used_aliases.insert(tok.text.to_owned());
                    if !is_exported(sym_tok.text) {
                        return Err(go1_error(
                            file,
                            tok.span.start..sym_tok.span.end,
                            "E-IMPORT-UNEXPORTED",
                            "type_check",
                            format!(
                                "cannot refer to unexported name {}.{}",
                                tok.text, sym_tok.text
                            ),
                        ));
                    }
                    let tpref = &mod_prefix[target_mod];
                    if !pkg_decls[target_mod].contains(sym_tok.text) {
                        return Err(go1_error(
                            file,
                            tok.span.start..sym_tok.span.end,
                            "E-GO1-BIND",
                            "bind",
                            format!("undefined symbol {}.{}", tok.text, sym_tok.text),
                        ));
                    }
                    let rw_start = out.len();
                    out.push_str(tpref);
                    out.push_str(sym_tok.text);
                    let rw_end = out.len();
                    span_map.push((rw_start..rw_end, tok.span.start..sym_tok.span.end));
                    out.push(' ');
                    prev_text = sym_tok.text;
                    i += 3;
                    continue;
                }
            }
        }

        // Handle `func init()` -> unique `__utpkgX_init_k()`
        if brace_depth == 0 && prev_text == "func" && tok.text == "init" {
            let k = *init_counter;
            *init_counter += 1;
            let rw_start = out.len();
            out.push_str(&format!("{my_prefix}init_{k}"));
            let rw_end = out.len();
            span_map.push((rw_start..rw_end, tok.span.clone()));
            out.push(' ');
            prev_text = tok.text;
            i += 1;
            continue;
        }

        if brace_depth == 0 && prev_text == "func" && is_main_pkg && tok.text == "main" {
            in_main_header = true;
            let rw_start = out.len();
            out.push_str("main");
            let rw_end = out.len();
            span_map.push((rw_start..rw_end, tok.span.clone()));
            out.push(' ');
            prev_text = "main";
            i += 1;
            continue;
        }

        if tok.text == "{" {
            brace_depth += 1;
            let rw_start = out.len();
            out.push('{');
            let rw_end = out.len();
            span_map.push((rw_start..rw_end, tok.span.clone()));
            out.push(' ');
            if in_main_header && brace_depth == 1 {
                in_main_header = false;
                for init_fn in main_inits {
                    out.push_str(init_fn);
                    out.push_str("(); ");
                }
            }
            prev_text = "{";
            i += 1;
            continue;
        }
        if tok.text == "}" {
            brace_depth = brace_depth.saturating_sub(1);
            let rw_start = out.len();
            out.push('}');
            let rw_end = out.len();
            span_map.push((rw_start..rw_end, tok.span.clone()));
            out.push(' ');
            prev_text = "}";
            i += 1;
            continue;
        }

        // Rename local package-level symbols (avoiding struct fields after `.` and keyed field `Name:`)
        if tok.text == "case" {
            in_case_clause = true;
        } else if tok.text == ":" {
            in_case_clause = false;
        }
        let is_selector_rhs = prev_text == ".";
        let is_struct_key = !in_case_clause
            && prev_text != "["
            && toks.get(i + 1).map(|t| t.text) == Some(":")
            && brace_depth > 0;
        let is_method_name = brace_depth == 0
            && prev_text == ")"
            && toks.get(i + 1).is_some_and(|t| matches!(t.text, "(" | "["));
        if !is_selector_rhs && !is_struct_key && !is_method_name && is_identifier(tok.text) {
            let is_keep_main = is_main_pkg && tok.text == "main";
            if !is_keep_main && my_syms.contains(tok.text) {
                let rw_start = out.len();
                // Keep non-mangled for main package symbols except init so existing entry tests (`run`) work directly!
                if !is_main_pkg {
                    out.push_str(my_prefix);
                }
                out.push_str(tok.text);
                let rw_end = out.len();
                span_map.push((rw_start..rw_end, tok.span.clone()));
                out.push(' ');
                prev_text = tok.text;
                i += 1;
                continue;
            }
            // Dot-imported exported symbols
            let mut resolved_dot = false;
            for dm in &dot_mods {
                if is_exported(tok.text) && pkg_decls[dm].contains(tok.text) {
                    used_dot_mods.insert(dm.clone());
                    let rw_start = out.len();
                    out.push_str(&mod_prefix[dm]);
                    out.push_str(tok.text);
                    let rw_end = out.len();
                    span_map.push((rw_start..rw_end, tok.span.clone()));
                    out.push(' ');
                    resolved_dot = true;
                    break;
                }
            }
            if resolved_dot {
                prev_text = tok.text;
                i += 1;
                continue;
            }
        }

        let rw_start = out.len();
        out.push_str(tok.text);
        let rw_end = out.len();
        span_map.push((rw_start..rw_end, tok.span.clone()));
        if !matches!(tok.text, "." | "(" | "[" | "&" | "*" | "!" | "^" | "<-") {
            out.push(' ');
        }
        prev_text = tok.text;
        i += 1;
    }
    // Go language spec: unused non-blank imports are compile errors (skip virtual __stdlib/)
    if !file.starts_with("__stdlib/") {
        for imp in &file_imports {
            if !headers.contains_key(&imp.path) {
                continue;
            }
            let is_used = match imp.alias.as_deref() {
                Some("_") => true,
                Some(".") => used_dot_mods.contains(&imp.path),
                Some(a) => used_aliases.contains(a),
                None => used_aliases.contains(&headers[&imp.path].package_name),
            };
            if !is_used {
                let mut err = go1_error(
                    file,
                    imp.span.clone(),
                    "E-GO1-UNUSED-IMPORT",
                    "import",
                    format!("imported and not used: {:?}", imp.path),
                );
                err.anchor = Some(format!("import:{}", imp.path));
                *err.help = vec![format!(
                    "remove the unused import or use a blank import `_ {:?}` if only side effects are needed",
                    imp.path
                )];
                return Err(err);
            }
        }
    }
    Ok((out, span_map))
}
