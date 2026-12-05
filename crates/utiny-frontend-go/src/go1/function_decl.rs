use super::*;

impl<'a> FunctionDecl<'a> {
    pub(super) fn parse(
        cursor: &mut Cursor<'a>,
        env: &mut GoTypeEnv,
        templates: &GenericTemplates<'a>,
    ) -> Go1Result<Self> {
        cursor.expect("func")?;
        let mut params = Vec::new();
        let receiver = if cursor.consume("(") {
            // Support both named `(r [*]T)` and unnamed `([*]T)` method receivers per Go spec
            let saved = cursor.clone();
            let (rname, rty) = if cursor.peek().is_some_and(|t| t.text == "*") {
                let star_tok = cursor.peek().unwrap();
                let rty = cursor.expect_type_with_templates(env, templates)?;
                (star_tok, rty)
            } else {
                let first = cursor.expect_identifier()?;
                if cursor.peek().is_some_and(|t| t.text == ")") {
                    *cursor = saved;
                    let rty = cursor.expect_type_with_templates(env, templates)?;
                    (first, rty)
                } else {
                    let rty = cursor.expect_type_with_templates(env, templates)?;
                    (first, rty)
                }
            };
            cursor.expect(")")?;
            let (is_pointer, base_ty) = match &rty {
                GoType::Pointer(inner) => (true, inner.as_ref()),
                other => (false, other),
            };
            let base_type_name = env.type_base_name(base_ty).ok_or_else(|| {
                go1_error(
                    cursor.file,
                    rname.span.clone(),
                    "E-TYPE-RECEIVER",
                    "type_check",
                    format!(
                        "invalid receiver type {} (must be named type or pointer to named type)",
                        env.display_name(&rty)
                    ),
                )
            })?;
            params.push(Parameter {
                name: rname,
                ty: rty.clone(),
            });
            Some(ReceiverSpec {
                base_type_name,
                is_pointer,
                ty: rty,
            })
        } else {
            None
        };
        let name = cursor.expect_identifier()?;
        let canonical_name = match &receiver {
            None => name.text.to_owned(),
            Some(r) if r.is_pointer => format!("(*{}).{}", r.base_type_name, name.text),
            Some(r) => format!("{}.{}", r.base_type_name, name.text),
        };
        if cursor.peek().is_some_and(|t| t.text == "[") {
            return Err(utiny_frontend_spi::unsupported_feature(
                cursor.file,
                cursor.peek().unwrap().span.clone(),
                "type.generics.go",
                "generic type parameters must be parsed via generic template parser",
                "declare generic parameters on the function or method",
            ));
        }
        cursor.expect("(")?;
        let mut variadic = false;
        while !cursor.consume(")") {
            let mut names = vec![cursor.expect_identifier()?];
            while cursor.consume(",") {
                names.push(cursor.expect_identifier()?);
            }
            let ty = if cursor.consume("...") {
                variadic = true;
                let elem = cursor.expect_type_with_templates(env, templates)?;
                let sl = GoType::Slice(Box::new(elem));
                env.intern_ir(&sl);
                sl
            } else {
                cursor.expect_type_with_templates(env, templates)?
            };
            for n in names {
                utiny_frontend_spi::local_slot_limit(cursor.file, n.span.clone(), params.len())?;
                params.push(Parameter {
                    name: n,
                    ty: ty.clone(),
                });
            }
            if cursor.consume(")") {
                break;
            }
            cursor.expect(",")?;
            if cursor.consume(")") {
                break;
            }
        }
        let mut results = Vec::new();
        let mut result_names: Vec<Option<&'a Token<'a>>> = Vec::new();
        if cursor.consume("(") {
            while !cursor.consume(")") {
                let mut rnames: Vec<&'a Token<'a>> = Vec::new();
                // Handle named return parameters like `(matched, stopped bool)` or `(res int)`
                let saved = cursor.clone();
                if let Some(first) = cursor.peek() {
                    if is_identifier(first.text)
                        && GoType::from_builtin_name(first.text).is_none()
                        && !env.by_name.contains_key(first.text)
                        && !templates.types.contains_key(first.text)
                    {
                        while cursor.peek().is_some_and(|t| is_identifier(t.text)) {
                            rnames.push(cursor.tokens.next().unwrap());
                            if !cursor.consume(",") {
                                break;
                            }
                        }
                        if cursor
                            .peek()
                            .is_some_and(|t| t.text != ")" && t.text != ",")
                        {
                            // valid named return group
                        } else {
                            *cursor = saved;
                            rnames.clear();
                        }
                    }
                }
                let ty = cursor.expect_type_with_templates(env, templates)?;
                if rnames.is_empty() {
                    results.push(ty);
                    result_names.push(None);
                } else {
                    for rn in rnames {
                        results.push(ty.clone());
                        result_names.push(Some(rn));
                    }
                }
                if cursor.consume(")") {
                    break;
                }
                cursor.expect(",")?;
                if cursor.consume(")") {
                    break;
                }
            }
        } else if let Some(ty) = cursor.consume_type_with_templates(env, templates)? {
            results.push(ty);
            result_names.push(None);
        }

        let remaining = cursor.tokens.as_slice();
        cursor.expect("{")?;
        let mut depth = 1_usize;
        while depth != 0 {
            let tok = cursor
                .tokens
                .next()
                .ok_or_else(|| cursor.error("expected '}'"))?;
            match tok.text {
                "{" => depth += 1,
                "}" => depth -= 1,
                _ => {}
            }
        }
        let body = &remaining[..remaining.len() - cursor.tokens.len()];
        Ok(Self {
            file: cursor.file,
            canonical_name,
            name,
            receiver,
            params,
            results,
            result_names,
            body,
            synth_init: None,
            variadic,
        })
    }

    pub(super) fn duplicate(&self, previous: &Self) -> Box<Diagnostic> {
        let mut err = go1_error(
            self.file,
            self.name.span.clone(),
            "E-GO1-BIND",
            "bind",
            format!("duplicate function {:?}", self.name.text),
        );
        err.related.push(RelatedSpan::new(
            previous.file,
            previous.name.span.start,
            previous.name.span.end,
            "first declared here",
        ));
        err
    }
}

#[derive(Clone)]
pub(crate) struct Cursor<'a> {
    pub(crate) tokens: std::slice::Iter<'a, Token<'a>>,
    pub(crate) file: &'a str,
    pub(crate) source_len: usize,
}

impl<'a> Cursor<'a> {
    pub(crate) fn new(tokens: &'a [Token<'a>], file: &'a str, source_len: usize) -> Self {
        Self {
            tokens: tokens.iter(),
            file,
            source_len,
        }
    }

    pub(crate) fn peek(&self) -> Option<&'a Token<'a>> {
        self.tokens.as_slice().first()
    }

    pub(crate) fn consume(&mut self, text: &str) -> bool {
        if self.peek().is_some_and(|t| t.text == text) {
            self.tokens.next();
            true
        } else {
            false
        }
    }

    pub(crate) fn expect(&mut self, text: &str) -> Go1Result<()> {
        if self.consume(text) {
            Ok(())
        } else {
            Err(self.error(format!("expected {text:?}")))
        }
    }

    pub(crate) fn expect_identifier(&mut self) -> Go1Result<&'a Token<'a>> {
        match self.peek() {
            Some(tok) if is_identifier(tok.text) => {
                self.tokens.next();
                Ok(tok)
            }
            _ => Err(self.error("expected an identifier")),
        }
    }
}
