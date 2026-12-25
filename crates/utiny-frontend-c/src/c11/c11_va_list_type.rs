//! W13-A (VA-1 D, ABI-CC-07): the native C `__builtin_va_list` type.
//!
//! On x86-64 SysV `__builtin_va_list` is `struct __va_list_tag[1]`: 24 bytes,
//! 8-aligned (two 32-bit offsets and two pointers). It is registered as a
//! synthetic complete record plus an array-of-one typedef, so every existing C
//! array rule applies unchanged: `va_list ap;` is addressable storage, `ap`
//! decays to `struct __va_list_tag *` in a call or assignment, `&ap` is a
//! pointer to the array (`va_list *`) and a `va_list` parameter adjusts to a
//! pointer (C11 6.7.6.3p7).

use super::*;

/// The synthetic record tag. It is deliberately not entered in
/// `struct_by_name`: user source cannot spell it, and a TU that defines its
/// own `struct __va_list_tag` keeps working.
pub(crate) const VA_LIST_TAG: &str = "__va_list_tag";
/// The synthetic record's provenance string (its `file` field).
const VA_LIST_FILE: &str = "<builtin>";

/// The synthetic `struct __va_list_tag` id, when installed.
pub(crate) fn tag_id(env: &C11TypeEnv) -> Option<usize> {
    env.structs
        .iter()
        .position(|s| s.file == VA_LIST_FILE && s.name == VA_LIST_TAG)
}

/// Installs the synthetic record and the `__builtin_va_list` typedef.
pub(crate) fn install(env: &mut C11TypeEnv) {
    if tag_id(env).is_some() {
        return;
    }
    let void_ptr = C11Type::Pointer {
        target: Box::new(C11Type::Void),
        quals: Qualifiers::default(),
    };
    let layout: [(&str, C11Type, u64); 4] = [
        ("gp_offset", C11Type::UInt, 0),
        ("fp_offset", C11Type::UInt, 4),
        ("overflow_arg_area", void_ptr.clone(), 8),
        ("reg_save_area", void_ptr, 16),
    ];
    let size = 24u64;
    let align = 8u64;
    let mut fields = Vec::with_capacity(layout.len());
    let mut ir_fields = Vec::with_capacity(layout.len());
    for (name, ty, byte_offset) in layout {
        let ir_ty = env.intern_ir(&ty);
        fields.push(C11Field {
            name: name.to_owned(),
            ty,
            byte_offset,
            bitfield: None,
            is_anonymous: false,
        });
        ir_fields.push(StructFieldDef {
            name: name.to_owned(),
            ty: ir_ty,
            byte_offset,
            bitfield: None,
            embedded: false,
        });
    }
    let def_digest = digest_bytes(
        format!("c11.struct:{VA_LIST_TAG}:{ir_fields:?}:{size}:{align}:false").as_bytes(),
    );
    let ir_id = env.table.intern(TypeKind::Struct {
        nominal_id: NominalId {
            profile: C11_PROFILE.to_owned(),
            file: VA_LIST_FILE.to_owned(),
            name: VA_LIST_TAG.to_owned(),
            def_digest: def_digest.clone(),
        },
        fields: ir_fields,
        size,
        align,
        has_flex_array: false,
        flex_member: None,
    });
    let id = env.structs.len();
    env.structs.push(C11StructDef {
        name: VA_LIST_TAG.to_owned(),
        file: VA_LIST_FILE.to_owned(),
        span: 0..0,
        fields,
        size,
        align,
        has_flex_array: false,
        flex_member: None,
        ir_id,
        def_digest,
        complete: true,
    });
    let va_list = C11Type::Array(Box::new(C11Type::Struct(id)), 1);
    env.typedefs.insert(
        "__builtin_va_list".to_owned(),
        TypedefBinding {
            ty: va_list,
            fn_type: false,
            quals: Qualifiers::default(),
        },
    );
}
