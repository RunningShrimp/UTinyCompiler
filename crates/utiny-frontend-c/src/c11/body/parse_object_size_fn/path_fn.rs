//! The object an address designates, for `__builtin_object_size`.

use super::*;

/// `whole` is the complete object the address lies in — its type and the
/// bytes from its start to the designated byte — or `None` for a pointer
/// whose object is not statically known (a parameter, a pointer variable).
/// `region` is the innermost member or array the byte lies in: its size and
/// the bytes from its own start. Types 0/2 read `whole`; types 1/3 read
/// `region`, falling back to the complete object when the address never
/// went through a member access or a subscript.
#[derive(Clone)]
pub(super) struct ObjectPath {
    whole: Option<(C11Type, i128)>,
    region: Option<(i128, i128)>,
}

impl ObjectPath {
    /// A complete object of a known type.
    pub(super) fn complete(ty: C11Type) -> Self {
        Self {
            whole: Some((ty, 0)),
            region: None,
        }
    }

    /// A pointer to an object that is not known.
    pub(super) fn unknown() -> Self {
        Self {
            whole: None,
            region: None,
        }
    }

    /// Whether any part of the address is known.
    pub(super) fn is_known(&self) -> bool {
        self.whole.is_some() || self.region.is_some()
    }

    pub(super) fn whole(&self) -> Option<(C11Type, i128)> {
        self.whole.clone()
    }

    pub(super) fn region(&self) -> Option<(i128, i128)> {
        self.region
    }

    /// An array designator decays: the array itself is the region.
    pub(super) fn decay(&mut self, array_bytes: i128) {
        self.region = Some((array_bytes, 0));
    }

    /// `[idx]` in an array of `len` elements of `elem` bytes.
    pub(super) fn subscript(&mut self, elem: i128, len: i128, idx: i128) {
        self.move_by(idx * elem);
        self.region = Some((len * elem, idx * elem));
    }

    /// Pointer arithmetic of `bytes`: the designated byte moves, the
    /// complete object and the region stay.
    pub(super) fn move_by(&mut self, bytes: i128) {
        if let Some((_, offset)) = self.whole.as_mut() {
            *offset += bytes;
        }
        if let Some((_, offset)) = self.region.as_mut() {
            *offset += bytes;
        }
    }

    /// `.member` of `size` bytes starting `offset` bytes into its container.
    pub(super) fn member(&mut self, offset: i128, size: i128) {
        self.move_by(offset);
        self.region = Some((size, 0));
    }
}
