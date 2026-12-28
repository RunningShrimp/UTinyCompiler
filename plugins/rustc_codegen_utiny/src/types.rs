use rustc_abi::{
    BackendRepr, FieldsShape, Float, Primitive, Reg, RegKind, Scalar, Signedness, Size,
    TagEncoding, TyAndLayout, Variants,
};
use rustc_middle::ty::layout::LayoutCx;
use rustc_middle::ty::{Ty, TyCtxt, TyKind, TypingEnv};
use rustc_session::Session;
use rustc_target::callconv::{ArgAbi, CastTarget, FnAbi, IndirectMode, PassMode};
use utiny_abi::TargetSpec;
use utiny_ir::ssa::{SsaModule, SsaType, SsaTypeTable, TypeId, Unverified};

/// Resolves the UTiny `TargetSpec` matching the active `rustc` session target triple.
pub fn target_spec_from_sess(sess: &Session) -> TargetSpec {
    let triple = sess.target.llvm_target.as_ref();
    let normalized = match triple {
        "x86_64-unknown-linux-gnu" => "x86_64-unknown-linux-gnu",
        "aarch64-unknown-linux-gnu" => "aarch64-unknown-linux-gnu",
        "aarch64-apple-darwin" | "arm64-apple-darwin" => "aarch64-apple-darwin",
        "wasm32-unknown-unknown" => "wasm32-unknown-unknown",
        other => {
            if other.starts_with("x86_64-") && other.contains("linux") {
                "x86_64-unknown-linux-gnu"
            } else if other.starts_with("aarch64-") && other.contains("linux") {
                "aarch64-unknown-linux-gnu"
            } else if other.starts_with("aarch64-") && other.contains("darwin") {
                "aarch64-apple-darwin"
            } else {
                sess.dcx().fatal(format!(
                    "rustc_codegen_utiny: unsupported target triple `{other}`"
                ));
            }
        }
    };
    TargetSpec::from_triple(normalized).unwrap_or_else(|| {
        sess.dcx().fatal(format!(
            "rustc_codegen_utiny: missing TargetSpec for `{normalized}`"
        ))
    })
}

pub fn int_type(module: &mut SsaModule<Unverified>, bits: u16) -> TypeId {
    match bits {
        1 => SsaTypeTable::I1,
        8 => SsaTypeTable::I8,
        16 => SsaTypeTable::I16,
        32 => SsaTypeTable::I32,
        64 => SsaTypeTable::I64,
        other => module.types_mut().intern(SsaType::Int { bits: other }),
    }
}

pub fn slot_array_type(module: &mut SsaModule<Unverified>, size: u64) -> TypeId {
    module.types_mut().intern(SsaType::Array {
        elem: SsaTypeTable::I8,
        len: size,
    })
}

pub fn struct_type(
    module: &mut SsaModule<Unverified>,
    fields: Vec<TypeId>,
    packed: bool,
) -> TypeId {
    module.types_mut().intern(SsaType::Struct {
        name: None,
        fields,
        packed,
    })
}

pub fn fn_type(
    module: &mut SsaModule<Unverified>,
    params: Vec<TypeId>,
    ret: TypeId,
    variadic: bool,
) -> TypeId {
    module.types_mut().intern(SsaType::Func {
        params,
        ret,
        variadic,
    })
}

pub fn primitive_ssa_type(
    module: &mut SsaModule<Unverified>,
    prim: Primitive,
    ptr_bits: u16,
) -> Result<TypeId, String> {
    match prim {
        Primitive::Bool => Ok(SsaTypeTable::I1),
        Primitive::Int(int, _) => Ok(int_type(module, int.size().bits() as u16)),
        Primitive::Float(Float::F32) => Ok(SsaTypeTable::F32),
        Primitive::Float(Float::F64) => Ok(SsaTypeTable::F64),
        Primitive::Float(other) => Err(format!("unsupported scalar float type {other:?}")),
        Primitive::Pointer(_) => {
            let _ = ptr_bits;
            Ok(SsaTypeTable::PTR)
        }
    }
}

pub fn scalar_ssa_type(
    module: &mut SsaModule<Unverified>,
    scalar: Scalar,
    ptr_bits: u16,
) -> Result<TypeId, String> {
    primitive_ssa_type(module, scalar.primitive(), ptr_bits)
}

