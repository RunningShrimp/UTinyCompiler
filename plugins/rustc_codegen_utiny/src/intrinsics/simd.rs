use rustc_middle::mir::Operand;
use rustc_middle::ty::{Instance, Ty, TyCtxt, TyKind};
use utiny_ir::ssa::{
    AsmDialect, BinOp, GepIndex, ICmpPred, InlineAsmPayload, Inst, SsaTypeTable, Term,
};

use super::int_layout_info;
use crate::lower::{FnCtx, PlaceAddr};
use crate::types::{int_type, mask_int, struct_type};

pub(crate) fn lower_llvm_intrinsic<'a, 'tcx>(
    fx: &mut FnCtx<'a, 'tcx>,
    instance: Instance<'tcx>,
    name: &str,
    args: &[Operand<'tcx>],
    dest: PlaceAddr<'tcx>,
) -> bool {
    let tcx = fx.cx.tcx;
    match name {
        // Unsigned high 16-bit lane multiply: ((a_i as u32) * (b_i as u32)) >> 16
        "llvm.x86.sse2.pmulhu.w" | "llvm.x86.avx2.pmulhu.w" => {
            let a = fx.eval_operand_to_place(&args[0]);
            let b = fx.eval_operand_to_place(&args[1]);
            let n = dest.layout.size.bytes() / 2;
            let shift = fx.const_int(SsaTypeTable::I32, 16);
            for i in 0..n {
                let off = i * 2;
                let pa = fx.gep_bytes(a.ptr, off);
                let pb = fx.gep_bytes(b.ptr, off);
                let pd = fx.gep_bytes(dest.ptr, off);
                let va = fx.load_raw(pa, SsaTypeTable::I16, 1, false, None);
                let vb = fx.load_raw(pb, SsaTypeTable::I16, 1, false, None);
                let ea = fx.emit(
                    SsaTypeTable::I32,
                    Inst::ZExt {
                        val: va,
                        to: SsaTypeTable::I32,
                    },
                );
                let eb = fx.emit(
                    SsaTypeTable::I32,
                    Inst::ZExt {
                        val: vb,
                        to: SsaTypeTable::I32,
                    },
                );
                let prod = fx.emit(
                    SsaTypeTable::I32,
                    Inst::BinOp {
                        op: BinOp::Mul,
                        lhs: ea,
                        rhs: eb,
                    },
                );
                let hi = fx.emit(
                    SsaTypeTable::I32,
                    Inst::BinOp {
                        op: BinOp::LShr,
                        lhs: prod,
                        rhs: shift,
                    },
                );
                let tr = fx.emit(
                    SsaTypeTable::I16,
                    Inst::Trunc {
                        val: hi,
                        to: SsaTypeTable::I16,
                    },
                );
                fx.store_raw(pd, tr, SsaTypeTable::I16, 1, false, None);
            }
            true
        }
        // Byte shuffle per 128-bit lane: mask bit 7 -> 0, else a[lane_base + (mask & 0x0f)]
        "llvm.x86.ssse3.pshuf.b.128" | "llvm.x86.avx2.pshuf.b" => {
            let a = fx.eval_operand_to_place(&args[0]);
            let b = fx.eval_operand_to_place(&args[1]);
            let total = dest.layout.size.bytes();
            let c_hi = fx.const_int(SsaTypeTable::I8, 0x80);
            let c_lo = fx.const_int(SsaTypeTable::I8, 0x0f);
            let c_zero = fx.const_int(SsaTypeTable::I8, 0);
            let usize_ty = fx.usize_ty();
            for i in 0..total {
                let lane_base = (i / 16) * 16;
                let pc = fx.gep_bytes(b.ptr, i);
                let ctrl = fx.load_raw(pc, SsaTypeTable::I8, 1, false, None);
                let masked_hi = fx.emit(
                    SsaTypeTable::I8,
                    Inst::BinOp {
                        op: BinOp::And,
                        lhs: ctrl,
                        rhs: c_hi,
                    },
                );
                let is_zero = fx.emit(
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred: ICmpPred::Ne,
                        lhs: masked_hi,
                        rhs: c_zero,
                    },
                );
                let idx8 = fx.emit(
                    SsaTypeTable::I8,
                    Inst::BinOp {
                        op: BinOp::And,
                        lhs: ctrl,
                        rhs: c_lo,
                    },
                );
                let idx_u = fx.emit(
                    usize_ty,
                    Inst::ZExt {
                        val: idx8,
                        to: usize_ty,
                    },
                );
                let base_ptr = fx.gep_bytes(a.ptr, lane_base);
                let src_ptr = fx.emit(
                    SsaTypeTable::PTR,
                    Inst::Gep {
                        base: base_ptr,
                        base_ty: SsaTypeTable::I8,
                        indices: vec![utiny_ir::ssa::GepIndex::Elem(idx_u)],
                    },
                );
                let byte = fx.load_raw(src_ptr, SsaTypeTable::I8, 1, false, None);
                let res = fx.emit(
                    SsaTypeTable::I8,
                    Inst::Select {
                        cond: is_zero,
                        then_val: c_zero,
                        else_val: byte,
                    },
                );
                let pd = fx.gep_bytes(dest.ptr, i);
                fx.store_raw(pd, res, SsaTypeTable::I8, 1, false, None);
            }
            true
        }
        // SSE2/AVX2 variable-count lane shifts (zero out when count >= lane_bits)
        "llvm.x86.sse2.psll.w"
        | "llvm.x86.sse2.psll.d"
        | "llvm.x86.sse2.psll.q"
        | "llvm.x86.sse2.psrl.w"
        | "llvm.x86.sse2.psrl.d"
        | "llvm.x86.sse2.psrl.q" => {
            let a = fx.eval_operand_to_place(&args[0]);
            let cnt = fx.eval_operand_to_place(&args[1]);
            let (bits, op) = match name {
                "llvm.x86.sse2.psll.w" => (16u16, BinOp::Shl),
                "llvm.x86.sse2.psll.d" => (32u16, BinOp::Shl),
                "llvm.x86.sse2.psll.q" => (64u16, BinOp::Shl),
                "llvm.x86.sse2.psrl.w" => (16u16, BinOp::LShr),
                "llvm.x86.sse2.psrl.d" => (32u16, BinOp::LShr),
                _ => (64u16, BinOp::LShr),
            };
            let lane_bytes = u64::from(bits / 8);
            let n = dest.layout.size.bytes() / lane_bytes;
            let ty = int_type(&mut fx.cx.module, bits);
            let cnt64 = fx.load_raw(cnt.ptr, SsaTypeTable::I64, 1, false, None);
            let limit = fx.const_int(SsaTypeTable::I64, u128::from(bits));
            let too_big = fx.emit(
                SsaTypeTable::I1,
                Inst::ICmp {
                    pred: ICmpPred::Uge,
                    lhs: cnt64,
                    rhs: limit,
                },
            );
            let zero = fx.const_int(ty, 0);
            let safe_cnt = if bits == 64 {
                cnt64
            } else {
                fx.emit(ty, Inst::Trunc { val: cnt64, to: ty })
            };
            let masked_cnt = fx.emit(
                ty,
                Inst::Select {
                    cond: too_big,
                    then_val: zero,
                    else_val: safe_cnt,
                },
            );
            for i in 0..n {
                let off = i * lane_bytes;
                let pa = fx.gep_bytes(a.ptr, off);
                let pd = fx.gep_bytes(dest.ptr, off);
                let va = fx.load_raw(pa, ty, 1, false, None);
                let shifted = fx.emit(
                    ty,
                    Inst::BinOp {
                        op,
                        lhs: va,
                        rhs: masked_cnt,
                    },
                );
                let vr = fx.emit(
                    ty,
                    Inst::Select {
                        cond: too_big,
                        then_val: zero,
                        else_val: shifted,
                    },
                );
                fx.store_raw(pd, vr, ty, 1, false, None);
            }
            true
        }
        // Carry-less 64x64->128-bit multiply per 128-bit lane (PCLMULQDQ / VPCLMULQDQ).
        "llvm.x86.pclmulqdq"
        | "llvm.x86.pclmulqdq.128"
        | "llvm.x86.pclmulqdq.256"
        | "llvm.x86.pclmulqdq.512" => {
            let a = fx.eval_operand_to_place(&args[0]);
            let b = fx.eval_operand_to_place(&args[1]);
            let imm = fx.eval_operand_scalar(&args[2]);
            let lanes = dest.layout.size.bytes() / 16;
            let imm_u8 = fx.coerce_int(imm, 8, false);
            let zero8 = fx.const_int(SsaTypeTable::I8, 0);
            let mask_a = fx.const_int(SsaTypeTable::I8, 0x01);
            let mask_b = fx.const_int(SsaTypeTable::I8, 0x10);
            let a_bit = fx.emit(
                SsaTypeTable::I8,
                Inst::BinOp {
                    op: BinOp::And,
                    lhs: imm_u8,
                    rhs: mask_a,
                },
            );
            let pick_a_hi = fx.emit(
                SsaTypeTable::I1,
                Inst::ICmp {
                    pred: ICmpPred::Ne,
                    lhs: a_bit,
                    rhs: zero8,
                },
            );
            let b_bit = fx.emit(
                SsaTypeTable::I8,
                Inst::BinOp {
                    op: BinOp::And,
                    lhs: imm_u8,
                    rhs: mask_b,
                },
            );
            let pick_b_hi = fx.emit(
                SsaTypeTable::I1,
                Inst::ICmp {
                    pred: ICmpPred::Ne,
                    lhs: b_bit,
                    rhs: zero8,
                },
            );
            let zero64 = fx.const_int(SsaTypeTable::I64, 0);
            let one64 = fx.const_int(SsaTypeTable::I64, 1);
            let limit64 = fx.const_int(SsaTypeTable::I64, 64);
            let idx_slot = fx.alloc_temp_bytes(8, 8);
            let lo_slot = fx.alloc_temp_bytes(8, 8);
            let hi_slot = fx.alloc_temp_bytes(8, 8);
            for lane in 0..lanes {
                let base_off = lane * 16;
                let pa_lo = fx.gep_bytes(a.ptr, base_off);
                let pa_hi = fx.gep_bytes(a.ptr, base_off + 8);
                let pb_lo = fx.gep_bytes(b.ptr, base_off);
                let pb_hi = fx.gep_bytes(b.ptr, base_off + 8);
                let a_lo = fx.load_raw(pa_lo, SsaTypeTable::I64, 1, false, None);
                let a_hi = fx.load_raw(pa_hi, SsaTypeTable::I64, 1, false, None);
                let b_lo = fx.load_raw(pb_lo, SsaTypeTable::I64, 1, false, None);
                let b_hi = fx.load_raw(pb_hi, SsaTypeTable::I64, 1, false, None);
                let aq = fx.emit(
                    SsaTypeTable::I64,
                    Inst::Select {
                        cond: pick_a_hi,
                        then_val: a_hi,
                        else_val: a_lo,
                    },
                );
                let bq = fx.emit(
                    SsaTypeTable::I64,
                    Inst::Select {
                        cond: pick_b_hi,
                        then_val: b_hi,
                        else_val: b_lo,
                    },
                );
                fx.store_raw(idx_slot, zero64, SsaTypeTable::I64, 8, false, None);
                fx.store_raw(lo_slot, zero64, SsaTypeTable::I64, 8, false, None);
                fx.store_raw(hi_slot, zero64, SsaTypeTable::I64, 8, false, None);
                let hdr_bb = fx.new_block("clmul_hdr");
                let body_bb = fx.new_block("clmul_body");
                let done_bb = fx.new_block("clmul_done");
                fx.terminate(Term::Br(hdr_bb));
                fx.cur_bb = hdr_bb;
                let i = fx.load_raw(idx_slot, SsaTypeTable::I64, 8, false, None);
                let cont = fx.emit(
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred: ICmpPred::Ult,
                        lhs: i,
                        rhs: limit64,
                    },
                );
                fx.terminate(Term::CondBr {
                    cond: cont,
                    then_bb: body_bb,
                    else_bb: done_bb,
                });
                fx.cur_bb = body_bb;
                let b_sh = fx.emit(
                    SsaTypeTable::I64,
                    Inst::BinOp {
                        op: BinOp::LShr,
                        lhs: bq,
                        rhs: i,
                    },
                );
                let bit = fx.emit(
                    SsaTypeTable::I64,
                    Inst::BinOp {
                        op: BinOp::And,
                        lhs: b_sh,
                        rhs: one64,
                    },
                );
                let mask = fx.emit(
                    SsaTypeTable::I64,
                    Inst::BinOp {
                        op: BinOp::Sub,
                        lhs: zero64,
                        rhs: bit,
                    },
                );
                let a_lo_sh = fx.emit(
                    SsaTypeTable::I64,
                    Inst::BinOp {
                        op: BinOp::Shl,
                        lhs: aq,
                        rhs: i,
                    },
                );
                let lo_add = fx.emit(
                    SsaTypeTable::I64,
                    Inst::BinOp {
                        op: BinOp::And,
                        lhs: a_lo_sh,
                        rhs: mask,
                    },
                );
                let lo_cur = fx.load_raw(lo_slot, SsaTypeTable::I64, 8, false, None);
                let lo_next = fx.emit(
                    SsaTypeTable::I64,
                    Inst::BinOp {
                        op: BinOp::Xor,
                        lhs: lo_cur,
                        rhs: lo_add,
                    },
                );
                fx.store_raw(lo_slot, lo_next, SsaTypeTable::I64, 8, false, None);
                let is_zero = fx.emit(
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred: ICmpPred::Eq,
                        lhs: i,
                        rhs: zero64,
                    },
                );
                let rem = fx.emit(
                    SsaTypeTable::I64,
                    Inst::BinOp {
                        op: BinOp::Sub,
                        lhs: limit64,
                        rhs: i,
                    },
                );
                let safe_rem = fx.emit(
                    SsaTypeTable::I64,
                    Inst::Select {
                        cond: is_zero,
                        then_val: zero64,
                        else_val: rem,
                    },
                );
                let a_hi_sh = fx.emit(
                    SsaTypeTable::I64,
                    Inst::BinOp {
                        op: BinOp::LShr,
                        lhs: aq,
                        rhs: safe_rem,
                    },
                );
                let hi_part = fx.emit(
                    SsaTypeTable::I64,
                    Inst::Select {
                        cond: is_zero,
                        then_val: zero64,
                        else_val: a_hi_sh,
                    },
                );
                let hi_add = fx.emit(
                    SsaTypeTable::I64,
                    Inst::BinOp {
                        op: BinOp::And,
                        lhs: hi_part,
                        rhs: mask,
                    },
                );
                let hi_cur = fx.load_raw(hi_slot, SsaTypeTable::I64, 8, false, None);
                let hi_next = fx.emit(
                    SsaTypeTable::I64,
                    Inst::BinOp {
                        op: BinOp::Xor,
                        lhs: hi_cur,
                        rhs: hi_add,
                    },
                );
                fx.store_raw(hi_slot, hi_next, SsaTypeTable::I64, 8, false, None);
                let i_next = fx.emit(
                    SsaTypeTable::I64,
                    Inst::BinOp {
                        op: BinOp::Add,
                        lhs: i,
                        rhs: one64,
                    },
                );
                fx.store_raw(idx_slot, i_next, SsaTypeTable::I64, 8, false, None);
                fx.terminate(Term::Br(hdr_bb));
                fx.cur_bb = done_bb;
                let res_lo = fx.load_raw(lo_slot, SsaTypeTable::I64, 8, false, None);
                let res_hi = fx.load_raw(hi_slot, SsaTypeTable::I64, 8, false, None);
                let pd_lo = fx.gep_bytes(dest.ptr, base_off);
                let pd_hi = fx.gep_bytes(dest.ptr, base_off + 8);
                fx.store_raw(pd_lo, res_lo, SsaTypeTable::I64, 1, false, None);
                fx.store_raw(pd_hi, res_hi, SsaTypeTable::I64, 1, false, None);
            }
            true
        }
        // Pure cache-prefetch hint; no observable side effect.
        "llvm.prefetch" | "llvm.prefetch.p0" => true,
        // Read extended control register XCR[ecx] into edx:eax.
        "llvm.x86.xgetbv" => {
            let arch = &fx.cx.tcx.sess.target.arch;
            if !matches!(
                arch,
                rustc_target::spec::Arch::X86 | rustc_target::spec::Arch::X86_64
            ) {
                fx.cx.tcx.dcx().fatal(format!(
                    "rustc_codegen_utiny: intrinsic `llvm.x86.xgetbv` is only supported on x86/x86_64 targets (got `{}`)",
                    arch.desc()
                ));
            }
            let xcr = fx.eval_operand_scalar(&args[0]);
            let xcr32 = fx.coerce_int(xcr, 32, false);
            let agg_ty = struct_type(
                &mut fx.cx.module,
                vec![SsaTypeTable::I32, SsaTypeTable::I32],
                false,
            );
            let res = fx.emit(
                agg_ty,
                Inst::InlineAsm(InlineAsmPayload {
                    template: "xgetbv".to_owned(),
                    constraints: "={ax},={dx},{cx},~{dirflag},~{fpsr},~{flags}".to_owned(),
                    args: vec![xcr32],
                    arg_types: vec![SsaTypeTable::I32],
                    arg_elem_types: vec![None],
                    side_effects: true,
                    align_stack: false,
                    dialect: AsmDialect::Att,
                }),
            );
            let lo32 = fx.emit(
                SsaTypeTable::I32,
                Inst::ExtractValue {
                    agg: res,
                    agg_ty,
                    indices: vec![0],
                },
            );
            let hi32 = fx.emit(
                SsaTypeTable::I32,
                Inst::ExtractValue {
                    agg: res,
                    agg_ty,
                    indices: vec![1],
                },
            );
            let lo = fx.emit(
                SsaTypeTable::I64,
                Inst::ZExt {
                    val: lo32,
                    to: SsaTypeTable::I64,
                },
            );
            let hi = fx.emit(
                SsaTypeTable::I64,
                Inst::ZExt {
                    val: hi32,
                    to: SsaTypeTable::I64,
                },
            );
            let sh32 = fx.const_int(SsaTypeTable::I64, 32);
            let hi_sh = fx.emit(
                SsaTypeTable::I64,
                Inst::BinOp {
                    op: BinOp::Shl,
                    lhs: hi,
                    rhs: sh32,
                },
            );
            let val = fx.emit(
                SsaTypeTable::I64,
                Inst::BinOp {
                    op: BinOp::Or,
                    lhs: hi_sh,
                    rhs: lo,
                },
            );
            fx.store_scalar(dest, val);
            true
        }
        "llvm.x86.sse2.pause" => {
            let arch = &fx.cx.tcx.sess.target.arch;
            if !matches!(
                arch,
                rustc_target::spec::Arch::X86 | rustc_target::spec::Arch::X86_64
            ) {
                fx.cx.tcx.dcx().fatal(format!(
                    "rustc_codegen_utiny: intrinsic `llvm.x86.sse2.pause` is only supported on x86/x86_64 targets (got `{}`)",
                    arch.desc()
                ));
            }
            fx.emit_void(Inst::InlineAsm(InlineAsmPayload {
                template: "pause".to_owned(),
                constraints: String::new(),
                args: Vec::new(),
                arg_types: Vec::new(),
                arg_elem_types: Vec::new(),
                side_effects: true,
                align_stack: false,
                dialect: AsmDialect::Att,
            }));
            true
        }
        // Intel SHA-NI 256-bit message schedule & 2-round compression lowered to exact portable SSA.
        "llvm.x86.sha256msg1" => {
            let ap = fx.eval_operand_to_place(&args[0]).ptr;
            let bp = fx.eval_operand_to_place(&args[1]).ptr;
            let a = load_i32x4(fx, ap);
            let b = load_i32x4(fx, bp);
            let s0 = |fx: &mut FnCtx<'a, 'tcx>, x| {
                let r7 = emit_ror32(fx, x, 7);
                let r18 = emit_ror32(fx, x, 18);
                let sh3 = emit_shr32(fx, x, 3);
                let t = emit_u32_bin(fx, BinOp::Xor, r7, r18);
                emit_u32_bin(fx, BinOp::Xor, t, sh3)
            };
            let w0 = {
                let sig = s0(fx, a[1]);
                emit_u32_bin(fx, BinOp::Add, a[0], sig)
            };
            let w1 = {
                let sig = s0(fx, a[2]);
                emit_u32_bin(fx, BinOp::Add, a[1], sig)
            };
            let w2 = {
                let sig = s0(fx, a[3]);
                emit_u32_bin(fx, BinOp::Add, a[2], sig)
            };
            let w3 = {
                let sig = s0(fx, b[0]);
                emit_u32_bin(fx, BinOp::Add, a[3], sig)
            };
            store_i32x4(fx, dest.ptr, [w0, w1, w2, w3]);
            true
        }
        "llvm.x86.sha256msg2" => {
            let ap = fx.eval_operand_to_place(&args[0]).ptr;
            let bp = fx.eval_operand_to_place(&args[1]).ptr;
            let a = load_i32x4(fx, ap);
            let b = load_i32x4(fx, bp);
            let s1 = |fx: &mut FnCtx<'a, 'tcx>, x| {
                let r17 = emit_ror32(fx, x, 17);
                let r19 = emit_ror32(fx, x, 19);
                let sh10 = emit_shr32(fx, x, 10);
                let t = emit_u32_bin(fx, BinOp::Xor, r17, r19);
                emit_u32_bin(fx, BinOp::Xor, t, sh10)
            };
            let w0 = {
                let sig = s1(fx, b[2]);
                emit_u32_bin(fx, BinOp::Add, a[0], sig)
            };
            let w1 = {
                let sig = s1(fx, b[3]);
                emit_u32_bin(fx, BinOp::Add, a[1], sig)
            };
            let w2 = {
                let sig = s1(fx, w0);
                emit_u32_bin(fx, BinOp::Add, a[2], sig)
            };
            let w3 = {
                let sig = s1(fx, w1);
                emit_u32_bin(fx, BinOp::Add, a[3], sig)
            };
            store_i32x4(fx, dest.ptr, [w0, w1, w2, w3]);
            true
        }
        "llvm.x86.sha256rnds2" => {
            let ap = fx.eval_operand_to_place(&args[0]).ptr;
            let bp = fx.eval_operand_to_place(&args[1]).ptr;
            let kp = fx.eval_operand_to_place(&args[2]).ptr;
            let av = load_i32x4(fx, ap);
            let bv = load_i32x4(fx, bp);
            let kv = load_i32x4(fx, kp);
            let (mut a, mut b, mut c, mut d) = (bv[3], bv[2], av[3], av[2]);
            let (mut e, mut f, mut g, mut h) = (bv[1], bv[0], av[1], av[0]);
            let all_ones = fx.const_int(SsaTypeTable::I32, 0xffff_ffff);
            for wk in [kv[0], kv[1]] {
                let ef = emit_u32_bin(fx, BinOp::And, e, f);
                let ne = emit_u32_bin(fx, BinOp::Xor, e, all_ones);
                let neg = emit_u32_bin(fx, BinOp::And, ne, g);
                let ch = emit_u32_bin(fx, BinOp::Xor, ef, neg);

                let ab = emit_u32_bin(fx, BinOp::And, a, b);
                let ac = emit_u32_bin(fx, BinOp::And, a, c);
                let bc = emit_u32_bin(fx, BinOp::And, b, c);
                let ab_ac = emit_u32_bin(fx, BinOp::Xor, ab, ac);
                let maj = emit_u32_bin(fx, BinOp::Xor, ab_ac, bc);

                let s0_2 = emit_ror32(fx, a, 2);
                let s0_13 = emit_ror32(fx, a, 13);
                let s0_22 = emit_ror32(fx, a, 22);
                let s0_t = emit_u32_bin(fx, BinOp::Xor, s0_2, s0_13);
                let s0 = emit_u32_bin(fx, BinOp::Xor, s0_t, s0_22);

                let s1_6 = emit_ror32(fx, e, 6);
                let s1_11 = emit_ror32(fx, e, 11);
                let s1_25 = emit_ror32(fx, e, 25);
                let s1_t = emit_u32_bin(fx, BinOp::Xor, s1_6, s1_11);
                let s1 = emit_u32_bin(fx, BinOp::Xor, s1_t, s1_25);

                let t1_a = emit_u32_bin(fx, BinOp::Add, ch, s1);
                let t1_b = emit_u32_bin(fx, BinOp::Add, wk, h);
                let t1 = emit_u32_bin(fx, BinOp::Add, t1_a, t1_b);
                let maj_s0 = emit_u32_bin(fx, BinOp::Add, maj, s0);
                let new_a = emit_u32_bin(fx, BinOp::Add, t1, maj_s0);
                let new_e = emit_u32_bin(fx, BinOp::Add, t1, d);
                h = g;
                g = f;
                f = e;
                e = new_e;
                d = c;
                c = b;
                b = a;
                a = new_a;
            }
            store_i32x4(fx, dest.ptr, [f, e, b, a]);
            true
        }
        other => {
            tcx.dcx().fatal(format!(
                "rustc_codegen_utiny: unsupported LLVM intrinsic `{other}` in `{instance}`"
            ));
        }
    }
}

