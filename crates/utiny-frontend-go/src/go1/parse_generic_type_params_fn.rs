use super::*;

pub(super) fn parse_generic_type_params(
    cursor: &mut Cursor<'_>,
) -> Go1Result<Vec<GenericTypeParam>> {
    cursor.expect("[")?;
    let mut params = Vec::new();
    while !cursor.consume("]") {
        let mut names = vec![cursor.expect_identifier()?];
        while cursor.consume(",") {
            // Check if next is another param name (followed by constraint or `,`) vs next group
            let is_same_group = {
                let slice = cursor.tokens.as_slice();
                matches!(slice, [id, next, ..] if is_identifier(id.text) && matches!(next.text, "," | "any" | "comparable") || (is_identifier(id.text) && is_identifier(next.text)))
            };
            if is_same_group {
                names.push(cursor.expect_identifier()?);
            } else {
                break;
            }
        }
        let mut constraint = String::new();
        if cursor.consume("interface") && cursor.consume("{") {
            // Support inline interface constraint `interface{ [3]int | [4]int }` (e.g. rivo/uniseg)
            let mut bdepth = 1usize;
            while bdepth > 0 {
                let t = cursor
                    .tokens
                    .next()
                    .ok_or_else(|| cursor.error("unterminated inline interface constraint"))?;
                match t.text {
                    "{" => {
                        bdepth += 1;
                        constraint.push('{');
                    }
                    "}" => {
                        bdepth -= 1;
                        if bdepth > 0 {
                            constraint.push('}');
                        }
                    }
                    ";" => {}
                    other => constraint.push_str(other),
                }
            }
            if constraint.is_empty() {
                constraint.push_str("any");
            }
        } else {
            loop {
                if cursor.consume("~") {
                    constraint.push('~');
                }
                if cursor.consume("[") {
                    constraint.push('[');
                    let mut depth = 1usize;
                    while depth > 0 {
                        let t = cursor
                            .tokens
                            .next()
                            .ok_or_else(|| cursor.error("unterminated constraint array/slice"))?;
                        match t.text {
                            "[" => depth += 1,
                            "]" => depth -= 1,
                            _ => {}
                        }
                        constraint.push_str(t.text);
                    }
                }
                let ctok = cursor
                    .tokens
                    .next()
                    .ok_or_else(|| cursor.error("expected type parameter constraint"))?;
                constraint.push_str(ctok.text);
                // Go 1.26: parameterized / self-referential constraints like `Adder[A]`
                if cursor.consume("[") {
                    constraint.push('[');
                    let mut depth = 1usize;
                    while depth > 0 {
                        let t = cursor.tokens.next().ok_or_else(|| {
                            cursor.error("unterminated constraint type argument list")
                        })?;
                        match t.text {
                            "[" => depth += 1,
                            "]" => depth -= 1,
                            _ => {}
                        }
                        constraint.push_str(t.text);
                    }
                }
                if cursor.consume("|") {
                    constraint.push('|');
                } else {
                    break;
                }
            }
        }
        for n in names {
            params.push(GenericTypeParam {
                name: n.text.to_owned(),
                constraint: constraint.clone(),
            });
        }
        if cursor.consume("]") {
            break;
        }
        cursor.expect(",")?;
    }
    Ok(params)
}

