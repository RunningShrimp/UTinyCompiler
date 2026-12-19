//! The value `__builtin_object_size` reports for an object path.

use super::path_fn::ObjectPath;
use super::*;

/// "Unknown": `(size_t)-1` for types 0/1, 0 for their "or 0" forms 2/3.
pub(super) fn unknown_object_size(kind: u8) -> u64 {
    if kind & 2 == 0 { u64::MAX } else { 0 }
}

/// The bytes left in the part `kind` asks about: the complete object for
/// types 0/2; for types 1/3 the innermost member or array, or the complete
/// object when the address went through neither. A part that is not
/// statically known answers "unknown".
pub(super) fn object_size(path: &ObjectPath, env: &C11TypeEnv, kind: u8) -> u64 {
    let whole = || {
        let (ty, offset) = path.whole()?;
        let (size, _) = env.size_and_align(&ty)?;
        Some((i128::from(size), offset))
    };
    let region = if kind & 1 == 0 {
        whole()
    } else {
        path.region().or_else(whole)
    };
    region.map_or_else(
        || unknown_object_size(kind),
        |(size, offset)| remaining_bytes(size, offset),
    )
}

/// Bytes from `offset` to the end of a region of `size` bytes; 0 once the
/// byte is at or past the end, and before the start, as in clang.
fn remaining_bytes(size: i128, offset: i128) -> u64 {
    if offset < 0 {
        0
    } else {
        (size - offset).max(0) as u64
    }
}
