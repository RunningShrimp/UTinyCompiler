use super::*;

mod fields;
mod fields_bitfield;
mod layout;
mod register;
mod tag;

/// Parses a struct specifier: tag and forward declarations, the member list,
/// the byte layout, then registration of the finished definition.
pub(super) fn parse_struct_specifier(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<C11Type> {
    let kw_span = tokens[*index].span.clone();
    *index += 1;
    // GNU attributes may sit between the keyword and the tag
    // (`struct __attribute__((packed)) inner { ... }`, compiler_attributes.h
    // idioms in kernel headers).
    while is_declaration_attribute_start(tokens, *index) {
        consume_declaration_attribute(tokens, index, file, source_len)?;
    }
    let (tag_name, tag_span) = tag::parse_struct_tag(tokens, index, env, &kw_span);
    if let Some(ty) =
        tag::resolve_forward_or_existing(tokens, index, file, env, tag_name.clone(), &tag_span)?
    {
        return Ok(ty);
    }
    *index += 1;

    let reserved_id = tag::reserve_incomplete_placeholder(&tag_name, &tag_span, file, env);
    let (parsed_fields, saw_flex) =
        fields::parse_struct_fields(tokens, index, file, source_len, env, &kw_span)?;
    // GNU attributes may trail the completed body
    // (`} __attribute__((packed));`): detect packed before the layout pass so
    // the definition lays out without padding (GCC `__attribute__((packed))`).
    let packed = scan_trailing_packed(tokens, index, file, source_len, env)?;
    let layout = layout::layout_struct_fields(parsed_fields, file, env, &tag_span, packed)?;
    let id =
        register::register_struct(layout, reserved_id, tag_name, tag_span, file, saw_flex, env)?;
    Ok(C11Type::Struct(id))
}

/// Consumes trailing GNU attributes and reports whether any of them is
/// `packed`/`__packed__` (the kernel `__packed` macro expands to exactly
/// that attribute spelling).
fn scan_trailing_packed(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<bool> {
    let _ = env;
    let mut packed = false;
    while is_declaration_attribute_start(tokens, *index) {
        let start = *index;
        consume_declaration_attribute(tokens, index, file, source_len)?;
        packed = packed
            || tokens[start..*index].iter().any(|t| {
                matches!(
                    &t.kind,
                    TokenKind::Ident(w) if matches!(w.as_str(), "packed" | "__packed__")
                )
            });
    }
    Ok(packed)
}
