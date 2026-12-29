//! Pure aggregate ABI classification across SysV AMD64, AAPCS64 (including HFA),
//! and Wasm32 calling conventions.

use serde::{Deserialize, Serialize};

use crate::target::{CcId, TargetSpec};

/// Register class of a single eightbyte slot or scalar value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AbiClass {
    Integer,
    Float,
    Memory,
}

/// Primitive scalar leaf kind inside a flattened aggregate layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScalarAbiKind {
    Int(u16),
    Float(u16),
    Pointer,
}

/// Single flattened leaf field in a struct or union layout.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldLayout {
    pub offset: u64,
    pub size: u64,
    pub kind: ScalarAbiKind,
}

/// Target-independent flattened aggregate layout fed to [`classify_aggregate`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TypeLayout {
    pub size: u64,
    pub align: u64,
    pub fields: Vec<FieldLayout>,
}

/// How an aggregate parameter or return value is lowered at a C ABI boundary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArgPassMode {
    /// Zero-sized aggregate carries no register or memory transfer.
    Empty,
    /// Passed directly in the listed register classes (one entry per eightbyte).
    Direct(Vec<AbiClass>),
    /// Passed directly as a single scalar (used by Wasm32 single-field wrappers).
    DirectScalar(ScalarAbiKind),
    /// AAPCS64 Homogeneous Floating-Point Aggregate (1..=4 identical float leaves).
    Hfa { elem: ScalarAbiKind, count: u8 },
    /// Passed indirectly via `byval` / `sret` memory slot.
    Indirect,
}

/// Resulting ABI lowering decision for a single aggregate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AbiPlan {
    pub cc_id: CcId,
    pub size: u64,
    pub align: u64,
    pub mode: ArgPassMode,
}

/// Rejection reasons returned by [`classify_aggregate`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AbiError {
    OverAligned { align: u64 },
}

impl std::fmt::Display for AbiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AbiError::OverAligned { align } => {
                write!(
                    f,
                    "aggregate alignment {align} exceeds 16-byte ABI register boundary"
                )
            }
        }
    }
}

impl std::error::Error for AbiError {}

/// Classifies an aggregate parameter/return according to `target`'s calling convention.
pub fn classify_aggregate(target: &TargetSpec, layout: &TypeLayout) -> Result<AbiPlan, AbiError> {
    if layout.align > 16 {
        return Err(AbiError::OverAligned {
            align: layout.align,
        });
    }
    let mode = if layout.size == 0 {
        ArgPassMode::Empty
    } else {
        match target.cc_id {
            CcId::Sysv64 => classify_sysv64(layout),
            CcId::Aapcs64 => classify_aapcs64(layout),
            CcId::WasmAbi => classify_wasm(layout),
        }
    };
    Ok(AbiPlan {
        cc_id: target.cc_id,
        size: layout.size,
        align: layout.align,
        mode,
    })
}

fn classify_sysv64(layout: &TypeLayout) -> ArgPassMode {
    if layout.size > 16 {
        return ArgPassMode::Indirect;
    }
    if layout.size > 0 && layout.fields.is_empty() {
        return ArgPassMode::Indirect;
    }
    if layout
        .fields
        .iter()
        .any(|f| matches!(f.kind, ScalarAbiKind::Float(w) if w > 64))
    {
        return ArgPassMode::Indirect;
    }
    if layout
        .fields
        .iter()
        .any(|f| f.size > 1 && f.offset % f.size.min(8) != 0)
    {
        return ArgPassMode::Indirect;
    }
    let n_chunks = usize::try_from(layout.size.div_ceil(8)).unwrap_or(usize::MAX);
    let mut has_any = vec![false; n_chunks];
    let mut has_int = vec![false; n_chunks];
    for field in &layout.fields {
        let start = usize::try_from(field.offset / 8).unwrap_or(n_chunks);
        let end = usize::try_from(
            field
                .offset
                .saturating_add(field.size.max(1))
                .saturating_sub(1)
                / 8,
        )
        .unwrap_or(n_chunks);
        for chunk in start..=end.min(n_chunks.saturating_sub(1)) {
            has_any[chunk] = true;
            match field.kind {
                ScalarAbiKind::Float(_) => {}
                ScalarAbiKind::Int(_) | ScalarAbiKind::Pointer => has_int[chunk] = true,
            }
        }
    }
    let mut classes = Vec::with_capacity(n_chunks);
    for i in 0..n_chunks {
        if has_any[i] {
            classes.push(if has_int[i] {
                AbiClass::Integer
            } else {
                AbiClass::Float
            });
        }
    }
    if classes.is_empty() {
        return ArgPassMode::Indirect;
    }
    ArgPassMode::Direct(classes)
}