pub fn reg_ssa_type(module: &mut SsaModule<Unverified>, reg: Reg) -> Result<TypeId, String> {
    let bits = reg.size.bits() as u16;
    match reg.kind {
        RegKind::Integer => Ok(int_type(module, bits)),
        RegKind::Float => match bits {
            32 => Ok(SsaTypeTable::F32),
            64 => Ok(SsaTypeTable::F64),
            _ => Err(format!(
                "unsupported CastTarget float register width {bits}"
            )),
        },
        RegKind::Vector { .. } => Err(format!(
            "unsupported CastTarget vector register width {bits}"
        )),
        other => Err(format!("unsupported CastTarget register kind {other:?}")),
    }
}

pub fn cast_target_types(
    module: &mut SsaModule<Unverified>,
    cast: &CastTarget,
) -> Result<Vec<TypeId>, String> {
    let mut fields = Vec::new();
    for unit in cast.prefix.iter() {
        fields.push(reg_ssa_type(module, *unit)?);
    }
    if cast.rest.total.bytes() > 0 {
        let unit_bytes = cast.rest.unit.size.bytes();
        if unit_bytes == 0 {
            return Err("zero-sized CastTarget rest unit".to_owned());
        }
        let unit_ty = reg_ssa_type(module, cast.rest.unit)?;
        let count = cast.rest.total.bytes().div_ceil(unit_bytes);
        for _ in 0..count {
            fields.push(unit_ty);
        }
    }
    if fields.is_empty() {
        fields.push(SsaTypeTable::I8);
    }
    Ok(fields)
}

fn byval_fallback_array(module: &mut SsaModule<Unverified>, size: u64, align: u64) -> TypeId {
    let eff_align = align.clamp(1, 16);
    if size == 0 {
        return slot_array_type(module, 0);
    }
    let chunk_bytes = if eff_align >= 8 && size.is_multiple_of(8) {
        8
    } else if eff_align >= 4 && size.is_multiple_of(4) {
        4
    } else if eff_align >= 2 && size.is_multiple_of(2) {
        2
    } else {
        1
    };
    let elem = int_type(module, (chunk_bytes * 8) as u16);
    let len = size / chunk_bytes;
    module.types_mut().intern(SsaType::Array { elem, len })
}

fn mem_primitive_ssa_type(
    module: &mut SsaModule<Unverified>,
    prim: Primitive,
    ptr_bits: u16,
) -> Result<TypeId, String> {
    match prim {
        Primitive::Bool => Ok(SsaTypeTable::I8),
        _ => primitive_ssa_type(module, prim, ptr_bits),
    }
}

fn collect_byval_leaves<'tcx>(
    tcx: TyCtxt<'tcx>,
    module: &mut SsaModule<Unverified>,
    layout: TyAndLayout<'tcx, Ty<'tcx>>,
    base_offset: u64,
    ptr_bits: u16,
    out: &mut Vec<(u64, u64, TypeId)>,
) -> Result<bool, String> {
    let total_size = layout.size.bytes();
    if total_size == 0 {
        return Ok(true);
    }
    match layout.backend_repr {
        BackendRepr::Scalar(s) => {
            let ty = mem_primitive_ssa_type(module, s.primitive(), ptr_bits)?;
            out.push((base_offset, total_size, ty));
            Ok(true)
        }
        BackendRepr::ScalarPair { a, b, b_offset } => {
            let ta = mem_primitive_ssa_type(module, a.primitive(), ptr_bits)?;
            let tb = mem_primitive_ssa_type(module, b.primitive(), ptr_bits)?;
            let sa = a.size(&tcx).bytes();
            let sb = b.size(&tcx).bytes();
            out.push((base_offset, sa, ta));
            out.push((base_offset + b_offset.bytes(), sb, tb));
            Ok(true)
        }
        BackendRepr::SimdVector { .. } | BackendRepr::SimdScalableVector { .. } => Err(format!(
            "unsupported SIMD field inside byval aggregate `{}`",
            layout.ty
        )),
        BackendRepr::Memory { .. } => {
            if matches!(layout.ty.kind(), TyKind::Adt(def, _) if def.is_union()) {
                return Ok(false);
            }
            if !matches!(layout.variants, Variants::Single { .. }) {
                return Ok(false);
            }
            match &layout.fields {
                FieldsShape::Union(_) => Ok(false),
                FieldsShape::Primitive => Ok(false),
                FieldsShape::Array { .. } | FieldsShape::Arbitrary { .. } => {
                    let layout_cx = LayoutCx::new(tcx, TypingEnv::fully_monomorphized());
                    for i in 0..layout.fields.count() {
                        let fl = layout.field(&layout_cx, i);
                        if fl.size.bytes() == 0 {
                            continue;
                        }
                        let off = base_offset + layout.fields.offset(i).bytes();
                        if !collect_byval_leaves(tcx, module, fl, off, ptr_bits, out)? {
                            return Ok(false);
                        }
                    }
                    Ok(true)
                }
            }
        }
    }
}

