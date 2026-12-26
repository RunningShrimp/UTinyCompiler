//! C-family aggregate layout helpers backed by `utiny_abi::TargetSpec`.

use utiny_abi::TargetSpec;

/// Byte size and natural alignment of one aggregate field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FieldSpec {
    pub size: u64,
    pub align: u64,
}

/// Computed layout for a C-family `struct`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StructLayout {
    pub offsets: Vec<u64>,
    pub size: u64,
    pub align: u64,
}

/// Computed layout for a C-family `union`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnionLayout {
    pub size: u64,
    pub align: u64,
}

/// Rounds `offset` up to the next multiple of `align` (power of two >= 1),
/// returning `None` on zero/non-power-of-two alignment or `u64` overflow.
pub fn align_up(offset: u64, align: u64) -> Option<u64> {
    if align == 0 || !align.is_power_of_two() {
        return None;
    }
    let mask = align - 1;
    offset.checked_add(mask).map(|v| v & !mask)
}

/// Computes offsets, total padded size, and effective alignment for a struct.
///
/// Honors `packed` (sets field alignment to 1) and `min_align` (e.g.
/// `__attribute__((aligned(N)))`). Returns `None` on invalid alignment or
/// arithmetic overflow.
pub fn compute_struct_layout(
    fields: &[FieldSpec],
    packed: bool,
    min_align: u64,
) -> Option<StructLayout> {
    if min_align != 0 && !min_align.is_power_of_two() {
        return None;
    }
    let mut offsets = Vec::with_capacity(fields.len());
    let mut cur: u64 = 0;
    let mut max_align: u64 = min_align.max(1);
    for field in fields {
        let f_align = if packed { 1 } else { field.align.max(1) };
        if !f_align.is_power_of_two() {
            return None;
        }
        cur = align_up(cur, f_align)?;
        offsets.push(cur);
        cur = cur.checked_add(field.size)?;
        max_align = max_align.max(f_align);
    }
    let size = align_up(cur, max_align)?;
    Some(StructLayout {
        offsets,
        size,
        align: max_align,
    })
}

/// Computes total padded size and effective alignment for a union.
pub fn compute_union_layout(
    fields: &[FieldSpec],
    packed: bool,
    min_align: u64,
) -> Option<UnionLayout> {
    if min_align != 0 && !min_align.is_power_of_two() {
        return None;
    }
    let mut max_size: u64 = 0;
    let mut max_align: u64 = min_align.max(1);
    for field in fields {
        let f_align = if packed { 1 } else { field.align.max(1) };
        if !f_align.is_power_of_two() {
            return None;
        }
        max_size = max_size.max(field.size);
        max_align = max_align.max(f_align);
    }
    let size = align_up(max_size, max_align)?;
    Some(UnionLayout {
        size,
        align: max_align,
    })
}

/// Pointer byte size and alignment for `target`.
pub fn ptr_layout(target: &TargetSpec) -> FieldSpec {
    let bytes = u64::from(target.pointer_width);
    FieldSpec {
        size: bytes,
        align: bytes,
    }
}

/// Scalar integer layout matching `TargetSpec`'s `i64:64-i128:128` datalayout.
/// Returns `None` for zero-width or unsupported widths (`> 128`).
pub fn scalar_int_layout(_target: &TargetSpec, bits: u32) -> Option<FieldSpec> {
    let bytes = match bits {
        1..=8 => 1,
        9..=16 => 2,
        17..=32 => 4,
        33..=64 => 8,
        65..=128 => 16,
        _ => return None,
    };
    Some(FieldSpec {
        size: bytes,
        align: bytes,
    })
}
