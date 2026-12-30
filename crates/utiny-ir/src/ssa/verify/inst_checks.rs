//! Instruction, terminator, GEP, call-signature, and inline-asm SSA verification checks.

use std::collections::BTreeSet;

use utiny_abi::TargetSpec;
use utiny_base::diagnostic_bag::DiagnosticBag;

use crate::ssa::arena::{BlockId, SymbolRef, TypeId, ValueId};
use crate::ssa::inst::{
    AtomicOrdering, FpCastOp, GepIndex, InlineAsmPayload, Inst, InstNode, Term, UnaryOp, VaOp,
};
use crate::ssa::module::{SsaFunction, SsaModuleData};
use crate::ssa::types::{FloatKind, SsaType, SsaTypeTable};

use super::{err, int_fits, val_ty, valid_align};

fn verify_inline_asm(
    tt: &SsaTypeTable,
    func: &SsaFunction,
    asm: &InlineAsmPayload,
    ctx: &str,
    bag: &mut DiagnosticBag,
) {
    if asm.template.trim().is_empty() {
        err(
            bag,
            "E-SSA-ASM",
            format!("func `{}` {ctx}: empty inline asm template", func.name),
            "provide a non-empty asm template",
        );
    }
    if asm.args.len() != asm.arg_types.len() {
        err(
            bag,
            "E-SSA-ASM-TYPE",
            format!(
                "func `{}` {ctx}: asm args/arg_types length mismatch",
                func.name
            ),
            "match arg_types length to args",
        );
        return;
    }
    for (i, (&arg, &declared)) in asm.args.iter().zip(&asm.arg_types).enumerate() {
        if !tt.is_sized(declared) || val_ty(func, arg) != Some(declared) {
            err(
                bag,
                "E-SSA-ASM-TYPE",
                format!("func `{}` {ctx}: asm arg {i} type mismatch", func.name),
                "match arg_types[i] to sized operand type",
            );
        }
    }
    if !asm.arg_elem_types.is_empty() {
        if asm.arg_elem_types.len() != asm.args.len() {
            err(
                bag,
                "E-SSA-ASM-TYPE",
                format!(
                    "func `{}` {ctx}: asm args/arg_elem_types length mismatch",
                    func.name
                ),
                "match arg_elem_types length to args or leave empty",
            );
        } else {
            for (i, (&declared, &elem_opt)) in
                asm.arg_types.iter().zip(&asm.arg_elem_types).enumerate()
            {
                if let Some(elem_ty) = elem_opt {
                    if declared != SsaTypeTable::PTR || !tt.is_sized(elem_ty) {
                        err(
                            bag,
                            "E-SSA-ASM-TYPE",
                            format!(
                                "func `{}` {ctx}: asm arg {i} elementtype requires ptr and sized type",
                                func.name
                            ),
                            "set elementtype only on sized indirect ptr operands",
                        );
                    }
                }
            }
        }
    }
}

