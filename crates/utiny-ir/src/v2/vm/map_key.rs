use super::*;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum CanonicalMapKey {
    Bool(bool),
    SignedInt(i64),
    UnsignedInt(u64),
    Float(u64, u64), // (total-order bits or u64::MAX for NaN, nan_seq)
    Complex(Box<CanonicalMapKey>, Box<CanonicalMapKey>),
    String(Vec<u8>),
    Pointer(u64, i64, u64),
    Array(Vec<CanonicalMapKey>),
    Struct(Vec<CanonicalMapKey>),
    TaggedEnum(u32, Vec<CanonicalMapKey>),
    Interface(u32, Option<Box<CanonicalMapKey>>),
    Chan(Option<u64>),
}

fn sortable_f32_bits(bits: u32) -> (u64, bool) {
    let f = f32::from_bits(bits);
    if f.is_nan() {
        return (u64::MAX, true);
    }
    let b = if f == 0.0 { 0_u32 } else { bits };
    let ordered = if (b & 0x8000_0000) != 0 {
        !b
    } else {
        b ^ 0x8000_0000
    };
    (u64::from(ordered), false)
}

fn sortable_f64_bits(bits: u64) -> (u64, bool) {
    let f = f64::from_bits(bits);
    if f.is_nan() {
        return (u64::MAX, true);
    }
    let b = if f == 0.0 { 0_u64 } else { bits };
    let ordered = if (b & 0x8000_0000_0000_0000) != 0 {
        !b
    } else {
        b ^ 0x8000_0000_0000_0000
    };
    (ordered, false)
}

/// Converts a verified comparable `VmValue` into a canonical totally-ordered key.
/// Returns `(key, contains_nan)`.
fn canonicalize_map_key(val: &VmValue, nan_seq: u64) -> (CanonicalMapKey, bool) {
    match val {
        VmValue::Bool { value } => (CanonicalMapKey::Bool(*value), false),
        VmValue::Int {
            width,
            signed,
            bits,
        } => {
            if *signed {
                (
                    CanonicalMapKey::SignedInt(sign_extend(*bits, width.bits())),
                    false,
                )
            } else {
                (
                    CanonicalMapKey::UnsignedInt(truncate_bits(*bits, width.bits())),
                    false,
                )
            }
        }
        VmValue::Float32 { bits } => {
            let (ord, is_nan) = sortable_f32_bits(*bits);
            (
                CanonicalMapKey::Float(ord, if is_nan { nan_seq } else { 0 }),
                is_nan,
            )
        }
        VmValue::Float64 { bits } => {
            let (ord, is_nan) = sortable_f64_bits(*bits);
            (
                CanonicalMapKey::Float(ord, if is_nan { nan_seq } else { 0 }),
                is_nan,
            )
        }
        VmValue::Complex64 { re_bits, im_bits } => {
            let (ro, rn) = sortable_f32_bits(*re_bits);
            let (io, in_) = sortable_f32_bits(*im_bits);
            let any_nan = rn || in_;
            (
                CanonicalMapKey::Complex(
                    Box::new(CanonicalMapKey::Float(
                        ro,
                        if any_nan { nan_seq } else { 0 },
                    )),
                    Box::new(CanonicalMapKey::Float(
                        io,
                        if any_nan { nan_seq } else { 0 },
                    )),
                ),
                any_nan,
            )
        }
        VmValue::Complex128 { re_bits, im_bits } => {
            let (ro, rn) = sortable_f64_bits(*re_bits);
            let (io, in_) = sortable_f64_bits(*im_bits);
            let any_nan = rn || in_;
            (
                CanonicalMapKey::Complex(
                    Box::new(CanonicalMapKey::Float(
                        ro,
                        if any_nan { nan_seq } else { 0 },
                    )),
                    Box::new(CanonicalMapKey::Float(
                        io,
                        if any_nan { nan_seq } else { 0 },
                    )),
                ),
                any_nan,
            )
        }
        VmValue::String { bytes } => (CanonicalMapKey::String(bytes.clone()), false),
        VmValue::Pointer { handle } => {
            if handle.is_null() {
                (CanonicalMapKey::Pointer(0, 0, 0), false)
            } else {
                (
                    CanonicalMapKey::Pointer(handle.alloc_id, handle.offset, handle.generation),
                    false,
                )
            }
        }
        VmValue::Array { elems, .. } => {
            let mut out = Vec::with_capacity(elems.len());
            let mut any_nan = false;
            for e in elems {
                let (k, n) = canonicalize_map_key(e, nan_seq);
                any_nan |= n;
                out.push(k);
            }
            (CanonicalMapKey::Array(out), any_nan)
        }
        VmValue::Struct { fields, .. } => {
            let mut out = Vec::with_capacity(fields.len());
            let mut any_nan = false;
            for f in fields {
                let (k, n) = canonicalize_map_key(f, nan_seq);
                any_nan |= n;
                out.push(k);
            }
            (CanonicalMapKey::Struct(out), any_nan)
        }
        VmValue::TaggedEnum { tag, fields, .. } => {
            let mut out = Vec::with_capacity(fields.len());
            let mut any_nan = false;
            for f in fields {
                let (k, n) = canonicalize_map_key(f, nan_seq);
                any_nan |= n;
                out.push(k);
            }
            (CanonicalMapKey::TaggedEnum(*tag, out), any_nan)
        }
        VmValue::Interface {
            concrete_ty,
            payload,
            ..
        } => match (concrete_ty, payload) {
            (Some(ct), Some(p)) => {
                let (k, n) = canonicalize_map_key(p, nan_seq);
                (CanonicalMapKey::Interface(ct.0, Some(Box::new(k))), n)
            }
            _ => (CanonicalMapKey::Interface(0, None), false),
        },
        VmValue::Chan { chan_id, .. } => (CanonicalMapKey::Chan(*chan_id), false),
        _ => unreachable!("verified comparable map key"),
    }
}

pub(super) struct DeterministicMap {
    pub(super) entries: BTreeMap<CanonicalMapKey, (VmValue, VmValue)>,
    next_nan_seq: u64,
}

impl DeterministicMap {
    pub(super) fn new() -> Self {
        Self {
            entries: BTreeMap::new(),
            next_nan_seq: 1,
        }
    }

    pub(super) fn get(&self, key: &VmValue) -> Option<&VmValue> {
        let (ck, has_nan) = canonicalize_map_key(key, 0);
        if has_nan {
            return None;
        }
        self.entries.get(&ck).map(|(_, v)| v)
    }

    pub(super) fn set(&mut self, key: VmValue, val: VmValue) {
        let seq = self.next_nan_seq;
        let (ck, has_nan) = canonicalize_map_key(&key, seq);
        if has_nan {
            self.next_nan_seq += 1;
        }
        self.entries.insert(ck, (key, val));
    }

    pub(super) fn delete(&mut self, key: &VmValue) {
        let (ck, has_nan) = canonicalize_map_key(key, 0);
        if !has_nan {
            self.entries.remove(&ck);
        }
    }
}
