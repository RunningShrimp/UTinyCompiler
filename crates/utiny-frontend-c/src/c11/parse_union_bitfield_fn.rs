use super::*;

/// Finishes a named bit-field declared directly as a union member
/// (`unsigned all : 16;` in uapi/linux/hdreg.h): validates the width against
/// the base integer type and consumes the terminating `;`. The field joins
/// the union like a same-typed member (offset 0); the direct-bit-field
/// container is all the union layout needs for hdreg.h consumers.
pub(super) fn finish_named_union_bitfield(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
    fty: &C11Type,
    fspan: Range<usize>,
) -> C11Result<()> {
    let colon_span = tokens[*index].span.clone();
    *index += 1;
    let width = parse_const_i128(tokens, index, file, source_len, env)?;
    if width <= 0 {
        return Err(c11_error(
            file,
            fspan,
            "E-TYPE-BITFIELD",
            "type_check",
            "named bit-field width must be positive",
        ));
    }
    if !fty.is_integer() {
        return Err(c11_error(
            file,
            fspan,
            "E-TYPE-BITFIELD",
            "type_check",
            "bit-field must have an integer or _Bool type",
        ));
    }
    let Some((unit_bytes, _)) = env.size_and_align(fty) else {
        return Err(c11_error(
            file,
            fspan,
            "E-TYPE-INCOMPLETE",
            "type_check",
            "union member has incomplete type",
        ));
    };
    let unit_bits = u32::from(unit_bytes as u8) * 8;
    if width > i128::from(unit_bits) {
        return Err(c11_error(
            file,
            colon_span,
            "E-TYPE-BITFIELD",
            "type_check",
            format!("bit-field width {width} exceeds type width {unit_bits}"),
        ));
    }
    expect_slice_sym(tokens, index, ";", file, source_len)?;
    Ok(())
}