pub(super) fn verify_inst_types(
    data: &SsaModuleData,
    target: &TargetSpec,
    func: &SsaFunction,
    node: &InstNode,
    bag: &mut DiagnosticBag,
) {
    let tt = &data.types;
    let res = node.result_ty;
    let n = &func.name;
    match &node.inst {
        Inst::ConstInt { ty, value } => {
            if *ty != res || !tt.int_bits(*ty).is_some_and(|b| int_fits(b, *value)) {
                err(
                    bag,
                    "E-SSA-TYPE",
                    format!("func `{n}`: ConstInt type or range mismatch"),
                    "match ConstInt.ty, width, and result_ty",
                );
            }
        }
        Inst::ConstFloat { ty, .. } => {
            if *ty != res || !tt.is_float(*ty) {
                err(
                    bag,
                    "E-SSA-TYPE",
                    format!("func `{n}`: ConstFloat type mismatch"),
                    "match ConstFloat.ty and result_ty",
                );
            }
        }
        Inst::ConstNull => {
            if !tt.is_ptr(res) {
                err(
                    bag,
                    "E-SSA-TYPE",
                    format!("func `{n}`: ConstNull requires Ptr"),
                    "set result_ty to PTR",
                );
            }
        }
        Inst::ConstAddr { sym } => {
            let exists = match sym {
                SymbolRef::Func(fid) => data.functions.get(fid.0).is_some(),
                SymbolRef::Global(gid) => data.globals.get(gid.0).is_some(),
            };
            if !tt.is_ptr(res) || !exists {
                err(
                    bag,
                    "E-SSA-CALL",
                    format!("func `{n}`: ConstAddr invalid symbol or non-Ptr"),
                    "use PTR and existing symbol",
                );
            }
        }
        Inst::BinOp { op, lhs, rhs } => {
            let kind_ok = if op.is_float() {
                tt.is_float(res)
            } else {
                tt.is_int(res)
            };
            if !kind_ok || val_ty(func, *lhs) != Some(res) || val_ty(func, *rhs) != Some(res) {
                err(
                    bag,
                    "E-SSA-TYPE",
                    format!("func `{n}`: BinOp {op:?} type mismatch"),
                    "match lhs, rhs, and result_ty",
                );
            }
        }
        Inst::UnaryOp { op, operand } => {
            let kind_ok = match op {
                UnaryOp::FNeg => tt.is_float(res),
                UnaryOp::BitNot => tt.is_int(res),
            };
            if !kind_ok || val_ty(func, *operand) != Some(res) {
                err(
                    bag,
                    "E-SSA-TYPE",
                    format!("func `{n}`: UnaryOp {op:?} type mismatch"),
                    "match operand and result_ty",
                );
            }
        }
        Inst::ICmp { lhs, rhs, .. } => {
            if res != SsaTypeTable::I1
                || val_ty(func, *lhs) != val_ty(func, *rhs)
                || !val_ty(func, *lhs).is_some_and(|t| tt.is_int(t) || tt.is_ptr(t))
            {
                err(
                    bag,
                    "E-SSA-TYPE",
                    format!("func `{n}`: ICmp type mismatch"),
                    "compare matching int/ptr types into i1",
                );
            }
        }
        Inst::FCmp { lhs, rhs, .. } => {
            if res != SsaTypeTable::I1
                || val_ty(func, *lhs) != val_ty(func, *rhs)
                || !val_ty(func, *lhs).is_some_and(|t| tt.is_float(t))
            {
                err(
                    bag,
                    "E-SSA-TYPE",
                    format!("func `{n}`: FCmp type mismatch"),
                    "compare matching float types into i1",
                );
            }
        }
        Inst::Select {
            cond,
            then_val,
            else_val,
        } => {
            if val_ty(func, *cond) != Some(SsaTypeTable::I1)
                || val_ty(func, *then_val) != Some(res)
                || val_ty(func, *else_val) != Some(res)
            {
                err(
                    bag,
                    "E-SSA-TYPE",
                    format!("func `{n}`: Select type mismatch"),
                    "use i1 cond and matching branch types",
                );
            }
        }
        Inst::Trunc { val, to } => check_int_cast(tt, func, *val, *to, res, true, bag),
        Inst::ZExt { val, to } | Inst::SExt { val, to } => {
            check_int_cast(tt, func, *val, *to, res, false, bag)
        }
        Inst::FpCast { op, val, to } => {
            let src = val_ty(func, *val);
            let ok = *to == res
                && match op {
                    FpCastOp::FpTrunc => {
                        match (src.and_then(|s| tt.float_bits(s)), tt.float_bits(*to)) {
                            (Some(sb), Some(db)) => sb > db,
                            _ => false,
                        }
                    }
                    FpCastOp::FpExt => {
                        match (src.and_then(|s| tt.float_bits(s)), tt.float_bits(*to)) {
                            (Some(sb), Some(db)) => sb < db,
                            _ => false,
                        }
                    }
                    FpCastOp::SIToFp | FpCastOp::UIToFp => {
                        src.is_some_and(|s| tt.is_int(s)) && tt.is_float(*to)
                    }
                    FpCastOp::FpToSI | FpCastOp::FpToUI => {
                        src.is_some_and(|s| tt.is_float(s)) && tt.is_int(*to)
                    }
                };
            if !ok {
                err(
                    bag,
                    "E-SSA-TYPE",
                    format!("func `{n}`: FpCast {op:?} type mismatch"),
                    "match float/int classes",
                );
            }
        }
        Inst::BitCast { val, to } => {
            let src = val_ty(func, *val);
            let same_sz = src.is_some_and(|s| {
                let sz_eq = tt.is_sized(s)
                    && tt.is_sized(*to)
                    && tt.size_of(target, s).is_some()
                    && tt.size_of(target, s) == tt.size_of(target, *to);
                let bits_ok = match (
                    scalar_bit_width(tt, target, s),
                    scalar_bit_width(tt, target, *to),
                ) {
                    (Some(a), Some(b)) => a == b,
                    _ => true,
                };
                sz_eq && bits_ok
            });
            if *to != res || !same_sz {
                err(
                    bag,
                    "E-SSA-TYPE",
                    format!(
                        "func `{n}`: BitCast requires equal-sized non-void types with matching scalar bit widths"
                    ),
                    "cast only between equal-sized types with identical scalar bit widths",
                );
            }
        }
        Inst::PtrToInt { val, to } => {
            if *to != res || val_ty(func, *val) != Some(SsaTypeTable::PTR) || !tt.is_int(*to) {
                err(
                    bag,
                    "E-SSA-TYPE",
                    format!("func `{n}`: PtrToInt requires Ptr -> Int"),
                    "cast Ptr to integer",
                );
            }
        }
        Inst::IntToPtr { val, to } => {
            if *to != res || !val_ty(func, *val).is_some_and(|s| tt.is_int(s)) || !tt.is_ptr(*to) {
                err(
                    bag,
                    "E-SSA-TYPE",
                    format!("func `{n}`: IntToPtr requires Int -> Ptr"),
                    "cast integer to Ptr",
                );
            }
        }
        Inst::Alloca { ty, align, count } => {
            let count_ok = match count {
                None => true,
                Some(c) => val_ty(func, *c).is_some_and(|t| tt.is_int(t)),
            };
            if !tt.is_ptr(res) || !tt.is_sized(*ty) || !valid_align(*align) || !count_ok {
                err(
                    bag,
                    "E-SSA-TYPE",
                    format!(
                        "func `{n}`: Alloca requires sized type, Ptr result, power-of-two align, and optional integer count"
                    ),
                    "allocate sized type with valid align and optional integer count",
                );
            }
        }
        Inst::Load {
            ptr,
            ty,
            align,
            atomic,
            ..
        } => {
            let ord_ok = !matches!(
                atomic,
                Some(AtomicOrdering::Release | AtomicOrdering::AcqRel)
            );
            if val_ty(func, *ptr) != Some(SsaTypeTable::PTR)
                || *ty != res
                || !tt.is_sized(*ty)
                || !valid_align(*align)
                || !ord_ok
            {
                err(
                    bag,
                    "E-SSA-TYPE",
                    format!("func `{n}`: Load invalid type, align, or atomic ordering"),
                    "use Ptr, sized ty, power-of-two align, and load ordering",
                );
            }
        }
        Inst::Store {
            ptr,
            val,
            align,
            atomic,
            ..
        } => {
            let ord_ok = !matches!(
                atomic,
                Some(AtomicOrdering::Acquire | AtomicOrdering::AcqRel)
            );
            if res != SsaTypeTable::VOID
                || val_ty(func, *ptr) != Some(SsaTypeTable::PTR)
                || !val_ty(func, *val).is_some_and(|t| tt.is_sized(t))
                || !valid_align(*align)
                || !ord_ok
            {
                err(
                    bag,
                    "E-SSA-TYPE",
                    format!("func `{n}`: Store invalid type, align, or atomic ordering"),
                    "use Ptr, sized val, Void result, power-of-two align, and store ordering",
                );
            }
        }
        Inst::AtomicRmw { ptr, val, .. } => {
            if val_ty(func, *ptr) != Some(SsaTypeTable::PTR)
                || val_ty(func, *val) != Some(res)
                || !tt.is_int(res)
            {
                err(
                    bag,
                    "E-SSA-TYPE",
                    format!("func `{n}`: AtomicRmw type mismatch"),
                    "use Ptr and matching integer operands",
                );
            }
        }
        Inst::CmpXchg {
            ptr,
            expected,
            new_val,
            success,
            failure,
        } => {
            let exp_ty = val_ty(func, *expected);
            let pair_ok = matches!(tt.get(res), Some(SsaType::Struct { fields, .. }) if fields.len() == 2 && Some(fields[0]) == exp_ty && fields[1] == SsaTypeTable::I1);
            let ord_ok = !matches!(failure, AtomicOrdering::Release | AtomicOrdering::AcqRel)
                && !matches!(
                    (*success, *failure),
                    (
                        AtomicOrdering::Relaxed | AtomicOrdering::Release,
                        AtomicOrdering::Acquire | AtomicOrdering::SeqCst
                    ) | (
                        AtomicOrdering::Acquire | AtomicOrdering::AcqRel,
                        AtomicOrdering::SeqCst
                    )
                );
            if val_ty(func, *ptr) != Some(SsaTypeTable::PTR)
                || exp_ty != val_ty(func, *new_val)
                || !exp_ty.is_some_and(|t| tt.is_int(t) || tt.is_ptr(t))
                || !pair_ok
                || !ord_ok
            {
                err(
                    bag,
                    "E-SSA-TYPE",
                    format!("func `{n}`: CmpXchg invalid result struct or atomic ordering"),
                    "return Struct { T, i1 } with valid success/failure ordering",
                );
            }
        }
        Inst::Fence { ordering } => {
            if res != SsaTypeTable::VOID {
                err(
                    bag,
                    "E-SSA-TYPE",
                    format!("func `{n}`: Fence requires Void result"),
                    "set Fence result_ty to VOID",
                );
            }
            if *ordering == AtomicOrdering::Relaxed {
                err(
                    bag,
                    "E-SSA-TYPE",
                    format!("func `{n}`: Fence ordering cannot be Relaxed"),
                    "use Acquire, Release, AcqRel, or SeqCst",
                );
            }
        }
        Inst::Gep {
            base,
            base_ty,
            indices,
        } => {
            if val_ty(func, *base) != Some(SsaTypeTable::PTR)
                || !tt.is_ptr(res)
                || !tt.is_sized(*base_ty)
                || indices.is_empty()
            {
                err(
                    bag,
                    "E-SSA-GEP",
                    format!("func `{n}`: Gep requires Ptr, sized base_ty, and non-empty indices"),
                    "provide Ptr base and >=1 Gep index",
                );
            } else {
                verify_gep_indices(tt, func, *base_ty, indices, bag);
            }
        }
        Inst::ExtractValue {
            agg,
            agg_ty,
            indices,
        } => {
            if val_ty(func, *agg) != Some(*agg_ty)
                || resolve_agg_indices(tt, *agg_ty, indices) != Some(res)
            {
                err(
                    bag,
                    "E-SSA-TYPE",
                    format!("func `{n}`: ExtractValue path or type mismatch"),
                    "match aggregate indices to result_ty",
                );
            }
        }
        Inst::InsertValue {
            agg,
            agg_ty,
            val,
            indices,
        } => {
            if val_ty(func, *agg) != Some(*agg_ty)
                || *agg_ty != res
                || resolve_agg_indices(tt, *agg_ty, indices) != val_ty(func, *val)
            {
                err(
                    bag,
                    "E-SSA-TYPE",
                    format!("func `{n}`: InsertValue path or type mismatch"),
                    "match inserted value to indexed field",
                );
            }
        }
        Inst::Memcpy { dst, src, len, .. } => {
            if res != SsaTypeTable::VOID
                || val_ty(func, *dst) != Some(SsaTypeTable::PTR)
                || val_ty(func, *src) != Some(SsaTypeTable::PTR)
                || !val_ty(func, *len).is_some_and(|t| tt.is_int(t))
            {
                err(
                    bag,
                    "E-SSA-TYPE",
                    format!("func `{n}`: Memcpy signature mismatch"),
                    "pass (Ptr, Ptr, Int) -> Void",
                );
            }
        }
        Inst::Memset { dst, val, len, .. } => {
            if res != SsaTypeTable::VOID
                || val_ty(func, *dst) != Some(SsaTypeTable::PTR)
                || val_ty(func, *val) != Some(SsaTypeTable::I8)
                || !val_ty(func, *len).is_some_and(|t| tt.is_int(t))
            {
                err(
                    bag,
                    "E-SSA-TYPE",
                    format!("func `{n}`: Memset signature mismatch"),
                    "pass (Ptr, I8, Int) -> Void",
                );
            }
        }
        Inst::Call { callee, args } => {
            let Some(target_fn) = data.functions.get(callee.0) else {
                err(
                    bag,
                    "E-SSA-CALL",
                    format!("func `{n}`: Call target f{} out of bounds", callee.0),
                    "reference a valid FuncId",
                );
                return;
            };
            verify_call_sig_iter(
                tt,
                func,
                target_fn.params.len(),
                |i| target_fn.params[i].ty,
                target_fn.ret_ty,
                target_fn.variadic,
                args,
                res,
                bag,
            );
        }
        Inst::CallIndirect { callee, sig, args } => {
            if val_ty(func, *callee) != Some(SsaTypeTable::PTR) {
                err(
                    bag,
                    "E-SSA-CALL",
                    format!("func `{n}`: CallIndirect callee must be Ptr"),
                    "pass a function pointer",
                );
            }
            let Some(SsaType::Func {
                params,
                ret,
                variadic,
            }) = tt.get(*sig)
            else {
                err(
                    bag,
                    "E-SSA-CALL",
                    format!("func `{n}`: CallIndirect sig must be Func"),
                    "intern an SsaType::Func",
                );
                return;
            };
            verify_call_sig_iter(
                tt,
                func,
                params.len(),
                |i| params[i],
                *ret,
                *variadic,
                args,
                res,
                bag,
            );
        }
        Inst::Phi { .. } => {}
        Inst::VaCtl { op, ap, src } => {
            let src_ok = match op {
                VaOp::Start | VaOp::End => src.is_none(),
                VaOp::Copy => src.is_some_and(|s| val_ty(func, s) == Some(SsaTypeTable::PTR)),
            };
            if res != SsaTypeTable::VOID || val_ty(func, *ap) != Some(SsaTypeTable::PTR) || !src_ok
            {
                err(
                    bag,
                    "E-SSA-TYPE",
                    format!("func `{n}`: VaCtl {op:?} invalid operands or result type"),
                    "use Void result, Ptr ap, src=None for Start/End, and Ptr src for Copy",
                );
            }
        }
        Inst::VaArg { ap, ty } => {
            if val_ty(func, *ap) != Some(SsaTypeTable::PTR) || *ty != res || !tt.is_sized(*ty) {
                err(
                    bag,
                    "E-SSA-TYPE",
                    format!("func `{n}`: VaArg invalid ap or result type"),
                    "pass Ptr ap and match result_ty to a sized non-void type",
                );
            }
        }
        Inst::InlineAsm(asm) => verify_inline_asm(tt, func, asm, "InlineAsm", bag),
    }
}