/// Builds a field-faithful aggregate type representing a `byval` (`IndirectMode::OnStack`)
/// argument, preserving `F32`/`F64` fields and exact byte offsets/padding for ABI classification.
pub fn byval_agg_type<'tcx>(
    tcx: TyCtxt<'tcx>,
    module: &mut SsaModule<Unverified>,
    layout: TyAndLayout<'tcx, Ty<'tcx>>,
    ptr_bits: u16,
) -> Result<TypeId, String> {
    let total_size = layout.size.bytes();
    let agg_align = layout.align.bytes();
    if total_size == 0 {
        return Ok(slot_array_type(module, 0));
    }
    let mut leaves = Vec::new();
    let faithful = collect_byval_leaves(tcx, module, layout, 0, ptr_bits, &mut leaves)?;
    if !faithful || leaves.is_empty() {
        return Ok(byval_fallback_array(module, total_size, agg_align));
    }
    leaves.sort_by_key(|(off, sz, _)| (*off, *sz));
    let mut cursor = 0u64;
    let mut fields = Vec::new();
    for &(off, sz, fty) in &leaves {
        if off < cursor || off.saturating_add(sz) > total_size {
            return Ok(byval_fallback_array(module, total_size, agg_align));
        }
        if off > cursor {
            fields.push(slot_array_type(module, off - cursor));
        }
        fields.push(fty);
        cursor = off + sz;
    }
    if total_size > cursor {
        fields.push(slot_array_type(module, total_size - cursor));
    }

    let target = target_spec_from_sess(tcx.sess);
    let mut packed = false;
    let mut nat_cur = 0u64;
    let mut max_align = 1u64;
    for &fty in &fields {
        let Some(f_size) = module.types().size_of(&target, fty) else {
            packed = true;
            break;
        };
        let Some(f_align) = module.types().align_of(&target, fty) else {
            packed = true;
            break;
        };
        let aligned = if f_align > 1 {
            nat_cur.div_ceil(f_align) * f_align
        } else {
            nat_cur
        };
        if aligned != nat_cur {
            packed = true;
            break;
        }
        nat_cur = aligned + f_size;
        max_align = max_align.max(f_align);
    }
    if !packed {
        let nat_total = if max_align > 1 {
            nat_cur.div_ceil(max_align) * max_align
        } else {
            nat_cur
        };
        if nat_total != total_size {
            packed = true;
        }
    }
    let st = struct_type(module, fields, packed);
    debug_assert_eq!(module.types().size_of(&target, st), Some(total_size));
    Ok(st)
}

#[derive(Debug, Clone)]
pub enum AbiArgPlan {
    Ignore,
    Direct(TypeId),
    Pair(TypeId, TypeId),
    Cast {
        fields: Vec<TypeId>,
        pad_i32_count: usize,
    },
    IndirectPtr {
        has_meta: bool,
        meta_ty: Option<TypeId>,
    },
    IndirectByVal {
        agg_ty: TypeId,
        size: u64,
        align: u32,
    },
}

#[derive(Debug, Clone)]
pub struct LoweredFnSig {
    pub ret_plan: AbiArgPlan,
    pub ret_ty: TypeId,
    pub has_sret: bool,
    pub arg_plans: Vec<AbiArgPlan>,
    pub param_tys: Vec<TypeId>,
    pub param_byval_aligns: Vec<Option<u32>>,
    pub variadic: bool,
}

