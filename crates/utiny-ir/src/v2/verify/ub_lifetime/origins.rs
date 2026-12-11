//! Value-origin encoding shared by the heap-lifecycle replay.
//!
//! The replay stack carries `Option<u32>` origins: small ordinals are heap
//! allocation sites, the reserved high band marks synthetic parameter slots
//! (a callee effect on a parameter flows back to the caller's allocation),
//! and `NULL_ORIGIN` marks the proven-null constant, which survives pointer
//! casts that preserve pointer identity.

/// Synthetic origin for parameter slots: parameters enter a function as
/// tracked values so an interprocedural free effect (a callee releasing its
/// parameter) can flow back to the caller's allocation site.
pub(super) const PARAM_SITE_BASE: u32 = 1 << 30;

/// Synthetic origin for the proven-null constant (`ConstNull`). Casts that
/// preserve pointer identity keep this origin, so a null constant stays
/// provably null through implicit widenings on the way to a call.
pub(super) const NULL_ORIGIN: u32 = PARAM_SITE_BASE - 1;

/// Synthetic origin for the result slot of a callee whose sole result is
/// definitely released on every return path (T30): the caller receives a
/// dangling pointer, so dereferencing (or storing through, or taking a
/// field address with) it reports use-after-free against the caller.
pub(super) const FREED_RETURN_ORIGIN: u32 = PARAM_SITE_BASE - 2;

pub(super) fn param_site(k: usize) -> u32 {
    PARAM_SITE_BASE + k as u32
}

/// The parameter index behind a (synthetic) parameter origin.
pub(super) fn param_index(origin: u32) -> usize {
    (origin - PARAM_SITE_BASE) as usize
}

/// Whether an origin denotes a (synthetic) parameter slot of this function.
pub(super) fn is_param_origin(origin: u32) -> bool {
    origin >= PARAM_SITE_BASE
}