fn check_int_cast(
    tt: &SsaTypeTable,
    func: &SsaFunction,
    val: ValueId,
    to: TypeId,
    res: TypeId,
    narrow: bool,
    bag: &mut DiagnosticBag,
) {
    let ok = match (
        val_ty(func, val).and_then(|t| tt.int_bits(t)),
        tt.int_bits(to),
    ) {
        (Some(src), Some(dst)) if to == res => {
            if narrow {
                dst < src
            } else {
                dst > src
            }
        }
        _ => false,
    };
    if !ok {
        err(
            bag,
            "E-SSA-TYPE",
            format!("func `{}`: invalid integer cast", func.name),
            "use valid narrowing/widening integer widths",
        );
    }
}

fn scalar_bit_width(tt: &SsaTypeTable, target: &TargetSpec, ty: TypeId) -> Option<u16> {
    match tt.get(ty)? {
        SsaType::Int { bits } => Some(*bits),
        SsaType::Float(FloatKind::F32) => Some(32),
        SsaType::Float(FloatKind::F64) => Some(64),
        SsaType::Float(FloatKind::F80) => Some(80),
        SsaType::Ptr => Some(u16::from(target.pointer_width) * 8),
        _ => None,
    }
}

fn verify_gep_indices(
    tt: &SsaTypeTable,
    func: &SsaFunction,
    base_ty: TypeId,
    indices: &[GepIndex],
    bag: &mut DiagnosticBag,
) {
    let mut cur = base_ty;
    for (i, idx) in indices.iter().enumerate() {
        match idx {
            GepIndex::Elem(v) => {
                if !val_ty(func, *v).is_some_and(|t| tt.is_int(t)) {
                    err(
                        bag,
                        "E-SSA-GEP",
                        format!("func `{}`: Gep Elem index {i} must be integer", func.name),
                        "use an integer index",
                    );
                }
                if i > 0 {
                    match tt.get(cur) {
                        Some(SsaType::Array { elem, .. }) => cur = *elem,
                        _ => err(
                            bag,
                            "E-SSA-GEP",
                            format!("func `{}`: trailing Gep Elem {i} on non-array", func.name),
                            "use Elem>0 only to index into Array",
                        ),
                    }
                }
            }
            GepIndex::Field(field_idx) => match tt.get(cur) {
                Some(SsaType::Struct { fields, .. }) => match fields.get(*field_idx as usize) {
                    Some(&f_ty) => cur = f_ty,
                    None => err(
                        bag,
                        "E-SSA-GEP",
                        format!("func `{}`: Gep field {field_idx} out of bounds", func.name),
                        "use a valid struct field index",
                    ),
                },
                _ => err(
                    bag,
                    "E-SSA-GEP",
                    format!("func `{}`: Gep Field on non-struct", func.name),
                    "index structs with Field",
                ),
            },
        }
    }
}

