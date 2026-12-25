use super::fields::ParsedField;
use super::*;

/// A parsed struct definition with every member placed at its byte offset.
pub(super) struct StructLayout {
    pub(super) fields: Vec<C11Field>,
    pub(super) ir_fields: Vec<StructFieldDef>,
    pub(super) size: u64,
    pub(super) max_align: u64,
    pub(super) flex_member: Option<(String, C11Type, u64, u64)>,
}

/// Places every parsed member: ordinary fields, bit-fields and the flexible
/// array member. Fails on an empty struct, an incomplete member type or a
/// definition above the 16 MiB by-value limit.
#[allow(clippy::too_many_lines)]
pub(super) fn layout_struct_fields(
    parsed_fields: Vec<ParsedField>,
    file: &str,
    env: &mut C11TypeEnv,
    tag_span: &Range<usize>,
    packed: bool,
    record_aligned: Option<u64>,
) -> C11Result<StructLayout> {
    if parsed_fields.is_empty() {
        if env.mode != CStandardMode::C11Native {
            return Err(c11_error(
                file,
                tag_span.clone(),
                "E-TYPE-EMPTY-STRUCT",
                "type_check",
                "C11 does not permit an empty struct",
            ));
        }
        // GNU extension: an empty struct has size 0 and alignment 1
        // (CONFIG-off member lists, linux/types.h kcov_common_handle_id).
        return Ok(StructLayout {
            fields: Vec::new(),
            ir_fields: Vec::new(),
            size: 0,
            max_align: 1,
            flex_member: None,
        });
    }

    let mut offset = 0_u64;
    let mut max_align = 1_u64;
    let mut active_bf: Option<(u64, u8, u32)> = None;
    let mut fields = Vec::new();
    let mut ir_fields = Vec::new();
    let mut flex_member: Option<(String, C11Type, u64, u64)> = None;

    for ParsedField {
        name: opt_name,
        ty: fty,
        bf_width: opt_bf_width,
        span: fspan,
        is_flex,
        is_anon,
        facts: ffacts,
    } in parsed_fields
    {
        if is_flex {
            active_bf = None;
            let elem_ty = flex_member_elem_type(&fty);
            let natural = env.size_and_align(&elem_ty).map_or(1, |(_, a)| a);
            let fa = if ffacts.packed {
                ffacts.aligned.unwrap_or(1)
            } else {
                ffacts.aligned.map_or(natural, |a| natural.max(a))
            };
            let flex_off = align_up(offset, if packed { 1 } else { fa });
            max_align = max_align.max(fa);
            if let Some(fname) = opt_name {
                flex_member = Some((fname, fty, flex_off, fa));
            }
            continue;
        }
        if let Some(bf_width) = opt_bf_width {
            if !fty.is_integer() {
                return Err(c11_error(
                    file,
                    fspan,
                    "E-TYPE-BITFIELD",
                    "type_check",
                    "bit-field must have an integer or _Bool type",
                ));
            }
            let (unit_bytes_u64, unit_align) = env.size_and_align(&fty).expect("int size");
            let unit_bytes = unit_bytes_u64 as u8;
            let unit_bits = u32::from(unit_bytes) * 8;
            if bf_width > unit_bits {
                return Err(c11_error(
                    file,
                    fspan,
                    "E-TYPE-BITFIELD",
                    "type_check",
                    format!("bit-field width {bf_width} exceeds type width {unit_bits}"),
                ));
            }
            if bf_width == 0 {
                active_bf = None;
                offset = align_up(offset, if packed { 1 } else { unit_align });
                max_align = max_align.max(unit_align);
                continue;
            }
            max_align = max_align.max(unit_align);
            let (unit_offset, bit_offset) = match active_bf {
                Some((uoff, ubytes, used))
                    if ubytes == unit_bytes && used + bf_width <= unit_bits =>
                {
                    active_bf = Some((uoff, ubytes, used + bf_width));
                    (uoff, used)
                }
                _ => {
                    offset = align_up(offset, if packed { 1 } else { unit_align });
                    let uoff = offset;
                    offset += unit_bytes_u64;
                    active_bf = Some((uoff, unit_bytes, bf_width));
                    (uoff, 0)
                }
            };
            if let Some(name) = opt_name {
                let signed = fty != C11Type::Bool && fty.int_info(env).is_some_and(|(_, s)| s);
                let bf_spec = BitFieldSpec {
                    bit_offset,
                    bit_width: bf_width,
                    storage_unit_offset: unit_offset,
                    storage_unit_bytes: unit_bytes,
                    signed,
                };
                let ir_ty = env.intern_ir(&fty);
                ir_fields.push(StructFieldDef {
                    name: name.clone(),
                    ty: ir_ty,
                    byte_offset: unit_offset,
                    bitfield: Some(bf_spec),
                    embedded: false,
                });
                fields.push(C11Field {
                    name,
                    ty: fty,
                    byte_offset: unit_offset,
                    bitfield: Some(bf_spec),
                    is_anonymous: false,
                });
            }
            continue;
        }
        active_bf = None;
        let (fsize, falign) = env.size_and_align(&fty).ok_or_else(|| {
            let code = if matches!(fty, C11Type::Struct(id) if !env.structs[id].complete) {
                "E-TYPE-STRUCT-FIELD"
            } else {
                "E-TYPE-INCOMPLETE"
            };
            c11_error(
                file,
                fspan.clone(),
                code,
                "type_check",
                "struct member has incomplete or recursive type",
            )
        })?;
        let falign = if ffacts.packed {
            ffacts.aligned.unwrap_or(1)
        } else {
            falign
        };
        offset = align_up(offset, if packed { 1 } else { falign });
        let byte_offset = offset;
        offset = offset.checked_add(fsize).ok_or_else(|| {
            c11_error(
                file,
                fspan,
                "E-IR-AGGREGATE-SIZE",
                "type_check",
                "struct size overflow",
            )
        })?;
        max_align = max_align.max(falign);
        let name = opt_name.expect("regular field has name");
        let ir_ty = env.intern_ir(&fty);
        ir_fields.push(StructFieldDef {
            name: name.clone(),
            ty: ir_ty,
            byte_offset,
            bitfield: None,
            embedded: false,
        });
        fields.push(C11Field {
            name,
            ty: fty,
            byte_offset,
            bitfield: None,
            is_anonymous: is_anon,
        });
    }

    let max_align = if packed { 1 } else { max_align };
    // Type-level `aligned(N)` raises the record alignment after the packed
    // reset and the size rounds to it (clang: struct {int a} aligned(16) is
    // 16 bytes, align 16).
    let max_align = max_align.max(record_aligned.unwrap_or(1));
    let size = align_up(offset, max_align);
    if size > MAX_BY_VALUE_AGGREGATE_BYTES {
        let mut diag = c11_error(
            file,
            tag_span.clone(),
            "E-IR-AGGREGATE-SIZE",
            "type_check",
            "struct exceeds the 16 MiB by-value aggregate limit",
        );
        diag.help = Box::new(vec![
            utiny_ir::v2::types::OVERSIZE_AGGREGATE_HELP.to_owned(),
        ]);
        return Err(diag);
    }
    Ok(StructLayout {
        fields,
        ir_fields,
        size,
        max_align,
        flex_member,
    })
}