fn classify_aapcs64(layout: &TypeLayout) -> ArgPassMode {
    if let Some((elem, count)) = detect_hfa(layout) {
        return ArgPassMode::Hfa { elem, count };
    }
    if layout.size > 16 {
        return ArgPassMode::Indirect;
    }
    let n_chunks = usize::try_from(layout.size.div_ceil(8)).unwrap_or(usize::MAX);
    ArgPassMode::Direct(vec![AbiClass::Integer; n_chunks])
}

fn detect_hfa(layout: &TypeLayout) -> Option<(ScalarAbiKind, u8)> {
    if layout.fields.is_empty() || layout.size == 0 || layout.size > 32 {
        return None;
    }
    let first = match layout.fields[0].kind {
        ScalarAbiKind::Float(w) if w == 32 || w == 64 => ScalarAbiKind::Float(w),
        _ => return None,
    };
    let elem_size = layout.fields[0].size;
    if elem_size == 0 || layout.align < elem_size || layout.size % elem_size != 0 {
        return None;
    }
    let count = layout.size / elem_size;
    if count == 0 || count > 4 {
        return None;
    }
    let mut covered = [false; 4];
    for field in &layout.fields {
        if field.kind != first || field.size != elem_size || field.offset % elem_size != 0 {
            return None;
        }
        let slot = usize::try_from(field.offset / elem_size).ok()?;
        if slot >= count as usize {
            return None;
        }
        covered[slot] = true;
    }
    if !covered[..count as usize].iter().all(|&c| c) {
        return None;
    }
    Some((first, count as u8))
}

