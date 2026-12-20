//! Abstract type-name declarators for GNU builtins that take type names
//! (`__builtin_types_compatible_p`, kernel DEFINE_IDTENTRY_SYSVEC static
//! asserts): pointer stars, arrays and `ret (*)(params)` function pointers,
//! without the parameter-array decay that `parse_declarator_impl` applies.

use super::parse_fn_param_list_fn::parse_fn_param_list;
use super::*;

/// Parses the abstract declarator after a specifier-qualifier list.
pub(crate) fn parse_abstract_type_name(
    base: C11Type,
    base_quals: Qualifiers,
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<C11Type> {
    let (ty, _final_quals, _had_stars) =
        parse_pointer_stars_with_attrs(base, base_quals, tokens, index, file, source_len, env)?;
    if !super::parse_declaration_attribute_fn::paren_declarator_starts_fn_ptr(tokens, *index) {
        return parse_array_suffixes(ty, tokens, index, file, source_len, env);
    }
    *index += 1; // `(`
    while is_declaration_attribute_start(tokens, *index) {
        consume_declaration_attribute(tokens, index, file, source_len)?;
    }
    expect_slice_sym(tokens, index, "*", file, source_len)?;
    let mut ptr_quals = Qualifiers::default();
    while let Some(Token {
        kind: TokenKind::Keyword(k),
        ..
    }) = tokens.get(*index)
    {
        match k.as_str() {
            "const" => ptr_quals.is_const = true,
            "volatile" => ptr_quals.is_volatile = true,
            "restrict" => ptr_quals.is_restrict = true,
            _ => break,
        }
        *index += 1;
    }
    while is_declaration_attribute_start(tokens, *index) {
        consume_declaration_attribute(tokens, index, file, source_len)?;
    }
    expect_slice_sym(tokens, index, ")", file, source_len)?;
    if matches!(
        tokens.get(*index),
        Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "["
    ) {
        let arr = parse_array_suffixes(ty, tokens, index, file, source_len, env)?;
        let ptr = C11Type::Pointer {
            target: Box::new(arr),
            quals: ptr_quals,
        };
        env.intern_ir(&ptr);
        return Ok(ptr);
    }
    expect_slice_sym(tokens, index, "(", file, source_len)?;
    let (params, is_variadic) = parse_fn_param_list(tokens, index, file, source_len, env)?;
    let fptr = C11Type::FuncPtr {
        params,
        return_type: Box::new(ty),
        is_variadic,
    };
    env.intern_ir(&fptr);
    Ok(fptr)
}
