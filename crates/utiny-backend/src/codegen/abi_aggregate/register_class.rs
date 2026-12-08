//! ABI-CC-03: the register classes of a small integer aggregate.
//!
//! The width of a coerced piece is measured, not guessed: SysV splits a
//! 9..=16-byte shape by eightbyte and the second piece is only as wide as the
//! bytes the field layout actually occupies there (a long followed by a char
//! is i64 + i8, three ints are i64 + i32). AAPCS64 uses i64 for every small
//! argument and the byte width for every small result.

use utiny_core::abi::{CcId, abi_target};

use super::*;

/// The calling convention of the target triple. The host fallback triple is
/// not one of the two ABI identities, so it falls back to the machine family.
pub(super) fn cc_id(triple: &str) -> CcId {
    abi_target(triple)
        .map(|target| target.cc_id)
        .unwrap_or_else(|| {
            if triple.starts_with("aarch64") || triple.starts_with("arm64") {
                CcId::Aapcs64
            } else {
                CcId::Sysv64
            }
        })
}

/// A register-sized aggregate that crosses in the integer register classes,
/// or None for anything that stays a first-class LLVM value.
pub(super) fn register_aggregate(
    table: &TypeTable,
    ty: TypeId,
    position: &str,
) -> DiagnosticResult<Option<(u64, TypeId)>> {
    let Some(size) = aggregate_size(table, ty) else {
        return Ok(None);
    };
    let resolved = table.unwrap_named(ty);
    if size == 0 {
        return Ok(None);
    }
    let align = table.align_of(resolved).unwrap_or(8);
    if align > 8 {
        return Err(native_codegen_error(
            "E-ABI-CC-UNSUPPORTED",
            format!(
                "{position}: a {size}-byte by-value aggregate is over-aligned (align {align} > 8); the over-aligned pass is not implemented (ABI-LAYOUT-05)"
            ),
            "pass the aggregate by pointer, or wait for the over-aligned ABI pass",
        ));
    }
    if contains_float(table, resolved, &mut BTreeSet::new()) {
        return Err(native_codegen_error(
            "E-ABI-CC-UNSUPPORTED",
            format!(
                "{position}: a {size}-byte by-value aggregate contains a floating-point field; the SSE and HFA register classes are not implemented (ABI-CC-03)"
            ),
            "pass the aggregate by pointer, or wait for the floating-point aggregate coercion",
        ));
    }
    Ok(Some((size, resolved)))
}

fn contains_float(table: &TypeTable, ty: TypeId, visited: &mut BTreeSet<TypeId>) -> bool {
    let resolved = table.unwrap_named(ty);
    if !visited.insert(resolved) {
        return false;
    }
    match table.get(resolved) {
        Some(TypeKind::Float { .. } | TypeKind::Complex { .. }) => true,
        Some(TypeKind::Struct { fields, .. }) => fields
            .iter()
            .any(|field| contains_float(table, field.ty, visited)),
        Some(TypeKind::Union { fields, .. }) => fields
            .iter()
            .any(|field| contains_float(table, field.ty, visited)),
        Some(TypeKind::Array { elem, .. }) => contains_float(table, *elem, visited),
        Some(
            TypeKind::Pointer { .. }
            | TypeKind::Func { .. }
            | TypeKind::Rc { .. }
            | TypeKind::RefCell { .. }
            | TypeKind::Map { .. }
            | TypeKind::Chan { .. }
            | TypeKind::Interface { .. }
            | TypeKind::DynValue,
        ) => false,
        _ => false,
    }
}

/// The integer width of a 1..=8-byte register piece.
fn width(bytes: u64) -> &'static str {
    match bytes {
        1 => "i8",
        2 => "i16",
        3 => "i24",
        4 => "i32",
        _ => "i64",
    }
}

pub(super) fn arg_chunks(table: &TypeTable, cc: CcId, resolved: TypeId, size: u64) -> Vec<Chunk> {
    match cc {
        CcId::Aapcs64 => {
            if size <= 8 {
                vec![Chunk {
                    offset: 0,
                    llvm: "i64".to_owned(),
                }]
            } else {
                vec![Chunk {
                    offset: 0,
                    llvm: "[2 x i64]".to_owned(),
                }]
            }
        }
        CcId::Sysv64 => {
            if size <= 8 {
                vec![Chunk {
                    offset: 0,
                    llvm: width(size).to_owned(),
                }]
            } else {
                let second = second_eightbyte_width(table, resolved, size);
                vec![
                    Chunk {
                        offset: 0,
                        llvm: "i64".to_owned(),
                    },
                    Chunk {
                        offset: 8,
                        llvm: width(second).to_owned(),
                    },
                ]
            }
        }
        CcId::WasmAbi => {
            // Unreachable through extern_sig: every wasm32 aggregate crosses
            // as a byval pointer before register coercion is considered.
            Vec::new()
        }
    }
}

pub(super) fn ret_chunk(table: &TypeTable, cc: CcId, resolved: TypeId, size: u64) -> String {
    match cc {
        CcId::Aapcs64 => {
            if size <= 8 {
                width(size).to_owned()
            } else {
                "[2 x i64]".to_owned()
            }
        }
        CcId::Sysv64 => {
            if size <= 8 {
                width(size).to_owned()
            } else {
                let second = second_eightbyte_width(table, resolved, size);
                format!("{{ i64, {} }}", width(second))
            }
        }
        CcId::WasmAbi => {
            // Unreachable through extern_sig; see arg_chunks.
            String::new()
        }
    }
}

/// The occupied width of the second eightbyte, measured from the field layout
/// (a long followed by a char occupies one byte, three ints occupy four).
fn second_eightbyte_width(table: &TypeTable, resolved: TypeId, size: u64) -> u64 {
    let mut occupied = vec![false; size as usize];
    mark_occupied(table, resolved, 0, &mut occupied);
    let mut width = 0;
    for (index, taken) in occupied.iter().enumerate().skip(8) {
        if *taken {
            width = index as u64 - 7;
        }
    }
    if width == 0 { 8 } else { width }
}

fn mark_occupied(table: &TypeTable, ty: TypeId, base: u64, occupied: &mut [bool]) {
    let resolved = table.unwrap_named(ty);
    let size = table.size_of(resolved).unwrap_or(0);
    match table.get(resolved) {
        Some(TypeKind::Struct { fields, .. }) => {
            for field in fields {
                if field.bitfield.is_some() {
                    mark_range(base, size, occupied);
                } else {
                    mark_occupied(table, field.ty, base + field.byte_offset, occupied);
                }
            }
        }
        Some(TypeKind::Union { .. }) => mark_range(base, size, occupied),
        Some(TypeKind::Array { elem, len }) => {
            let stride = table.size_of(*elem).unwrap_or(1).max(1);
            for index in 0..*len {
                mark_occupied(table, *elem, base + index * stride, occupied);
            }
        }
        _ => mark_range(base, size, occupied),
    }
}

fn mark_range(base: u64, size: u64, occupied: &mut [bool]) {
    let len = occupied.len();
    let start = (base as usize).min(len);
    let end = ((base + size) as usize).min(len);
    for byte in occupied.iter_mut().take(end).skip(start) {
        *byte = true;
    }
}
