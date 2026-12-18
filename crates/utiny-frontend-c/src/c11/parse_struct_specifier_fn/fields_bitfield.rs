//! Bit-field struct members (C11 6.7.2.1p1): anonymous and named, plus
//! the GNU/C11 comma list that shares one base type across declarators.

use super::fields::ParsedField;
use super::*;

/// Parses `: width` after the base type for an anonymous bit-field. Returns
/// whether a `,` continues the declaration list.
#[allow(clippy::too_many_arguments)]
pub(super) fn parse_anon_bitfield(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
    fields: &mut Vec<ParsedField>,
    extra_declarator: &mut Option<(C11Type, Qualifiers)>,
    shared_base: (C11Type, Qualifiers),
    ty: C11Type,
    colon_span: Range<usize>,
) -> C11Result<bool> {
    *index += 1;
    let width = parse_const_i128(tokens, index, file, source_len, env)?;
    if width < 0 {
        return Err(c11_error(
            file,
            colon_span.clone(),
            "E-TYPE-BITFIELD",
            "type_check",
            "bit-field width cannot be negative",
        ));
    }
    let continues_list = matches!(
        tokens.get(*index),
        Some(Token { kind: TokenKind::Symbol(s), .. }) if s == ","
    );
    if continues_list {
        *extra_declarator = Some(shared_base);
        *index += 1;
    }
    fields.push(ParsedField {
        name: None,
        ty,
        bf_width: Some(width as u32),
        span: colon_span,
        is_flex: false,
        is_anon: false,
        facts: TypeAttrFacts::none(),
    });
    if !continues_list {
        expect_slice_sym(tokens, index, ";", file, source_len)?;
    }
    Ok(continues_list)
}

/// Parses `: width` after a named declarator for a named bit-field. Returns
/// whether a `,` continues the declaration list.
#[allow(clippy::too_many_arguments)]
pub(super) fn parse_named_bitfield(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
    fields: &mut Vec<ParsedField>,
    extra_declarator: &mut Option<(C11Type, Qualifiers)>,
    shared_base: (C11Type, Qualifiers),
    ty: C11Type,
    name: String,
    span: Range<usize>,
) -> C11Result<bool> {
    *index += 1;
    let width = parse_const_i128(tokens, index, file, source_len, env)?;
    if width <= 0 {
        return Err(c11_error(
            file,
            span.clone(),
            "E-TYPE-BITFIELD",
            "type_check",
            "named bit-field width must be positive",
        ));
    }
    let continues_list = matches!(
        tokens.get(*index),
        Some(Token { kind: TokenKind::Symbol(s), .. }) if s == ","
    );
    if continues_list {
        *extra_declarator = Some(shared_base);
        *index += 1;
    }
    fields.push(ParsedField {
        name: Some(name),
        ty,
        bf_width: Some(width as u32),
        span,
        is_flex: false,
        is_anon: false,
        facts: TypeAttrFacts::none(),
    });
    if !continues_list {
        expect_slice_sym(tokens, index, ";", file, source_len)?;
    }
    Ok(continues_list)
}
