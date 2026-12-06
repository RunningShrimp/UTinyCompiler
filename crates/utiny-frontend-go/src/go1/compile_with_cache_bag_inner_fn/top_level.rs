use super::*;

pub(super) struct TopLevelDecls<'a> {
    pub(super) package: Option<(&'a Token<'a>, &'a str)>,
    pub(super) raw_types: Vec<RawTypeDecl<'a>>,
    pub(super) raw_consts: Vec<RawConstDecl<'a>>,
    pub(super) raw_vars: Vec<RawVarDecl<'a>>,
    pub(super) raw_funcs: Vec<RawFuncTokens<'a>>,
    pub(super) templates: GenericTemplates<'a>,
}

pub(super) fn scan_inputs<'a>(
    inputs: &'a [ParsedFile<'a>],
    allow_multi_dir: bool,
    bag: &mut DiagnosticBag,
    recovery_steps: &mut usize,
) -> TopLevelDecls<'a> {
    let mut package: Option<(&'a Token<'a>, &'a str)> = None;
    let mut raw_types: Vec<RawTypeDecl<'a>> = Vec::new();
    let mut raw_consts: Vec<RawConstDecl<'a>> = Vec::new();
    let mut raw_vars: Vec<RawVarDecl<'a>> = Vec::new();
    let mut raw_funcs: Vec<RawFuncTokens<'a>> = Vec::new();
    let mut templates = GenericTemplates::default();

    for input in inputs {
        let mut cursor = Cursor::new(&input.tokens, input.file, input.len);
        while cursor.peek().is_some_and(|t| t.text == ";") {
            cursor.tokens.next();
        }
        if cursor.peek().is_none() {
            continue;
        }
        if let Err(err) = cursor.expect("package") {
            bag.push_boxed(err);
            let cur_len = cursor.tokens.len();
            if !sync_go_top_level(&mut cursor, cur_len, recovery_steps) {
                continue;
            }
        } else {
            match cursor.expect_identifier() {
                Ok(pkg_name) => {
                    if let Err(err) = cursor.expect(";") {
                        bag.push_boxed(err);
                    }
                    if let Some((prev, orig_file)) = package {
                        if !allow_multi_dir {
                            if let Err(err) = check_package(pkg_name, input.file, prev, orig_file) {
                                bag.push_boxed(err);
                            }
                        }
                    } else {
                        package = Some((pkg_name, input.file));
                    }
                }
                Err(err) => {
                    bag.push_boxed(err);
                    let cur_len = cursor.tokens.len();
                    if !sync_go_top_level(&mut cursor, cur_len, recovery_steps) {
                        continue;
                    }
                }
            }
        }

        while let Some(tok) = cursor.peek() {
            if tok.text == ";" {
                cursor.tokens.next();
                continue;
            }
            let prev_len = cursor.tokens.len();
            let res: Go1Result<()> = match tok.text {
                "type" => parse_raw_type_decl(&mut cursor, &mut raw_types, &mut templates),
                "const" => parse_const_decl(&mut cursor, &mut raw_consts),
                "func" => capture_raw_func(&mut cursor, input.bytes).map(|rf| raw_funcs.push(rf)),
                "import" => {
                    let sp = tok.span.clone();
                    Err(utiny_frontend_spi::unsupported_feature(
                        input.file,
                        sp,
                        "go1.imports",
                        "package imports are outside explicit-manifest go1/0.2",
                        "list same-package source files explicitly in project.json",
                    ))
                }
                "var" if allow_multi_dir => parse_var_decl(&mut cursor, &mut raw_vars),
                "var" => {
                    let sp = tok.span.clone();
                    Err(utiny_frontend_spi::unsupported_feature(
                        input.file,
                        sp,
                        "go1.package_var",
                        "package-level var declarations require go1/0.3",
                        "declare variables inside functions in go1/0.2 or upgrade to go1/0.3",
                    ))
                }
                _ => Err(cursor.error(format!("unexpected top-level token {:?}", tok.text))),
            };
            if let Err(err) = res {
                bag.push_boxed(err);
                if !sync_go_top_level(&mut cursor, prev_len, recovery_steps) {
                    break;
                }
            } else if cursor.tokens.len() >= prev_len {
                // Safety net: ensure strict monotonic consumption
                if cursor.tokens.next().is_none() {
                    break;
                }
            }
        }
    }

    TopLevelDecls {
        package,
        raw_types,
        raw_consts,
        raw_vars,
        raw_funcs,
        templates,
    }
}
