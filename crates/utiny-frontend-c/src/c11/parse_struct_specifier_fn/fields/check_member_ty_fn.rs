//! Struct member type checks (fields.rs companion, W5-B 2026-12-18):
//! (1) a `typedef T name[]` member is the C99 6.7.2.1p18 flexible array
//! member (FAM) in the GNU dialect — the same representation as the
//! explicit `T m[]` spelling (element type + is_flex). The clang probe
//! (2026-12-18) accepts `typedef int a2[]; struct S { int n; a2 m; };`
//! with rc=0 and sizeof(struct S)==8, so this is legal, not an error;
//! strict profiles keep E-TYPE-INCOMPLETE at the member. (2) The
//! pre-existing GNU nesting acceptance for structs containing a FAM
//! (arch/x86/include/asm/setup_data.h) moved here unchanged.
use super::*;

pub(super) fn check_member_ty(
    fty: C11Type,
    parsed_fields: &[ParsedField],
    fspan: &Range<usize>,
    file: &str,
    env: &mut C11TypeEnv,
) -> C11Result<(C11Type, bool)> {
    let fty = if let C11Type::IncompleteArray(elem) = fty {
        if env.mode != CStandardMode::C11Native {
            return Err(c11_error(
                file,
                fspan.clone(),
                "E-TYPE-INCOMPLETE",
                "type_check",
                "struct member has incomplete array type",
            ));
        }
        if parsed_fields.iter().all(|f| f.name.is_none()) {
            return Err(c11_error(
                file,
                fspan.clone(),
                "E-TYPE-FLEX-ARRAY",
                "type_check",
                "flexible array member cannot be the sole member of a struct",
            ));
        }
        (*elem, true)
    } else {
        (fty, false)
    };
    // ISO C11 6.7.2.1p18 gives a flexible array member an incomplete type,
    // so a strictly conforming program cannot nest such a struct by value.
    // GNU C (gcc and clang) accepts the nesting and treats the member as
    // if the flexible array were a zero-length array: its size ends at the
    // first byte after the last non-flexible member and the alignment is
    // unchanged. linux-7.3.8 relies on this extension
    // (arch/x86/include/asm/setup_data.h `struct pci_setup_rom { struct
    // setup_data data; ... }`), so the GNU dialect accepts it while the
    // strict ISO profiles keep rejecting.
    if matches!(fty.0, C11Type::Struct(id) if env.structs[id].has_flex_array)
        && env.mode != CStandardMode::C11Native
    {
        return Err(c11_error(
            file,
            fspan.clone(),
            "E-TYPE-FLEX-ARRAY",
            "type_check",
            "struct with flexible array member cannot be nested by value",
        ));
    }
    Ok(fty)
}