pub fn lower_fn_abi<'tcx>(
    tcx: TyCtxt<'tcx>,
    module: &mut SsaModule<Unverified>,
    fn_abi: &FnAbi<'tcx, Ty<'tcx>>,
    allow_simd_indirect: bool,
) -> Result<LoweredFnSig, String> {
    let ptr_bits = tcx.data_layout.pointer_size().bits() as u16;
    let is_rust_abi = matches!(fn_abi.conv, rustc_abi::CanonAbi::Rust);
    let allow_simd = is_rust_abi && allow_simd_indirect;
    let ret_plan = classify_arg_abi(tcx, module, &fn_abi.ret, ptr_bits, true, allow_simd)?;
    let mut param_tys = Vec::new();
    let mut param_byval_aligns = Vec::new();
    let mut has_sret = false;
    let ret_ty = match &ret_plan {
        AbiArgPlan::Ignore => SsaTypeTable::VOID,
        AbiArgPlan::Direct(ty) => *ty,
        AbiArgPlan::Pair(a, b) => struct_type(module, vec![*a, *b], false),
        AbiArgPlan::Cast { fields, .. } => {
            if fields.len() == 1 {
                fields[0]
            } else {
                struct_type(module, fields.clone(), false)
            }
        }
        AbiArgPlan::IndirectPtr { .. } => {
            has_sret = true;
            param_tys.push(SsaTypeTable::PTR);
            param_byval_aligns.push(None);
            SsaTypeTable::VOID
        }
        AbiArgPlan::IndirectByVal { .. } => {
            return Err("byval PassMode invalid for function return".to_owned());
        }
    };

    let mut arg_plans = Vec::with_capacity(fn_abi.args.len());
    for arg in &fn_abi.args {
        let plan = classify_arg_abi(tcx, module, arg, ptr_bits, false, allow_simd)?;
        match &plan {
            AbiArgPlan::Ignore => {}
            AbiArgPlan::Direct(ty) => {
                param_tys.push(*ty);
                param_byval_aligns.push(None);
            }
            AbiArgPlan::Pair(a, b) => {
                param_tys.push(*a);
                param_tys.push(*b);
                param_byval_aligns.push(None);
                param_byval_aligns.push(None);
            }
            AbiArgPlan::Cast {
                fields,
                pad_i32_count,
            } => {
                for _ in 0..*pad_i32_count {
                    param_tys.push(SsaTypeTable::I32);
                    param_byval_aligns.push(None);
                }
                for &fty in fields {
                    param_tys.push(fty);
                    param_byval_aligns.push(None);
                }
            }
            AbiArgPlan::IndirectPtr { meta_ty, .. } => {
                param_tys.push(SsaTypeTable::PTR);
                param_byval_aligns.push(None);
                if let Some(mty) = meta_ty {
                    param_tys.push(*mty);
                    param_byval_aligns.push(None);
                }
            }
            AbiArgPlan::IndirectByVal { agg_ty, align, .. } => {
                param_tys.push(*agg_ty);
                param_byval_aligns.push(Some(*align));
            }
        }
        arg_plans.push(plan);
    }

    Ok(LoweredFnSig {
        ret_plan,
        ret_ty,
        has_sret,
        arg_plans,
        param_tys,
        param_byval_aligns,
        variadic: fn_abi.c_variadic,
    })
}