fn resolve_agg_indices(tt: &SsaTypeTable, mut cur: TypeId, indices: &[u32]) -> Option<TypeId> {
    if indices.is_empty() {
        return None;
    }
    for &idx in indices {
        cur = match tt.get(cur)? {
            SsaType::Struct { fields, .. } => *fields.get(idx as usize)?,
            SsaType::Array { elem, len } if (idx as u64) < *len => *elem,
            _ => return None,
        };
    }
    Some(cur)
}

#[allow(clippy::too_many_arguments)]
fn verify_call_sig_iter(
    tt: &SsaTypeTable,
    func: &SsaFunction,
    param_len: usize,
    param_ty: impl Fn(usize) -> TypeId,
    ret: TypeId,
    variadic: bool,
    args: &[ValueId],
    res: TypeId,
    bag: &mut DiagnosticBag,
) {
    let arity_ok = if variadic {
        args.len() >= param_len
    } else {
        args.len() == param_len
    };
    if !arity_ok || res != ret {
        err(
            bag,
            "E-SSA-CALL",
            format!("func `{}`: call arity or return type mismatch", func.name),
            "match callee signature",
        );
        return;
    }
    for (i, &arg) in args.iter().take(param_len).enumerate() {
        if val_ty(func, arg) != Some(param_ty(i)) {
            err(
                bag,
                "E-SSA-CALL",
                format!("func `{}`: call arg {i} type mismatch", func.name),
                "match argument types to callee",
            );
        }
    }
    for (i, &extra) in args.iter().enumerate().skip(param_len) {
        if !val_ty(func, extra).is_some_and(|t| tt.is_sized(t)) {
            err(
                bag,
                "E-SSA-CALL",
                format!("func `{}`: variadic arg {i} must be sized", func.name),
                "pass sized non-void variadic arguments",
            );
        }
    }
}

