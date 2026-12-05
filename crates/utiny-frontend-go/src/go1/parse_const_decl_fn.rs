use super::*;

pub(super) fn parse_const_decl<'a>(
    cursor: &mut Cursor<'a>,
    out: &mut Vec<RawConstDecl<'a>>,
) -> Go1Result<()> {
    cursor.expect("const")?;
    if cursor.consume("(") {
        let mut iota: i64 = 0;
        let mut last_ty: Option<&'a [Token<'a>]> = None;
        let mut last_expr: Option<&'a [Token<'a>]> = None;
        while !cursor.consume(")") {
            if cursor.consume(";") {
                continue;
            }
            let name = cursor.expect_identifier()?;
            let explicit_ty = capture_optional_const_type(cursor);
            let expr_tokens = if cursor.consume("=") {
                let slice = consume_until_semicolon_or_rparen(cursor);
                last_ty = explicit_ty;
                last_expr = Some(slice);
                slice
            } else {
                last_expr.ok_or_else(|| cursor.error("missing value in const declaration"))?
            };
            let _ = cursor.consume(";");
            out.push(RawConstDecl {
                file: cursor.file,
                name,
                ty_tokens: explicit_ty.or(last_ty),
                expr_tokens,
                iota,
            });
            iota += 1;
        }
        let _ = cursor.consume(";");
    } else {
        let name = cursor.expect_identifier()?;
        let ty_tokens = capture_optional_const_type(cursor);
        cursor.expect("=")?;
        let expr_tokens = consume_until_semicolon_or_rparen(cursor);
        let _ = cursor.consume(";");
        out.push(RawConstDecl {
            file: cursor.file,
            name,
            ty_tokens,
            expr_tokens,
            iota: 0,
        });
    }
    Ok(())
}

pub(super) fn capture_optional_const_type<'a>(cursor: &mut Cursor<'a>) -> Option<&'a [Token<'a>]> {
    let slice = cursor.tokens.as_slice();
    if slice.is_empty() || matches!(slice[0].text, "=" | ";" | ")") {
        return None;
    }
    let mut consumed = 0_usize;
    while let Some(tok) = cursor.peek() {
        if matches!(tok.text, "=" | ";" | ")") {
            break;
        }
        cursor.tokens.next();
        consumed += 1;
    }
    (consumed > 0).then_some(&slice[..consumed])
}

pub(super) fn consume_until_semicolon_or_rparen<'a>(cursor: &mut Cursor<'a>) -> &'a [Token<'a>] {
    let start_slice = cursor.tokens.as_slice();
    let mut depth = 0_usize;
    let mut consumed = 0_usize;
    while let Some(tok) = cursor.peek() {
        if depth == 0 && matches!(tok.text, ";" | ")") {
            break;
        }
        match tok.text {
            "(" | "[" | "{" => depth += 1,
            ")" | "]" | "}" => depth = depth.saturating_sub(1),
            _ => {}
        }
        cursor.tokens.next();
        consumed += 1;
    }
    &start_slice[..consumed]
}

pub(crate) struct Token<'a> {
    pub(crate) text: &'a str,
    pub(crate) span: Range<usize>,
    pub(crate) ends_line: bool,
}

pub(crate) struct ReceiverSpec {
    pub(crate) base_type_name: String,
    pub(crate) is_pointer: bool,
    pub(crate) ty: GoType,
}

pub(crate) struct FunctionDecl<'a> {
    pub(crate) file: &'a str,
    pub(crate) canonical_name: String,
    pub(crate) name: &'a Token<'a>,
    pub(crate) receiver: Option<ReceiverSpec>,
    pub(crate) params: Vec<Parameter<'a>>,
    pub(crate) results: Vec<GoType>,
    pub(crate) result_names: Vec<Option<&'a Token<'a>>>,
    pub(crate) body: &'a [Token<'a>],
    pub(crate) synth_init: Option<&'a [Token<'a>]>,
    pub(crate) variadic: bool,
}

pub(crate) struct Parameter<'a> {
    pub(crate) name: &'a Token<'a>,
    pub(crate) ty: GoType,
}