fn emit_u32_bin(
    fx: &mut FnCtx<'_, '_>,
    op: BinOp,
    lhs: utiny_ir::ssa::ValueId,
    rhs: utiny_ir::ssa::ValueId,
) -> utiny_ir::ssa::ValueId {
    fx.emit(SsaTypeTable::I32, Inst::BinOp { op, lhs, rhs })
}

fn emit_shr32(fx: &mut FnCtx<'_, '_>, x: utiny_ir::ssa::ValueId, n: u32) -> utiny_ir::ssa::ValueId {
    let sh = fx.const_int(SsaTypeTable::I32, u128::from(n));
    emit_u32_bin(fx, BinOp::LShr, x, sh)
}

fn emit_ror32(fx: &mut FnCtx<'_, '_>, x: utiny_ir::ssa::ValueId, n: u32) -> utiny_ir::ssa::ValueId {
    let r = fx.const_int(SsaTypeTable::I32, u128::from(n));
    let l = fx.const_int(SsaTypeTable::I32, u128::from(32 - n));
    let lo = emit_u32_bin(fx, BinOp::LShr, x, r);
    let hi = emit_u32_bin(fx, BinOp::Shl, x, l);
    emit_u32_bin(fx, BinOp::Or, lo, hi)
}

fn load_i32x4(fx: &mut FnCtx<'_, '_>, ptr: utiny_ir::ssa::ValueId) -> [utiny_ir::ssa::ValueId; 4] {
    std::array::from_fn(|i| {
        let p = fx.gep_bytes(ptr, (i * 4) as u64);
        fx.load_raw(p, SsaTypeTable::I32, 1, false, None)
    })
}