fn classify_arg_abi<'tcx>(
    tcx: TyCtxt<'tcx>,
    module: &mut SsaModule<Unverified>,
    arg: &ArgAbi<'tcx, Ty<'tcx>>,
    ptr_bits: u16,
    is_ret: bool,
    allow_simd_indirect: bool,
) -> Result<AbiArgPlan, String> {
    match arg.mode {
        PassMode::Ignore => Ok(AbiArgPlan::Ignore),
        PassMode::Direct(_) => {
            let ty = match arg.layout.backend_repr {
                BackendRepr::Scalar(s) => {
                    if arg.layout.ty.is_bool() {
                        SsaTypeTable::I1
                    } else {
                        scalar_ssa_type(module, s, ptr_bits)?
                    }
                }
                BackendRepr::SimdVector { .. } if allow_simd_indirect => {
                    return Ok(AbiArgPlan::IndirectPtr {
                        has_meta: false,
                        meta_ty: None,
                    });
                }
                BackendRepr::SimdVector { .. } => {
                    return Err(format!(
                        "SimdVector ABI boundary is only allowed for internal CanonAbi::Rust direct calls (`{}`)",
                        arg.layout.ty
                    ));
                }
                _ if arg.layout.size.bytes() == 0 => return Ok(AbiArgPlan::Ignore),
                _ => {
                    return Err(format!(
                        "Direct PassMode on non-scalar type `{}` ({:?})",
                        arg.layout.ty, arg.layout.backend_repr
                    ));
                }
            };
            Ok(AbiArgPlan::Direct(ty))
        }
        PassMode::Pair(_, _) => {
            let BackendRepr::ScalarPair { a, b, .. } = arg.layout.backend_repr else {
                return Err(format!(
                    "Pair PassMode on non-ScalarPair type `{}` ({:?})",
                    arg.layout.ty, arg.layout.backend_repr
                ));
            };
            let t1 = scalar_ssa_type(module, a, ptr_bits)?;
            let t2 = scalar_ssa_type(module, b, ptr_bits)?;
            Ok(AbiArgPlan::Pair(t1, t2))
        }
        PassMode::Cast {
            ref cast,
            pad_i32_count,
        } => {
            if matches!(
                arg.layout.backend_repr,
                BackendRepr::SimdVector { .. } | BackendRepr::SimdScalableVector { .. }
            ) && !allow_simd_indirect
            {
                return Err(format!(
                    "SimdVector ABI boundary is only allowed for internal CanonAbi::Rust direct calls (`{}`)",
                    arg.layout.ty
                ));
            }
            let fields = cast_target_types(module, cast)?;
            Ok(AbiArgPlan::Cast {
                fields,
                pad_i32_count: usize::from(pad_i32_count),
            })
        }
        PassMode::Indirect { mode, .. } => {
            if !is_ret && matches!(mode, IndirectMode::OnStack) {
                let size = arg.layout.size.bytes();
                let align = is_valid_mem_align(arg.layout.align.bytes());
                let agg_ty = byval_agg_type(tcx, module, arg.layout, ptr_bits)?;
                Ok(AbiArgPlan::IndirectByVal {
                    agg_ty,
                    size,
                    align,
                })
            } else {
                Ok(AbiArgPlan::IndirectPtr {
                    has_meta: false,
                    meta_ty: None,
                })
            }
        }
        PassMode::IndirectUnsized { .. } => {
            let BackendRepr::ScalarPair { b: s_meta, .. } = tcx
                .layout_of(
                    rustc_middle::ty::TypingEnv::fully_monomorphized()
                        .as_query_input(Ty::new_imm_ptr(tcx, arg.layout.ty)),
                )
                .map_err(|e| format!("layout of fat ptr for `{}`: {e:?}", arg.layout.ty))?
                .backend_repr
            else {
                return Err(format!(
                    "unsized indirect arg `{}` lacks ScalarPair pointer metadata",
                    arg.layout.ty
                ));
            };
            Ok(AbiArgPlan::IndirectPtr {
                has_meta: true,
                meta_ty: Some(scalar_ssa_type(module, s_meta, ptr_bits)?),
            })
        }
    }
}

pub fn pair_second_offset<'tcx>(layout: TyAndLayout<'tcx, Ty<'tcx>>) -> u64 {
    if let BackendRepr::ScalarPair { b_offset, .. } = layout.backend_repr {
        b_offset.bytes()
    } else {
        0
    }
}

pub fn scalar_int_bits(prim: Primitive, ptr_bits: u16) -> u16 {
    match prim {
        Primitive::Bool => 1,
        Primitive::Int(int, _) => int.size().bits() as u16,
        Primitive::Float(Float::F32) => 32,
        Primitive::Float(Float::F64) => 64,
        Primitive::Float(Float::F16 | Float::F16B) => 16,
        Primitive::Float(Float::X87F80) => 80,
        Primitive::Float(Float::F128 | Float::PpcF128) => 128,
        Primitive::Pointer(_) => ptr_bits,
    }
}

pub fn prim_is_signed(prim: Primitive) -> bool {
    matches!(prim, Primitive::Int(_, Signedness::Signed))
}

pub fn is_ty_packed(ty: Ty<'_>) -> bool {
    matches!(ty.kind(), rustc_middle::ty::TyKind::Adt(def, _) if def.repr().packed())
}

pub fn is_valid_mem_align(bytes: u64) -> u32 {
    if bytes == 0 {
        1
    } else {
        u32::try_from(bytes).unwrap_or(16).next_power_of_two()
    }
}

pub fn mask_int(bits: u16, value: u128) -> u128 {
    if bits >= 128 {
        value
    } else if bits == 0 {
        0
    } else {
        value & ((1u128 << bits) - 1)
    }
}

pub fn discriminant_tag_info<'tcx>(
    layout: TyAndLayout<'tcx, Ty<'tcx>>,
) -> Option<(u64, Primitive, TagEncoding<rustc_abi::VariantIdx>)> {
    match &layout.variants {
        Variants::Multiple {
            tag_field,
            tag,
            tag_encoding,
            ..
        } => {
            let offset = match &layout.fields {
                FieldsShape::Arbitrary { offsets, .. } => offsets[*tag_field].bytes(),
                _ => Size::ZERO.bytes(),
            };
            Some((offset, tag.primitive(), tag_encoding.clone()))
        }
        Variants::Single { .. } | Variants::Empty => None,
    }
}