pub(super) fn verify_term_types(
    data: &SsaModuleData,
    func: &SsaFunction,
    bb: BlockId,
    term: &Term,
    bag: &mut DiagnosticBag,
) {
    let tt = &data.types;
    match term {
        Term::Br(_) | Term::Unreachable | Term::Trap(_) => {}
        Term::CondBr { cond, .. } => {
            if val_ty(func, *cond) != Some(SsaTypeTable::I1) {
                err(
                    bag,
                    "E-SSA-TYPE",
                    format!("func `{}` b{}: CondBr cond must be i1", func.name, bb.0),
                    "use an i1 condition",
                );
            }
        }
        Term::Switch {
            scrutinee, cases, ..
        } => {
            let Some(bits) = val_ty(func, *scrutinee).and_then(|t| tt.int_bits(t)) else {
                err(
                    bag,
                    "E-SSA-TYPE",
                    format!(
                        "func `{}` b{}: Switch scrutinee must be integer",
                        func.name, bb.0
                    ),
                    "use an integer scrutinee",
                );
                return;
            };
            let mut seen = BTreeSet::new();
            for &(val, _) in cases {
                if !int_fits(bits, val) {
                    err(
                        bag,
                        "E-SSA-TYPE",
                        format!(
                            "func `{}` b{}: Switch case {val} overflows i{bits}",
                            func.name, bb.0
                        ),
                        "fit case labels in scrutinee width",
                    );
                }
                if !seen.insert(val) {
                    err(
                        bag,
                        "E-SSA-TYPE",
                        format!(
                            "func `{}` b{}: duplicate Switch case {val}",
                            func.name, bb.0
                        ),
                        "give each Switch case a unique value",
                    );
                }
            }
        }
        Term::CallBr { asm, .. } => {
            verify_inline_asm(tt, func, asm, &format!("b{} CallBr", bb.0), bag)
        }
        Term::Ret(val) => match val {
            None if func.ret_ty == SsaTypeTable::VOID => {}
            Some(v) if val_ty(func, *v) == Some(func.ret_ty) => {}
            _ => err(
                bag,
                "E-SSA-RET",
                format!("func `{}` b{}: Ret type mismatch", func.name, bb.0),
                "match func.ret_ty",
            ),
        },
    }
}