pub(super) fn try_parse_generic_func_or_method<'a>(
    cursor: &mut Cursor<'a>,
    templates: &mut GenericTemplates<'a>,
) -> Go1Result<bool> {
    cursor.expect("func")?;
    // Case 1: Method on generic receiver `func (b Box[T]) Get() T` OR Go 1.27 generic method `func (c *Calc) Apply[T C](x T) T`
    if cursor.consume("(") {
        let mut recv_param_name: Option<&'a Token<'a>> = None;
        let mut recv_is_ptr = false;
        let base_tok: &'a Token<'a>;
        // Handle both named `(r [*]T[...])` and unnamed `([*]T[...])` receivers
        if cursor.consume("*") {
            recv_is_ptr = true;
            base_tok = cursor.expect_identifier()?;
        } else {
            let first = cursor.expect_identifier()?;
            if cursor.peek().is_some_and(|t| matches!(t.text, ")" | "[")) {
                base_tok = first;
            } else {
                recv_param_name = Some(first);
                recv_is_ptr = cursor.consume("*");
                base_tok = cursor.expect_identifier()?;
            }
        }
        let mut recv_type_params = Vec::new();
        if cursor.consume("[") {
            while !cursor.consume("]") {
                recv_type_params.push(cursor.expect_identifier()?.text.to_owned());
                if cursor.consume("]") {
                    break;
                }
                cursor.expect(",")?;
            }
        }
        cursor.expect(")")?;
        let method_name = cursor.expect_identifier()?;
        let method_type_params = if cursor.peek().is_some_and(|t| t.text == "[") {
            parse_generic_type_params(cursor)?
        } else {
            Vec::new()
        };
        if recv_type_params.is_empty() && method_type_params.is_empty() {
            return Ok(false);
        }
        let (param_specs, result_specs, body, variadic) = capture_generic_sig_and_body(cursor)?;
        let tpl = GenericMethodTemplate {
            file: cursor.file,
            recv_param_name,
            recv_is_ptr,
            recv_type_params,
            method_type_params,
            method_name,
            param_specs,
            result_specs,
            body,
            variadic,
        };
        if !tpl.recv_type_params.is_empty() {
            templates
                .methods
                .entry(base_tok.text.to_owned())
                .or_default()
                .push(tpl);
        } else {
            templates
                .generic_methods
                .insert((base_tok.text.to_owned(), method_name.text.to_owned()), tpl);
        }
        return Ok(true);
    }
    // Case 2: Generic function `func Name[T C](...) ... { ... }`
    let name = cursor.expect_identifier()?;
    if !cursor.peek().is_some_and(|t| t.text == "[") {
        return Ok(false);
    }
    let type_params = parse_generic_type_params(cursor)?;
    let (param_specs, result_specs, body, variadic) = capture_generic_sig_and_body(cursor)?;
    templates.funcs.insert(
        name.text.to_owned(),
        GenericFuncTemplate {
            file: cursor.file,
            type_params,
            param_specs,
            result_specs,
            body,
            variadic,
        },
    );
    Ok(true)
}

#[allow(clippy::type_complexity)]
pub(super) fn capture_generic_sig_and_body<'a>(
    cursor: &mut Cursor<'a>,
) -> Go1Result<(
    Vec<(&'a Token<'a>, &'a [Token<'a>])>,
    Vec<(Option<&'a Token<'a>>, &'a [Token<'a>])>,
    &'a [Token<'a>],
    bool,
)> {
    cursor.expect("(")?;
    let mut param_specs = Vec::new();
    let mut variadic = false;
    while !cursor.consume(")") {
        let mut names = vec![cursor.expect_identifier()?];
        while cursor.consume(",") {
            names.push(cursor.expect_identifier()?);
        }
        let ty_toks = capture_type_until(cursor, &[",", ")"]);
        if ty_toks.first().is_some_and(|t| t.text == "...") {
            variadic = true;
        }
        for n in names {
            param_specs.push((n, ty_toks));
        }
        if cursor.consume(")") {
            break;
        }
        cursor.expect(",")?;
        if cursor.consume(")") {
            break;
        }
    }
    let mut result_specs: Vec<(Option<&'a Token<'a>>, &'a [Token<'a>])> = Vec::new();
    if cursor.consume("(") {
        while !cursor.consume(")") {
            let chunk = capture_type_until(cursor, &[",", ")"]);
            // Support named results like `(value V, found bool)` or `(a, b int)`
            if chunk.len() >= 2
                && is_identifier(chunk[0].text)
                && GoType::from_builtin_name(chunk[0].text).is_none()
                && !matches!(chunk[1].text, "[" | ".")
            {
                result_specs.push((Some(&chunk[0]), &chunk[1..]));
            } else {
                result_specs.push((None, chunk));
            }
            if cursor.consume(")") {
                break;
            }
            cursor.expect(",")?;
            if cursor.consume(")") {
                break;
            }
        }
    } else if cursor.peek().is_some_and(|t| t.text != "{") {
        result_specs.push((None, capture_type_until(cursor, &["{"])));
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
    Ok((param_specs, result_specs, body, variadic))
}