fn store_i32x4(
    fx: &mut FnCtx<'_, '_>,
    ptr: utiny_ir::ssa::ValueId,
    vals: [utiny_ir::ssa::ValueId; 4],
) {
    for (i, v) in vals.into_iter().enumerate() {
        let p = fx.gep_bytes(ptr, (i * 4) as u64);
        fx.store_raw(p, v, SsaTypeTable::I32, 1, false, None);
    }
}

fn simd_int_elem_info<'tcx>(
    tcx: TyCtxt<'tcx>,
    instance: Instance<'tcx>,
    name: &str,
    elem_ty: Ty<'tcx>,
    ptr_bits: u16,
) -> (u16, u64) {
    let bits = match elem_ty.kind() {
        TyKind::Int(i) => i.bit_width().unwrap_or(u64::from(ptr_bits)),
        TyKind::Uint(u) => u.bit_width().unwrap_or(u64::from(ptr_bits)),
        _ => tcx.dcx().fatal(format!(
            "rustc_codegen_utiny: unsupported non-integer element `{elem_ty}` in `{name}` (`{instance}`)"
        )),
    };
    let bits_u16 = bits as u16;
    (bits_u16, u64::from(bits_u16 / 8))
}

pub(super) fn lower_simd_intrinsic<'a, 'tcx>(
    fx: &mut FnCtx<'a, 'tcx>,
    instance: Instance<'tcx>,
    name: &str,
    args: &[Operand<'tcx>],
    dest: PlaceAddr<'tcx>,
) {
    let tcx = fx.cx.tcx;
    let ptr_bits = fx.cx.ptr_bits;
    match name {
        "simd_splat" => {
            let (n, elem_ty) = dest.layout.ty.simd_size_and_type(tcx);
            let elem = fx.eval_operand_to_place(&args[0]);
            let elem_bytes = elem.layout.size.bytes();
            if n == 0 || elem_bytes == 0 {
                return;
            }
            if elem_bytes == 1 {
                let b = fx.load_raw(elem.ptr, SsaTypeTable::I8, 1, false, None);
                let len = fx.const_int(fx.usize_ty(), n as u128);
                fx.emit_void(Inst::Memset {
                    dst: dest.ptr,
                    val: b,
                    len,
                    volatile: false,
                });
                return;
            }
            let _ = elem_ty;
            let len = fx.const_int(fx.usize_ty(), elem_bytes as u128);
            for i in 0..n {
                let dst = fx.gep_bytes(dest.ptr, i * elem_bytes);
                fx.emit_void(Inst::Memcpy {
                    dst,
                    src: elem.ptr,
                    len,
                    volatile: false,
                    allow_overlap: false,
                });
            }
        }
        "simd_and" | "simd_or" | "simd_xor" => {
            let a = fx.eval_operand_to_place(&args[0]);
            let b = fx.eval_operand_to_place(&args[1]);
            let total = dest.layout.size.bytes();
            let op = match name {
                "simd_and" => BinOp::And,
                "simd_or" => BinOp::Or,
                _ => BinOp::Xor,
            };
            for i in 0..total {
                let pa = fx.gep_bytes(a.ptr, i);
                let pb = fx.gep_bytes(b.ptr, i);
                let pd = fx.gep_bytes(dest.ptr, i);
                let va = fx.load_raw(pa, SsaTypeTable::I8, 1, false, None);
                let vb = fx.load_raw(pb, SsaTypeTable::I8, 1, false, None);
                let vr = fx.emit(
                    SsaTypeTable::I8,
                    Inst::BinOp {
                        op,
                        lhs: va,
                        rhs: vb,
                    },
                );
                fx.store_raw(pd, vr, SsaTypeTable::I8, 1, false, None);
            }
        }
        "simd_add" | "simd_sub" | "simd_mul" | "simd_shl" | "simd_shr" => {
            let a = fx.eval_operand_to_place(&args[0]);
            let b = fx.eval_operand_to_place(&args[1]);
            let (n, elem_ty) = a.layout.ty.simd_size_and_type(tcx);
            let (bits, elem_bytes) = simd_int_elem_info(tcx, instance, name, elem_ty, ptr_bits);
            let ty = int_type(&mut fx.cx.module, bits);
            let signed = matches!(elem_ty.kind(), TyKind::Int(_));
            let op = match (name, signed) {
                ("simd_add", _) => BinOp::Add,
                ("simd_sub", _) => BinOp::Sub,
                ("simd_mul", _) => BinOp::Mul,
                ("simd_shl", _) => BinOp::Shl,
                ("simd_shr", true) => BinOp::AShr,
                ("simd_shr", false) => BinOp::LShr,
                _ => unreachable!(),
            };
            for i in 0..n {
                let pa = fx.gep_bytes(a.ptr, i * elem_bytes);
                let pb = fx.gep_bytes(b.ptr, i * elem_bytes);
                let pd = fx.gep_bytes(dest.ptr, i * elem_bytes);
                let va = fx.load_raw(pa, ty, 1, false, None);
                let vb = fx.load_raw(pb, ty, 1, false, None);
                let vr = fx.emit(
                    ty,
                    Inst::BinOp {
                        op,
                        lhs: va,
                        rhs: vb,
                    },
                );
                fx.store_raw(pd, vr, ty, 1, false, None);
            }
        }
        "simd_eq" | "simd_ne" | "simd_lt" | "simd_le" | "simd_gt" | "simd_ge" => {
            let a = fx.eval_operand_to_place(&args[0]);
            let b = fx.eval_operand_to_place(&args[1]);
            let (n, in_elem_ty) = a.layout.ty.simd_size_and_type(tcx);
            let (_, out_elem_ty) = dest.layout.ty.simd_size_and_type(tcx);
            let (in_bits, in_bytes) = simd_int_elem_info(tcx, instance, name, in_elem_ty, ptr_bits);
            let (out_bits, out_bytes) =
                simd_int_elem_info(tcx, instance, name, out_elem_ty, ptr_bits);
            let in_ty = int_type(&mut fx.cx.module, in_bits);
            let out_ty = int_type(&mut fx.cx.module, out_bits);
            let signed = matches!(in_elem_ty.kind(), TyKind::Int(_));
            let pred = match (name, signed) {
                ("simd_eq", _) => ICmpPred::Eq,
                ("simd_ne", _) => ICmpPred::Ne,
                ("simd_lt", true) => ICmpPred::Slt,
                ("simd_lt", false) => ICmpPred::Ult,
                ("simd_le", true) => ICmpPred::Sle,
                ("simd_le", false) => ICmpPred::Ule,
                ("simd_gt", true) => ICmpPred::Sgt,
                ("simd_gt", false) => ICmpPred::Ugt,
                ("simd_ge", true) => ICmpPred::Sge,
                ("simd_ge", false) => ICmpPred::Uge,
                _ => unreachable!(),
            };
            let ones = fx.const_int(out_ty, mask_int(out_bits, u128::MAX));
            let zeros = fx.const_int(out_ty, 0);
            for i in 0..n {
                let pa = fx.gep_bytes(a.ptr, i * in_bytes);
                let pb = fx.gep_bytes(b.ptr, i * in_bytes);
                let pd = fx.gep_bytes(dest.ptr, i * out_bytes);
                let va = fx.load_raw(pa, in_ty, 1, false, None);
                let vb = fx.load_raw(pb, in_ty, 1, false, None);
                let cond = fx.emit(
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred,
                        lhs: va,
                        rhs: vb,
                    },
                );
                let vr = fx.emit(
                    out_ty,
                    Inst::Select {
                        cond,
                        then_val: ones,
                        else_val: zeros,
                    },
                );
                fx.store_raw(pd, vr, out_ty, 1, false, None);
            }
        }
        "simd_extract" => {
            let v = fx.eval_operand_to_place(&args[0]);
            let idx = fx.eval_operand_scalar(&args[1]);
            let (_, elem_ty) = v.layout.ty.simd_size_and_type(tcx);
            let elem_bytes = fx.layout_of(elem_ty).size.bytes();
            let usize_ty = fx.usize_ty();
            let idx_u = fx.coerce_int(idx, ptr_bits, false);
            let stride = fx.const_int(usize_ty, elem_bytes as u128);
            let off = fx.emit(
                usize_ty,
                Inst::BinOp {
                    op: BinOp::Mul,
                    lhs: idx_u,
                    rhs: stride,
                },
            );
            let src_ptr = fx.emit(
                SsaTypeTable::PTR,
                Inst::Gep {
                    base: v.ptr,
                    base_ty: SsaTypeTable::I8,
                    indices: vec![utiny_ir::ssa::GepIndex::Elem(off)],
                },
            );
            let len = fx.const_int(usize_ty, elem_bytes as u128);
            fx.emit_void(Inst::Memcpy {
                dst: dest.ptr,
                src: src_ptr,
                len,
                volatile: false,
                allow_overlap: false,
            });
        }
        "simd_insert" => {
            let v = fx.eval_operand_to_place(&args[0]);
            let idx = fx.eval_operand_scalar(&args[1]);
            let val = fx.eval_operand_to_place(&args[2]);
            let total = dest.layout.size.bytes();
            let (_, elem_ty) = v.layout.ty.simd_size_and_type(tcx);
            let elem_bytes = fx.layout_of(elem_ty).size.bytes();
            let usize_ty = fx.usize_ty();
            let total_val = fx.const_int(usize_ty, total as u128);
            fx.emit_void(Inst::Memcpy {
                dst: dest.ptr,
                src: v.ptr,
                len: total_val,
                volatile: false,
                allow_overlap: true,
            });
            let idx_u = fx.coerce_int(idx, ptr_bits, false);
            let stride = fx.const_int(usize_ty, elem_bytes as u128);
            let off = fx.emit(
                usize_ty,
                Inst::BinOp {
                    op: BinOp::Mul,
                    lhs: idx_u,
                    rhs: stride,
                },
            );
            let dst_ptr = fx.emit(
                SsaTypeTable::PTR,
                Inst::Gep {
                    base: dest.ptr,
                    base_ty: SsaTypeTable::I8,
                    indices: vec![utiny_ir::ssa::GepIndex::Elem(off)],
                },
            );
            let elem_len = fx.const_int(usize_ty, elem_bytes as u128);
            fx.emit_void(Inst::Memcpy {
                dst: dst_ptr,
                src: val.ptr,
                len: elem_len,
                volatile: false,
                allow_overlap: false,
            });
        }
        "simd_reduce_all" | "simd_reduce_any" => {
            let a = fx.eval_operand_to_place(&args[0]);
            let (n, elem_ty) = a.layout.ty.simd_size_and_type(tcx);
            let (bits, elem_bytes) = simd_int_elem_info(tcx, instance, name, elem_ty, ptr_bits);
            let elem_ty_ssa = int_type(&mut fx.cx.module, bits);
            let zero = fx.const_int(elem_ty_ssa, 0);
            let is_all = name == "simd_reduce_all";
            let mut acc = fx.const_int(SsaTypeTable::I1, u128::from(is_all));
            for i in 0..n {
                let pa = fx.gep_bytes(a.ptr, i * elem_bytes);
                let va = fx.load_raw(pa, elem_ty_ssa, 1, false, None);
                let lane_nz = fx.emit(
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred: ICmpPred::Ne,
                        lhs: va,
                        rhs: zero,
                    },
                );
                acc = fx.emit(
                    SsaTypeTable::I1,
                    Inst::BinOp {
                        op: if is_all { BinOp::And } else { BinOp::Or },
                        lhs: acc,
                        rhs: lane_nz,
                    },
                );
            }
            fx.store_scalar(dest, acc);
        }
        "simd_bitmask" => {
            let a = fx.eval_operand_to_place(&args[0]);
            let (n, elem_ty) = a.layout.ty.simd_size_and_type(tcx);
            let (bits, elem_bytes) = simd_int_elem_info(tcx, instance, name, elem_ty, ptr_bits);
            let elem_ty_ssa = int_type(&mut fx.cx.module, bits);
            let (res_bits, _) = int_layout_info(dest.layout);
            let res_ty = int_type(&mut fx.cx.module, res_bits);
            let zero = fx.const_int(elem_ty_ssa, 0);
            let mut acc = fx.const_int(res_ty, 0);
            for i in 0..n {
                let pa = fx.gep_bytes(a.ptr, i * elem_bytes);
                let va = fx.load_raw(pa, elem_ty_ssa, 1, false, None);
                let bit = fx.emit(
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred: ICmpPred::Ne,
                        lhs: va,
                        rhs: zero,
                    },
                );
                let ext = fx.emit(
                    res_ty,
                    Inst::ZExt {
                        val: bit,
                        to: res_ty,
                    },
                );
                let shifted = if i == 0 {
                    ext
                } else {
                    let sh = fx.const_int(res_ty, i as u128);
                    fx.emit(
                        res_ty,
                        Inst::BinOp {
                            op: BinOp::Shl,
                            lhs: ext,
                            rhs: sh,
                        },
                    )
                };
                acc = fx.emit(
                    res_ty,
                    Inst::BinOp {
                        op: BinOp::Or,
                        lhs: acc,
                        rhs: shifted,
                    },
                );
            }
            fx.store_scalar(dest, acc);
        }
        "simd_shuffle" => {
            let a = fx.eval_operand_to_place(&args[0]);
            let b = fx.eval_operand_to_place(&args[1]);
            let idx = fx.eval_operand_to_place(&args[2]);
            let (in_len, elem_ty) = a.layout.ty.simd_size_and_type(tcx);
            let (out_len, _) = dest.layout.ty.simd_size_and_type(tcx);
            let elem_bytes = fx.layout_of(elem_ty).size.bytes();
            let usize_ty = fx.usize_ty();
            let in_len_val = fx.const_int(usize_ty, in_len as u128);
            let two_in_len_val = fx.const_int(usize_ty, (in_len as u128) * 2);
            let elem_bytes_val = fx.const_int(usize_ty, elem_bytes as u128);
            for i in 0..out_len {
                let pi = fx.gep_bytes(idx.ptr, i * 4);
                let raw_i = fx.load_raw(pi, SsaTypeTable::I32, 1, false, None);
                let lane_i = fx.coerce_int(raw_i, ptr_bits, false);
                let in_bounds = fx.emit(
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred: ICmpPred::Ult,
                        lhs: lane_i,
                        rhs: two_in_len_val,
                    },
                );
                let ok_bb = fx.new_block("shuffle_ok");
                let oob_bb = fx.new_block("shuffle_oob");
                fx.terminate(Term::CondBr {
                    cond: in_bounds,
                    then_bb: ok_bb,
                    else_bb: oob_bb,
                });
                fx.cur_bb = oob_bb;
                fx.terminate_trap(utiny_ir::ssa::TrapCode::ExplicitTrap);
                fx.cur_bb = ok_bb;
                let in_first = fx.emit(
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred: ICmpPred::Ult,
                        lhs: lane_i,
                        rhs: in_len_val,
                    },
                );
                let b_lane = fx.emit(
                    usize_ty,
                    Inst::BinOp {
                        op: BinOp::Sub,
                        lhs: lane_i,
                        rhs: in_len_val,
                    },
                );
                let sel_lane = fx.emit(
                    usize_ty,
                    Inst::Select {
                        cond: in_first,
                        then_val: lane_i,
                        else_val: b_lane,
                    },
                );
                let byte_off = fx.emit(
                    usize_ty,
                    Inst::BinOp {
                        op: BinOp::Mul,
                        lhs: sel_lane,
                        rhs: elem_bytes_val,
                    },
                );
                let sel_base = fx.emit(
                    SsaTypeTable::PTR,
                    Inst::Select {
                        cond: in_first,
                        then_val: a.ptr,
                        else_val: b.ptr,
                    },
                );
                let src = fx.emit(
                    SsaTypeTable::PTR,
                    Inst::Gep {
                        base: sel_base,
                        base_ty: SsaTypeTable::I8,
                        indices: vec![GepIndex::Elem(byte_off)],
                    },
                );
                let dst = fx.gep_bytes(dest.ptr, i * elem_bytes);
                fx.emit_void(Inst::Memcpy {
                    dst,
                    src,
                    len: elem_bytes_val,
                    volatile: false,
                    allow_overlap: false,
                });
            }
        }
        "simd_select" => {
            let mask = fx.eval_operand_to_place(&args[0]);
            let a = fx.eval_operand_to_place(&args[1]);
            let b = fx.eval_operand_to_place(&args[2]);
            let (n, mask_elem_ty) = mask.layout.ty.simd_size_and_type(tcx);
            let (_, val_elem_ty) = dest.layout.ty.simd_size_and_type(tcx);
            let (mask_bits, mask_bytes) =
                simd_int_elem_info(tcx, instance, name, mask_elem_ty, ptr_bits);
            let mask_ty = int_type(&mut fx.cx.module, mask_bits);
            let val_bytes = fx.layout_of(val_elem_ty).size.bytes();
            let val_bits = (val_bytes * 8) as u16;
            let val_ty = int_type(&mut fx.cx.module, val_bits);
            let zero = fx.const_int(mask_ty, 0);
            for i in 0..n {
                let pm = fx.gep_bytes(mask.ptr, i * mask_bytes);
                let pa = fx.gep_bytes(a.ptr, i * val_bytes);
                let pb = fx.gep_bytes(b.ptr, i * val_bytes);
                let pd = fx.gep_bytes(dest.ptr, i * val_bytes);
                let vm = fx.load_raw(pm, mask_ty, 1, false, None);
                let cond = fx.emit(
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred: ICmpPred::Ne,
                        lhs: vm,
                        rhs: zero,
                    },
                );
                let va = fx.load_raw(pa, val_ty, 1, false, None);
                let vb = fx.load_raw(pb, val_ty, 1, false, None);
                let vr = fx.emit(
                    val_ty,
                    Inst::Select {
                        cond,
                        then_val: va,
                        else_val: vb,
                    },
                );
                fx.store_raw(pd, vr, val_ty, 1, false, None);
            }
        }
        other => tcx.dcx().fatal(format!(
            "rustc_codegen_utiny: unsupported SIMD intrinsic `{other}` in `{instance}`"
        )),
    }
}
