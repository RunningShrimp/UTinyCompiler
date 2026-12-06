use super::*;

mod fields;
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
    let layout = layout::layout_struct_fields(parsed_fields, file, env, &tag_span)?;
    let id =
        register::register_struct(layout, reserved_id, tag_name, tag_span, file, saw_flex, env)?;
    Ok(C11Type::Struct(id))
}
