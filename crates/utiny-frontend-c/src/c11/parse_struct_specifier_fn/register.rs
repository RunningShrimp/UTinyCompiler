use super::layout::StructLayout;
use super::*;

/// Interns the finished layout and records it under its tag: replaces the
/// reserved placeholder, accepts an identical redefinition, or adds a new
/// definition and fails on a conflicting one.
pub(super) fn register_struct(
    layout: StructLayout,
    reserved_id: Option<(usize, TypeId)>,
    tag_name: String,
    tag_span: Range<usize>,
    file: &str,
    saw_flex: bool,
    env: &mut C11TypeEnv,
) -> C11Result<usize> {
    let StructLayout {
        fields,
        ir_fields,
        size,
        max_align,
        flex_member,
    } = layout;
    let has_flex_array = flex_member.is_some();
    let _ = saw_flex;
    let flex_ir = flex_member.as_ref().map(|(name, fty, byte_offset, align)| {
        let elem_ty = flex_member_elem_type(fty);
        StructFlexMember {
            name: name.clone(),
            elem: env.intern_ir(&elem_ty),
            byte_offset: *byte_offset,
            align: *align,
        }
    });
    let flex_digest = flex_member
        .as_ref()
        .map(|(name, _, offset, align)| (name.as_str(), *offset, *align));
    let def_digest = digest_bytes(
        format!(
            "c11.struct:{tag_name}:{ir_fields:?}:{size}:{max_align}:{has_flex_array}:{flex_digest:?}"
        )
        .as_bytes(),
    );

    if let Some((id, placeholder_ir)) = reserved_id {
        env.table.set_entry(
            placeholder_ir,
            TypeKind::Struct {
                nominal_id: NominalId {
                    profile: C11_PROFILE.to_owned(),
                    file: file.to_owned(),
                    name: tag_name.clone(),
                    def_digest: def_digest.clone(),
                },
                fields: ir_fields,
                size,
                align: max_align,
                has_flex_array,
                flex_member: flex_ir.clone(),
            },
        );
        env.structs[id] = C11StructDef {
            name: tag_name,
            file: file.to_owned(),
            span: tag_span,
            fields,
            size,
            align: max_align,
            has_flex_array,
            flex_member,
            ir_id: placeholder_ir,
            def_digest,
            complete: true,
        };
        return Ok(id);
    }

    if let Some(existing_id) = env.lookup_struct_tag_in_current_scope(&tag_name) {
        if env.structs[existing_id].def_digest == def_digest {
            return Ok(existing_id);
        }
        return Err(c11_error(
            file,
            tag_span,
            "E-TYPE-STRUCT-FIELD",
            "type_check",
            format!("conflicting redefinition of struct {tag_name}"),
        ));
    }

    let ir_id = env.table.intern(TypeKind::Struct {
        nominal_id: NominalId {
            profile: C11_PROFILE.to_owned(),
            file: file.to_owned(),
            name: tag_name.clone(),
            def_digest: def_digest.clone(),
        },
        fields: ir_fields,
        size,
        align: max_align,
        has_flex_array,
        flex_member: flex_ir,
    });
    let id = env.structs.len();
    env.structs.push(C11StructDef {
        name: tag_name.clone(),
        file: file.to_owned(),
        span: tag_span,
        fields,
        size,
        align: max_align,
        has_flex_array,
        flex_member,
        ir_id,
        def_digest,
        complete: true,
    });
    env.define_struct_tag(tag_name, id);
    Ok(id)
}