fn classify_wasm(layout: &TypeLayout) -> ArgPassMode {
    if layout.fields.len() == 1
        && layout.fields[0].offset == 0
        && layout.size == layout.fields[0].size
    {
        ArgPassMode::DirectScalar(layout.fields[0].kind)
    } else {
        ArgPassMode::Indirect
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AbiClass, AbiError, ArgPassMode, FieldLayout, ScalarAbiKind, TypeLayout, classify_aggregate,
    };
    use crate::target::TargetSpec;

    #[test]
    fn sysv_mixed_eightbyte_prefers_integer() {
        let sysv = TargetSpec::from_triple("x86_64-unknown-linux-gnu").unwrap();
        let mixed = TypeLayout {
            size: 16,
            align: 8,
            fields: vec![
                FieldLayout {
                    offset: 0,
                    size: 4,
                    kind: ScalarAbiKind::Int(32),
                },
                FieldLayout {
                    offset: 4,
                    size: 4,
                    kind: ScalarAbiKind::Float(32),
                },
                FieldLayout {
                    offset: 8,
                    size: 8,
                    kind: ScalarAbiKind::Float(64),
                },
            ],
        };
        assert_eq!(
            classify_aggregate(&sysv, &mixed).unwrap().mode,
            ArgPassMode::Direct(vec![AbiClass::Integer, AbiClass::Float])
        );
    }

    #[test]
    fn aapcs64_hfa_four_f32_and_wasm_single_scalar() {
        let aapcs = TargetSpec::from_triple("aarch64-apple-darwin").unwrap();
        let wasm = TargetSpec::from_triple("wasm32-unknown-unknown").unwrap();
        let vec4 = TypeLayout {
            size: 16,
            align: 4,
            fields: (0..4)
                .map(|i| FieldLayout {
                    offset: i * 4,
                    size: 4,
                    kind: ScalarAbiKind::Float(32),
                })
                .collect(),
        };
        assert_eq!(
            classify_aggregate(&aapcs, &vec4).unwrap().mode,
            ArgPassMode::Hfa {
                elem: ScalarAbiKind::Float(32),
                count: 4
            }
        );
        let wrap = TypeLayout {
            size: 4,
            align: 4,
            fields: vec![FieldLayout {
                offset: 0,
                size: 4,
                kind: ScalarAbiKind::Int(32),
            }],
        };
        assert_eq!(
            classify_aggregate(&wasm, &wrap).unwrap().mode,
            ArgPassMode::DirectScalar(ScalarAbiKind::Int(32))
        );
        let over = TypeLayout {
            size: 64,
            align: 32,
            fields: Vec::new(),
        };
        assert_eq!(
            classify_aggregate(&aapcs, &over),
            Err(AbiError::OverAligned { align: 32 })
        );
    }

    #[test]
    fn sysv_unaligned_packed_field_is_indirect() {
        let sysv = TargetSpec::from_triple("x86_64-unknown-linux-gnu").unwrap();
        let packed = TypeLayout {
            size: 9,
            align: 1,
            fields: vec![
                FieldLayout {
                    offset: 0,
                    size: 1,
                    kind: ScalarAbiKind::Int(8),
                },
                FieldLayout {
                    offset: 1,
                    size: 8,
                    kind: ScalarAbiKind::Int(64),
                },
            ],
        };
        assert_eq!(
            classify_aggregate(&sysv, &packed).unwrap().mode,
            ArgPassMode::Indirect
        );
    }

    #[test]
    fn union_hfa_and_sysv_trailing_empty_eightbyte() {
        let sysv = TargetSpec::from_triple("x86_64-unknown-linux-gnu").unwrap();
        let aapcs = TargetSpec::from_triple("aarch64-unknown-linux-gnu").unwrap();

        let funion = TypeLayout {
            size: 4,
            align: 4,
            fields: vec![
                FieldLayout {
                    offset: 0,
                    size: 4,
                    kind: ScalarAbiKind::Float(32),
                },
                FieldLayout {
                    offset: 0,
                    size: 4,
                    kind: ScalarAbiKind::Float(32),
                },
            ],
        };
        assert_eq!(
            classify_aggregate(&aapcs, &funion).unwrap().mode,
            ArgPassMode::Hfa {
                elem: ScalarAbiKind::Float(32),
                count: 1
            }
        );

        let nested_u = TypeLayout {
            size: 8,
            align: 4,
            fields: vec![
                FieldLayout {
                    offset: 0,
                    size: 4,
                    kind: ScalarAbiKind::Float(32),
                },
                FieldLayout {
                    offset: 4,
                    size: 4,
                    kind: ScalarAbiKind::Float(32),
                },
                FieldLayout {
                    offset: 0,
                    size: 4,
                    kind: ScalarAbiKind::Float(32),
                },
                FieldLayout {
                    offset: 4,
                    size: 4,
                    kind: ScalarAbiKind::Float(32),
                },
            ],
        };
        assert_eq!(
            classify_aggregate(&aapcs, &nested_u).unwrap().mode,
            ArgPassMode::Hfa {
                elem: ScalarAbiKind::Float(32),
                count: 2
            }
        );

        let mixed_fu = TypeLayout {
            size: 8,
            align: 8,
            fields: vec![
                FieldLayout {
                    offset: 0,
                    size: 4,
                    kind: ScalarAbiKind::Float(32),
                },
                FieldLayout {
                    offset: 0,
                    size: 8,
                    kind: ScalarAbiKind::Float(64),
                },
            ],
        };
        assert_eq!(
            classify_aggregate(&aapcs, &mixed_fu).unwrap().mode,
            ArgPassMode::Direct(vec![AbiClass::Integer])
        );

        let aligned_pair = TypeLayout {
            size: 16,
            align: 16,
            fields: vec![
                FieldLayout {
                    offset: 0,
                    size: 4,
                    kind: ScalarAbiKind::Float(32),
                },
                FieldLayout {
                    offset: 4,
                    size: 4,
                    kind: ScalarAbiKind::Float(32),
                },
            ],
        };
        assert_eq!(
            classify_aggregate(&sysv, &aligned_pair).unwrap().mode,
            ArgPassMode::Direct(vec![AbiClass::Float])
        );
        // Padding leaves slots 2..4 uncovered on AAPCS64, so NOT an HFA.
        assert_eq!(
            classify_aggregate(&aapcs, &aligned_pair).unwrap().mode,
            ArgPassMode::Direct(vec![AbiClass::Integer, AbiClass::Integer])
        );
    }

    #[test]
    fn test_v2_w4_abi_flatten_empty_fields_and_lead_anon_bf() {
        let sysv = TargetSpec::from_triple("x86_64-unknown-linux-gnu").unwrap();
        let empty_16 = TypeLayout {
            size: 16,
            align: 8,
            fields: Vec::new(),
        };
        assert_eq!(
            classify_aggregate(&sysv, &empty_16).unwrap().mode,
            ArgPassMode::Indirect
        );
        let empty_8 = TypeLayout {
            size: 8,
            align: 8,
            fields: Vec::new(),
        };
        assert_eq!(
            classify_aggregate(&sysv, &empty_8).unwrap().mode,
            ArgPassMode::Indirect
        );
        // Leading unnamed bitfield leaves eightbyte 0 as NO_CLASS and eightbyte 1 as Float.
        let lead_anon_bf = TypeLayout {
            size: 16,
            align: 8,
            fields: vec![FieldLayout {
                offset: 8,
                size: 8,
                kind: ScalarAbiKind::Float(64),
            }],
        };
        assert_eq!(
            classify_aggregate(&sysv, &lead_anon_bf).unwrap().mode,
            ArgPassMode::Direct(vec![AbiClass::Float])
        );
        // Packed bitfields represented as byte-level leaves stay Direct Integer.
        let packed_bf1 = TypeLayout {
            size: 3,
            align: 1,
            fields: vec![
                FieldLayout {
                    offset: 0,
                    size: 1,
                    kind: ScalarAbiKind::Int(8),
                },
                FieldLayout {
                    offset: 1,
                    size: 1,
                    kind: ScalarAbiKind::Int(8),
                },
                FieldLayout {
                    offset: 2,
                    size: 1,
                    kind: ScalarAbiKind::Int(8),
                },
            ],
        };
        assert_eq!(
            classify_aggregate(&sysv, &packed_bf1).unwrap().mode,
            ArgPassMode::Direct(vec![AbiClass::Integer])
        );
    }
}
