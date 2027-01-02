//! Wave 5 Track 5E strict TDD tests for `utiny_ir::ssa::passes`.
//!
//! Covers:
//! - `TEST-V2-W5-PASS-01`: Constant propagation, folding, identities, and UB safety locks.
//! - `TEST-V2-W5-PASS-02`: Dead code elimination and exhaustive side-effect preservation.
//! - `TEST-V2-W5-PASS-03`: CFG simplification, Phi pruning, linear merge, and `CallBr` compaction.

use utiny_ir::ssa::{
    AsmDialect, AtomicOrdering, AtomicRmwOp, BinOp, CallingConv, ConstPropPass, DcePass, FCmpPred,
    ICmpPred, InlineAsmPayload, InlineHint, Inst, Linkage, MemOptPass, PassManager, PassStats,
    SimplifyCfgPass, SsaFunction, SsaModuleBuilder, SsaType, SsaTypeTable, Term, VaOp,
    link_ssa_modules, optimize_ssa, verify_ssa,
};

const X86_64: &str = "x86_64-unknown-linux-gnu";

fn run_single_pass(
    pass: impl utiny_ir::ssa::SsaPass + 'static,
    module: utiny_ir::ssa::SsaModule<utiny_ir::ssa::Verified>,
) -> (utiny_ir::ssa::SsaModule<utiny_ir::ssa::Verified>, PassStats) {
    let mut pm = PassManager::new().with_max_rounds(1);
    pm.add_pass(pass);
    pm.run(module).expect("pass output must pass verify_ssa")
}

fn find_fn<'a>(
    module: &'a utiny_ir::ssa::SsaModule<utiny_ir::ssa::Verified>,
    name: &str,
) -> &'a SsaFunction {
    module
        .functions()
        .iter()
        .map(|(_, f)| f)
        .find(|f| f.name == name)
        .unwrap_or_else(|| panic!("function `{name}` not found"))
}

fn ret_inst(func: &SsaFunction) -> &Inst {
    let bb = func.entry.expect("entry");
    let block = func.blocks.get(bb.0).expect("entry block");
    let val = match block.term {
        Term::Ret(Some(v)) => v,
        ref other => panic!("expected Ret(Some), got {other:?}"),
    };
    let vdef = func.values.get(val.0).expect("ret val def");
    match vdef.kind {
        utiny_ir::ssa::ValueKind::Inst { block: db, index } => {
            &func.blocks.get(db.0).unwrap().insts[index as usize].inst
        }
        other => panic!("expected Inst defining ret val, got {other:?}"),
    }
}

fn is_const_int(func: &SsaFunction, val: utiny_ir::ssa::ValueId, expected: u128) -> bool {
    let Some(vdef) = func.values.get(val.0) else {
        return false;
    };
    match vdef.kind {
        utiny_ir::ssa::ValueKind::Inst { block, index } => matches!(
            func.blocks.get(block.0).unwrap().insts[index as usize].inst,
            Inst::ConstInt { value, .. } if value == expected
        ),
        _ => false,
    }
}

// TEST-V2-W5-PASS-01
#[test]
fn test_v2_w5_pass_01_const_prop_and_safety_locks() {
    let mut b = SsaModuleBuilder::new("const-prop", X86_64);
    let i1 = SsaTypeTable::I1;
    let i8 = SsaTypeTable::I8;
    let i32_ty = SsaTypeTable::I32;
    let i64_ty = SsaTypeTable::I64;
    let i128_ty = b.intern_type(SsaType::Int { bits: 128 });
    let f64_ty = SsaTypeTable::F64;

    // 1. Constant arithmetic across i1, i8, i32, i64, i128 + BitNot + casts.
    {
        let mut f = b.begin_function(
            "arith_widths",
            Linkage::External,
            CallingConv::C,
            vec![],
            i128_ty,
            false,
        );
        let entry = f.new_block("entry");
        f.set_entry(entry);

        // i1: 1 + 1 == 0, 0 - 1 == 1, BitNot(0) == 1, SExt(1) -> i128 == u128::MAX
        let one_1 = f.emit(entry, i1, Inst::ConstInt { ty: i1, value: 1 });
        let zero_1 = f.emit(entry, i1, Inst::ConstInt { ty: i1, value: 0 });
        let add_1 = f.emit(
            entry,
            i1,
            Inst::BinOp {
                op: BinOp::Add,
                lhs: one_1,
                rhs: one_1,
            },
        );
        let sub_1 = f.emit(
            entry,
            i1,
            Inst::BinOp {
                op: BinOp::Sub,
                lhs: zero_1,
                rhs: one_1,
            },
        );
        let not_1 = f.emit(
            entry,
            i1,
            Inst::UnaryOp {
                op: utiny_ir::ssa::UnaryOp::BitNot,
                operand: zero_1,
            },
        );
        let _ = (add_1, sub_1, not_1);

        // i8: wrapping, AShr, LShr, SDiv, SRem, UDiv, URem, Trunc/ZExt/SExt
        let c200 = f.emit(entry, i8, Inst::ConstInt { ty: i8, value: 200 });
        let c100 = f.emit(entry, i8, Inst::ConstInt { ty: i8, value: 100 });
        let _add_8 = f.emit(
            entry,
            i8,
            Inst::BinOp {
                op: BinOp::Add,
                lhs: c200,
                rhs: c100,
            },
        );
        let c_neg128_8 = f.emit(
            entry,
            i8,
            Inst::ConstInt {
                ty: i8,
                value: 0x80,
            },
        );
        let c_neg5_8 = f.emit(
            entry,
            i8,
            Inst::ConstInt {
                ty: i8,
                value: 0xFB,
            },
        );
        let c2_8 = f.emit(entry, i8, Inst::ConstInt { ty: i8, value: 2 });
        let c1_8 = f.emit(entry, i8, Inst::ConstInt { ty: i8, value: 1 });
        let _ashr_8 = f.emit(
            entry,
            i8,
            Inst::BinOp {
                op: BinOp::AShr,
                lhs: c_neg128_8,
                rhs: c1_8,
            },
        );
        let _lshr_8 = f.emit(
            entry,
            i8,
            Inst::BinOp {
                op: BinOp::LShr,
                lhs: c_neg128_8,
                rhs: c1_8,
            },
        );
        let _sdiv_8 = f.emit(
            entry,
            i8,
            Inst::BinOp {
                op: BinOp::SDiv,
                lhs: c_neg128_8,
                rhs: c2_8,
            },
        );
        let _srem_8 = f.emit(
            entry,
            i8,
            Inst::BinOp {
                op: BinOp::SRem,
                lhs: c_neg5_8,
                rhs: c2_8,
            },
        );
        let c_ff_8 = f.emit(
            entry,
            i8,
            Inst::ConstInt {
                ty: i8,
                value: 0xFF,
            },
        );
        let _not_8 = f.emit(
            entry,
            i8,
            Inst::UnaryOp {
                op: utiny_ir::ssa::UnaryOp::BitNot,
                operand: c_neg128_8,
            },
        );
        let _udiv_8 = f.emit(
            entry,
            i8,
            Inst::BinOp {
                op: BinOp::UDiv,
                lhs: c_ff_8,
                rhs: c2_8,
            },
        );
        let _urem_8 = f.emit(
            entry,
            i8,
            Inst::BinOp {
                op: BinOp::URem,
                lhs: c_ff_8,
                rhs: c2_8,
            },
        );
        let _shl_8 = f.emit(
            entry,
            i8,
            Inst::BinOp {
                op: BinOp::Shl,
                lhs: c1_8,
                rhs: c2_8,
            },
        );

        // i32 & i64 wrapping
        let cmax32 = f.emit(
            entry,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: u32::MAX as u128,
            },
        );
        let c1_32 = f.emit(
            entry,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 1,
            },
        );
        let _add_32 = f.emit(
            entry,
            i32_ty,
            Inst::BinOp {
                op: BinOp::Add,
                lhs: cmax32,
                rhs: c1_32,
            },
        );
        let cmax64 = f.emit(
            entry,
            i64_ty,
            Inst::ConstInt {
                ty: i64_ty,
                value: u64::MAX as u128,
            },
        );
        let c2_64 = f.emit(
            entry,
            i64_ty,
            Inst::ConstInt {
                ty: i64_ty,
                value: 2,
            },
        );
        let _mul_64 = f.emit(
            entry,
            i64_ty,
            Inst::BinOp {
                op: BinOp::Mul,
                lhs: cmax64,
                rhs: c2_64,
            },
        );

        // i128 wrapping: u128::MAX + 1 == 0, sext(i1 1 -> i128) == u128::MAX, trunc(i128 -> i8) == 0xFF
        let cmax128 = f.emit(
            entry,
            i128_ty,
            Inst::ConstInt {
                ty: i128_ty,
                value: u128::MAX,
            },
        );
        let c1_128 = f.emit(
            entry,
            i128_ty,
            Inst::ConstInt {
                ty: i128_ty,
                value: 1,
            },
        );
        let _wrap_128 = f.emit(
            entry,
            i128_ty,
            Inst::BinOp {
                op: BinOp::Add,
                lhs: cmax128,
                rhs: c1_128,
            },
        );
        let _zext_1_128 = f.emit(
            entry,
            i128_ty,
            Inst::ZExt {
                val: one_1,
                to: i128_ty,
            },
        );
        let sext_1_128 = f.emit(
            entry,
            i128_ty,
            Inst::SExt {
                val: one_1,
                to: i128_ty,
            },
        );
        let _trunc_128_8 = f.emit(
            entry,
            i8,
            Inst::Trunc {
                val: cmax128,
                to: i8,
            },
        );
        f.terminate(entry, Term::Ret(Some(sext_1_128)));
        b.finish_function(f);
    }

    // 2. All 10 ICmp preds folded into i1 (comparing i8 0xFF = -1/255 vs 1).
    let icmp_cases = [
        (ICmpPred::Eq, 0),
        (ICmpPred::Ne, 1),
        (ICmpPred::Slt, 1),
        (ICmpPred::Sle, 1),
        (ICmpPred::Sgt, 0),
        (ICmpPred::Sge, 0),
        (ICmpPred::Ult, 0),
        (ICmpPred::Ule, 0),
        (ICmpPred::Ugt, 1),
        (ICmpPred::Uge, 1),
    ];
    for (idx, (pred, _)) in icmp_cases.iter().enumerate() {
        let mut f = b.begin_function(
            format!("icmp_{idx}"),
            Linkage::External,
            CallingConv::C,
            vec![],
            i1,
            false,
        );
        let entry = f.new_block("entry");
        f.set_entry(entry);
        let lhs = f.emit(
            entry,
            i8,
            Inst::ConstInt {
                ty: i8,
                value: 0xFF,
            },
        );
        let rhs = f.emit(entry, i8, Inst::ConstInt { ty: i8, value: 1 });
        let cmp = f.emit(
            entry,
            i1,
            Inst::ICmp {
                pred: *pred,
                lhs,
                rhs,
            },
        );
        f.terminate(entry, Term::Ret(Some(cmp)));
        b.finish_function(f);
    }

    // 3. Select (const cond + identical arms) and single-value Phi.
    {
        let mut f = b.begin_function(
            "select_and_phi",
            Linkage::External,
            CallingConv::C,
            vec![("c", i1), ("x", i32_ty), ("y", i32_ty)],
            i32_ty,
            false,
        );
        let c = f.param_value(0);
        let x = f.param_value(1);
        let y = f.param_value(2);
        let entry = f.new_block("entry");
        let left = f.new_block("left");
        let right = f.new_block("right");
        let merge = f.new_block("merge");
        f.set_entry(entry);
        let t_const = f.emit(entry, i1, Inst::ConstInt { ty: i1, value: 1 });
        let f_const = f.emit(entry, i1, Inst::ConstInt { ty: i1, value: 0 });
        let s_true = f.emit(
            entry,
            i32_ty,
            Inst::Select {
                cond: t_const,
                then_val: x,
                else_val: y,
            },
        );
        let s_false = f.emit(
            entry,
            i32_ty,
            Inst::Select {
                cond: f_const,
                then_val: x,
                else_val: y,
            },
        );
        let s_same = f.emit(
            entry,
            i32_ty,
            Inst::Select {
                cond: c,
                then_val: x,
                else_val: x,
            },
        );
        f.terminate(
            entry,
            Term::CondBr {
                cond: c,
                then_bb: left,
                else_bb: right,
            },
        );
        f.terminate(left, Term::Br(merge));
        f.terminate(right, Term::Br(merge));
        let phi = f.emit(
            merge,
            i32_ty,
            Inst::Phi {
                incoming: vec![(left, x), (right, x)],
            },
        );
        let s1 = f.emit(
            merge,
            i32_ty,
            Inst::BinOp {
                op: BinOp::Add,
                lhs: s_true,
                rhs: s_false,
            },
        );
        let s2 = f.emit(
            merge,
            i32_ty,
            Inst::BinOp {
                op: BinOp::Add,
                lhs: s_same,
                rhs: phi,
            },
        );
        let out = f.emit(
            merge,
            i32_ty,
            Inst::BinOp {
                op: BinOp::Add,
                lhs: s1,
                rhs: s2,
            },
        );
        f.terminate(merge, Term::Ret(Some(out)));
        b.finish_function(f);
    }

    // 4. Algebraic identities on dynamic param x.
    {
        let mut f = b.begin_function(
            "identities",
            Linkage::External,
            CallingConv::C,
            vec![("x", i32_ty)],
            i32_ty,
            false,
        );
        let x = f.param_value(0);
        let entry = f.new_block("entry");
        f.set_entry(entry);
        let z = f.emit(
            entry,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 0,
            },
        );
        let one = f.emit(
            entry,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 1,
            },
        );
        let all1 = f.emit(
            entry,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: u32::MAX as u128,
            },
        );
        let id_exprs = [
            (BinOp::Add, x, z),
            (BinOp::Add, z, x),
            (BinOp::Sub, x, z),
            (BinOp::Mul, x, one),
            (BinOp::Mul, one, x),
            (BinOp::Or, x, z),
            (BinOp::Or, z, x),
            (BinOp::Xor, x, z),
            (BinOp::Xor, z, x),
            (BinOp::And, x, all1),
            (BinOp::And, all1, x),
            (BinOp::Shl, x, z),
            (BinOp::LShr, x, z),
            (BinOp::AShr, x, z),
        ];
        let mut acc = x;
        for (op, lhs, rhs) in id_exprs {
            let v = f.emit(entry, i32_ty, Inst::BinOp { op, lhs, rhs });
            acc = f.emit(
                entry,
                i32_ty,
                Inst::BinOp {
                    op: BinOp::Or,
                    lhs: acc,
                    rhs: v,
                },
            );
        }
        let zero_exprs = [
            (BinOp::Mul, x, z),
            (BinOp::Mul, z, x),
            (BinOp::And, x, z),
            (BinOp::And, z, x),
            (BinOp::Xor, x, x),
            (BinOp::Sub, x, x),
        ];
        for (op, lhs, rhs) in zero_exprs {
            let v = f.emit(entry, i32_ty, Inst::BinOp { op, lhs, rhs });
            acc = f.emit(
                entry,
                i32_ty,
                Inst::BinOp {
                    op: BinOp::Add,
                    lhs: acc,
                    rhs: v,
                },
            );
        }
        f.terminate(entry, Term::Ret(Some(acc)));
        b.finish_function(f);
    }

    // 5. Safety locks: div/rem by 0, MIN_W / -1 (incl. i1 & i128), shift >= W, float ops.
    {
        let mut f = b.begin_function(
            "safety_locks",
            Linkage::External,
            CallingConv::C,
            vec![],
            i32_ty,
            false,
        );
        let entry = f.new_block("entry");
        f.set_entry(entry);

        // i1 MIN_1 / -1 and div by 0
        let i1_0 = f.emit(entry, i1, Inst::ConstInt { ty: i1, value: 0 });
        let i1_1 = f.emit(entry, i1, Inst::ConstInt { ty: i1, value: 1 });
        let _ = f.emit(
            entry,
            i1,
            Inst::BinOp {
                op: BinOp::SDiv,
                lhs: i1_1,
                rhs: i1_1,
            },
        );
        let _ = f.emit(
            entry,
            i1,
            Inst::BinOp {
                op: BinOp::SRem,
                lhs: i1_1,
                rhs: i1_1,
            },
        );
        let _ = f.emit(
            entry,
            i1,
            Inst::BinOp {
                op: BinOp::UDiv,
                lhs: i1_1,
                rhs: i1_0,
            },
        );
        let _ = f.emit(
            entry,
            i1,
            Inst::BinOp {
                op: BinOp::Shl,
                lhs: i1_1,
                rhs: i1_1,
            },
        );

        // i32 div/rem by 0, MIN_32 / -1, shift >= 32
        let i32_0 = f.emit(
            entry,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 0,
            },
        );
        let i32_1 = f.emit(
            entry,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 1,
            },
        );
        let i32_min = f.emit(
            entry,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 0x8000_0000,
            },
        );
        let i32_neg1 = f.emit(
            entry,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 0xFFFF_FFFF,
            },
        );
        let i32_32 = f.emit(
            entry,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 32,
            },
        );
        for op in [BinOp::SDiv, BinOp::UDiv, BinOp::SRem, BinOp::URem] {
            let _ = f.emit(
                entry,
                i32_ty,
                Inst::BinOp {
                    op,
                    lhs: i32_1,
                    rhs: i32_0,
                },
            );
        }
        for op in [BinOp::SDiv, BinOp::SRem] {
            let _ = f.emit(
                entry,
                i32_ty,
                Inst::BinOp {
                    op,
                    lhs: i32_min,
                    rhs: i32_neg1,
                },
            );
        }
        for op in [BinOp::Shl, BinOp::LShr, BinOp::AShr] {
            let _ = f.emit(
                entry,
                i32_ty,
                Inst::BinOp {
                    op,
                    lhs: i32_1,
                    rhs: i32_32,
                },
            );
        }

        // i128 MIN_128 / -1 and shift >= 128
        let i128_min = f.emit(
            entry,
            i128_ty,
            Inst::ConstInt {
                ty: i128_ty,
                value: 1_u128 << 127,
            },
        );
        let i128_neg1 = f.emit(
            entry,
            i128_ty,
            Inst::ConstInt {
                ty: i128_ty,
                value: u128::MAX,
            },
        );
        let i128_128 = f.emit(
            entry,
            i128_ty,
            Inst::ConstInt {
                ty: i128_ty,
                value: 128,
            },
        );
        let _ = f.emit(
            entry,
            i128_ty,
            Inst::BinOp {
                op: BinOp::SDiv,
                lhs: i128_min,
                rhs: i128_neg1,
            },
        );
        let _ = f.emit(
            entry,
            i128_ty,
            Inst::BinOp {
                op: BinOp::SRem,
                lhs: i128_min,
                rhs: i128_neg1,
            },
        );
        let _ = f.emit(
            entry,
            i128_ty,
            Inst::BinOp {
                op: BinOp::AShr,
                lhs: i128_min,
                rhs: i128_128,
            },
        );

        // Float BinOp and FCmp must NEVER be folded.
        let fa = f.emit(
            entry,
            f64_ty,
            Inst::ConstFloat {
                ty: f64_ty,
                bits: 1.5_f64.to_bits() as u128,
            },
        );
        let fb = f.emit(
            entry,
            f64_ty,
            Inst::ConstFloat {
                ty: f64_ty,
                bits: 2.5_f64.to_bits() as u128,
            },
        );
        let _ = f.emit(
            entry,
            f64_ty,
            Inst::BinOp {
                op: BinOp::FAdd,
                lhs: fa,
                rhs: fb,
            },
        );
        let _ = f.emit(
            entry,
            i1,
            Inst::FCmp {
                pred: FCmpPred::Oeq,
                lhs: fa,
                rhs: fb,
            },
        );

        f.terminate(entry, Term::Ret(Some(i32_0)));
        b.finish_function(f);
    }

    let verified = verify_ssa(b.finish()).expect("initial module valid");
    let (opt, stats) = run_single_pass(ConstPropPass, verified);
    assert!(
        stats.changed_passes > 0,
        "ConstPropPass must report changes"
    );

    // Check arith_widths expected folded values by scanning instruction list order.
    let aw = find_fn(&opt, "arith_widths");
    let aw_insts = &aw.blocks.get(0).unwrap().insts;
    let check_at = |idx: usize, expected: u128, label: &str| {
        assert_eq!(
            aw_insts[idx].inst,
            Inst::ConstInt {
                ty: aw_insts[idx].result_ty,
                value: expected,
            },
            "{label} mismatch at inst {idx}"
        );
    };
    check_at(2, 0, "i1 1+1");
    check_at(3, 1, "i1 0-1");
    check_at(4, 1, "i1 ~0");
    check_at(7, 44, "i8 200+100");
    check_at(12, 0xC0, "i8 ashr(-128, 1)");
    check_at(13, 0x40, "i8 lshr(0x80, 1)");
    check_at(14, 0xC0, "i8 sdiv(-128, 2)");
    check_at(15, 0xFF, "i8 srem(-5, 2)");
    check_at(17, 0x7F, "i8 ~0x80");
    check_at(18, 127, "i8 udiv(255, 2)");
    check_at(19, 1, "i8 urem(255, 2)");
    check_at(20, 4, "i8 shl(1, 2)");
    check_at(23, 0, "i32 u32::MAX+1");
    check_at(26, u64::MAX as u128 - 1, "i64 u64::MAX*2");
    check_at(29, 0, "i128 u128::MAX+1");
    check_at(30, 1, "zext i1 1 to i128");
    check_at(31, u128::MAX, "sext i1 1 to i128");
    check_at(32, 0xFF, "trunc i128 MAX to i8");

    // Check all 10 ICmp preds.
    for (idx, (pred, expected)) in icmp_cases.iter().enumerate() {
        let f = find_fn(&opt, &format!("icmp_{idx}"));
        assert_eq!(
            ret_inst(f),
            &Inst::ConstInt {
                ty: i1,
                value: *expected,
            },
            "ICmp {pred:?} should fold to {expected}"
        );
    }

    // Check Select & Phi uses were rewritten away from Select/Phi to param x / y.
    let sp = find_fn(&opt, "select_and_phi");
    let x_param = sp.params[1].value;
    let y_param = sp.params[2].value;
    let merge_insts = &sp.blocks.get(3).unwrap().insts;
    match merge_insts[1].inst {
        Inst::BinOp { lhs, rhs, .. } => {
            assert_eq!(lhs, x_param, "Select(true, x, y) must rewrite to x");
            assert_eq!(rhs, y_param, "Select(false, x, y) must rewrite to y");
        }
        ref other => panic!("expected BinOp, got {other:?}"),
    }
    match merge_insts[2].inst {
        Inst::BinOp { lhs, rhs, .. } => {
            assert_eq!(lhs, x_param, "Select(c, x, x) must rewrite to x");
            assert_eq!(rhs, x_param, "Phi(x, x) must rewrite to x");
        }
        ref other => panic!("expected BinOp, got {other:?}"),
    }

    // Check algebraic identities rewritten to x or ConstInt(0).
    let id_fn = find_fn(&opt, "identities");
    let id_x = id_fn.params[0].value;
    let id_insts = &id_fn.blocks.get(0).unwrap().insts;
    // Every accumulator OR combines acc with rewritten identity (should reference x_param directly).
    for step in 0..14 {
        let acc_idx = 3 + step * 2 + 1;
        match id_insts[acc_idx].inst {
            Inst::BinOp {
                op: BinOp::Or, rhs, ..
            } => assert_eq!(rhs, id_x, "identity step {step} must rewrite to x"),
            ref other => panic!("expected Or acc at {acc_idx}, got {other:?}"),
        }
    }
    for step in 0..6 {
        let zero_idx = 3 + 14 * 2 + step * 2;
        assert_eq!(
            id_insts[zero_idx].inst,
            Inst::ConstInt {
                ty: i32_ty,
                value: 0,
            },
            "zero-identity step {step} must fold to ConstInt(0)"
        );
    }

    // Check safety locks: NONE of the dangerous/float ops were folded to ConstInt/ConstFloat.
    let sl = find_fn(&opt, "safety_locks");
    let sl_insts = &sl.blocks.get(0).unwrap().insts;
    let non_const_count = sl_insts
        .iter()
        .filter(|n| !matches!(n.inst, Inst::ConstInt { .. } | Inst::ConstFloat { .. }))
        .count();
    assert_eq!(
        non_const_count, 18,
        "all 18 dangerous/float ops must stay unfolded; got {non_const_count}: {sl_insts:?}"
    );
}

// TEST-V2-W5-PASS-02
#[test]
fn test_v2_w5_pass_02_dce_and_side_effects() {
    let mut b = SsaModuleBuilder::new("dce-test", X86_64);
    let i1 = SsaTypeTable::I1;
    let i8 = SsaTypeTable::I8;
    let i32_ty = SsaTypeTable::I32;
    let ptr = SsaTypeTable::PTR;
    let void = SsaTypeTable::VOID;
    let fn_sig = b.intern_type(SsaType::Func {
        params: vec![],
        ret: i32_ty,
        variadic: false,
    });
    let xchg_ty = b.intern_type(SsaType::Struct {
        name: None,
        fields: vec![i32_ty, i1],
        packed: false,
    });
    let callee = b.declare_function("ext_side", CallingConv::C, vec![], i32_ty, false);

    // 1. Dead pure chain + dead Phi + unused fixed Alloca must be eliminated.
    {
        let mut f = b.begin_function(
            "dead_pure",
            Linkage::External,
            CallingConv::C,
            vec![("c", i1), ("x", i32_ty)],
            i32_ty,
            false,
        );
        let c = f.param_value(0);
        let x = f.param_value(1);
        let entry = f.new_block("entry");
        let left = f.new_block("left");
        let right = f.new_block("right");
        let merge = f.new_block("merge");
        f.set_entry(entry);
        let _dead_alloca = f.alloca(entry, i32_ty, 4);
        let dead_k = f.emit(
            entry,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 7,
            },
        );
        let dead_add = f.emit(
            entry,
            i32_ty,
            Inst::BinOp {
                op: BinOp::Add,
                lhs: x,
                rhs: dead_k,
            },
        );
        let _dead_xor = f.emit(
            entry,
            i32_ty,
            Inst::BinOp {
                op: BinOp::Xor,
                lhs: dead_add,
                rhs: x,
            },
        );
        f.terminate(
            entry,
            Term::CondBr {
                cond: c,
                then_bb: left,
                else_bb: right,
            },
        );
        f.terminate(left, Term::Br(merge));
        f.terminate(right, Term::Br(merge));
        let _dead_phi = f.emit(
            merge,
            i32_ty,
            Inst::Phi {
                incoming: vec![(left, x), (right, dead_add)],
            },
        );
        f.terminate(merge, Term::Ret(Some(x)));
        b.finish_function(f);
    }

    // 2. Side-effecting instructions MUST all survive even when results are unused.
    {
        let mut f = b.begin_function(
            "keep_side_effects",
            Linkage::External,
            CallingConv::C,
            vec![("p", ptr), ("q", ptr), ("fp", ptr), ("n", i32_ty)],
            void,
            true,
        );
        let p = f.param_value(0);
        let q = f.param_value(1);
        let fp = f.param_value(2);
        let n = f.param_value(3);
        let entry = f.new_block("entry");
        f.set_entry(entry);
        let c1 = f.emit(
            entry,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 1,
            },
        );
        let c0_8 = f.emit(entry, i8, Inst::ConstInt { ty: i8, value: 0 });
        for op in [BinOp::SDiv, BinOp::UDiv, BinOp::SRem, BinOp::URem] {
            let _ = f.emit(
                entry,
                i32_ty,
                Inst::BinOp {
                    op,
                    lhs: n,
                    rhs: c1,
                },
            );
        }
        let _ = f.alloca_dyn(entry, i8, 1, n);
        let _ = f.emit(
            entry,
            i32_ty,
            Inst::Load {
                ptr: p,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        let _ = f.emit(
            entry,
            void,
            Inst::Store {
                ptr: p,
                val: n,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        let _ = f.memcpy(entry, p, q, n, false);
        let _ = f.emit(
            entry,
            void,
            Inst::Memset {
                dst: p,
                val: c0_8,
                len: n,
                volatile: false,
            },
        );
        let _ = f.emit(
            entry,
            i32_ty,
            Inst::Call {
                callee,
                args: vec![],
            },
        );
        let _ = f.emit(
            entry,
            i32_ty,
            Inst::CallIndirect {
                callee: fp,
                sig: fn_sig,
                args: vec![],
            },
        );
        let _ = f.emit(
            entry,
            i32_ty,
            Inst::AtomicRmw {
                op: AtomicRmwOp::Add,
                ptr: p,
                val: c1,
                ordering: AtomicOrdering::SeqCst,
            },
        );
        let _ = f.emit(
            entry,
            xchg_ty,
            Inst::CmpXchg {
                ptr: p,
                expected: c1,
                new_val: n,
                success: AtomicOrdering::SeqCst,
                failure: AtomicOrdering::Acquire,
            },
        );
        let _ = f.emit(
            entry,
            void,
            Inst::Fence {
                ordering: AtomicOrdering::SeqCst,
            },
        );
        let _ = f.emit(
            entry,
            void,
            Inst::InlineAsm(InlineAsmPayload {
                template: "nop".to_owned(),
                constraints: String::new(),
                args: vec![],
                arg_types: vec![],
                arg_elem_types: vec![],
                side_effects: false,
                align_stack: false,
                dialect: AsmDialect::Att,
            }),
        );
        let _ = f.va_ctl(entry, VaOp::Start, p, None);
        let _ = f.va_arg(entry, p, i32_ty);
        f.terminate(entry, Term::Ret(None));
        b.finish_function(f);
    }

    let verified = verify_ssa(b.finish()).expect("valid module");
    let (opt, stats) = run_single_pass(DcePass, verified);
    assert!(stats.changed_passes > 0, "DcePass must report changes");

    let dp = find_fn(&opt, "dead_pure");
    let total_insts: usize = dp.blocks.iter().map(|(_, bb)| bb.insts.len()).sum();
    assert_eq!(
        total_insts, 0,
        "all dead pure insts, dead Phi, and unused fixed Alloca must be deleted"
    );
    assert_eq!(
        dp.values.len(),
        dp.params.len(),
        "ValueDef arena must stay dense"
    );

    let se = find_fn(&opt, "keep_side_effects");
    let se_insts = &se.blocks.get(0).unwrap().insts;
    // 2 live constants + 17 side-effecting instructions = 19 total.
    assert_eq!(
        se_insts.len(),
        19,
        "all 17 side-effecting instructions and their 2 operand constants must survive; got {}",
        se_insts.len()
    );
    assert!(se_insts.iter().any(|n| matches!(
        n.inst,
        Inst::BinOp {
            op: BinOp::SDiv,
            ..
        }
    )));
    assert!(se_insts.iter().any(|n| matches!(
        n.inst,
        Inst::BinOp {
            op: BinOp::UDiv,
            ..
        }
    )));
    assert!(se_insts.iter().any(|n| matches!(
        n.inst,
        Inst::BinOp {
            op: BinOp::SRem,
            ..
        }
    )));
    assert!(se_insts.iter().any(|n| matches!(
        n.inst,
        Inst::BinOp {
            op: BinOp::URem,
            ..
        }
    )));
    assert!(
        se_insts
            .iter()
            .any(|n| matches!(n.inst, Inst::Alloca { count: Some(_), .. }))
    );
    assert!(se_insts.iter().any(|n| matches!(n.inst, Inst::Load { .. })));
    assert!(
        se_insts
            .iter()
            .any(|n| matches!(n.inst, Inst::Store { .. }))
    );
    assert!(
        se_insts
            .iter()
            .any(|n| matches!(n.inst, Inst::Memcpy { .. }))
    );
    assert!(
        se_insts
            .iter()
            .any(|n| matches!(n.inst, Inst::Memset { .. }))
    );
    assert!(se_insts.iter().any(|n| matches!(n.inst, Inst::Call { .. })));
    assert!(
        se_insts
            .iter()
            .any(|n| matches!(n.inst, Inst::CallIndirect { .. }))
    );
    assert!(
        se_insts
            .iter()
            .any(|n| matches!(n.inst, Inst::AtomicRmw { .. }))
    );
    assert!(
        se_insts
            .iter()
            .any(|n| matches!(n.inst, Inst::CmpXchg { .. }))
    );
    assert!(
        se_insts
            .iter()
            .any(|n| matches!(n.inst, Inst::Fence { .. }))
    );
    assert!(
        se_insts
            .iter()
            .any(|n| matches!(n.inst, Inst::InlineAsm(_)))
    );
    assert!(
        se_insts
            .iter()
            .any(|n| matches!(n.inst, Inst::VaCtl { .. }))
    );
    assert!(
        se_insts
            .iter()
            .any(|n| matches!(n.inst, Inst::VaArg { .. }))
    );
}

// TEST-V2-W5-PASS-03
#[test]
fn test_v2_w5_pass_03_simplify_cfg() {
    let mut b = SsaModuleBuilder::new("simplify-cfg", X86_64);
    let i1 = SsaTypeTable::I1;
    let i32_ty = SsaTypeTable::I32;

    // 1. Constant CondBr (true & false) and same-target CondBr.
    {
        let mut f = b.begin_function(
            "const_condbr_true",
            Linkage::External,
            CallingConv::C,
            vec![],
            i32_ty,
            false,
        );
        let entry = f.new_block("entry");
        let then_bb = f.new_block("then");
        let else_bb = f.new_block("else");
        f.set_entry(entry);
        let t = f.emit(entry, i1, Inst::ConstInt { ty: i1, value: 1 });
        f.terminate(
            entry,
            Term::CondBr {
                cond: t,
                then_bb,
                else_bb,
            },
        );
        let v1 = f.emit(
            then_bb,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 11,
            },
        );
        f.terminate(then_bb, Term::Ret(Some(v1)));
        let v2 = f.emit(
            else_bb,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 22,
            },
        );
        f.terminate(else_bb, Term::Ret(Some(v2)));
        b.finish_function(f);
    }
    {
        let mut f = b.begin_function(
            "const_condbr_false",
            Linkage::External,
            CallingConv::C,
            vec![],
            i32_ty,
            false,
        );
        let entry = f.new_block("entry");
        let then_bb = f.new_block("then");
        let else_bb = f.new_block("else");
        f.set_entry(entry);
        let f_val = f.emit(entry, i1, Inst::ConstInt { ty: i1, value: 0 });
        f.terminate(
            entry,
            Term::CondBr {
                cond: f_val,
                then_bb,
                else_bb,
            },
        );
        let v1 = f.emit(
            then_bb,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 11,
            },
        );
        f.terminate(then_bb, Term::Ret(Some(v1)));
        let v2 = f.emit(
            else_bb,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 22,
            },
        );
        f.terminate(else_bb, Term::Ret(Some(v2)));
        b.finish_function(f);
    }
    {
        let mut f = b.begin_function(
            "same_target_condbr",
            Linkage::External,
            CallingConv::C,
            vec![("c", i1)],
            i32_ty,
            false,
        );
        let c = f.param_value(0);
        let entry = f.new_block("entry");
        let target = f.new_block("target");
        f.set_entry(entry);
        f.terminate(
            entry,
            Term::CondBr {
                cond: c,
                then_bb: target,
                else_bb: target,
            },
        );
        let v = f.emit(
            target,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 77,
            },
        );
        f.terminate(target, Term::Ret(Some(v)));
        b.finish_function(f);
    }

    // 2. Constant Switch (matching case + default fallback).
    {
        let mut f = b.begin_function(
            "const_switch_case",
            Linkage::External,
            CallingConv::C,
            vec![],
            i32_ty,
            false,
        );
        let entry = f.new_block("entry");
        let c1_bb = f.new_block("c1");
        let def_bb = f.new_block("def");
        f.set_entry(entry);
        let k = f.emit(
            entry,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 2,
            },
        );
        f.terminate(
            entry,
            Term::Switch {
                scrutinee: k,
                default_bb: def_bb,
                cases: vec![(2, c1_bb)],
            },
        );
        let v1 = f.emit(
            c1_bb,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 100,
            },
        );
        f.terminate(c1_bb, Term::Ret(Some(v1)));
        let vd = f.emit(
            def_bb,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 999,
            },
        );
        f.terminate(def_bb, Term::Ret(Some(vd)));
        b.finish_function(f);
    }
    {
        let mut f = b.begin_function(
            "const_switch_default",
            Linkage::External,
            CallingConv::C,
            vec![],
            i32_ty,
            false,
        );
        let entry = f.new_block("entry");
        let c1_bb = f.new_block("c1");
        let def_bb = f.new_block("def");
        f.set_entry(entry);
        let k = f.emit(
            entry,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 9,
            },
        );
        f.terminate(
            entry,
            Term::Switch {
                scrutinee: k,
                default_bb: def_bb,
                cases: vec![(2, c1_bb)],
            },
        );
        let v1 = f.emit(
            c1_bb,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 100,
            },
        );
        f.terminate(c1_bb, Term::Ret(Some(v1)));
        let vd = f.emit(
            def_bb,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 999,
            },
        );
        f.terminate(def_bb, Term::Ret(Some(vd)));
        b.finish_function(f);
    }

    // 3. Unreachable block elimination + Phi predecessor pruning (via folded const CondBr).
    {
        let mut f = b.begin_function(
            "prune_phi",
            Linkage::External,
            CallingConv::C,
            vec![("c", i1), ("x", i32_ty)],
            i32_ty,
            false,
        );
        let c = f.param_value(0);
        let x = f.param_value(1);
        let entry = f.new_block("entry");
        let gate = f.new_block("gate");
        let dead = f.new_block("dead");
        let live = f.new_block("live");
        let merge = f.new_block("merge");
        f.set_entry(entry);
        f.terminate(
            entry,
            Term::CondBr {
                cond: c,
                then_bb: gate,
                else_bb: merge,
            },
        );
        let f_const = f.emit(gate, i1, Inst::ConstInt { ty: i1, value: 0 });
        f.terminate(
            gate,
            Term::CondBr {
                cond: f_const,
                then_bb: dead,
                else_bb: live,
            },
        );
        let dead_v = f.emit(
            dead,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 55,
            },
        );
        f.terminate(dead, Term::Br(merge));
        let live_v = f.emit(
            live,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 66,
            },
        );
        f.terminate(live, Term::Br(merge));
        let phi = f.emit(
            merge,
            i32_ty,
            Inst::Phi {
                incoming: vec![(entry, x), (live, live_v), (dead, dead_v)],
            },
        );
        f.terminate(merge, Term::Ret(Some(phi)));
        b.finish_function(f);
    }

    // 4. Linear chain A -> B -> C merging with downstream Phi predecessor rewrite (C -> A).
    {
        let mut f = b.begin_function(
            "linear_chain",
            Linkage::External,
            CallingConv::C,
            vec![("c", i1), ("x", i32_ty)],
            i32_ty,
            false,
        );
        let c = f.param_value(0);
        let x = f.param_value(1);
        let entry = f.new_block("entry");
        let a = f.new_block("a");
        let b_blk = f.new_block("b");
        let c_blk = f.new_block("c");
        let alt = f.new_block("alt");
        let merge = f.new_block("merge");
        f.set_entry(entry);
        f.terminate(
            entry,
            Term::CondBr {
                cond: c,
                then_bb: a,
                else_bb: alt,
            },
        );
        let va = f.emit(
            a,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 1,
            },
        );
        f.terminate(a, Term::Br(b_blk));
        let vb = f.emit(
            b_blk,
            i32_ty,
            Inst::BinOp {
                op: BinOp::Add,
                lhs: x,
                rhs: va,
            },
        );
        f.terminate(b_blk, Term::Br(c_blk));
        let vc = f.emit(
            c_blk,
            i32_ty,
            Inst::BinOp {
                op: BinOp::Add,
                lhs: vb,
                rhs: va,
            },
        );
        f.terminate(c_blk, Term::Br(merge));
        f.terminate(alt, Term::Br(merge));
        let phi = f.emit(
            merge,
            i32_ty,
            Inst::Phi {
                incoming: vec![(c_blk, vc), (alt, x)],
            },
        );
        f.terminate(merge, Term::Ret(Some(phi)));
        b.finish_function(f);
    }

    // 5. CallBr target preservation + CallBrResult compaction safety (with preceding unreachable block).
    {
        let mut f = b.begin_function(
            "callbr_compact",
            Linkage::External,
            CallingConv::C,
            vec![("x", i32_ty)],
            i32_ty,
            false,
        );
        let x = f.param_value(0);
        let entry = f.new_block("entry");
        let unreach = f.new_block("unreach");
        let mid = f.new_block("mid");
        let normal = f.new_block("normal");
        let indirect = f.new_block("indirect");
        f.set_entry(entry);
        f.terminate(entry, Term::Br(mid));
        let _dead = f.emit(
            unreach,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 404,
            },
        );
        f.terminate(unreach, Term::Unreachable);
        let callbr_res = f.alloc_value(
            i32_ty,
            utiny_ir::ssa::ValueKind::CallBrResult { block: mid },
        );
        f.terminate(
            mid,
            Term::CallBr {
                asm: InlineAsmPayload {
                    template: "mov $1, $0".to_owned(),
                    constraints: "=r,r".to_owned(),
                    args: vec![x],
                    arg_types: vec![i32_ty],
                    arg_elem_types: vec![None],
                    side_effects: true,
                    align_stack: false,
                    dialect: AsmDialect::Att,
                },
                ret_ty: i32_ty,
                result: callbr_res,
                normal,
                indirect: vec![indirect],
            },
        );
        let phi = f.emit(
            normal,
            i32_ty,
            Inst::Phi {
                incoming: vec![(mid, callbr_res)],
            },
        );
        let sum = f.emit(
            normal,
            i32_ty,
            Inst::BinOp {
                op: BinOp::Add,
                lhs: phi,
                rhs: callbr_res,
            },
        );
        f.terminate(normal, Term::Ret(Some(sum)));
        let ind_val = f.emit(
            indirect,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 0,
            },
        );
        f.terminate(indirect, Term::Ret(Some(ind_val)));
        b.finish_function(f);
    }

    let verified = verify_ssa(b.finish()).expect("initial module valid");
    let (opt, stats) = run_single_pass(SimplifyCfgPass, verified);
    assert!(
        stats.changed_passes > 0,
        "SimplifyCfgPass must report changes"
    );

    for (name, expected) in [
        ("const_condbr_true", 11_u128),
        ("const_condbr_false", 22_u128),
        ("same_target_condbr", 77_u128),
        ("const_switch_case", 100_u128),
        ("const_switch_default", 999_u128),
    ] {
        let f = find_fn(&opt, name);
        assert_eq!(f.blocks.len(), 1, "{name} should collapse to 1 block");
        match f.blocks.get(0).unwrap().term {
            Term::Ret(Some(v)) => {
                assert!(is_const_int(f, v, expected), "{name} expected {expected}")
            }
            ref other => panic!("{name}: expected Ret(Some), got {other:?}"),
        }
    }

    let pp = find_fn(&opt, "prune_phi");
    assert_eq!(
        pp.blocks.len(),
        3,
        "dead block must be removed from prune_phi"
    );
    let has_two_preds = pp.blocks.iter().any(|(_, bb)| {
        bb.insts
            .iter()
            .any(|n| matches!(&n.inst, Inst::Phi { incoming } if incoming.len() == 2))
    });
    assert!(
        has_two_preds,
        "Phi must retain exactly 2 reachable predecessors"
    );

    let lc = find_fn(&opt, "linear_chain");
    // entry, (a+b+c), alt, merge = 4 blocks.
    assert_eq!(
        lc.blocks.len(),
        4,
        "A -> B -> C chain must merge to 1 block"
    );
    let merge_bb = lc
        .blocks
        .iter()
        .find(|(_, bb)| bb.name == "merge")
        .unwrap()
        .1;
    let a_id = utiny_ir::ssa::BlockId(lc.blocks.iter().find(|(_, bb)| bb.name == "a").unwrap().0);
    match &merge_bb.insts[0].inst {
        Inst::Phi { incoming } => {
            assert!(
                incoming.iter().any(|(pred, _)| *pred == a_id),
                "downstream Phi predecessor must rewrite from c to merged block a ({a_id:?}); got {incoming:?}"
            );
        }
        other => panic!("expected Phi, got {other:?}"),
    }

    let cb = find_fn(&opt, "callbr_compact");
    // unreach dropped and entry+mid merged => 3 blocks: entry(with CallBr), normal, indirect.
    assert_eq!(
        cb.blocks.len(),
        3,
        "unreachable dropped + entry->mid merged"
    );
    let entry_id = cb.entry.unwrap();
    let entry_blk = cb.blocks.get(entry_id.0).unwrap();
    match &entry_blk.term {
        Term::CallBr {
            result,
            normal,
            indirect,
            ..
        } => {
            assert_eq!(
                indirect.len(),
                1,
                "CallBr indirect target must be preserved"
            );
            assert_eq!(
                cb.values.get(result.0).unwrap().kind,
                utiny_ir::ssa::ValueKind::CallBrResult { block: entry_id },
                "CallBrResult block metadata must point to merged entry block"
            );
            let norm_blk = cb.blocks.get(normal.0).unwrap();
            assert!(
                matches!(&norm_blk.insts[0].inst, Inst::Phi { incoming } if incoming == &[(entry_id, *result)]),
                "Phi in normal block must reference rewritten (entry_id, callbr_res)"
            );
        }
        other => panic!("expected CallBr on merged entry block, got {other:?}"),
    }

    // Also verify opt_level=0 is a zero-run no-op via optimize_ssa / PassManager::for_opt_level(0).
    let (unchanged, zero_stats) = PassManager::for_opt_level(0)
        .run(opt.clone())
        .expect("O0 run ok");
    assert_eq!(zero_stats, PassStats::default());
    assert_eq!(unchanged.functions().len(), opt.functions().len());
    let _ = optimize_ssa(opt, 2).expect("O2 optimize_ssa re-verifies cleanly");
}

// TEST-V2-W5-PASS-05
#[test]
fn test_v2_w5_pass_05_reject_entry_pred_and_empty_phi() {
    let i32_ty = SsaTypeTable::I32;

    let codes = |bag: &utiny_base::diagnostic_bag::DiagnosticBag| -> Vec<String> {
        bag.items().iter().map(|d| d.code.clone()).collect()
    };

    // 1. Reachable block branches back to entry.
    {
        let mut b = SsaModuleBuilder::new("entry-pred-reach", X86_64);
        let mut f = b.begin_function(
            "loop_to_entry",
            Linkage::External,
            CallingConv::C,
            vec![("c", SsaTypeTable::I1)],
            i32_ty,
            false,
        );
        let c = f.param_value(0);
        let entry = f.new_block("entry");
        let loop_bb = f.new_block("loop_bb");
        let exit = f.new_block("exit");
        f.set_entry(entry);
        f.terminate(
            entry,
            Term::CondBr {
                cond: c,
                then_bb: loop_bb,
                else_bb: exit,
            },
        );
        f.terminate(loop_bb, Term::Br(entry));
        let z = f.emit(
            exit,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 0,
            },
        );
        f.terminate(exit, Term::Ret(Some(z)));
        b.finish_function(f);

        let err = verify_ssa(b.finish()).expect_err("reachable pred to entry must fail verify_ssa");
        assert!(
            codes(&err).iter().any(|c| c == "E-SSA-ENTRY-PRED"),
            "expected E-SSA-ENTRY-PRED, got {:?}",
            codes(&err)
        );
    }

    // 2. Unreachable block branches back to entry.
    {
        let mut b = SsaModuleBuilder::new("entry-pred-dead", X86_64);
        let mut f = b.begin_function(
            "dead_to_entry",
            Linkage::External,
            CallingConv::C,
            vec![],
            i32_ty,
            false,
        );
        let entry = f.new_block("entry");
        let dead = f.new_block("dead");
        f.set_entry(entry);
        let z = f.emit(
            entry,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 0,
            },
        );
        f.terminate(entry, Term::Ret(Some(z)));
        f.terminate(dead, Term::Br(entry));
        b.finish_function(f);

        let err =
            verify_ssa(b.finish()).expect_err("unreachable pred to entry must fail verify_ssa");
        assert!(
            codes(&err).iter().any(|c| c == "E-SSA-ENTRY-PRED"),
            "expected E-SSA-ENTRY-PRED, got {:?}",
            codes(&err)
        );
    }

    // 3. Entry block self-loops back to itself.
    {
        let mut b = SsaModuleBuilder::new("entry-self-loop", X86_64);
        let mut f = b.begin_function(
            "self_entry",
            Linkage::External,
            CallingConv::C,
            vec![],
            i32_ty,
            false,
        );
        let entry = f.new_block("entry");
        f.set_entry(entry);
        f.terminate(entry, Term::Br(entry));
        b.finish_function(f);

        let err = verify_ssa(b.finish()).expect_err("entry self-loop must fail verify_ssa");
        assert!(
            codes(&err).iter().any(|c| c == "E-SSA-ENTRY-PRED"),
            "expected E-SSA-ENTRY-PRED, got {:?}",
            codes(&err)
        );
    }

    // 4. Empty Phi in reachable entry block.
    {
        let mut b = SsaModuleBuilder::new("empty-phi-entry", X86_64);
        let mut f = b.begin_function(
            "empty_phi_entry",
            Linkage::External,
            CallingConv::C,
            vec![],
            i32_ty,
            false,
        );
        let entry = f.new_block("entry");
        f.set_entry(entry);
        let phi = f.emit(entry, i32_ty, Inst::Phi { incoming: vec![] });
        f.terminate(entry, Term::Ret(Some(phi)));
        b.finish_function(f);

        let err = verify_ssa(b.finish()).expect_err("empty Phi in entry must fail verify_ssa");
        assert!(
            codes(&err).iter().any(|c| c == "E-SSA-PHI-EMPTY"),
            "expected E-SSA-PHI-EMPTY, got {:?}",
            codes(&err)
        );
    }

    // 5. Empty Phi in unreachable block.
    {
        let mut b = SsaModuleBuilder::new("empty-phi-dead", X86_64);
        let mut f = b.begin_function(
            "empty_phi_dead",
            Linkage::External,
            CallingConv::C,
            vec![],
            i32_ty,
            false,
        );
        let entry = f.new_block("entry");
        let dead = f.new_block("dead");
        f.set_entry(entry);
        let z = f.emit(
            entry,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 0,
            },
        );
        f.terminate(entry, Term::Ret(Some(z)));
        let _phi = f.emit(dead, i32_ty, Inst::Phi { incoming: vec![] });
        f.terminate(dead, Term::Unreachable);
        b.finish_function(f);

        let err = verify_ssa(b.finish()).expect_err("empty Phi in dead block must fail verify_ssa");
        assert!(
            codes(&err).iter().any(|c| c == "E-SSA-PHI-EMPTY"),
            "expected E-SSA-PHI-EMPTY, got {:?}",
            codes(&err)
        );
    }
}

// TEST-V2-W5-PASS-06
#[test]
fn test_v2_w5_pass_06_edge_cases() {
    let i32_ty = SsaTypeTable::I32;
    let i64_ty = SsaTypeTable::I64;
    let ptr_ty = SsaTypeTable::PTR;
    let void_ty = SsaTypeTable::VOID;

    let mut b = SsaModuleBuilder::new("w5e-edge-cases", X86_64);
    let sink = b.declare_function("escape_sink", CallingConv::C, vec![i64_ty], void_ty, false);

    // 1. SimplifyCfg: CallBr with normal == indirect merges cleanly when b has CallBr and c has Phi referencing b.
    {
        let mut f = b.begin_function(
            "callbr_same_target_merge",
            Linkage::External,
            CallingConv::C,
            vec![("x", i32_ty)],
            i32_ty,
            false,
        );
        let x = f.param_value(0);
        let entry = f.new_block("entry");
        let b_blk = f.new_block("b");
        let c_blk = f.new_block("c");
        f.set_entry(entry);
        f.terminate(entry, Term::Br(b_blk));
        let callbr_res = f.alloc_value(
            void_ty,
            utiny_ir::ssa::ValueKind::CallBrResult { block: b_blk },
        );
        f.terminate(
            b_blk,
            Term::CallBr {
                asm: InlineAsmPayload {
                    template: "nop".to_owned(),
                    constraints: String::new(),
                    args: vec![],
                    arg_types: vec![],
                    arg_elem_types: vec![],
                    side_effects: true,
                    align_stack: false,
                    dialect: AsmDialect::Att,
                },
                ret_ty: void_ty,
                result: callbr_res,
                normal: c_blk,
                indirect: vec![c_blk],
            },
        );
        let phi = f.emit(
            c_blk,
            i32_ty,
            Inst::Phi {
                incoming: vec![(b_blk, x)],
            },
        );
        f.terminate(c_blk, Term::Ret(Some(phi)));
        b.finish_function(f);
    }

    // 2. DcePass: escaping fixed Alloca { count: None } via Gep -> PtrToInt -> Call survives; unused one is dropped.
    {
        let mut f = b.begin_function(
            "escaping_alloca",
            Linkage::External,
            CallingConv::C,
            vec![],
            void_ty,
            false,
        );
        let entry = f.new_block("entry");
        f.set_entry(entry);
        let _dead = f.alloca(entry, i32_ty, 4);
        let live_slot = f.alloca(entry, i32_ty, 4);
        let idx = f.emit(
            entry,
            i64_ty,
            Inst::ConstInt {
                ty: i64_ty,
                value: 0,
            },
        );
        let gep = f.emit(
            entry,
            ptr_ty,
            Inst::Gep {
                base: live_slot,
                base_ty: i32_ty,
                indices: vec![utiny_ir::ssa::GepIndex::Elem(idx)],
            },
        );
        let as_int = f.emit(
            entry,
            i64_ty,
            Inst::PtrToInt {
                val: gep,
                to: i64_ty,
            },
        );
        let _ = f.emit(
            entry,
            void_ty,
            Inst::Call {
                callee: sink,
                args: vec![as_int],
            },
        );
        f.terminate(entry, Term::Ret(None));
        b.finish_function(f);
    }

    // 3. ConstPropPass: BinOp::Or and BinOp::Xor constant folding.
    {
        let mut f = b.begin_function(
            "or_xor_fold",
            Linkage::External,
            CallingConv::C,
            vec![],
            i32_ty,
            false,
        );
        let entry = f.new_block("entry");
        f.set_entry(entry);
        let lhs = f.emit(
            entry,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 0b1010,
            },
        );
        let rhs = f.emit(
            entry,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 0b1100,
            },
        );
        let or_v = f.emit(
            entry,
            i32_ty,
            Inst::BinOp {
                op: BinOp::Or,
                lhs,
                rhs,
            },
        );
        let xor_v = f.emit(
            entry,
            i32_ty,
            Inst::BinOp {
                op: BinOp::Xor,
                lhs: or_v,
                rhs: lhs,
            },
        );
        f.terminate(entry, Term::Ret(Some(xor_v)));
        b.finish_function(f);
    }

    let verified = verify_ssa(b.finish()).expect("edge-case module valid");
    let (opt, _) = run_single_pass(SimplifyCfgPass, verified);

    let cb = find_fn(&opt, "callbr_same_target_merge");
    assert_eq!(cb.blocks.len(), 2, "entry and b must merge cleanly");
    let entry_id = cb.entry.unwrap();
    match &cb.blocks.get(entry_id.0).unwrap().term {
        Term::CallBr {
            normal, indirect, ..
        } => {
            assert_eq!(indirect, &vec![*normal]);
            let c_blk = cb.blocks.get(normal.0).unwrap();
            assert_eq!(
                c_blk.insts[0].inst,
                Inst::Phi {
                    incoming: vec![(entry_id, cb.params[0].value)],
                }
            );
        }
        other => panic!("expected CallBr on merged entry block, got {other:?}"),
    }

    let (opt, _) = run_single_pass(DcePass, opt);
    let ea = find_fn(&opt, "escaping_alloca");
    let ea_insts = &ea.blocks.get(ea.entry.unwrap().0).unwrap().insts;
    let alloca_count = ea_insts
        .iter()
        .filter(|n| matches!(n.inst, Inst::Alloca { count: None, .. }))
        .count();
    assert_eq!(alloca_count, 1, "only escaping fixed Alloca must survive");
    assert!(ea_insts.iter().any(|n| matches!(n.inst, Inst::Gep { .. })));
    assert!(
        ea_insts
            .iter()
            .any(|n| matches!(n.inst, Inst::PtrToInt { .. }))
    );
    assert!(ea_insts.iter().any(|n| matches!(n.inst, Inst::Call { .. })));

    let (opt, _) = run_single_pass(ConstPropPass, opt);
    let ox = find_fn(&opt, "or_xor_fold");
    let ox_insts = &ox.blocks.get(ox.entry.unwrap().0).unwrap().insts;
    assert_eq!(
        ox_insts[2].inst,
        Inst::ConstInt {
            ty: i32_ty,
            value: 0b1110,
        },
        "BinOp::Or 0b1010 | 0b1100 must fold to 0b1110"
    );
    assert_eq!(
        ox_insts[3].inst,
        Inst::ConstInt {
            ty: i32_ty,
            value: 0b0100,
        },
        "BinOp::Xor 0b1110 ^ 0b1010 must fold to 0b0100"
    );
}

fn count_insts_matching(func: &SsaFunction, pred: impl Fn(&Inst) -> bool) -> usize {
    func.blocks
        .iter()
        .flat_map(|(_, b)| b.insts.iter())
        .filter(|n| pred(&n.inst))
        .count()
}

fn emit_void(f: &mut utiny_ir::ssa::FuncBuilder, block: utiny_ir::ssa::BlockId, inst: Inst) {
    f.emit(block, SsaTypeTable::VOID, inst);
}

fn count_all_mem_ops(func: &SsaFunction) -> usize {
    count_insts_matching(func, |inst| {
        matches!(
            inst,
            Inst::Alloca { .. }
                | Inst::Gep { .. }
                | Inst::Load { .. }
                | Inst::Store { .. }
                | Inst::Memset { .. }
        )
    })
}

// TEST-V2-W6-MEM2REG-01
#[test]
fn test_v2_w6_mem2reg_01_diamond_loop_and_uninit_zero_refinement() {
    use utiny_ir::ssa::Mem2RegPass;

    let mut b = SsaModuleBuilder::new("mem2reg-01", X86_64);
    let i1_ty = SsaTypeTable::I1;
    let i32_ty = SsaTypeTable::I32;
    let f64_ty = SsaTypeTable::F64;
    let ptr_ty = SsaTypeTable::PTR;
    let sink_fn = b.declare_function(
        "sink3",
        CallingConv::C,
        vec![i32_ty, f64_ty, ptr_ty],
        i32_ty,
        false,
    );

    // 1. Straight-line overwrite.
    {
        let mut f = b.begin_function(
            "straight_line",
            Linkage::External,
            CallingConv::C,
            vec![],
            i32_ty,
            false,
        );
        let entry = f.new_block("entry");
        f.set_entry(entry);
        let x = f.emit(
            entry,
            ptr_ty,
            Inst::Alloca {
                ty: i32_ty,
                align: 4,
                count: None,
            },
        );
        let c10 = f.emit(
            entry,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 10,
            },
        );
        emit_void(
            &mut f,
            entry,
            Inst::Store {
                ptr: x,
                val: c10,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        let _dead_ld = f.emit(
            entry,
            i32_ty,
            Inst::Load {
                ptr: x,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        let c25 = f.emit(
            entry,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 25,
            },
        );
        emit_void(
            &mut f,
            entry,
            Inst::Store {
                ptr: x,
                val: c25,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        let final_ld = f.emit(
            entry,
            i32_ty,
            Inst::Load {
                ptr: x,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(entry, Term::Ret(Some(final_ld)));
        b.finish_function(f);
    }

    // 2. Diamond if/else over i32, f64, ptr (must insert 1 Phi each = 3 Phis).
    {
        let mut f = b.begin_function(
            "diamond",
            Linkage::External,
            CallingConv::C,
            vec![("cond", i1_ty), ("p", ptr_ty)],
            i32_ty,
            false,
        );
        let cond = f.param_value(0);
        let p_arg = f.param_value(1);
        let entry = f.new_block("entry");
        let then_bb = f.new_block("then");
        let else_bb = f.new_block("else");
        let merge_bb = f.new_block("merge");
        f.set_entry(entry);
        let x = f.emit(
            entry,
            ptr_ty,
            Inst::Alloca {
                ty: i32_ty,
                align: 4,
                count: None,
            },
        );
        let d = f.emit(
            entry,
            ptr_ty,
            Inst::Alloca {
                ty: f64_ty,
                align: 8,
                count: None,
            },
        );
        let p = f.emit(
            entry,
            ptr_ty,
            Inst::Alloca {
                ty: ptr_ty,
                align: 8,
                count: None,
            },
        );
        f.terminate(
            entry,
            Term::CondBr {
                cond,
                then_bb,
                else_bb,
            },
        );

        let c11 = f.emit(
            then_bb,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 11,
            },
        );
        let d1 = f.emit(
            then_bb,
            f64_ty,
            Inst::ConstFloat {
                ty: f64_ty,
                bits: 1.5_f64.to_bits() as u128,
            },
        );
        emit_void(
            &mut f,
            then_bb,
            Inst::Store {
                ptr: x,
                val: c11,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        emit_void(
            &mut f,
            then_bb,
            Inst::Store {
                ptr: d,
                val: d1,
                align: 8,
                volatile: false,
                atomic: None,
            },
        );
        emit_void(
            &mut f,
            then_bb,
            Inst::Store {
                ptr: p,
                val: p_arg,
                align: 8,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(then_bb, Term::Br(merge_bb));

        let c22 = f.emit(
            else_bb,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 22,
            },
        );
        let d2 = f.emit(
            else_bb,
            f64_ty,
            Inst::ConstFloat {
                ty: f64_ty,
                bits: 2.5_f64.to_bits() as u128,
            },
        );
        let null_p = f.emit(else_bb, ptr_ty, Inst::ConstNull);
        emit_void(
            &mut f,
            else_bb,
            Inst::Store {
                ptr: x,
                val: c22,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        emit_void(
            &mut f,
            else_bb,
            Inst::Store {
                ptr: d,
                val: d2,
                align: 8,
                volatile: false,
                atomic: None,
            },
        );
        emit_void(
            &mut f,
            else_bb,
            Inst::Store {
                ptr: p,
                val: null_p,
                align: 8,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(else_bb, Term::Br(merge_bb));

        let lx = f.emit(
            merge_bb,
            i32_ty,
            Inst::Load {
                ptr: x,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        let ld = f.emit(
            merge_bb,
            f64_ty,
            Inst::Load {
                ptr: d,
                ty: f64_ty,
                align: 8,
                volatile: false,
                atomic: None,
            },
        );
        let lp = f.emit(
            merge_bb,
            ptr_ty,
            Inst::Load {
                ptr: p,
                ty: ptr_ty,
                align: 8,
                volatile: false,
                atomic: None,
            },
        );
        let out = f.emit(
            merge_bb,
            i32_ty,
            Inst::Call {
                callee: sink_fn,
                args: vec![lx, ld, lp],
            },
        );
        f.terminate(merge_bb, Term::Ret(Some(out)));
        b.finish_function(f);
    }

    // 3. Loop counter + accumulator (must insert 2 loop-header Phis).
    {
        let mut f = b.begin_function(
            "loop_acc",
            Linkage::External,
            CallingConv::C,
            vec![("n", i32_ty)],
            i32_ty,
            false,
        );
        let n = f.param_value(0);
        let entry = f.new_block("entry");
        let header = f.new_block("header");
        let body = f.new_block("body");
        let exit = f.new_block("exit");
        f.set_entry(entry);
        let i_slot = f.emit(
            entry,
            ptr_ty,
            Inst::Alloca {
                ty: i32_ty,
                align: 4,
                count: None,
            },
        );
        let acc_slot = f.emit(
            entry,
            ptr_ty,
            Inst::Alloca {
                ty: i32_ty,
                align: 4,
                count: None,
            },
        );
        let zero = f.emit(
            entry,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 0,
            },
        );
        emit_void(
            &mut f,
            entry,
            Inst::Store {
                ptr: i_slot,
                val: zero,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        emit_void(
            &mut f,
            entry,
            Inst::Store {
                ptr: acc_slot,
                val: zero,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(entry, Term::Br(header));

        let i_h = f.emit(
            header,
            i32_ty,
            Inst::Load {
                ptr: i_slot,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        let cmp = f.emit(
            header,
            i1_ty,
            Inst::ICmp {
                pred: ICmpPred::Slt,
                lhs: i_h,
                rhs: n,
            },
        );
        f.terminate(
            header,
            Term::CondBr {
                cond: cmp,
                then_bb: body,
                else_bb: exit,
            },
        );

        let i_b = f.emit(
            body,
            i32_ty,
            Inst::Load {
                ptr: i_slot,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        let acc_b = f.emit(
            body,
            i32_ty,
            Inst::Load {
                ptr: acc_slot,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        let acc_next = f.emit(
            body,
            i32_ty,
            Inst::BinOp {
                op: BinOp::Add,
                lhs: acc_b,
                rhs: i_b,
            },
        );
        let one = f.emit(
            body,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 1,
            },
        );
        let i_next = f.emit(
            body,
            i32_ty,
            Inst::BinOp {
                op: BinOp::Add,
                lhs: i_b,
                rhs: one,
            },
        );
        emit_void(
            &mut f,
            body,
            Inst::Store {
                ptr: acc_slot,
                val: acc_next,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        emit_void(
            &mut f,
            body,
            Inst::Store {
                ptr: i_slot,
                val: i_next,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(body, Term::Br(header));

        let acc_out = f.emit(
            exit,
            i32_ty,
            Inst::Load {
                ptr: acc_slot,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(exit, Term::Ret(Some(acc_out)));
        b.finish_function(f);
    }

    // 4. Simultaneous multi-alloca copy chain (b = a; c = b;).
    {
        let mut f = b.begin_function(
            "copy_chain",
            Linkage::External,
            CallingConv::C,
            vec![("v", i32_ty)],
            i32_ty,
            false,
        );
        let v = f.param_value(0);
        let entry = f.new_block("entry");
        f.set_entry(entry);
        let a_s = f.emit(
            entry,
            ptr_ty,
            Inst::Alloca {
                ty: i32_ty,
                align: 4,
                count: None,
            },
        );
        let b_s = f.emit(
            entry,
            ptr_ty,
            Inst::Alloca {
                ty: i32_ty,
                align: 4,
                count: None,
            },
        );
        let c_s = f.emit(
            entry,
            ptr_ty,
            Inst::Alloca {
                ty: i32_ty,
                align: 4,
                count: None,
            },
        );
        emit_void(
            &mut f,
            entry,
            Inst::Store {
                ptr: a_s,
                val: v,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        let la = f.emit(
            entry,
            i32_ty,
            Inst::Load {
                ptr: a_s,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        emit_void(
            &mut f,
            entry,
            Inst::Store {
                ptr: b_s,
                val: la,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        let lb = f.emit(
            entry,
            i32_ty,
            Inst::Load {
                ptr: b_s,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        emit_void(
            &mut f,
            entry,
            Inst::Store {
                ptr: c_s,
                val: lb,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        let lc = f.emit(
            entry,
            i32_ty,
            Inst::Load {
                ptr: c_s,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(entry, Term::Ret(Some(lc)));
        b.finish_function(f);
    }

    // 5. Uninitialized branch read refined cleanly to typed zero constants.
    {
        let mut f = b.begin_function(
            "uninit_branch",
            Linkage::External,
            CallingConv::C,
            vec![("cond", i1_ty), ("p", ptr_ty)],
            i32_ty,
            false,
        );
        let cond = f.param_value(0);
        let p_arg = f.param_value(1);
        let entry = f.new_block("entry");
        let then_bb = f.new_block("then");
        let else_bb = f.new_block("else");
        let merge_bb = f.new_block("merge");
        f.set_entry(entry);
        let x = f.emit(
            entry,
            ptr_ty,
            Inst::Alloca {
                ty: i32_ty,
                align: 4,
                count: None,
            },
        );
        let d = f.emit(
            entry,
            ptr_ty,
            Inst::Alloca {
                ty: f64_ty,
                align: 8,
                count: None,
            },
        );
        let p = f.emit(
            entry,
            ptr_ty,
            Inst::Alloca {
                ty: ptr_ty,
                align: 8,
                count: None,
            },
        );
        f.terminate(
            entry,
            Term::CondBr {
                cond,
                then_bb,
                else_bb,
            },
        );

        let c7 = f.emit(
            then_bb,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 7,
            },
        );
        let d7 = f.emit(
            then_bb,
            f64_ty,
            Inst::ConstFloat {
                ty: f64_ty,
                bits: 7.0_f64.to_bits() as u128,
            },
        );
        emit_void(
            &mut f,
            then_bb,
            Inst::Store {
                ptr: x,
                val: c7,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        emit_void(
            &mut f,
            then_bb,
            Inst::Store {
                ptr: d,
                val: d7,
                align: 8,
                volatile: false,
                atomic: None,
            },
        );
        emit_void(
            &mut f,
            then_bb,
            Inst::Store {
                ptr: p,
                val: p_arg,
                align: 8,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(then_bb, Term::Br(merge_bb));
        f.terminate(else_bb, Term::Br(merge_bb));

        let lx = f.emit(
            merge_bb,
            i32_ty,
            Inst::Load {
                ptr: x,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        let ld = f.emit(
            merge_bb,
            f64_ty,
            Inst::Load {
                ptr: d,
                ty: f64_ty,
                align: 8,
                volatile: false,
                atomic: None,
            },
        );
        let lp = f.emit(
            merge_bb,
            ptr_ty,
            Inst::Load {
                ptr: p,
                ty: ptr_ty,
                align: 8,
                volatile: false,
                atomic: None,
            },
        );
        let out = f.emit(
            merge_bb,
            i32_ty,
            Inst::Call {
                callee: sink_fn,
                args: vec![lx, ld, lp],
            },
        );
        f.terminate(merge_bb, Term::Ret(Some(out)));
        b.finish_function(f);
    }

    let verified = verify_ssa(b.finish()).expect("mem2reg-01 module must verify");
    let (opt, stats) = run_single_pass(Mem2RegPass, verified);
    assert!(stats.changed_passes > 0, "Mem2RegPass must report changes");

    let sl = find_fn(&opt, "straight_line");
    assert_eq!(
        count_all_mem_ops(sl),
        0,
        "straight_line must have no memory ops"
    );
    assert!(matches!(ret_inst(sl), Inst::ConstInt { value: 25, .. }));

    let dm = find_fn(&opt, "diamond");
    assert_eq!(count_all_mem_ops(dm), 0, "diamond must have no memory ops");
    assert_eq!(
        count_insts_matching(dm, |i| matches!(i, Inst::Phi { .. })),
        3,
        "diamond must insert 1 Phi per scalar alloca"
    );

    let lp = find_fn(&opt, "loop_acc");
    assert_eq!(count_all_mem_ops(lp), 0, "loop_acc must have no memory ops");
    assert_eq!(
        count_insts_matching(lp, |i| matches!(i, Inst::Phi { .. })),
        2,
        "loop_acc must insert 2 loop-header Phis"
    );

    let cc = find_fn(&opt, "copy_chain");
    assert_eq!(
        count_all_mem_ops(cc),
        0,
        "copy_chain must have no memory ops"
    );
    let cc_entry = cc.blocks.get(cc.entry.unwrap().0).unwrap();
    assert_eq!(cc_entry.term, Term::Ret(Some(cc.params[0].value)));

    let ub = find_fn(&opt, "uninit_branch");
    assert_eq!(
        count_all_mem_ops(ub),
        0,
        "uninit_branch must have no memory ops"
    );
    assert_eq!(
        count_insts_matching(ub, |i| matches!(i, Inst::Phi { .. })),
        3,
        "uninit_branch must insert 3 Phis with typed zero refinements"
    );
    assert!(
        ub.blocks
            .get(ub.entry.unwrap().0)
            .unwrap()
            .insts
            .iter()
            .any(|n| matches!(n.inst, Inst::ConstInt { ty, value: 0 } if ty == i32_ty))
    );
    assert!(
        ub.blocks
            .get(ub.entry.unwrap().0)
            .unwrap()
            .insts
            .iter()
            .any(|n| matches!(n.inst, Inst::ConstFloat { ty, bits: 0 } if ty == f64_ty))
    );
    assert!(
        ub.blocks
            .get(ub.entry.unwrap().0)
            .unwrap()
            .insts
            .iter()
            .any(|n| matches!(n.inst, Inst::ConstNull))
    );
}

// TEST-V2-W6-MEM2REG-02
#[test]
fn test_v2_w6_mem2reg_02_safety_rejections() {
    use utiny_ir::ssa::{GepIndex, Mem2RegPass};

    let mut b = SsaModuleBuilder::new("mem2reg-02", X86_64);
    let i1_ty = SsaTypeTable::I1;
    let i16_ty = SsaTypeTable::I16;
    let i32_ty = SsaTypeTable::I32;
    let i64_ty = SsaTypeTable::I64;
    let f32_ty = SsaTypeTable::F32;
    let ptr_ty = SsaTypeTable::PTR;
    let void_ty = SsaTypeTable::VOID;
    let take_ptr = b.declare_function("take_ptr", CallingConv::C, vec![ptr_ty], void_ty, false);

    // Address passed to Call.
    {
        let mut f = b.begin_function(
            "addr_call",
            Linkage::External,
            CallingConv::C,
            vec![],
            void_ty,
            false,
        );
        let e = f.new_block("entry");
        f.set_entry(e);
        let a = f.emit(
            e,
            ptr_ty,
            Inst::Alloca {
                ty: i32_ty,
                align: 4,
                count: None,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Call {
                callee: take_ptr,
                args: vec![a],
            },
        );
        f.terminate(e, Term::Ret(None));
        b.finish_function(f);
    }

    // Address stored as value into another pointer.
    {
        let mut f = b.begin_function(
            "addr_stored",
            Linkage::External,
            CallingConv::C,
            vec![("out", ptr_ty)],
            void_ty,
            false,
        );
        let out = f.param_value(0);
        let e = f.new_block("entry");
        f.set_entry(e);
        let a = f.emit(
            e,
            ptr_ty,
            Inst::Alloca {
                ty: i32_ty,
                align: 4,
                count: None,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Store {
                ptr: out,
                val: a,
                align: 8,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(e, Term::Ret(None));
        b.finish_function(f);
    }

    // Address cast via PtrToInt.
    {
        let mut f = b.begin_function(
            "addr_ptrtoint",
            Linkage::External,
            CallingConv::C,
            vec![],
            i64_ty,
            false,
        );
        let e = f.new_block("entry");
        f.set_entry(e);
        let a = f.emit(
            e,
            ptr_ty,
            Inst::Alloca {
                ty: i32_ty,
                align: 4,
                count: None,
            },
        );
        let iv = f.emit(e, i64_ty, Inst::PtrToInt { val: a, to: i64_ty });
        f.terminate(e, Term::Ret(Some(iv)));
        b.finish_function(f);
    }

    // Address passed to BitCast.
    {
        let mut f = b.begin_function(
            "addr_bitcast",
            Linkage::External,
            CallingConv::C,
            vec![],
            ptr_ty,
            false,
        );
        let e = f.new_block("entry");
        f.set_entry(e);
        let a = f.emit(
            e,
            ptr_ty,
            Inst::Alloca {
                ty: i32_ty,
                align: 4,
                count: None,
            },
        );
        let bc = f.emit(e, ptr_ty, Inst::BitCast { val: a, to: ptr_ty });
        f.terminate(e, Term::Ret(Some(bc)));
        b.finish_function(f);
    }

    // Address used in Gep.
    {
        let mut f = b.begin_function(
            "addr_gep",
            Linkage::External,
            CallingConv::C,
            vec![],
            ptr_ty,
            false,
        );
        let e = f.new_block("entry");
        f.set_entry(e);
        let a = f.emit(
            e,
            ptr_ty,
            Inst::Alloca {
                ty: i32_ty,
                align: 4,
                count: None,
            },
        );
        let z = f.emit(
            e,
            i64_ty,
            Inst::ConstInt {
                ty: i64_ty,
                value: 0,
            },
        );
        let gp = f.emit(
            e,
            ptr_ty,
            Inst::Gep {
                base: a,
                base_ty: i32_ty,
                indices: vec![GepIndex::Elem(z)],
            },
        );
        f.terminate(e, Term::Ret(Some(gp)));
        b.finish_function(f);
    }

    // Address used in InlineAsm.
    {
        let mut f = b.begin_function(
            "addr_inline_asm",
            Linkage::External,
            CallingConv::C,
            vec![],
            void_ty,
            false,
        );
        let e = f.new_block("entry");
        f.set_entry(e);
        let a = f.emit(
            e,
            ptr_ty,
            Inst::Alloca {
                ty: i32_ty,
                align: 4,
                count: None,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::InlineAsm(InlineAsmPayload {
                template: "# $0".to_owned(),
                constraints: "r".to_owned(),
                args: vec![a],
                arg_types: vec![ptr_ty],
                arg_elem_types: vec![None],
                side_effects: true,
                align_stack: false,
                dialect: AsmDialect::Att,
            }),
        );
        f.terminate(e, Term::Ret(None));
        b.finish_function(f);
    }

    // Address flowing through Select and Phi.
    {
        let mut f = b.begin_function(
            "addr_phi_select",
            Linkage::External,
            CallingConv::C,
            vec![("cond", i1_ty)],
            i32_ty,
            false,
        );
        let cond = f.param_value(0);
        let e = f.new_block("entry");
        let t = f.new_block("then");
        let el = f.new_block("else");
        let m = f.new_block("merge");
        f.set_entry(e);
        let a = f.emit(
            e,
            ptr_ty,
            Inst::Alloca {
                ty: i32_ty,
                align: 4,
                count: None,
            },
        );
        let b_slot = f.emit(
            e,
            ptr_ty,
            Inst::Alloca {
                ty: i32_ty,
                align: 4,
                count: None,
            },
        );
        let _sel = f.emit(
            e,
            ptr_ty,
            Inst::Select {
                cond,
                then_val: a,
                else_val: b_slot,
            },
        );
        f.terminate(
            e,
            Term::CondBr {
                cond,
                then_bb: t,
                else_bb: el,
            },
        );
        f.terminate(t, Term::Br(m));
        f.terminate(el, Term::Br(m));
        let mp = f.emit(
            m,
            ptr_ty,
            Inst::Phi {
                incoming: vec![(t, a), (el, b_slot)],
            },
        );
        let v = f.emit(
            m,
            i32_ty,
            Inst::Load {
                ptr: mp,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(m, Term::Ret(Some(v)));
        b.finish_function(f);
    }

    // Volatile load/store.
    {
        let mut f = b.begin_function(
            "volatile_access",
            Linkage::External,
            CallingConv::C,
            vec![("v", i32_ty)],
            i32_ty,
            false,
        );
        let v = f.param_value(0);
        let e = f.new_block("entry");
        f.set_entry(e);
        let a = f.emit(
            e,
            ptr_ty,
            Inst::Alloca {
                ty: i32_ty,
                align: 4,
                count: None,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Store {
                ptr: a,
                val: v,
                align: 4,
                volatile: true,
                atomic: None,
            },
        );
        let r = f.emit(
            e,
            i32_ty,
            Inst::Load {
                ptr: a,
                ty: i32_ty,
                align: 4,
                volatile: true,
                atomic: None,
            },
        );
        f.terminate(e, Term::Ret(Some(r)));
        b.finish_function(f);
    }

    // Atomic load/store.
    {
        let mut f = b.begin_function(
            "atomic_access",
            Linkage::External,
            CallingConv::C,
            vec![("v", i32_ty)],
            i32_ty,
            false,
        );
        let v = f.param_value(0);
        let e = f.new_block("entry");
        f.set_entry(e);
        let a = f.emit(
            e,
            ptr_ty,
            Inst::Alloca {
                ty: i32_ty,
                align: 4,
                count: None,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Store {
                ptr: a,
                val: v,
                align: 4,
                volatile: false,
                atomic: Some(AtomicOrdering::Release),
            },
        );
        let r = f.emit(
            e,
            i32_ty,
            Inst::Load {
                ptr: a,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: Some(AtomicOrdering::Acquire),
            },
        );
        f.terminate(e, Term::Ret(Some(r)));
        b.finish_function(f);
    }

    // Mismatched load/store types.
    {
        let mut f = b.begin_function(
            "mismatched_type",
            Linkage::External,
            CallingConv::C,
            vec![("v", i32_ty)],
            i16_ty,
            false,
        );
        let v = f.param_value(0);
        let e = f.new_block("entry");
        f.set_entry(e);
        let a1 = f.emit(
            e,
            ptr_ty,
            Inst::Alloca {
                ty: i32_ty,
                align: 4,
                count: None,
            },
        );
        let a2 = f.emit(
            e,
            ptr_ty,
            Inst::Alloca {
                ty: i32_ty,
                align: 4,
                count: None,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Store {
                ptr: a1,
                val: v,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        let bad1 = f.emit(
            e,
            i16_ty,
            Inst::Load {
                ptr: a1,
                ty: i16_ty,
                align: 2,
                volatile: false,
                atomic: None,
            },
        );
        let _bad2 = f.emit(
            e,
            f32_ty,
            Inst::Load {
                ptr: a2,
                ty: f32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(e, Term::Ret(Some(bad1)));
        b.finish_function(f);
    }

    // Dynamic alloca (count: Some(_)).
    {
        let mut f = b.begin_function(
            "dynamic_alloca",
            Linkage::External,
            CallingConv::C,
            vec![("n", i32_ty)],
            i32_ty,
            false,
        );
        let n = f.param_value(0);
        let e = f.new_block("entry");
        f.set_entry(e);
        let a = f.emit(
            e,
            ptr_ty,
            Inst::Alloca {
                ty: i32_ty,
                align: 4,
                count: Some(n),
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Store {
                ptr: a,
                val: n,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        let r = f.emit(
            e,
            i32_ty,
            Inst::Load {
                ptr: a,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(e, Term::Ret(Some(r)));
        b.finish_function(f);
    }

    // Non-entry-block alloca inside a loop.
    {
        let mut f = b.begin_function(
            "non_entry_alloca",
            Linkage::External,
            CallingConv::C,
            vec![("cond", i1_ty), ("v", i32_ty)],
            i32_ty,
            false,
        );
        let cond = f.param_value(0);
        let v = f.param_value(1);
        let e = f.new_block("entry");
        let loop_bb = f.new_block("loop");
        let exit_bb = f.new_block("exit");
        f.set_entry(e);
        f.terminate(e, Term::Br(loop_bb));
        let a = f.emit(
            loop_bb,
            ptr_ty,
            Inst::Alloca {
                ty: i32_ty,
                align: 4,
                count: None,
            },
        );
        emit_void(
            &mut f,
            loop_bb,
            Inst::Store {
                ptr: a,
                val: v,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        let _r = f.emit(
            loop_bb,
            i32_ty,
            Inst::Load {
                ptr: a,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(
            loop_bb,
            Term::CondBr {
                cond,
                then_bb: loop_bb,
                else_bb: exit_bb,
            },
        );
        f.terminate(exit_bb, Term::Ret(Some(v)));
        b.finish_function(f);
    }

    let verified = verify_ssa(b.finish()).expect("mem2reg-02 module must verify");
    let (opt, stats) = run_single_pass(Mem2RegPass, verified);
    assert_eq!(
        stats.changed_passes, 0,
        "Mem2RegPass must refuse every unsafe alloca"
    );
    for name in [
        "addr_call",
        "addr_stored",
        "addr_ptrtoint",
        "addr_bitcast",
        "addr_gep",
        "addr_inline_asm",
        "addr_phi_select",
        "volatile_access",
        "atomic_access",
        "mismatched_type",
        "dynamic_alloca",
        "non_entry_alloca",
    ] {
        let func = find_fn(&opt, name);
        assert!(
            count_insts_matching(func, |i| matches!(i, Inst::Alloca { .. })) >= 1,
            "{name} must preserve its Alloca"
        );
    }
}

// TEST-V2-W6-SROA-01
#[test]
fn test_v2_w6_sroa_01_flat_struct_and_safety_rejections() {
    use utiny_ir::ssa::{GepIndex, Mem2RegPass, SroaPass};

    let mut b = SsaModuleBuilder::new("sroa-01", X86_64);
    let i8_ty = SsaTypeTable::I8;
    let i32_ty = SsaTypeTable::I32;
    let i64_ty = SsaTypeTable::I64;
    let f32_ty = SsaTypeTable::F32;
    let f64_ty = SsaTypeTable::F64;
    let ptr_ty = SsaTypeTable::PTR;
    let void_ty = SsaTypeTable::VOID;

    let point3_ty = b.intern_type(SsaType::Struct {
        name: Some("Point3".to_owned()),
        fields: vec![i32_ty, f64_ty, ptr_ty],
        packed: false,
    });
    let big_ty = b.intern_type(SsaType::Struct {
        name: Some("TooBig".to_owned()),
        fields: vec![i32_ty; 17],
        packed: false,
    });
    let inner_ty = b.intern_type(SsaType::Struct {
        name: Some("Inner".to_owned()),
        fields: vec![i32_ty, i32_ty],
        packed: false,
    });
    let nested_ty = b.intern_type(SsaType::Struct {
        name: Some("Nested".to_owned()),
        fields: vec![inner_ty, i32_ty],
        packed: false,
    });
    let sink_fn = b.declare_function(
        "sink3_sroa",
        CallingConv::C,
        vec![i32_ty, f64_ty, ptr_ty],
        i32_ty,
        false,
    );
    let take_ptr = b.declare_function(
        "take_ptr_sroa",
        CallingConv::C,
        vec![ptr_ty],
        void_ty,
        false,
    );

    // Eligible 1: Field(i) + Elem(0), Field(i) GEPs.
    {
        let mut f = b.begin_function(
            "eligible_gep",
            Linkage::External,
            CallingConv::C,
            vec![("a", i32_ty), ("d", f64_ty), ("p", ptr_ty)],
            i32_ty,
            false,
        );
        let a = f.param_value(0);
        let d = f.param_value(1);
        let p = f.param_value(2);
        let e = f.new_block("entry");
        f.set_entry(e);
        let s = f.emit(
            e,
            ptr_ty,
            Inst::Alloca {
                ty: point3_ty,
                align: 8,
                count: None,
            },
        );
        let z64 = f.emit(
            e,
            i64_ty,
            Inst::ConstInt {
                ty: i64_ty,
                value: 0,
            },
        );
        let g0 = f.emit(
            e,
            ptr_ty,
            Inst::Gep {
                base: s,
                base_ty: point3_ty,
                indices: vec![GepIndex::Field(0)],
            },
        );
        let g1 = f.emit(
            e,
            ptr_ty,
            Inst::Gep {
                base: s,
                base_ty: point3_ty,
                indices: vec![GepIndex::Elem(z64), GepIndex::Field(1)],
            },
        );
        let g2 = f.emit(
            e,
            ptr_ty,
            Inst::Gep {
                base: s,
                base_ty: point3_ty,
                indices: vec![GepIndex::Field(2)],
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Store {
                ptr: g0,
                val: a,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Store {
                ptr: g1,
                val: d,
                align: 8,
                volatile: false,
                atomic: None,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Store {
                ptr: g2,
                val: p,
                align: 8,
                volatile: false,
                atomic: None,
            },
        );
        let l0 = f.emit(
            e,
            i32_ty,
            Inst::Load {
                ptr: g0,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        let l1 = f.emit(
            e,
            f64_ty,
            Inst::Load {
                ptr: g1,
                ty: f64_ty,
                align: 8,
                volatile: false,
                atomic: None,
            },
        );
        let l2 = f.emit(
            e,
            ptr_ty,
            Inst::Load {
                ptr: g2,
                ty: ptr_ty,
                align: 8,
                volatile: false,
                atomic: None,
            },
        );
        let res = f.emit(
            e,
            i32_ty,
            Inst::Call {
                callee: sink_fn,
                args: vec![l0, l1, l2],
            },
        );
        f.terminate(e, Term::Ret(Some(res)));
        b.finish_function(f);
    }

    // Eligible 2: full-struct zero Memset + whole-struct Store decomposed via ExtractValue.
    {
        let mut f = b.begin_function(
            "eligible_memset_and_whole_store",
            Linkage::External,
            CallingConv::C,
            vec![("val_s", point3_ty)],
            i32_ty,
            false,
        );
        let val_s = f.param_value(0);
        let e = f.new_block("entry");
        f.set_entry(e);
        let s = f.emit(
            e,
            ptr_ty,
            Inst::Alloca {
                ty: point3_ty,
                align: 8,
                count: None,
            },
        );
        let z8 = f.emit(
            e,
            i8_ty,
            Inst::ConstInt {
                ty: i8_ty,
                value: 0,
            },
        );
        let sz = f.emit(
            e,
            i64_ty,
            Inst::ConstInt {
                ty: i64_ty,
                value: 24,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Memset {
                dst: s,
                val: z8,
                len: sz,
                volatile: false,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Store {
                ptr: s,
                val: val_s,
                align: 8,
                volatile: false,
                atomic: None,
            },
        );
        let g0 = f.emit(
            e,
            ptr_ty,
            Inst::Gep {
                base: s,
                base_ty: point3_ty,
                indices: vec![GepIndex::Field(0)],
            },
        );
        let l0 = f.emit(
            e,
            i32_ty,
            Inst::Load {
                ptr: g0,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(e, Term::Ret(Some(l0)));
        b.finish_function(f);
    }

    // Eligible 3: full-struct zero Memset directly read back as typed zeros.
    {
        let mut f = b.begin_function(
            "eligible_memset_zero_read",
            Linkage::External,
            CallingConv::C,
            vec![],
            i32_ty,
            false,
        );
        let e = f.new_block("entry");
        f.set_entry(e);
        let s = f.emit(
            e,
            ptr_ty,
            Inst::Alloca {
                ty: point3_ty,
                align: 8,
                count: None,
            },
        );
        let z8 = f.emit(
            e,
            i8_ty,
            Inst::ConstInt {
                ty: i8_ty,
                value: 0,
            },
        );
        let sz = f.emit(
            e,
            i64_ty,
            Inst::ConstInt {
                ty: i64_ty,
                value: 24,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Memset {
                dst: s,
                val: z8,
                len: sz,
                volatile: false,
            },
        );
        let g0 = f.emit(
            e,
            ptr_ty,
            Inst::Gep {
                base: s,
                base_ty: point3_ty,
                indices: vec![GepIndex::Field(0)],
            },
        );
        let g1 = f.emit(
            e,
            ptr_ty,
            Inst::Gep {
                base: s,
                base_ty: point3_ty,
                indices: vec![GepIndex::Field(1)],
            },
        );
        let g2 = f.emit(
            e,
            ptr_ty,
            Inst::Gep {
                base: s,
                base_ty: point3_ty,
                indices: vec![GepIndex::Field(2)],
            },
        );
        let l0 = f.emit(
            e,
            i32_ty,
            Inst::Load {
                ptr: g0,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        let l1 = f.emit(
            e,
            f64_ty,
            Inst::Load {
                ptr: g1,
                ty: f64_ty,
                align: 8,
                volatile: false,
                atomic: None,
            },
        );
        let l2 = f.emit(
            e,
            ptr_ty,
            Inst::Load {
                ptr: g2,
                ty: ptr_ty,
                align: 8,
                volatile: false,
                atomic: None,
            },
        );
        let res = f.emit(
            e,
            i32_ty,
            Inst::Call {
                callee: sink_fn,
                args: vec![l0, l1, l2],
            },
        );
        f.terminate(e, Term::Ret(Some(res)));
        b.finish_function(f);
    }

    let verified = verify_ssa(b.finish()).expect("sroa-01 eligible module must verify");
    let mut pm = PassManager::new().with_max_rounds(4);
    pm.add_pass(SroaPass);
    pm.add_pass(Mem2RegPass);
    pm.add_pass(ConstPropPass);
    pm.add_pass(DcePass);
    let (opt, stats) = pm.run(verified).expect("sroa pipeline must verify");
    assert!(stats.changed_passes > 0, "SroaPass pipeline must optimize");

    for name in [
        "eligible_gep",
        "eligible_memset_and_whole_store",
        "eligible_memset_zero_read",
    ] {
        let func = find_fn(&opt, name);
        assert_eq!(
            count_all_mem_ops(func),
            0,
            "{name} must eliminate all Alloca/Gep/Load/Store/Memset"
        );
    }

    // Safety rejections module: SroaPass alone must return changed == false.
    let mut rb = SsaModuleBuilder::new("sroa-reject", X86_64);
    let r_point3 = rb.intern_type(SsaType::Struct {
        name: Some("Point3".to_owned()),
        fields: vec![i32_ty, f64_ty, ptr_ty],
        packed: false,
    });
    let r_big = rb.intern_type(SsaType::Struct {
        name: Some("TooBig".to_owned()),
        fields: vec![i32_ty; 33],
        packed: false,
    });
    let r_inner = rb.intern_type(SsaType::Struct {
        name: Some("Inner".to_owned()),
        fields: vec![i32_ty, i32_ty],
        packed: false,
    });
    let r_d2 = rb.intern_type(SsaType::Struct {
        name: None,
        fields: vec![r_inner],
        packed: false,
    });
    let r_d3 = rb.intern_type(SsaType::Struct {
        name: None,
        fields: vec![r_d2],
        packed: false,
    });
    let r_d4 = rb.intern_type(SsaType::Struct {
        name: None,
        fields: vec![r_d3],
        packed: false,
    });
    let r_nested = rb.intern_type(SsaType::Struct {
        name: Some("Nested".to_owned()),
        fields: vec![r_d4, i32_ty],
        packed: false,
    });
    let _ = (big_ty, nested_ty, take_ptr);
    let r_take_ptr =
        rb.declare_function("take_ptr_r", CallingConv::C, vec![ptr_ty], void_ty, false);

    // 1. Address taken.
    {
        let mut f = rb.begin_function(
            "rej_addr_taken",
            Linkage::External,
            CallingConv::C,
            vec![],
            void_ty,
            false,
        );
        let e = f.new_block("entry");
        f.set_entry(e);
        let s = f.emit(
            e,
            ptr_ty,
            Inst::Alloca {
                ty: r_point3,
                align: 8,
                count: None,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Call {
                callee: r_take_ptr,
                args: vec![s],
            },
        );
        f.terminate(e, Term::Ret(None));
        rb.finish_function(f);
    }

    // 2. Non-const Elem index.
    {
        let mut f = rb.begin_function(
            "rej_non_const_elem",
            Linkage::External,
            CallingConv::C,
            vec![("idx", i64_ty)],
            i32_ty,
            false,
        );
        let idx = f.param_value(0);
        let e = f.new_block("entry");
        f.set_entry(e);
        let s = f.emit(
            e,
            ptr_ty,
            Inst::Alloca {
                ty: r_point3,
                align: 8,
                count: None,
            },
        );
        let gp = f.emit(
            e,
            ptr_ty,
            Inst::Gep {
                base: s,
                base_ty: r_point3,
                indices: vec![GepIndex::Elem(idx), GepIndex::Field(0)],
            },
        );
        let v = f.emit(
            e,
            i32_ty,
            Inst::Load {
                ptr: gp,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(e, Term::Ret(Some(v)));
        rb.finish_function(f);
    }

    // 3. Mismatched field access type (type-punning).
    {
        let mut f = rb.begin_function(
            "rej_type_pun",
            Linkage::External,
            CallingConv::C,
            vec![],
            f32_ty,
            false,
        );
        let e = f.new_block("entry");
        f.set_entry(e);
        let s = f.emit(
            e,
            ptr_ty,
            Inst::Alloca {
                ty: r_point3,
                align: 8,
                count: None,
            },
        );
        let gp = f.emit(
            e,
            ptr_ty,
            Inst::Gep {
                base: s,
                base_ty: r_point3,
                indices: vec![GepIndex::Field(0)],
            },
        );
        let v = f.emit(
            e,
            f32_ty,
            Inst::Load {
                ptr: gp,
                ty: f32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(e, Term::Ret(Some(v)));
        rb.finish_function(f);
    }

    // 4. Volatile / atomic field access.
    {
        let mut f = rb.begin_function(
            "rej_volatile_atomic",
            Linkage::External,
            CallingConv::C,
            vec![("v", i32_ty)],
            i32_ty,
            false,
        );
        let v = f.param_value(0);
        let e = f.new_block("entry");
        f.set_entry(e);
        let s = f.emit(
            e,
            ptr_ty,
            Inst::Alloca {
                ty: r_point3,
                align: 8,
                count: None,
            },
        );
        let gp = f.emit(
            e,
            ptr_ty,
            Inst::Gep {
                base: s,
                base_ty: r_point3,
                indices: vec![GepIndex::Field(0)],
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Store {
                ptr: gp,
                val: v,
                align: 4,
                volatile: false,
                atomic: Some(AtomicOrdering::Release),
            },
        );
        let out = f.emit(
            e,
            i32_ty,
            Inst::Load {
                ptr: gp,
                ty: i32_ty,
                align: 4,
                volatile: true,
                atomic: None,
            },
        );
        f.terminate(e, Term::Ret(Some(out)));
        rb.finish_function(f);
    }

    // 5. fields.len() > 32.
    {
        let mut f = rb.begin_function(
            "rej_too_many_fields",
            Linkage::External,
            CallingConv::C,
            vec![],
            i32_ty,
            false,
        );
        let e = f.new_block("entry");
        f.set_entry(e);
        let s = f.emit(
            e,
            ptr_ty,
            Inst::Alloca {
                ty: r_big,
                align: 4,
                count: None,
            },
        );
        let gp = f.emit(
            e,
            ptr_ty,
            Inst::Gep {
                base: s,
                base_ty: r_big,
                indices: vec![GepIndex::Field(0)],
            },
        );
        let out = f.emit(
            e,
            i32_ty,
            Inst::Load {
                ptr: gp,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(e, Term::Ret(Some(out)));
        rb.finish_function(f);
    }

    // 6. Nested struct exceeding MAX_SROA_DEPTH (4).
    {
        let mut f = rb.begin_function(
            "rej_nested_struct",
            Linkage::External,
            CallingConv::C,
            vec![],
            i32_ty,
            false,
        );
        let e = f.new_block("entry");
        f.set_entry(e);
        let s = f.emit(
            e,
            ptr_ty,
            Inst::Alloca {
                ty: r_nested,
                align: 4,
                count: None,
            },
        );
        let gp = f.emit(
            e,
            ptr_ty,
            Inst::Gep {
                base: s,
                base_ty: r_nested,
                indices: vec![GepIndex::Field(1)],
            },
        );
        let out = f.emit(
            e,
            i32_ty,
            Inst::Load {
                ptr: gp,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(e, Term::Ret(Some(out)));
        rb.finish_function(f);
    }

    // 7. Non-zero Memset.
    {
        let mut f = rb.begin_function(
            "rej_nonzero_memset",
            Linkage::External,
            CallingConv::C,
            vec![],
            i32_ty,
            false,
        );
        let e = f.new_block("entry");
        f.set_entry(e);
        let s = f.emit(
            e,
            ptr_ty,
            Inst::Alloca {
                ty: r_point3,
                align: 8,
                count: None,
            },
        );
        let one = f.emit(
            e,
            i8_ty,
            Inst::ConstInt {
                ty: i8_ty,
                value: 1,
            },
        );
        let sz = f.emit(
            e,
            i64_ty,
            Inst::ConstInt {
                ty: i64_ty,
                value: 24,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Memset {
                dst: s,
                val: one,
                len: sz,
                volatile: false,
            },
        );
        let gp = f.emit(
            e,
            ptr_ty,
            Inst::Gep {
                base: s,
                base_ty: r_point3,
                indices: vec![GepIndex::Field(0)],
            },
        );
        let out = f.emit(
            e,
            i32_ty,
            Inst::Load {
                ptr: gp,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(e, Term::Ret(Some(out)));
        rb.finish_function(f);
    }

    // 8. Partial-size Memset.
    {
        let mut f = rb.begin_function(
            "rej_partial_memset",
            Linkage::External,
            CallingConv::C,
            vec![],
            i32_ty,
            false,
        );
        let e = f.new_block("entry");
        f.set_entry(e);
        let s = f.emit(
            e,
            ptr_ty,
            Inst::Alloca {
                ty: r_point3,
                align: 8,
                count: None,
            },
        );
        let z8 = f.emit(
            e,
            i8_ty,
            Inst::ConstInt {
                ty: i8_ty,
                value: 0,
            },
        );
        let half = f.emit(
            e,
            i64_ty,
            Inst::ConstInt {
                ty: i64_ty,
                value: 12,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Memset {
                dst: s,
                val: z8,
                len: half,
                volatile: false,
            },
        );
        let gp = f.emit(
            e,
            ptr_ty,
            Inst::Gep {
                base: s,
                base_ty: r_point3,
                indices: vec![GepIndex::Field(0)],
            },
        );
        let out = f.emit(
            e,
            i32_ty,
            Inst::Load {
                ptr: gp,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(e, Term::Ret(Some(out)));
        rb.finish_function(f);
    }

    // 9. Whole-struct Load.
    {
        let mut f = rb.begin_function(
            "rej_whole_load",
            Linkage::External,
            CallingConv::C,
            vec![],
            r_point3,
            false,
        );
        let e = f.new_block("entry");
        f.set_entry(e);
        let s = f.emit(
            e,
            ptr_ty,
            Inst::Alloca {
                ty: r_point3,
                align: 8,
                count: None,
            },
        );
        let out = f.emit(
            e,
            r_point3,
            Inst::Load {
                ptr: s,
                ty: r_point3,
                align: 8,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(e, Term::Ret(Some(out)));
        rb.finish_function(f);
    }

    // 10. Non-entry-block struct Alloca.
    {
        let mut f = rb.begin_function(
            "rej_non_entry",
            Linkage::External,
            CallingConv::C,
            vec![],
            i32_ty,
            false,
        );
        let e = f.new_block("entry");
        let b1 = f.new_block("body");
        f.set_entry(e);
        f.terminate(e, Term::Br(b1));
        let s = f.emit(
            b1,
            ptr_ty,
            Inst::Alloca {
                ty: r_point3,
                align: 8,
                count: None,
            },
        );
        let gp = f.emit(
            b1,
            ptr_ty,
            Inst::Gep {
                base: s,
                base_ty: r_point3,
                indices: vec![GepIndex::Field(0)],
            },
        );
        let out = f.emit(
            b1,
            i32_ty,
            Inst::Load {
                ptr: gp,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(b1, Term::Ret(Some(out)));
        rb.finish_function(f);
    }

    let r_verified = verify_ssa(rb.finish()).expect("sroa-reject module must verify");
    let (r_opt, r_stats) = run_single_pass(SroaPass, r_verified);
    assert_eq!(
        r_stats.changed_passes, 0,
        "SroaPass must reject every unsafe struct alloca"
    );
    for name in [
        "rej_addr_taken",
        "rej_non_const_elem",
        "rej_type_pun",
        "rej_volatile_atomic",
        "rej_too_many_fields",
        "rej_nested_struct",
        "rej_nonzero_memset",
        "rej_partial_memset",
        "rej_whole_load",
        "rej_non_entry",
    ] {
        let func = find_fn(&r_opt, name);
        assert_eq!(
            count_insts_matching(func, |i| matches!(i, Inst::Alloca { .. })),
            1,
            "{name} must preserve its original struct Alloca"
        );
    }
}

// TEST-V2-W6-CFG-01
#[test]
fn test_v2_w6_cfg_01_linear_chain_batch_merge() {
    let mut b = SsaModuleBuilder::new("cfg-chain", X86_64);
    let i32_ty = SsaTypeTable::I32;
    let mut f = b.begin_function(
        "long_chain",
        Linkage::External,
        CallingConv::C,
        vec![("x", i32_ty)],
        i32_ty,
        false,
    );
    let mut cur_val = f.param_value(0);
    let mut blocks = Vec::with_capacity(200);
    for i in 0..200 {
        blocks.push(f.new_block(format!("b{i}")));
    }
    let exit = f.new_block("exit");
    f.set_entry(blocks[0]);

    for i in 0..199 {
        let one = f.emit(
            blocks[i],
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 1,
            },
        );
        cur_val = f.emit(
            blocks[i],
            i32_ty,
            Inst::BinOp {
                op: BinOp::Add,
                lhs: cur_val,
                rhs: one,
            },
        );
        f.terminate(blocks[i], Term::Br(blocks[i + 1]));
    }
    f.terminate(blocks[199], Term::Br(exit));
    let phi = f.emit(
        exit,
        i32_ty,
        Inst::Phi {
            incoming: vec![(blocks[199], cur_val)],
        },
    );
    f.terminate(exit, Term::Ret(Some(phi)));
    b.finish_function(f);

    let verified = verify_ssa(b.finish()).expect("200-block chain must verify");
    let (opt, stats) = run_single_pass(SimplifyCfgPass, verified);
    assert_eq!(stats.changed_passes, 1);
    let lc = find_fn(&opt, "long_chain");
    assert_eq!(
        lc.blocks.len(),
        2,
        "200-block linear chain must collapse to entry + exit in a single pass"
    );
    let entry_id = lc.entry.unwrap();
    let Term::Br(exit_id) = lc.blocks.get(entry_id.0).unwrap().term else {
        panic!("merged entry must branch directly to exit");
    };
    let exit_blk = lc.blocks.get(exit_id.0).unwrap();
    match &exit_blk.insts[0].inst {
        Inst::Phi { incoming } => {
            assert_eq!(incoming.len(), 1);
            assert_eq!(incoming[0].0, entry_id, "exit Phi pred must rewrite to b0");
        }
        other => panic!("expected Phi in exit block, got {other:?}"),
    }
}

// TEST-V2-W7-SROA-01
#[test]
fn test_v2_w7_sroa_01_byte_offset_struct_and_direct_field0() {
    use utiny_ir::ssa::{FieldLayout, GepIndex, Mem2RegPass, ScalarAbiKind, SroaPass, TypeLayout};

    let i8_ty = SsaTypeTable::I8;
    let i32_ty = SsaTypeTable::I32;
    let i64_ty = SsaTypeTable::I64;
    let ptr_ty = SsaTypeTable::PTR;

    // 1. Eligible: %Point { i32, i32 } accessed via direct field-0 Store/Load + byte-offset Gep i8, 4.
    let mut b = SsaModuleBuilder::new("sroa-byte-offset", X86_64);
    let point_ty = b.intern_type(SsaType::Struct {
        name: Some("Point".to_owned()),
        fields: vec![i32_ty, i32_ty],
        packed: false,
    });
    {
        let mut f = b.begin_function(
            "point_byte_offset",
            Linkage::External,
            CallingConv::C,
            vec![("x", i32_ty), ("y", i32_ty)],
            i32_ty,
            false,
        );
        let x = f.param_value(0);
        let y = f.param_value(1);
        let e = f.new_block("entry");
        f.set_entry(e);
        let pt = f.emit(
            e,
            ptr_ty,
            Inst::Alloca {
                ty: point_ty,
                align: 4,
                count: None,
            },
        );
        // Direct field-0 store (no GEP).
        emit_void(
            &mut f,
            e,
            Inst::Store {
                ptr: pt,
                val: x,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        // Byte-offset GEP i8, 4 for field 1.
        let off4 = f.emit(
            e,
            i64_ty,
            Inst::ConstInt {
                ty: i64_ty,
                value: 4,
            },
        );
        let py = f.emit(
            e,
            ptr_ty,
            Inst::Gep {
                base: pt,
                base_ty: i8_ty,
                indices: vec![GepIndex::Elem(off4)],
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Store {
                ptr: py,
                val: y,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        // Direct field-0 load (no GEP).
        let lx = f.emit(
            e,
            i32_ty,
            Inst::Load {
                ptr: pt,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        let ly = f.emit(
            e,
            i32_ty,
            Inst::Load {
                ptr: py,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        let sum = f.emit(
            e,
            i32_ty,
            Inst::BinOp {
                op: BinOp::Add,
                lhs: lx,
                rhs: ly,
            },
        );
        f.terminate(e, Term::Ret(Some(sum)));
        b.finish_function(f);
    }

    // 2. Also test mixed byte-offset GEP i8, 0 + whole-struct Store + padded struct { i8, i32 }.
    let padded_ty = b.intern_type(SsaType::Struct {
        name: Some("Padded".to_owned()),
        fields: vec![i8_ty, i32_ty],
        packed: false,
    });
    {
        let mut f = b.begin_function(
            "padded_byte_offset",
            Linkage::External,
            CallingConv::C,
            vec![("a", i8_ty), ("b", i32_ty)],
            i32_ty,
            false,
        );
        let pa = f.param_value(0);
        let pb = f.param_value(1);
        let e = f.new_block("entry");
        f.set_entry(e);
        let s = f.emit(
            e,
            ptr_ty,
            Inst::Alloca {
                ty: padded_ty,
                align: 4,
                count: None,
            },
        );
        let z = f.emit(
            e,
            i64_ty,
            Inst::ConstInt {
                ty: i64_ty,
                value: 0,
            },
        );
        let o4 = f.emit(
            e,
            i64_ty,
            Inst::ConstInt {
                ty: i64_ty,
                value: 4,
            },
        );
        let p0 = f.emit(
            e,
            ptr_ty,
            Inst::Gep {
                base: s,
                base_ty: i8_ty,
                indices: vec![GepIndex::Elem(z)],
            },
        );
        let p1 = f.emit(
            e,
            ptr_ty,
            Inst::Gep {
                base: s,
                base_ty: i8_ty,
                indices: vec![GepIndex::Elem(o4)],
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Store {
                ptr: p0,
                val: pa,
                align: 1,
                volatile: false,
                atomic: None,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Store {
                ptr: p1,
                val: pb,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        let la = f.emit(
            e,
            i8_ty,
            Inst::Load {
                ptr: p0,
                ty: i8_ty,
                align: 1,
                volatile: false,
                atomic: None,
            },
        );
        let lb = f.emit(
            e,
            i32_ty,
            Inst::Load {
                ptr: p1,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        let ea = f.emit(
            e,
            i32_ty,
            Inst::ZExt {
                val: la,
                to: i32_ty,
            },
        );
        let sum = f.emit(
            e,
            i32_ty,
            Inst::BinOp {
                op: BinOp::Add,
                lhs: ea,
                rhs: lb,
            },
        );
        f.terminate(e, Term::Ret(Some(sum)));
        b.finish_function(f);
    }

    let verified = verify_ssa(b.finish()).expect("sroa byte-offset module must verify");
    let mut pm = PassManager::new().with_max_rounds(4);
    pm.add_pass(SroaPass);
    pm.add_pass(Mem2RegPass);
    pm.add_pass(ConstPropPass);
    pm.add_pass(DcePass);
    let (opt, stats) = pm.run(verified).expect("sroa pipeline must verify");
    assert!(stats.changed_passes > 0);
    for name in ["point_byte_offset", "padded_byte_offset"] {
        let func = find_fn(&opt, name);
        assert_eq!(
            count_insts_matching(func, |i| matches!(i, Inst::Alloca { .. })),
            0,
            "{name} must eliminate all allocas via byte-offset SROA + Mem2Reg"
        );
        assert_eq!(
            count_all_mem_ops(func),
            0,
            "{name} must eliminate all memory ops"
        );
    }

    // 3. Rejection: abi_layouts mismatch on field offset must disable byte-offset SROA.
    let mut mb = SsaModuleBuilder::new("sroa-layout-mismatch", X86_64);
    let mm_ty = mb.intern_type(SsaType::Struct {
        name: Some("Mismatch".to_owned()),
        fields: vec![i32_ty, i32_ty],
        packed: false,
    });
    {
        let mut f = mb.begin_function(
            "rej_layout_mismatch",
            Linkage::External,
            CallingConv::C,
            vec![("v", i32_ty)],
            i32_ty,
            false,
        );
        let v = f.param_value(0);
        let e = f.new_block("entry");
        f.set_entry(e);
        let s = f.emit(
            e,
            ptr_ty,
            Inst::Alloca {
                ty: mm_ty,
                align: 4,
                count: None,
            },
        );
        let o4 = f.emit(
            e,
            i64_ty,
            Inst::ConstInt {
                ty: i64_ty,
                value: 4,
            },
        );
        let p1 = f.emit(
            e,
            ptr_ty,
            Inst::Gep {
                base: s,
                base_ty: i8_ty,
                indices: vec![GepIndex::Elem(o4)],
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Store {
                ptr: p1,
                val: v,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        let l1 = f.emit(
            e,
            i32_ty,
            Inst::Load {
                ptr: p1,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(e, Term::Ret(Some(l1)));
        mb.finish_function(f);
    }
    let mut m_unverified = mb.finish();
    // Claim layout size 8, but field 1 at offset 0 (e.g., overlapping/custom layout).
    m_unverified.data_mut().abi_layouts.insert(
        mm_ty,
        TypeLayout {
            size: 8,
            align: 4,
            fields: vec![
                FieldLayout {
                    offset: 0,
                    size: 4,
                    kind: ScalarAbiKind::Int(32),
                },
                FieldLayout {
                    offset: 0,
                    size: 4,
                    kind: ScalarAbiKind::Int(32),
                },
            ],
        },
    );
    let m_verified = verify_ssa(m_unverified).expect("mismatch module verifies");
    let (m_opt, m_stats) = run_single_pass(SroaPass, m_verified);
    assert_eq!(
        m_stats.changed_passes, 0,
        "SroaPass must reject byte-offset SROA when abi_layouts field offsets mismatch"
    );
    assert_eq!(
        count_insts_matching(find_fn(&m_opt, "rej_layout_mismatch"), |i| matches!(
            i,
            Inst::Alloca { .. }
        )),
        1
    );

    // 4. Rejection: signed i8 negative offset 252 (-4) on struct byte-offset GEP.
    let mut nb = SsaModuleBuilder::new("sroa-neg-struct-off", X86_64);
    let p_ty = nb.intern_type(SsaType::Struct {
        name: Some("PtNeg".to_owned()),
        fields: vec![i32_ty, i32_ty],
        packed: false,
    });
    {
        let mut f = nb.begin_function(
            "rej_neg_i8_off",
            Linkage::External,
            CallingConv::C,
            vec![],
            i32_ty,
            false,
        );
        let e = f.new_block("entry");
        f.set_entry(e);
        let s = f.emit(
            e,
            ptr_ty,
            Inst::Alloca {
                ty: p_ty,
                align: 4,
                count: None,
            },
        );
        let neg4 = f.emit(
            e,
            i8_ty,
            Inst::ConstInt {
                ty: i8_ty,
                value: 252,
            },
        );
        let p = f.emit(
            e,
            ptr_ty,
            Inst::Gep {
                base: s,
                base_ty: i8_ty,
                indices: vec![GepIndex::Elem(neg4)],
            },
        );
        let v = f.emit(
            e,
            i32_ty,
            Inst::Load {
                ptr: p,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(e, Term::Ret(Some(v)));
        nb.finish_function(f);
    }
    let n_verified = verify_ssa(nb.finish()).expect("neg struct off verifies");
    let (_, n_stats) = run_single_pass(SroaPass, n_verified);
    assert_eq!(n_stats.changed_passes, 0);
}

// TEST-V2-W7-SROA-02
#[test]
fn test_v2_w7_sroa_02_byte_array_disjoint_slices_and_rejections() {
    use utiny_ir::ssa::{GepIndex, Mem2RegPass, SroaPass};

    let i8_ty = SsaTypeTable::I8;
    let i32_ty = SsaTypeTable::I32;
    let i64_ty = SsaTypeTable::I64;
    let f32_ty = SsaTypeTable::F32;
    let ptr_ty = SsaTypeTable::PTR;
    let void_ty = SsaTypeTable::VOID;

    // 1. Eligible: [16 x i8] with zero Memset, disjoint i32 @ 0 and i64 @ 8 -> 0 allocas.
    let mut b = SsaModuleBuilder::new("sroa-byte-array", X86_64);
    let arr16 = b.intern_type(SsaType::Array {
        elem: i8_ty,
        len: 16,
    });
    {
        let mut f = b.begin_function(
            "disjoint_slices",
            Linkage::External,
            CallingConv::C,
            vec![("a", i32_ty), ("b", i64_ty)],
            i64_ty,
            false,
        );
        let a = f.param_value(0);
        let bv = f.param_value(1);
        let e = f.new_block("entry");
        f.set_entry(e);
        let buf = f.emit(
            e,
            ptr_ty,
            Inst::Alloca {
                ty: arr16,
                align: 8,
                count: None,
            },
        );
        let z8 = f.emit(
            e,
            i8_ty,
            Inst::ConstInt {
                ty: i8_ty,
                value: 0,
            },
        );
        let sz16 = f.emit(
            e,
            i64_ty,
            Inst::ConstInt {
                ty: i64_ty,
                value: 16,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Memset {
                dst: buf,
                val: z8,
                len: sz16,
                volatile: false,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Store {
                ptr: buf,
                val: a,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        let o8 = f.emit(
            e,
            i64_ty,
            Inst::ConstInt {
                ty: i64_ty,
                value: 8,
            },
        );
        let p8 = f.emit(
            e,
            ptr_ty,
            Inst::Gep {
                base: buf,
                base_ty: i8_ty,
                indices: vec![GepIndex::Elem(o8)],
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Store {
                ptr: p8,
                val: bv,
                align: 8,
                volatile: false,
                atomic: None,
            },
        );
        let la = f.emit(
            e,
            i32_ty,
            Inst::Load {
                ptr: buf,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        let lb = f.emit(
            e,
            i64_ty,
            Inst::Load {
                ptr: p8,
                ty: i64_ty,
                align: 8,
                volatile: false,
                atomic: None,
            },
        );
        let ea = f.emit(
            e,
            i64_ty,
            Inst::ZExt {
                val: la,
                to: i64_ty,
            },
        );
        let out = f.emit(
            e,
            i64_ty,
            Inst::BinOp {
                op: BinOp::Add,
                lhs: ea,
                rhs: lb,
            },
        );
        f.terminate(e, Term::Ret(Some(out)));
        b.finish_function(f);
    }

    let verified = verify_ssa(b.finish()).expect("byte-array eligible verifies");
    let mut pm = PassManager::new().with_max_rounds(4);
    pm.add_pass(SroaPass);
    pm.add_pass(Mem2RegPass);
    pm.add_pass(ConstPropPass);
    pm.add_pass(DcePass);
    let (opt, stats) = pm.run(verified).expect("byte-array sroa pipeline verifies");
    assert!(stats.changed_passes > 0);
    assert_eq!(
        count_all_mem_ops(find_fn(&opt, "disjoint_slices")),
        0,
        "disjoint [16 x i8] slices must promote cleanly to 0 memory ops"
    );

    // 2. Rejections: overlap, type-pun, neg i8 offset 252, volatile, atomic, Memcpy,
    // escape, non-zero Memset, partial Memset, size > 128.
    let mut rb = SsaModuleBuilder::new("sroa-byte-array-reject", X86_64);
    let r_arr16 = rb.intern_type(SsaType::Array {
        elem: i8_ty,
        len: 16,
    });
    let r_arr129 = rb.intern_type(SsaType::Array {
        elem: i8_ty,
        len: 129,
    });
    let esc_fn = rb.declare_function("esc_buf", CallingConv::C, vec![ptr_ty], void_ty, false);

    // Overlap: i64 @ 0 and i32 @ 4.
    {
        let mut f = rb.begin_function(
            "rej_overlap",
            Linkage::External,
            CallingConv::C,
            vec![("v", i64_ty)],
            i32_ty,
            false,
        );
        let v = f.param_value(0);
        let e = f.new_block("entry");
        f.set_entry(e);
        let buf = f.emit(
            e,
            ptr_ty,
            Inst::Alloca {
                ty: r_arr16,
                align: 8,
                count: None,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Store {
                ptr: buf,
                val: v,
                align: 8,
                volatile: false,
                atomic: None,
            },
        );
        let o4 = f.emit(
            e,
            i64_ty,
            Inst::ConstInt {
                ty: i64_ty,
                value: 4,
            },
        );
        let p4 = f.emit(
            e,
            ptr_ty,
            Inst::Gep {
                base: buf,
                base_ty: i8_ty,
                indices: vec![GepIndex::Elem(o4)],
            },
        );
        let out = f.emit(
            e,
            i32_ty,
            Inst::Load {
                ptr: p4,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(e, Term::Ret(Some(out)));
        rb.finish_function(f);
    }

    // Type-pun: i32 @ 0 and f32 @ 0.
    {
        let mut f = rb.begin_function(
            "rej_type_pun",
            Linkage::External,
            CallingConv::C,
            vec![("v", i32_ty)],
            f32_ty,
            false,
        );
        let v = f.param_value(0);
        let e = f.new_block("entry");
        f.set_entry(e);
        let buf = f.emit(
            e,
            ptr_ty,
            Inst::Alloca {
                ty: r_arr16,
                align: 4,
                count: None,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Store {
                ptr: buf,
                val: v,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        let out = f.emit(
            e,
            f32_ty,
            Inst::Load {
                ptr: buf,
                ty: f32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(e, Term::Ret(Some(out)));
        rb.finish_function(f);
    }

    // Negative i8 offset 252 (-4).
    {
        let mut f = rb.begin_function(
            "rej_neg_offset",
            Linkage::External,
            CallingConv::C,
            vec![],
            i32_ty,
            false,
        );
        let e = f.new_block("entry");
        f.set_entry(e);
        let buf = f.emit(
            e,
            ptr_ty,
            Inst::Alloca {
                ty: r_arr16,
                align: 4,
                count: None,
            },
        );
        let neg4 = f.emit(
            e,
            i8_ty,
            Inst::ConstInt {
                ty: i8_ty,
                value: 252,
            },
        );
        let p = f.emit(
            e,
            ptr_ty,
            Inst::Gep {
                base: buf,
                base_ty: i8_ty,
                indices: vec![GepIndex::Elem(neg4)],
            },
        );
        let out = f.emit(
            e,
            i32_ty,
            Inst::Load {
                ptr: p,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(e, Term::Ret(Some(out)));
        rb.finish_function(f);
    }

    // Volatile.
    {
        let mut f = rb.begin_function(
            "rej_volatile",
            Linkage::External,
            CallingConv::C,
            vec![("v", i32_ty)],
            i32_ty,
            false,
        );
        let v = f.param_value(0);
        let e = f.new_block("entry");
        f.set_entry(e);
        let buf = f.emit(
            e,
            ptr_ty,
            Inst::Alloca {
                ty: r_arr16,
                align: 4,
                count: None,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Store {
                ptr: buf,
                val: v,
                align: 4,
                volatile: true,
                atomic: None,
            },
        );
        let out = f.emit(
            e,
            i32_ty,
            Inst::Load {
                ptr: buf,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(e, Term::Ret(Some(out)));
        rb.finish_function(f);
    }

    // Atomic.
    {
        let mut f = rb.begin_function(
            "rej_atomic",
            Linkage::External,
            CallingConv::C,
            vec![],
            i32_ty,
            false,
        );
        let e = f.new_block("entry");
        f.set_entry(e);
        let buf = f.emit(
            e,
            ptr_ty,
            Inst::Alloca {
                ty: r_arr16,
                align: 4,
                count: None,
            },
        );
        let out = f.emit(
            e,
            i32_ty,
            Inst::Load {
                ptr: buf,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: Some(AtomicOrdering::Acquire),
            },
        );
        f.terminate(e, Term::Ret(Some(out)));
        rb.finish_function(f);
    }

    // Memcpy.
    {
        let mut f = rb.begin_function(
            "rej_memcpy",
            Linkage::External,
            CallingConv::C,
            vec![("src", ptr_ty)],
            i32_ty,
            false,
        );
        let src = f.param_value(0);
        let e = f.new_block("entry");
        f.set_entry(e);
        let buf = f.emit(
            e,
            ptr_ty,
            Inst::Alloca {
                ty: r_arr16,
                align: 4,
                count: None,
            },
        );
        let sz16 = f.emit(
            e,
            i64_ty,
            Inst::ConstInt {
                ty: i64_ty,
                value: 16,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Memcpy {
                dst: buf,
                src,
                len: sz16,
                volatile: false,
                allow_overlap: false,
            },
        );
        let out = f.emit(
            e,
            i32_ty,
            Inst::Load {
                ptr: buf,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(e, Term::Ret(Some(out)));
        rb.finish_function(f);
    }

    // Escape via Call.
    {
        let mut f = rb.begin_function(
            "rej_escape",
            Linkage::External,
            CallingConv::C,
            vec![],
            i32_ty,
            false,
        );
        let e = f.new_block("entry");
        f.set_entry(e);
        let buf = f.emit(
            e,
            ptr_ty,
            Inst::Alloca {
                ty: r_arr16,
                align: 4,
                count: None,
            },
        );
        let o4 = f.emit(
            e,
            i64_ty,
            Inst::ConstInt {
                ty: i64_ty,
                value: 4,
            },
        );
        let p4 = f.emit(
            e,
            ptr_ty,
            Inst::Gep {
                base: buf,
                base_ty: i8_ty,
                indices: vec![GepIndex::Elem(o4)],
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Call {
                callee: esc_fn,
                args: vec![p4],
            },
        );
        let out = f.emit(
            e,
            i32_ty,
            Inst::Load {
                ptr: buf,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(e, Term::Ret(Some(out)));
        rb.finish_function(f);
    }

    // Non-zero Memset.
    {
        let mut f = rb.begin_function(
            "rej_nonzero_memset",
            Linkage::External,
            CallingConv::C,
            vec![],
            i32_ty,
            false,
        );
        let e = f.new_block("entry");
        f.set_entry(e);
        let buf = f.emit(
            e,
            ptr_ty,
            Inst::Alloca {
                ty: r_arr16,
                align: 4,
                count: None,
            },
        );
        let one = f.emit(
            e,
            i8_ty,
            Inst::ConstInt {
                ty: i8_ty,
                value: 1,
            },
        );
        let sz16 = f.emit(
            e,
            i64_ty,
            Inst::ConstInt {
                ty: i64_ty,
                value: 16,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Memset {
                dst: buf,
                val: one,
                len: sz16,
                volatile: false,
            },
        );
        let out = f.emit(
            e,
            i32_ty,
            Inst::Load {
                ptr: buf,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(e, Term::Ret(Some(out)));
        rb.finish_function(f);
    }

    // Partial Memset.
    {
        let mut f = rb.begin_function(
            "rej_partial_memset",
            Linkage::External,
            CallingConv::C,
            vec![],
            i32_ty,
            false,
        );
        let e = f.new_block("entry");
        f.set_entry(e);
        let buf = f.emit(
            e,
            ptr_ty,
            Inst::Alloca {
                ty: r_arr16,
                align: 4,
                count: None,
            },
        );
        let z8 = f.emit(
            e,
            i8_ty,
            Inst::ConstInt {
                ty: i8_ty,
                value: 0,
            },
        );
        let sz8 = f.emit(
            e,
            i64_ty,
            Inst::ConstInt {
                ty: i64_ty,
                value: 8,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Memset {
                dst: buf,
                val: z8,
                len: sz8,
                volatile: false,
            },
        );
        let out = f.emit(
            e,
            i32_ty,
            Inst::Load {
                ptr: buf,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(e, Term::Ret(Some(out)));
        rb.finish_function(f);
    }

    // Oversized [129 x i8].
    {
        let mut f = rb.begin_function(
            "rej_oversize",
            Linkage::External,
            CallingConv::C,
            vec![],
            i32_ty,
            false,
        );
        let e = f.new_block("entry");
        f.set_entry(e);
        let buf = f.emit(
            e,
            ptr_ty,
            Inst::Alloca {
                ty: r_arr129,
                align: 4,
                count: None,
            },
        );
        let out = f.emit(
            e,
            i32_ty,
            Inst::Load {
                ptr: buf,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(e, Term::Ret(Some(out)));
        rb.finish_function(f);
    }

    let r_verified = verify_ssa(rb.finish()).expect("byte-array reject module verifies");
    let (r_opt, r_stats) = run_single_pass(SroaPass, r_verified);
    assert_eq!(
        r_stats.changed_passes, 0,
        "SroaPass must reject every unsafe [N x i8] candidate"
    );
    for name in [
        "rej_overlap",
        "rej_type_pun",
        "rej_neg_offset",
        "rej_volatile",
        "rej_atomic",
        "rej_memcpy",
        "rej_escape",
        "rej_nonzero_memset",
        "rej_partial_memset",
        "rej_oversize",
    ] {
        assert_eq!(
            count_insts_matching(find_fn(&r_opt, name), |i| matches!(i, Inst::Alloca { .. })),
            1,
            "{name} must keep its original alloca"
        );
    }
}

// TEST-V2-W7-COMBINE-01
#[test]
fn test_v2_w7_combine_01_casts_zero_gep_select_icmp() {
    use utiny_ir::ssa::{GepIndex, InstCombinePass};

    let i1_ty = SsaTypeTable::I1;
    let i8_ty = SsaTypeTable::I8;
    let i32_ty = SsaTypeTable::I32;
    let i64_ty = SsaTypeTable::I64;
    let f32_ty = SsaTypeTable::F32;
    let ptr_ty = SsaTypeTable::PTR;

    let mut b = SsaModuleBuilder::new("inst-combine", X86_64);

    // 1. Same-type no-op casts, BitCast(BitCast), Trunc(ZExt), Trunc(SExt), zero-GEP, Select, BinOp(x,x).
    {
        let mut f = b.begin_function(
            "combines",
            Linkage::External,
            CallingConv::C,
            vec![("x", i8_ty), ("p", ptr_ty), ("c", i1_ty)],
            i32_ty,
            false,
        );
        let x = f.param_value(0);
        let p = f.param_value(1);
        let c = f.param_value(2);
        let e = f.new_block("entry");
        f.set_entry(e);

        let same_bc = f.emit(e, i8_ty, Inst::BitCast { val: x, to: i8_ty });
        let bc_src = f.emit(
            e,
            i32_ty,
            Inst::ZExt {
                val: same_bc,
                to: i32_ty,
            },
        );
        let bc_mid = f.emit(
            e,
            f32_ty,
            Inst::BitCast {
                val: bc_src,
                to: f32_ty,
            },
        );
        let bc_f = f.emit(
            e,
            i32_ty,
            Inst::BitCast {
                val: bc_mid,
                to: i32_ty,
            },
        );
        let zext_w = f.emit(e, i32_ty, Inst::ZExt { val: x, to: i32_ty });
        let tz = f.emit(
            e,
            i8_ty,
            Inst::Trunc {
                val: zext_w,
                to: i8_ty,
            },
        );
        let sext_w = f.emit(
            e,
            i32_ty,
            Inst::SExt {
                val: tz,
                to: i32_ty,
            },
        );
        let ts = f.emit(
            e,
            i8_ty,
            Inst::Trunc {
                val: sext_w,
                to: i8_ty,
            },
        );
        let and_self = f.emit(
            e,
            i8_ty,
            Inst::BinOp {
                op: BinOp::And,
                lhs: ts,
                rhs: ts,
            },
        );
        let or_self = f.emit(
            e,
            i8_ty,
            Inst::BinOp {
                op: BinOp::Or,
                lhs: and_self,
                rhs: and_self,
            },
        );
        let sub_self = f.emit(
            e,
            i8_ty,
            Inst::BinOp {
                op: BinOp::Sub,
                lhs: x,
                rhs: x,
            },
        );
        let xor_self = f.emit(
            e,
            i8_ty,
            Inst::BinOp {
                op: BinOp::Xor,
                lhs: x,
                rhs: x,
            },
        );
        let zero64 = f.emit(
            e,
            i64_ty,
            Inst::ConstInt {
                ty: i64_ty,
                value: 0,
            },
        );
        let gep0 = f.emit(
            e,
            ptr_ty,
            Inst::Gep {
                base: p,
                base_ty: i8_ty,
                indices: vec![GepIndex::Elem(zero64)],
            },
        );
        let lv = f.emit(
            e,
            i8_ty,
            Inst::Load {
                ptr: gep0,
                ty: i8_ty,
                align: 1,
                volatile: false,
                atomic: None,
            },
        );
        let c1 = f.emit(
            e,
            i1_ty,
            Inst::ConstInt {
                ty: i1_ty,
                value: 1,
            },
        );
        let c0 = f.emit(
            e,
            i1_ty,
            Inst::ConstInt {
                ty: i1_ty,
                value: 0,
            },
        );
        let sel_same = f.emit(
            e,
            i8_ty,
            Inst::Select {
                cond: c,
                then_val: or_self,
                else_val: or_self,
            },
        );
        let sel_t = f.emit(
            e,
            i8_ty,
            Inst::Select {
                cond: c1,
                then_val: sel_same,
                else_val: lv,
            },
        );
        let sel_f = f.emit(
            e,
            i8_ty,
            Inst::Select {
                cond: c0,
                then_val: lv,
                else_val: sub_self,
            },
        );
        let mix = f.emit(
            e,
            i8_ty,
            Inst::BinOp {
                op: BinOp::Add,
                lhs: sel_t,
                rhs: sel_f,
            },
        );
        let mix2 = f.emit(
            e,
            i8_ty,
            Inst::BinOp {
                op: BinOp::Add,
                lhs: mix,
                rhs: xor_self,
            },
        );
        let mix32 = f.emit(
            e,
            i32_ty,
            Inst::ZExt {
                val: mix2,
                to: i32_ty,
            },
        );
        let out = f.emit(
            e,
            i32_ty,
            Inst::BinOp {
                op: BinOp::Add,
                lhs: bc_f,
                rhs: mix32,
            },
        );
        f.terminate(e, Term::Ret(Some(out)));
        b.finish_function(f);
    }

    // 2. Reflexive ICmp (must fold) vs FCmp (must NOT fold for NaN safety).
    let icmp_preds = [
        (ICmpPred::Eq, 1),
        (ICmpPred::Sle, 1),
        (ICmpPred::Sge, 1),
        (ICmpPred::Ule, 1),
        (ICmpPred::Uge, 1),
        (ICmpPred::Ne, 0),
        (ICmpPred::Slt, 0),
        (ICmpPred::Sgt, 0),
        (ICmpPred::Ult, 0),
        (ICmpPred::Ugt, 0),
    ];
    for (idx, (pred, _)) in icmp_preds.iter().enumerate() {
        let mut f = b.begin_function(
            format!("icmp_refl_{idx}"),
            Linkage::External,
            CallingConv::C,
            vec![("x", i32_ty)],
            i1_ty,
            false,
        );
        let x = f.param_value(0);
        let e = f.new_block("entry");
        f.set_entry(e);
        let cmp = f.emit(
            e,
            i1_ty,
            Inst::ICmp {
                pred: *pred,
                lhs: x,
                rhs: x,
            },
        );
        f.terminate(e, Term::Ret(Some(cmp)));
        b.finish_function(f);
    }
    {
        let mut f = b.begin_function(
            "fcmp_refl_kept",
            Linkage::External,
            CallingConv::C,
            vec![("v", f32_ty)],
            i1_ty,
            false,
        );
        let v = f.param_value(0);
        let e = f.new_block("entry");
        f.set_entry(e);
        let same_bc = f.emit(e, f32_ty, Inst::BitCast { val: v, to: f32_ty });
        let cmp = f.emit(
            e,
            i1_ty,
            Inst::FCmp {
                pred: FCmpPred::Oeq,
                lhs: same_bc,
                rhs: same_bc,
            },
        );
        f.terminate(e, Term::Ret(Some(cmp)));
        b.finish_function(f);
    }

    let verified = verify_ssa(b.finish()).expect("inst-combine module verifies");
    let (opt, stats) = run_single_pass(InstCombinePass, verified);
    assert!(
        stats.changed_passes > 0,
        "InstCombinePass must optimize module"
    );
    let (opt, _) = run_single_pass(DcePass, opt);

    let comb = find_fn(&opt, "combines");
    assert_eq!(
        count_insts_matching(comb, |i| matches!(i, Inst::Gep { .. })),
        0,
        "zero-index Gep must be replaced by base pointer"
    );
    assert_eq!(
        count_insts_matching(comb, |i| matches!(i, Inst::BitCast { .. })),
        0,
        "same-type BitCast and round-trip BitCast(BitCast) must be eliminated"
    );
    assert_eq!(
        count_insts_matching(comb, |i| matches!(i, Inst::Trunc { .. })),
        0,
        "Trunc(ZExt/SExt) must be eliminated"
    );
    assert_eq!(
        count_insts_matching(comb, |i| matches!(i, Inst::Select { .. })),
        0,
        "trivial Select instructions must be eliminated"
    );

    for (idx, (_, expected)) in icmp_preds.iter().enumerate() {
        let func = find_fn(&opt, &format!("icmp_refl_{idx}"));
        assert_eq!(
            ret_inst(func),
            &Inst::ConstInt {
                ty: i1_ty,
                value: *expected,
            },
            "icmp_refl_{idx} must fold to ConstInt({expected})"
        );
    }

    let fcmp_fn = find_fn(&opt, "fcmp_refl_kept");
    assert_eq!(
        count_insts_matching(fcmp_fn, |i| matches!(i, Inst::FCmp { .. })),
        1,
        "FCmp(x, x) must NEVER be folded (NaN safety)"
    );
    // Same-type BitCast should be bypassed so FCmp reads param %v directly.
    assert_eq!(
        count_insts_matching(
            fcmp_fn,
            |i| matches!(i, Inst::FCmp { lhs, rhs, .. } if *lhs == fcmp_fn.params[0].value && *rhs == fcmp_fn.params[0].value)
        ),
        1,
        "same-type BitCast must be eliminated"
    );
}

// TEST-V2-W7-CSE-01
#[test]
fn test_v2_w7_cse_01_dominator_scoped_and_sibling_safety() {
    use utiny_ir::ssa::CsePass;

    let i1_ty = SsaTypeTable::I1;
    let i32_ty = SsaTypeTable::I32;
    let f64_ty = SsaTypeTable::F64;

    let mut b = SsaModuleBuilder::new("cse-test", X86_64);

    // 1. Dominator reuse + commutative integer Add & ICmp::Eq canonicalization.
    {
        let mut f = b.begin_function(
            "dom_and_comm",
            Linkage::External,
            CallingConv::C,
            vec![("c", i1_ty), ("a", i32_ty), ("b", i32_ty)],
            i32_ty,
            false,
        );
        let c = f.param_value(0);
        let a = f.param_value(1);
        let bv = f.param_value(2);
        let e = f.new_block("entry");
        let then_bb = f.new_block("then");
        let else_bb = f.new_block("else");
        let merge = f.new_block("merge");
        f.set_entry(e);

        let sum1 = f.emit(
            e,
            i32_ty,
            Inst::BinOp {
                op: BinOp::Add,
                lhs: a,
                rhs: bv,
            },
        );
        let eq1 = f.emit(
            e,
            i1_ty,
            Inst::ICmp {
                pred: ICmpPred::Eq,
                lhs: a,
                rhs: bv,
            },
        );
        f.terminate(
            e,
            Term::CondBr {
                cond: c,
                then_bb,
                else_bb,
            },
        );

        // Dominated then-block recomputes reversed Add and reversed Eq.
        let sum2 = f.emit(
            then_bb,
            i32_ty,
            Inst::BinOp {
                op: BinOp::Add,
                lhs: bv,
                rhs: a,
            },
        );
        let eq2 = f.emit(
            then_bb,
            i1_ty,
            Inst::ICmp {
                pred: ICmpPred::Eq,
                lhs: bv,
                rhs: a,
            },
        );
        let s_then = f.emit(
            then_bb,
            i32_ty,
            Inst::Select {
                cond: eq2,
                then_val: sum2,
                else_val: a,
            },
        );
        f.terminate(then_bb, Term::Br(merge));

        // Sibling else-block computes a unique subexpression NOT in entry.
        let _ = (sum1, eq1);
        let sib_l = f.emit(
            else_bb,
            i32_ty,
            Inst::BinOp {
                op: BinOp::Sub,
                lhs: a,
                rhs: bv,
            },
        );
        f.terminate(else_bb, Term::Br(merge));

        let phi = f.emit(
            merge,
            i32_ty,
            Inst::Phi {
                incoming: vec![(then_bb, s_then), (else_bb, sib_l)],
            },
        );
        f.terminate(merge, Term::Ret(Some(phi)));
        b.finish_function(f);
    }

    // 2. Sibling branches MUST NOT cross-reuse non-dominating Sub(a, b).
    {
        let mut f = b.begin_function(
            "sibling_no_cross_reuse",
            Linkage::External,
            CallingConv::C,
            vec![("c", i1_ty), ("a", i32_ty), ("b", i32_ty)],
            i32_ty,
            false,
        );
        let c = f.param_value(0);
        let a = f.param_value(1);
        let bv = f.param_value(2);
        let e = f.new_block("entry");
        let left = f.new_block("left");
        let right = f.new_block("right");
        let merge = f.new_block("merge");
        f.set_entry(e);
        f.terminate(
            e,
            Term::CondBr {
                cond: c,
                then_bb: left,
                else_bb: right,
            },
        );
        let lsub = f.emit(
            left,
            i32_ty,
            Inst::BinOp {
                op: BinOp::Sub,
                lhs: a,
                rhs: bv,
            },
        );
        f.terminate(left, Term::Br(merge));
        let rsub = f.emit(
            right,
            i32_ty,
            Inst::BinOp {
                op: BinOp::Sub,
                lhs: a,
                rhs: bv,
            },
        );
        f.terminate(right, Term::Br(merge));
        let phi = f.emit(
            merge,
            i32_ty,
            Inst::Phi {
                incoming: vec![(left, lsub), (right, rsub)],
            },
        );
        f.terminate(merge, Term::Ret(Some(phi)));
        b.finish_function(f);
    }

    // 3. Trapping div/rem MUST NOT be merged; FAdd operand order MUST NOT be swapped.
    {
        let mut f = b.begin_function(
            "trapping_and_float",
            Linkage::External,
            CallingConv::C,
            vec![("a", i32_ty), ("b", i32_ty), ("fa", f64_ty), ("fb", f64_ty)],
            i32_ty,
            false,
        );
        let a = f.param_value(0);
        let bv = f.param_value(1);
        let fa = f.param_value(2);
        let fb = f.param_value(3);
        let e = f.new_block("entry");
        f.set_entry(e);
        let mut acc = a;
        for op in [BinOp::SDiv, BinOp::UDiv, BinOp::SRem, BinOp::URem] {
            let d1 = f.emit(
                e,
                i32_ty,
                Inst::BinOp {
                    op,
                    lhs: a,
                    rhs: bv,
                },
            );
            let d2 = f.emit(
                e,
                i32_ty,
                Inst::BinOp {
                    op,
                    lhs: a,
                    rhs: bv,
                },
            );
            let ds = f.emit(
                e,
                i32_ty,
                Inst::BinOp {
                    op: BinOp::Add,
                    lhs: d1,
                    rhs: d2,
                },
            );
            acc = f.emit(
                e,
                i32_ty,
                Inst::BinOp {
                    op: BinOp::Add,
                    lhs: acc,
                    rhs: ds,
                },
            );
        }
        let f1 = f.emit(
            e,
            f64_ty,
            Inst::BinOp {
                op: BinOp::FAdd,
                lhs: fa,
                rhs: fb,
            },
        );
        let f2 = f.emit(
            e,
            f64_ty,
            Inst::BinOp {
                op: BinOp::FAdd,
                lhs: fb,
                rhs: fa,
            },
        );
        let fc = f.emit(
            e,
            i1_ty,
            Inst::FCmp {
                pred: FCmpPred::Oeq,
                lhs: f1,
                rhs: f2,
            },
        );
        let fi = f.emit(
            e,
            i32_ty,
            Inst::ZExt {
                val: fc,
                to: i32_ty,
            },
        );
        let out = f.emit(
            e,
            i32_ty,
            Inst::BinOp {
                op: BinOp::Add,
                lhs: acc,
                rhs: fi,
            },
        );
        f.terminate(e, Term::Ret(Some(out)));
        b.finish_function(f);
    }

    let verified = verify_ssa(b.finish()).expect("cse module verifies");
    let (opt, stats) = run_single_pass(CsePass, verified);
    assert!(
        stats.changed_passes > 0,
        "CsePass must eliminate dom duplicates"
    );
    let (after_dce, _) = run_single_pass(DcePass, opt);

    let dc = find_fn(&after_dce, "dom_and_comm");
    assert_eq!(
        count_insts_matching(dc, |i| matches!(i, Inst::BinOp { op: BinOp::Add, .. })),
        1,
        "dominated reversed Add must be merged by CsePass + DcePass"
    );
    assert_eq!(
        count_insts_matching(dc, |i| matches!(
            i,
            Inst::ICmp {
                pred: ICmpPred::Eq,
                ..
            }
        )),
        1,
        "dominated reversed ICmp::Eq must be merged by CsePass + DcePass"
    );

    let sib = find_fn(&after_dce, "sibling_no_cross_reuse");
    assert_eq!(
        count_insts_matching(sib, |i| matches!(i, Inst::BinOp { op: BinOp::Sub, .. })),
        2,
        "sibling branches must keep independent Sub instructions"
    );

    let tf = find_fn(&after_dce, "trapping_and_float");
    for op in [BinOp::SDiv, BinOp::UDiv, BinOp::SRem, BinOp::URem] {
        assert_eq!(
            count_insts_matching(tf, |i| matches!(i, Inst::BinOp { op: o, .. } if *o == op)),
            2,
            "trapping {op:?} must NOT be merged by CsePass"
        );
    }
    assert_eq!(
        count_insts_matching(tf, |i| matches!(
            i,
            Inst::BinOp {
                op: BinOp::FAdd,
                ..
            }
        )),
        2,
        "FAdd(fa, fb) and FAdd(fb, fa) must NOT be merged by CsePass"
    );
}

#[test]
fn test_v2_w7_perf_01_cfg_euler_tour_dominators_match_idom_walk() {
    use utiny_ir::ssa::arena::BlockId;
    use utiny_ir::ssa::verify::SsaCfg;

    fn brute_dom(cfg: &SsaCfg, a: BlockId, b: BlockId) -> bool {
        let (ai, bi) = (a.0 as usize, b.0 as usize);
        if ai >= cfg.reachable.len()
            || bi >= cfg.reachable.len()
            || !cfg.reachable[ai]
            || !cfg.reachable[bi]
        {
            return false;
        }
        let mut cur = b;
        loop {
            if cur == a {
                return true;
            }
            match cfg.idom[cur.0 as usize] {
                Some(p) if p != cur => cur = p,
                _ => return false,
            }
        }
    }

    fn check_all_pairs(func: &utiny_ir::ssa::module::SsaFunction, label: &str) {
        let cfg = SsaCfg::build(func);
        let n = func.blocks.len();
        assert_eq!(cfg.tin.len(), n, "{label}: tin length");
        assert_eq!(cfg.tout.len(), n, "{label}: tout length");
        for a in 0..n {
            for b in 0..n {
                let (ba, bb) = (BlockId(a as u32), BlockId(b as u32));
                let expected = brute_dom(&cfg, ba, bb);
                assert_eq!(
                    cfg.dominates(ba, bb),
                    expected,
                    "{label}: dominates({a}, {b}) mismatch"
                );
                assert_eq!(
                    cfg.strictly_dominates(ba, bb),
                    a != b && expected,
                    "{label}: strictly_dominates({a}, {b}) mismatch"
                );
                if cfg.reachable[a] && cfg.reachable[b] {
                    let euler = cfg.tin[a] <= cfg.tin[b] && cfg.tout[b] <= cfg.tout[a];
                    assert_eq!(euler, expected, "{label}: Euler tour({a}, {b}) mismatch");
                }
            }
        }
        assert!(!cfg.dominates(BlockId(0), BlockId(n as u32 + 5)));
        assert!(!cfg.dominates(BlockId(n as u32 + 5), BlockId(0)));
    }

    // 1. Complex CFG: diamond + nested loop + multi-pred switch + unreachable blocks
    let mut b = SsaModuleBuilder::new("cfg_euler", "x86_64-unknown-linux-gnu");
    let mut f = b.begin_function(
        "complex",
        Linkage::External,
        CallingConv::C,
        vec![("n", SsaTypeTable::I32)],
        SsaTypeTable::I32,
        false,
    );
    let n_val = f.param_value(0);
    let entry = f.new_block("entry");
    f.set_entry(entry);
    let d_then = f.new_block("d_then");
    let d_else = f.new_block("d_else");
    let d_merge = f.new_block("d_merge");
    let sw_b0 = f.new_block("sw0");
    let sw_b1 = f.new_block("sw1");
    let sw_b2 = f.new_block("sw2");
    let sw_def = f.new_block("sw_def");
    let outer_hdr = f.new_block("outer_hdr");
    let inner_hdr = f.new_block("inner_hdr");
    let inner_body = f.new_block("inner_body");
    let outer_latch = f.new_block("outer_latch");
    let exit_bb = f.new_block("exit");
    let dead_a = f.new_block("dead_a");
    let dead_b = f.new_block("dead_b");

    let zero = f.emit(
        entry,
        SsaTypeTable::I32,
        Inst::ConstInt {
            ty: SsaTypeTable::I32,
            value: 0,
        },
    );
    let cmp0 = f.emit(
        entry,
        SsaTypeTable::I1,
        Inst::ICmp {
            pred: ICmpPred::Eq,
            lhs: n_val,
            rhs: zero,
        },
    );
    f.terminate(
        entry,
        Term::CondBr {
            cond: cmp0,
            then_bb: d_then,
            else_bb: d_else,
        },
    );
    f.terminate(d_then, Term::Br(d_merge));
    f.terminate(d_else, Term::Br(d_merge));
    f.terminate(
        d_merge,
        Term::Switch {
            scrutinee: n_val,
            default_bb: sw_def,
            cases: vec![(0, sw_b0), (1, sw_b1), (2, sw_b2), (3, outer_hdr)],
        },
    );
    for bb in [sw_b0, sw_b1, sw_b2, sw_def] {
        f.terminate(bb, Term::Br(outer_hdr));
    }
    let cmp1 = f.emit(
        outer_hdr,
        SsaTypeTable::I1,
        Inst::ICmp {
            pred: ICmpPred::Sgt,
            lhs: n_val,
            rhs: zero,
        },
    );
    f.terminate(
        outer_hdr,
        Term::CondBr {
            cond: cmp1,
            then_bb: inner_hdr,
            else_bb: exit_bb,
        },
    );
    f.terminate(
        inner_hdr,
        Term::CondBr {
            cond: cmp1,
            then_bb: inner_body,
            else_bb: outer_latch,
        },
    );
    f.terminate(inner_body, Term::Br(inner_hdr));
    f.terminate(
        outer_latch,
        Term::CondBr {
            cond: cmp0,
            then_bb: outer_hdr,
            else_bb: exit_bb,
        },
    );
    f.terminate(exit_bb, Term::Ret(Some(n_val)));
    f.terminate(dead_a, Term::Br(dead_b));
    f.terminate(dead_b, Term::Ret(Some(zero)));
    let fid = b.finish_function(f);
    let verified = verify_ssa(b.finish()).expect("complex cfg verifies");
    check_all_pairs(verified.data().functions.get(fid.0).unwrap(), "complex");

    // 2. Deep linear chain (600 blocks) verifying iterative Euler-tour DFS (no stack overflow)
    let mut b2 = SsaModuleBuilder::new("cfg_deep", "x86_64-unknown-linux-gnu");
    let mut f2 = b2.begin_function(
        "deep",
        Linkage::External,
        CallingConv::C,
        vec![],
        SsaTypeTable::VOID,
        false,
    );
    let mut prev = f2.new_block("c0");
    f2.set_entry(prev);
    let chain_len = 600_usize;
    for i in 1..chain_len {
        let next = f2.new_block(format!("c{i}"));
        f2.terminate(prev, Term::Br(next));
        prev = next;
    }
    f2.terminate(prev, Term::Ret(None));
    let fid2 = b2.finish_function(f2);
    let v2 = verify_ssa(b2.finish()).expect("deep chain verifies");
    let func2 = v2.data().functions.get(fid2.0).unwrap();
    let cfg2 = SsaCfg::build(func2);
    assert_eq!(cfg2.tin.len(), chain_len);
    assert_eq!(cfg2.tout.len(), chain_len);
    assert!(cfg2.dominates(BlockId(0), BlockId((chain_len - 1) as u32)));
    assert!(cfg2.strictly_dominates(BlockId(123), BlockId(456)));
    assert!(!cfg2.dominates(BlockId(456), BlockId(123)));
}

// TEST-V2-W8-OPT-01
#[test]
fn test_v2_w8_opt_01_inline_small_internal_leaf_and_guards() {
    use utiny_base::diagnostic::SourceSpan;
    use utiny_ir::ssa::{DebugLoc, DebugSubprogram, InlinePass, ValueKind};

    let i1_ty = SsaTypeTable::I1;
    let i32_ty = SsaTypeTable::I32;

    let mut b = SsaModuleBuilder::new("inline-test", X86_64);

    // Callee 1: single-block internal leaf `add_twice(x) = x + x`
    let add_twice_id = {
        let mut f = b.begin_function(
            "add_twice",
            Linkage::Internal,
            CallingConv::C,
            vec![("x", i32_ty)],
            i32_ty,
            false,
        );
        let x = f.param_value(0);
        let e = f.new_block("entry");
        f.set_entry(e);
        let sum = f.emit(
            e,
            i32_ty,
            Inst::BinOp {
                op: BinOp::Add,
                lhs: x,
                rhs: x,
            },
        );
        f.terminate(e, Term::Ret(Some(sum)));
        b.finish_function(f)
    };

    // Callee 2: 4-block diamond internal leaf `min_i32(a, b)`
    let min_id = {
        let mut f = b.begin_function(
            "min_i32",
            Linkage::Internal,
            CallingConv::C,
            vec![("a", i32_ty), ("b", i32_ty)],
            i32_ty,
            false,
        );
        let a = f.param_value(0);
        let bv = f.param_value(1);
        let e = f.new_block("entry");
        let lt_bb = f.new_block("then");
        let ge_bb = f.new_block("else");
        let merge_bb = f.new_block("merge");
        f.set_entry(e);
        let cond = f.emit(
            e,
            i1_ty,
            Inst::ICmp {
                pred: ICmpPred::Slt,
                lhs: a,
                rhs: bv,
            },
        );
        f.terminate(
            e,
            Term::CondBr {
                cond,
                then_bb: lt_bb,
                else_bb: ge_bb,
            },
        );
        f.terminate(lt_bb, Term::Br(merge_bb));
        f.terminate(ge_bb, Term::Br(merge_bb));
        let res = f.emit(
            merge_bb,
            i32_ty,
            Inst::Phi {
                incoming: vec![(lt_bb, a), (ge_bb, bv)],
            },
        );
        f.terminate(merge_bb, Term::Ret(Some(res)));
        b.finish_function(f)
    };

    // Callee 3: 3-block multi-return internal leaf `max_i32(a, b)`
    let max_id = {
        let mut f = b.begin_function(
            "max_i32",
            Linkage::Internal,
            CallingConv::C,
            vec![("a", i32_ty), ("b", i32_ty)],
            i32_ty,
            false,
        );
        let a = f.param_value(0);
        let bv = f.param_value(1);
        let e = f.new_block("entry");
        let gt_bb = f.new_block("gt");
        let le_bb = f.new_block("le");
        f.set_entry(e);
        let cond = f.emit(
            e,
            i1_ty,
            Inst::ICmp {
                pred: ICmpPred::Sgt,
                lhs: a,
                rhs: bv,
            },
        );
        f.terminate(
            e,
            Term::CondBr {
                cond,
                then_bb: gt_bb,
                else_bb: le_bb,
            },
        );
        f.terminate(gt_bb, Term::Ret(Some(a)));
        f.terminate(le_bb, Term::Ret(Some(bv)));
        b.finish_function(f)
    };

    // Callee 4: DWARF debug location rewrite check
    let callee_dbg_id = {
        let mut f = b.begin_function(
            "dbg_leaf",
            Linkage::Internal,
            CallingConv::C,
            vec![("x", i32_ty)],
            i32_ty,
            false,
        );
        f.set_debug_subprogram(DebugSubprogram {
            name: "dbg_leaf".to_owned(),
            file: "callee.c".to_owned(),
            line: 90,
        });
        let x = f.param_value(0);
        let e = f.new_block("entry");
        f.set_entry(e);
        let c1 = f.emit_with_loc(
            e,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 7,
            },
            Some(SourceSpan {
                file: "callee.c".to_owned(),
                start: 10,
                end: 11,
            }),
            Some(DebugLoc {
                file: "callee.c".to_owned(),
                line: 91,
                column: 5,
            }),
        );
        let sum = f.emit_with_loc(
            e,
            i32_ty,
            Inst::BinOp {
                op: BinOp::Add,
                lhs: x,
                rhs: c1,
            },
            Some(SourceSpan {
                file: "callee.c".to_owned(),
                start: 12,
                end: 17,
            }),
            Some(DebugLoc {
                file: "callee.c".to_owned(),
                line: 92,
                column: 9,
            }),
        );
        f.terminate(e, Term::Ret(Some(sum)));
        b.finish_function(f)
    };

    // Caller A: constant-foldable chain of single + multi-block leaf calls
    {
        let mut f = b.begin_function(
            "caller_const",
            Linkage::External,
            CallingConv::C,
            vec![],
            i32_ty,
            false,
        );
        let e = f.new_block("entry");
        f.set_entry(e);
        let c10 = f.emit(
            e,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 10,
            },
        );
        let c20 = f.emit(
            e,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 20,
            },
        );
        let doubled = f.emit(
            e,
            i32_ty,
            Inst::Call {
                callee: add_twice_id,
                args: vec![c10],
            },
        );
        let mn = f.emit(
            e,
            i32_ty,
            Inst::Call {
                callee: min_id,
                args: vec![doubled, c20],
            },
        );
        let mx = f.emit(
            e,
            i32_ty,
            Inst::Call {
                callee: max_id,
                args: vec![mn, c10],
            },
        );
        f.terminate(e, Term::Ret(Some(mx)));
        b.finish_function(f);
    }

    // Caller B: dynamic multi-return inline with self-loop Phi referencing call_bb
    {
        let mut f = b.begin_function(
            "caller_dyn_selfloop",
            Linkage::External,
            CallingConv::C,
            vec![("a", i32_ty), ("b", i32_ty), ("c", i1_ty)],
            i32_ty,
            false,
        );
        let a = f.param_value(0);
        let bv = f.param_value(1);
        let cond = f.param_value(2);
        let e = f.new_block("entry");
        let loop_bb = f.new_block("loop");
        let exit_bb = f.new_block("exit");
        f.set_entry(e);
        f.terminate(e, Term::Br(loop_bb));
        let phi = f.emit(
            loop_bb,
            i32_ty,
            Inst::Phi {
                incoming: vec![(e, a)],
            },
        );
        let m1 = f.emit(
            loop_bb,
            i32_ty,
            Inst::Call {
                callee: max_id,
                args: vec![phi, bv],
            },
        );
        let m2 = f.emit(
            loop_bb,
            i32_ty,
            Inst::Call {
                callee: min_id,
                args: vec![m1, a],
            },
        );
        let _ = phi;
        f.terminate(
            loop_bb,
            Term::CondBr {
                cond,
                then_bb: loop_bb,
                else_bb: exit_bb,
            },
        );
        f.terminate(exit_bb, Term::Ret(Some(m2)));
        b.finish_function(f);
    }

    // Caller C: DWARF debug_loc rewrite verification
    let caller_loc = DebugLoc {
        file: "caller.c".to_owned(),
        line: 12,
        column: 5,
    };
    let caller_span = SourceSpan {
        file: "caller.c".to_owned(),
        start: 100,
        end: 112,
    };
    {
        let mut f = b.begin_function(
            "caller_dbg",
            Linkage::External,
            CallingConv::C,
            vec![("x", i32_ty)],
            i32_ty,
            false,
        );
        f.set_debug_subprogram(DebugSubprogram {
            name: "caller_dbg".to_owned(),
            file: "caller.c".to_owned(),
            line: 10,
        });
        let x = f.param_value(0);
        let e = f.new_block("entry");
        f.set_entry(e);
        let r = f.emit_with_loc(
            e,
            i32_ty,
            Inst::Call {
                callee: callee_dbg_id,
                args: vec![x],
            },
            Some(caller_span.clone()),
            Some(caller_loc.clone()),
        );
        f.terminate(e, Term::Ret(Some(r)));
        b.finish_function(f);
    }

    // Guard callees
    let ext_id = {
        let mut f = b.begin_function(
            "ext_callee",
            Linkage::External,
            CallingConv::C,
            vec![("x", i32_ty)],
            i32_ty,
            false,
        );
        let x = f.param_value(0);
        let e = f.new_block("entry");
        f.set_entry(e);
        f.terminate(e, Term::Ret(Some(x)));
        b.finish_function(f)
    };
    let variadic_id = {
        let mut f = b.begin_function(
            "var_callee",
            Linkage::Internal,
            CallingConv::C,
            vec![("x", i32_ty)],
            i32_ty,
            true,
        );
        let x = f.param_value(0);
        let e = f.new_block("entry");
        f.set_entry(e);
        f.terminate(e, Term::Ret(Some(x)));
        b.finish_function(f)
    };
    let alloca_id = {
        let mut f = b.begin_function(
            "alloca_callee",
            Linkage::Internal,
            CallingConv::C,
            vec![("x", i32_ty)],
            i32_ty,
            false,
        );
        let x = f.param_value(0);
        let e = f.new_block("entry");
        f.set_entry(e);
        let cnt = f.emit(
            e,
            SsaTypeTable::I64,
            Inst::ConstInt {
                ty: SsaTypeTable::I64,
                value: 2,
            },
        );
        let slot = f.emit(
            e,
            SsaTypeTable::PTR,
            Inst::Alloca {
                ty: i32_ty,
                align: 4,
                count: Some(cnt),
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Store {
                ptr: slot,
                val: x,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        let loaded = f.emit(
            e,
            i32_ty,
            Inst::Load {
                ptr: slot,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(e, Term::Ret(Some(loaded)));
        b.finish_function(f)
    };
    let asm_id = {
        let mut f = b.begin_function(
            "asm_callee",
            Linkage::Internal,
            CallingConv::C,
            vec![("x", i32_ty)],
            i32_ty,
            false,
        );
        let x = f.param_value(0);
        let e = f.new_block("entry");
        f.set_entry(e);
        emit_void(
            &mut f,
            e,
            Inst::InlineAsm(InlineAsmPayload {
                template: "nop".to_owned(),
                constraints: String::new(),
                args: vec![],
                arg_types: vec![],
                arg_elem_types: vec![],
                side_effects: true,
                align_stack: false,
                dialect: AsmDialect::Att,
            }),
        );
        f.terminate(e, Term::Ret(Some(x)));
        b.finish_function(f)
    };
    let sec_id = {
        let mut f = b.begin_function(
            "sec_callee",
            Linkage::Internal,
            CallingConv::C,
            vec![("x", i32_ty)],
            i32_ty,
            false,
        );
        f.set_section(".text.custom");
        let x = f.param_value(0);
        let e = f.new_block("entry");
        f.set_entry(e);
        f.terminate(e, Term::Ret(Some(x)));
        b.finish_function(f)
    };
    let noreturn_id = {
        let mut f = b.begin_function(
            "noreturn_callee",
            Linkage::Internal,
            CallingConv::C,
            vec![],
            SsaTypeTable::VOID,
            false,
        );
        f.set_noreturn(true);
        let e = f.new_block("entry");
        f.set_entry(e);
        f.terminate(e, Term::Unreachable);
        b.finish_function(f)
    };
    let non_leaf_id = {
        let mut f = b.begin_function(
            "non_leaf_callee",
            Linkage::Internal,
            CallingConv::C,
            vec![("x", i32_ty)],
            i32_ty,
            false,
        );
        let x = f.param_value(0);
        let e = f.new_block("entry");
        f.set_entry(e);
        let r = f.emit(
            e,
            i32_ty,
            Inst::Call {
                callee: ext_id,
                args: vec![x],
            },
        );
        f.terminate(e, Term::Ret(Some(r)));
        b.finish_function(f)
    };

    // Guard caller calling every rejected callee
    {
        let mut f = b.begin_function(
            "caller_guards",
            Linkage::External,
            CallingConv::C,
            vec![("x", i32_ty)],
            i32_ty,
            false,
        );
        let x = f.param_value(0);
        let e = f.new_block("entry");
        f.set_entry(e);
        let v1 = f.emit(
            e,
            i32_ty,
            Inst::Call {
                callee: ext_id,
                args: vec![x],
            },
        );
        let v2 = f.emit(
            e,
            i32_ty,
            Inst::Call {
                callee: variadic_id,
                args: vec![v1],
            },
        );
        let v3 = f.emit(
            e,
            i32_ty,
            Inst::Call {
                callee: alloca_id,
                args: vec![v2],
            },
        );
        let v4 = f.emit(
            e,
            i32_ty,
            Inst::Call {
                callee: asm_id,
                args: vec![v3],
            },
        );
        let v5 = f.emit(
            e,
            i32_ty,
            Inst::Call {
                callee: sec_id,
                args: vec![v4],
            },
        );
        let v6 = f.emit(
            e,
            i32_ty,
            Inst::Call {
                callee: non_leaf_id,
                args: vec![v5],
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Call {
                callee: noreturn_id,
                args: vec![],
            },
        );
        f.terminate(e, Term::Ret(Some(v6)));
        b.finish_function(f);
    }

    // Direct recursion guard
    let self_rec_id = {
        let mut f = b.begin_function(
            "self_rec",
            Linkage::Internal,
            CallingConv::C,
            vec![("x", i32_ty)],
            i32_ty,
            false,
        );
        let x = f.param_value(0);
        let e = f.new_block("entry");
        f.set_entry(e);
        let self_id_guess = utiny_ir::ssa::FuncId(12);
        let r = f.emit(
            e,
            i32_ty,
            Inst::Call {
                callee: self_id_guess,
                args: vec![x],
            },
        );
        f.terminate(e, Term::Ret(Some(r)));
        b.finish_function(f)
    };
    let mut unverified = b.finish();
    // Patch self-loop Phi incoming edge in `caller_dyn_selfloop`.
    if let Some(f) = unverified
        .functions_mut()
        .iter_mut()
        .find(|(_, f)| f.name == "caller_dyn_selfloop")
        .map(|(_, f)| f)
    {
        let loop_id = f.blocks.iter().find(|(_, bl)| bl.name == "loop").unwrap().0;
        let m2_val = f.blocks.get(loop_id).unwrap().insts[2].result;
        if let Inst::Phi { incoming } = &mut f.blocks.get_mut(loop_id).unwrap().insts[0].inst {
            incoming.push((utiny_ir::ssa::BlockId(loop_id), m2_val));
        }
    }
    // Ensure direct recursion points to exact `self_rec_id`.
    if let Some(f) = unverified.functions_mut().get_mut(self_rec_id.0) {
        let entry = f.entry.unwrap();
        if let Inst::Call { callee, .. } = &mut f.blocks.get_mut(entry.0).unwrap().insts[0].inst {
            *callee = self_rec_id;
        }
    }

    // Growth-budget guard: callee with 30 insts called 10 times => 8*30=240 <= 256, 2 remain un-inlined.
    let big_id = {
        let mut mb = unverified.into_data();
        let mut f_vals = utiny_ir::ssa::Arena::new();
        let p0 = utiny_ir::ssa::ValueId(f_vals.alloc(utiny_ir::ssa::ValueDef {
            ty: i32_ty,
            kind: ValueKind::Param { index: 0 },
        }));
        let mut blocks = utiny_ir::ssa::Arena::new();
        let mut insts = Vec::new();
        let mut acc = p0;
        let c1 = utiny_ir::ssa::ValueId(f_vals.alloc(utiny_ir::ssa::ValueDef {
            ty: i32_ty,
            kind: ValueKind::Inst {
                block: utiny_ir::ssa::BlockId(0),
                index: 0,
            },
        }));
        insts.push(utiny_ir::ssa::InstNode {
            inst: Inst::ConstInt {
                ty: i32_ty,
                value: 1,
            },
            result: c1,
            result_ty: i32_ty,
            span: None,
            debug_loc: None,
        });
        for i in 1_u32..30 {
            let v = utiny_ir::ssa::ValueId(f_vals.alloc(utiny_ir::ssa::ValueDef {
                ty: i32_ty,
                kind: ValueKind::Inst {
                    block: utiny_ir::ssa::BlockId(0),
                    index: i,
                },
            }));
            insts.push(utiny_ir::ssa::InstNode {
                inst: Inst::BinOp {
                    op: BinOp::Add,
                    lhs: acc,
                    rhs: c1,
                },
                result: v,
                result_ty: i32_ty,
                span: None,
                debug_loc: None,
            });
            acc = v;
        }
        let e = utiny_ir::ssa::BlockId(blocks.alloc(utiny_ir::ssa::SsaBlock {
            name: "entry".to_owned(),
            insts,
            term: Term::Ret(Some(acc)),
        }));
        let id = utiny_ir::ssa::FuncId(mb.functions.alloc(SsaFunction {
            name: "big_leaf".to_owned(),
            linkage: Linkage::Internal,
            calling_conv: CallingConv::C,
            params: vec![utiny_ir::ssa::SsaParam {
                name: "x".to_owned(),
                ty: i32_ty,
                value: p0,
                byval_align: None,
            }],
            ret_ty: i32_ty,
            variadic: false,
            section: None,
            is_declaration: false,
            blocks,
            values: f_vals,
            entry: Some(e),
            span: None,
            debug_subprogram: None,
            is_noreturn: false,
            inline_hint: InlineHint::None,
        }));
        unverified = utiny_ir::ssa::SsaModule::from_data(mb);
        id
    };
    {
        let mut mb = unverified.into_data();
        let mut f_vals = utiny_ir::ssa::Arena::new();
        let p0 = utiny_ir::ssa::ValueId(f_vals.alloc(utiny_ir::ssa::ValueDef {
            ty: i32_ty,
            kind: ValueKind::Param { index: 0 },
        }));
        let mut insts = Vec::new();
        let mut acc = p0;
        for i in 0_u32..10 {
            let v = utiny_ir::ssa::ValueId(f_vals.alloc(utiny_ir::ssa::ValueDef {
                ty: i32_ty,
                kind: ValueKind::Inst {
                    block: utiny_ir::ssa::BlockId(0),
                    index: i,
                },
            }));
            insts.push(utiny_ir::ssa::InstNode {
                inst: Inst::Call {
                    callee: big_id,
                    args: vec![acc],
                },
                result: v,
                result_ty: i32_ty,
                span: None,
                debug_loc: None,
            });
            acc = v;
        }
        let mut blocks = utiny_ir::ssa::Arena::new();
        let e = utiny_ir::ssa::BlockId(blocks.alloc(utiny_ir::ssa::SsaBlock {
            name: "entry".to_owned(),
            insts,
            term: Term::Ret(Some(acc)),
        }));
        mb.functions.alloc(SsaFunction {
            name: "caller_budget".to_owned(),
            linkage: Linkage::External,
            calling_conv: CallingConv::C,
            params: vec![utiny_ir::ssa::SsaParam {
                name: "x".to_owned(),
                ty: i32_ty,
                value: p0,
                byval_align: None,
            }],
            ret_ty: i32_ty,
            variadic: false,
            section: None,
            is_declaration: false,
            blocks,
            values: f_vals,
            entry: Some(e),
            span: None,
            debug_subprogram: None,
            is_noreturn: false,
            inline_hint: InlineHint::None,
        });
        unverified = utiny_ir::ssa::SsaModule::from_data(mb);
    }

    let verified = verify_ssa(unverified).expect("inline test module must verify");

    // 1. Run InlinePass alone and verify direct effects & guards.
    let (inlined, stats) = run_single_pass(InlinePass::default(), verified.clone());
    assert!(stats.changed_passes > 0, "InlinePass must report changes");

    let c_const = find_fn(&inlined, "caller_const");
    assert_eq!(
        count_insts_matching(c_const, |i| matches!(i, Inst::Call { .. })),
        0,
        "all small internal leaf calls in caller_const must be inlined"
    );
    let c_dyn = find_fn(&inlined, "caller_dyn_selfloop");
    assert_eq!(
        count_insts_matching(c_dyn, |i| matches!(i, Inst::Call { .. })),
        0,
        "dynamic calls inside self-loop block must be inlined"
    );
    let c_dbg = find_fn(&inlined, "caller_dbg");
    assert_eq!(
        count_insts_matching(c_dbg, |i| matches!(i, Inst::Call { .. })),
        0,
        "dbg_leaf must be inlined"
    );
    for (_, blk) in c_dbg.blocks.iter() {
        for node in &blk.insts {
            assert_eq!(
                node.debug_loc.as_ref(),
                Some(&caller_loc),
                "inlined instruction must rewrite debug_loc to call-site"
            );
            assert_eq!(
                node.span.as_ref(),
                Some(&caller_span),
                "inlined instruction must rewrite span to call-site"
            );
        }
    }

    let c_guards = find_fn(&inlined, "caller_guards");
    assert_eq!(
        count_insts_matching(c_guards, |i| matches!(i, Inst::Call { .. })),
        7,
        "none of the guarded callees may be inlined"
    );
    let self_rec = find_fn(&inlined, "self_rec");
    assert_eq!(
        count_insts_matching(self_rec, |i| matches!(i, Inst::Call { .. })),
        1,
        "direct recursion must NOT be inlined"
    );
    let c_budget = find_fn(&inlined, "caller_budget");
    assert_eq!(
        count_insts_matching(c_budget, |i| matches!(i, Inst::Call { .. })),
        2,
        "growth budget (256 insts) must allow 8x30=240 and keep 2 calls un-inlined"
    );

    // 2. Full O2 pipeline folds inlined constant calls to ConstInt(20).
    let o2 = optimize_ssa(verified, 2).expect("O2 optimize_ssa must verify");
    let o2_const = find_fn(&o2, "caller_const");
    assert_eq!(
        count_insts_matching(o2_const, |i| matches!(i, Inst::Call { .. })),
        0
    );
    let ret_val = o2_const
        .blocks
        .iter()
        .find_map(|(_, bl)| match bl.term {
            Term::Ret(Some(v)) => Some(v),
            _ => None,
        })
        .expect("caller_const must have Ret(Some)");
    assert!(
        is_const_int(o2_const, ret_val, 20),
        "inlined add_twice/min/max on constants must fold to 20, got IR:\n{o2}"
    );
    let (o2_final, _) = run_single_pass(SimplifyCfgPass, o2);
    let o2_final_const = find_fn(&o2_final, "caller_const");
    assert_eq!(
        o2_final_const.blocks.len(),
        1,
        "folded caller_const must simplify to 1 block, got:\n{o2_final}"
    );
    assert_eq!(
        ret_inst(o2_final_const),
        &Inst::ConstInt {
            ty: i32_ty,
            value: 20,
        },
        "inlined add_twice/min/max on constants must fold to 20"
    );
}

// TEST-V2-W8-OPT-02
#[test]
fn test_v2_w8_opt_02_licm_hoists_pure_loop_invariants_and_guards() {
    use utiny_ir::ssa::{BlockId, FpCastOp, GepIndex, LicmPass, SsaType};

    let i1_ty = SsaTypeTable::I1;
    let i32_ty = SsaTypeTable::I32;
    let i64_ty = SsaTypeTable::I64;
    let f64_ty = SsaTypeTable::F64;
    let ptr_ty = SsaTypeTable::PTR;

    let mut b = SsaModuleBuilder::new("licm-test", X86_64);
    let arr_ty = b.intern_type(SsaType::Array {
        elem: i32_ty,
        len: 4,
    });
    let ext_fn = b.declare_function("side_effect", CallingConv::C, vec![i32_ty], i32_ty, false);

    // 1. Existing Term::Br preheader with pure invariant ops
    {
        let mut f = b.begin_function(
            "br_preheader",
            Linkage::External,
            CallingConv::C,
            vec![("a", i32_ty), ("b", i32_ty), ("p", ptr_ty), ("c", i1_ty)],
            i32_ty,
            false,
        );
        let a = f.param_value(0);
        let bv = f.param_value(1);
        let p = f.param_value(2);
        let c = f.param_value(3);
        let pre = f.new_block("preheader");
        let hdr = f.new_block("header");
        let exit = f.new_block("exit");
        f.set_entry(pre);
        f.terminate(pre, Term::Br(hdr));
        let inv_add = f.emit(
            hdr,
            i32_ty,
            Inst::BinOp {
                op: BinOp::Add,
                lhs: a,
                rhs: bv,
            },
        );
        let inv_mul = f.emit(
            hdr,
            i32_ty,
            Inst::BinOp {
                op: BinOp::Mul,
                lhs: inv_add,
                rhs: bv,
            },
        );
        let inv_and = f.emit(
            hdr,
            i32_ty,
            Inst::BinOp {
                op: BinOp::And,
                lhs: inv_mul,
                rhs: a,
            },
        );
        let inv_cmp = f.emit(
            hdr,
            i1_ty,
            Inst::ICmp {
                pred: ICmpPred::Slt,
                lhs: inv_and,
                rhs: bv,
            },
        );
        let inv_zext = f.emit(
            hdr,
            i64_ty,
            Inst::ZExt {
                val: inv_cmp,
                to: i64_ty,
            },
        );
        let _inv_gep = f.emit(
            hdr,
            ptr_ty,
            Inst::Gep {
                base: p,
                base_ty: arr_ty,
                indices: vec![GepIndex::Elem(inv_zext)],
            },
        );
        f.terminate(
            hdr,
            Term::CondBr {
                cond: c,
                then_bb: hdr,
                else_bb: exit,
            },
        );
        f.terminate(exit, Term::Ret(Some(inv_and)));
        b.finish_function(f);
    }

    // 2. Lazily created preheader from CondBr outside pred + header Phi update
    {
        let mut f = b.begin_function(
            "lazy_preheader",
            Linkage::External,
            CallingConv::C,
            vec![("a", i32_ty), ("b", i32_ty), ("c", i1_ty)],
            i32_ty,
            false,
        );
        let a = f.param_value(0);
        let bv = f.param_value(1);
        let c = f.param_value(2);
        let entry = f.new_block("entry");
        let hdr = f.new_block("hdr");
        let latch = f.new_block("latch");
        let exit = f.new_block("exit");
        f.set_entry(entry);
        f.terminate(
            entry,
            Term::CondBr {
                cond: c,
                then_bb: hdr,
                else_bb: exit,
            },
        );
        let phi = f.emit(
            hdr,
            i32_ty,
            Inst::Phi {
                incoming: vec![(entry, a), (latch, a)],
            },
        );
        let inv = f.emit(
            hdr,
            i32_ty,
            Inst::BinOp {
                op: BinOp::Add,
                lhs: a,
                rhs: bv,
            },
        );
        let step = f.emit(
            hdr,
            i32_ty,
            Inst::BinOp {
                op: BinOp::Add,
                lhs: phi,
                rhs: inv,
            },
        );
        f.terminate(
            hdr,
            Term::CondBr {
                cond: c,
                then_bb: latch,
                else_bb: exit,
            },
        );
        f.terminate(latch, Term::Br(hdr));
        let ret_phi = f.emit(
            exit,
            i32_ty,
            Inst::Phi {
                incoming: vec![(entry, a), (hdr, step)],
            },
        );
        f.terminate(exit, Term::Ret(Some(ret_phi)));
        b.finish_function(f);
    }

    // 3. Nested loop invariant hoisting across rounds
    {
        let mut f = b.begin_function(
            "nested_loops",
            Linkage::External,
            CallingConv::C,
            vec![("a", i32_ty), ("b", i32_ty), ("c", i1_ty)],
            i32_ty,
            false,
        );
        let a = f.param_value(0);
        let bv = f.param_value(1);
        let c = f.param_value(2);
        let pre = f.new_block("outer_pre");
        let outer_hdr = f.new_block("outer_hdr");
        let inner_pre = f.new_block("inner_pre");
        let inner_hdr = f.new_block("inner_hdr");
        let outer_latch = f.new_block("outer_latch");
        let exit = f.new_block("exit");
        f.set_entry(pre);
        f.terminate(pre, Term::Br(outer_hdr));
        f.terminate(
            outer_hdr,
            Term::CondBr {
                cond: c,
                then_bb: inner_pre,
                else_bb: exit,
            },
        );
        f.terminate(inner_pre, Term::Br(inner_hdr));
        let inv = f.emit(
            inner_hdr,
            i32_ty,
            Inst::BinOp {
                op: BinOp::Mul,
                lhs: a,
                rhs: bv,
            },
        );
        f.terminate(
            inner_hdr,
            Term::CondBr {
                cond: c,
                then_bb: inner_hdr,
                else_bb: outer_latch,
            },
        );
        f.terminate(
            outer_latch,
            Term::CondBr {
                cond: c,
                then_bb: outer_hdr,
                else_bb: exit,
            },
        );
        let ret_phi = f.emit(
            exit,
            i32_ty,
            Inst::Phi {
                incoming: vec![(outer_hdr, a), (outer_latch, inv)],
            },
        );
        f.terminate(exit, Term::Ret(Some(ret_phi)));
        b.finish_function(f);
    }

    // 4. Guards: side-effecting & trapping ops + Alloca + Phi must NOT hoist
    {
        let mut f = b.begin_function(
            "guards",
            Linkage::External,
            CallingConv::C,
            vec![
                ("a", i32_ty),
                ("b", i32_ty),
                ("fx", f64_ty),
                ("fy", f64_ty),
                ("p", ptr_ty),
                ("c", i1_ty),
            ],
            i32_ty,
            false,
        );
        let a = f.param_value(0);
        let bv = f.param_value(1);
        let fx = f.param_value(2);
        let fy = f.param_value(3);
        let p = f.param_value(4);
        let c = f.param_value(5);
        let pre = f.new_block("pre");
        let hdr = f.new_block("hdr");
        let exit = f.new_block("exit");
        f.set_entry(pre);
        f.terminate(pre, Term::Br(hdr));
        let phi = f.emit(
            hdr,
            i32_ty,
            Inst::Phi {
                incoming: vec![(pre, a), (hdr, a)],
            },
        );
        let _al = f.alloca(hdr, i32_ty, 4);
        let _ld = f.emit(
            hdr,
            i32_ty,
            Inst::Load {
                ptr: p,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        emit_void(
            &mut f,
            hdr,
            Inst::Store {
                ptr: p,
                val: a,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        let _call = f.emit(
            hdr,
            i32_ty,
            Inst::Call {
                callee: ext_fn,
                args: vec![a],
            },
        );
        for op in [BinOp::SDiv, BinOp::UDiv, BinOp::SRem, BinOp::URem] {
            let _ = f.emit(
                hdr,
                i32_ty,
                Inst::BinOp {
                    op,
                    lhs: a,
                    rhs: bv,
                },
            );
        }
        for op in [BinOp::FDiv, BinOp::FRem] {
            let _ = f.emit(
                hdr,
                f64_ty,
                Inst::BinOp {
                    op,
                    lhs: fx,
                    rhs: fy,
                },
            );
        }
        let _ = f.emit(
            hdr,
            i32_ty,
            Inst::FpCast {
                op: FpCastOp::FpToSI,
                val: fx,
                to: i32_ty,
            },
        );
        let _ = f.emit(
            hdr,
            i32_ty,
            Inst::FpCast {
                op: FpCastOp::FpToUI,
                val: fx,
                to: i32_ty,
            },
        );
        emit_void(
            &mut f,
            hdr,
            Inst::InlineAsm(InlineAsmPayload {
                template: "nop".to_owned(),
                constraints: String::new(),
                args: vec![],
                arg_types: vec![],
                arg_elem_types: vec![],
                side_effects: false,
                align_stack: false,
                dialect: AsmDialect::Att,
            }),
        );
        f.terminate(
            hdr,
            Term::CondBr {
                cond: c,
                then_bb: hdr,
                else_bb: exit,
            },
        );
        f.terminate(exit, Term::Ret(Some(phi)));
        b.finish_function(f);
    }

    // 5. CallBr outside pred must NOT be rewritten
    {
        let mut f = b.begin_function(
            "callbr_guard",
            Linkage::External,
            CallingConv::C,
            vec![("a", i32_ty), ("b", i32_ty), ("c", i1_ty)],
            i32_ty,
            false,
        );
        let a = f.param_value(0);
        let bv = f.param_value(1);
        let c = f.param_value(2);
        let entry = f.new_block("entry");
        let hdr = f.new_block("hdr");
        let exit = f.new_block("exit");
        f.set_entry(entry);
        let cb_res = f.alloc_value(
            i32_ty,
            utiny_ir::ssa::ValueKind::CallBrResult { block: entry },
        );
        f.terminate(
            entry,
            Term::CallBr {
                asm: InlineAsmPayload {
                    template: "nop".to_owned(),
                    constraints: "=r".to_owned(),
                    args: vec![],
                    arg_types: vec![],
                    arg_elem_types: vec![],
                    side_effects: true,
                    align_stack: false,
                    dialect: AsmDialect::Att,
                },
                ret_ty: i32_ty,
                result: cb_res,
                normal: hdr,
                indirect: vec![exit],
            },
        );
        let inv = f.emit(
            hdr,
            i32_ty,
            Inst::BinOp {
                op: BinOp::Add,
                lhs: a,
                rhs: bv,
            },
        );
        f.terminate(
            hdr,
            Term::CondBr {
                cond: c,
                then_bb: hdr,
                else_bb: exit,
            },
        );
        f.terminate(exit, Term::Ret(Some(a)));
        let _ = inv;
        b.finish_function(f);
    }

    let verified = verify_ssa(b.finish()).expect("licm test module verifies");
    let (opt, stats) = run_single_pass(LicmPass, verified);
    assert!(stats.changed_passes > 0, "LicmPass must hoist invariants");

    // 1. Existing preheader received all 6 pure invariants
    let br_fn = find_fn(&opt, "br_preheader");
    let pre_blk = br_fn
        .blocks
        .iter()
        .find(|(_, bl)| bl.name == "preheader")
        .unwrap()
        .1;
    let hdr_blk = br_fn
        .blocks
        .iter()
        .find(|(_, bl)| bl.name == "header")
        .unwrap()
        .1;
    assert_eq!(
        pre_blk.insts.len(),
        6,
        "all 6 pure ops must hoist to preheader"
    );
    assert_eq!(
        hdr_blk.insts.len(),
        0,
        "loop header must be empty after LICM"
    );

    // 2. Lazy preheader created cleanly & Phi incoming updated
    let lazy_fn = find_fn(&opt, "lazy_preheader");
    let entry_blk = lazy_fn
        .blocks
        .iter()
        .find(|(_, bl)| bl.name == "entry")
        .unwrap()
        .1;
    let ph_id = match entry_blk.term {
        Term::CondBr { then_bb, .. } => then_bb,
        ref other => panic!("expected CondBr in entry, got {other:?}"),
    };
    let (hdr_id, lazy_hdr) = lazy_fn
        .blocks
        .iter()
        .find(|(_, bl)| bl.name == "hdr")
        .unwrap();
    assert_ne!(
        ph_id,
        BlockId(hdr_id),
        "entry must branch to lazily created preheader"
    );
    let ph_blk = lazy_fn.blocks.get(ph_id.0).unwrap();
    assert_eq!(ph_blk.term, Term::Br(BlockId(hdr_id)));
    assert_eq!(
        ph_blk.insts.len(),
        1,
        "invariant add must hoist into lazy preheader"
    );
    if let Inst::Phi { incoming } = &lazy_hdr.insts[0].inst {
        assert!(
            incoming.iter().any(|(bb, _)| *bb == ph_id),
            "header Phi must reference new preheader"
        );
    } else {
        panic!("expected header Phi at index 0");
    }

    // 3. Nested loop invariant hoisted all the way to outer_pre
    let nested_fn = find_fn(&opt, "nested_loops");
    let outer_pre = nested_fn
        .blocks
        .iter()
        .find(|(_, bl)| bl.name == "outer_pre")
        .unwrap()
        .1;
    let inner_hdr = nested_fn
        .blocks
        .iter()
        .find(|(_, bl)| bl.name == "inner_hdr")
        .unwrap()
        .1;
    assert_eq!(
        outer_pre.insts.len(),
        1,
        "invariant must hoist out of nested loops to outer_pre"
    );
    assert_eq!(inner_hdr.insts.len(), 0);

    // 4. Guard ops all stay in loop header
    let guard_fn = find_fn(&opt, "guards");
    let guard_pre = guard_fn
        .blocks
        .iter()
        .find(|(_, bl)| bl.name == "pre")
        .unwrap()
        .1;
    assert_eq!(
        guard_pre.insts.len(),
        0,
        "NO guarded/side-effecting/trapping ops may hoist into preheader"
    );

    // 5. CallBr pred untouched
    let cb_fn = find_fn(&opt, "callbr_guard");
    let cb_entry = cb_fn
        .blocks
        .iter()
        .find(|(_, bl)| bl.name == "entry")
        .unwrap()
        .1;
    let cb_hdr_id = cb_fn
        .blocks
        .iter()
        .find(|(_, bl)| bl.name == "hdr")
        .unwrap()
        .0;
    assert!(
        matches!(cb_entry.term, Term::CallBr { normal, .. } if normal == BlockId(cb_hdr_id)),
        "CallBr outside pred must NOT be rewritten"
    );
}

// TEST-V2-W8-OPT-03
#[test]
fn test_v2_w8_opt_03_cse_gvn_ordered_icmp_trivial_phi_and_const_vn() {
    use utiny_ir::ssa::{CsePass, GlobalData, GlobalInit, SymbolRef};

    let i1_ty = SsaTypeTable::I1;
    let i32_ty = SsaTypeTable::I32;
    let f64_ty = SsaTypeTable::F64;
    let ptr_ty = SsaTypeTable::PTR;

    let mut b = SsaModuleBuilder::new("cse-gvn-test", X86_64);
    let g_id = b.add_global(GlobalData {
        name: "g_sym".to_owned(),
        ty: i32_ty,
        linkage: Linkage::External,
        is_const: false,
        align: 4,
        section: None,
        init: GlobalInit::Int {
            ty: i32_ty,
            value: 1,
        },
        span: None,
    });

    // 1. Ordered ICmp canonicalization (4 pairs merged; non-equivalent pair preserved)
    {
        let mut f = b.begin_function(
            "ordered_icmp",
            Linkage::External,
            CallingConv::C,
            vec![("a", i32_ty), ("b", i32_ty)],
            i32_ty,
            false,
        );
        let a = f.param_value(0);
        let bv = f.param_value(1);
        let e = f.new_block("entry");
        f.set_entry(e);
        let pairs = [
            (ICmpPred::Sgt, ICmpPred::Slt),
            (ICmpPred::Sge, ICmpPred::Sle),
            (ICmpPred::Ugt, ICmpPred::Ult),
            (ICmpPred::Uge, ICmpPred::Ule),
        ];
        let mut acc = f.emit(
            e,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 0,
            },
        );
        for (p1, p2) in pairs {
            let c1 = f.emit(
                e,
                i1_ty,
                Inst::ICmp {
                    pred: p1,
                    lhs: a,
                    rhs: bv,
                },
            );
            let c2 = f.emit(
                e,
                i1_ty,
                Inst::ICmp {
                    pred: p2,
                    lhs: bv,
                    rhs: a,
                },
            );
            let z1 = f.emit(
                e,
                i32_ty,
                Inst::ZExt {
                    val: c1,
                    to: i32_ty,
                },
            );
            let z2 = f.emit(
                e,
                i32_ty,
                Inst::ZExt {
                    val: c2,
                    to: i32_ty,
                },
            );
            let s = f.emit(
                e,
                i32_ty,
                Inst::BinOp {
                    op: BinOp::Add,
                    lhs: z1,
                    rhs: z2,
                },
            );
            acc = f.emit(
                e,
                i32_ty,
                Inst::BinOp {
                    op: BinOp::Add,
                    lhs: acc,
                    rhs: s,
                },
            );
        }
        // Distinct ordered compare: Slt(a, b) vs Slt(b, a) must NOT merge
        let d1 = f.emit(
            e,
            i1_ty,
            Inst::ICmp {
                pred: ICmpPred::Slt,
                lhs: a,
                rhs: bv,
            },
        );
        let zd1 = f.emit(
            e,
            i32_ty,
            Inst::ZExt {
                val: d1,
                to: i32_ty,
            },
        );
        acc = f.emit(
            e,
            i32_ty,
            Inst::BinOp {
                op: BinOp::Add,
                lhs: acc,
                rhs: zd1,
            },
        );
        f.terminate(e, Term::Ret(Some(acc)));
        b.finish_function(f);
    }

    // 2. Trivial Phi folding (diamond & self-loop) + trivial Select(cond, x, x)
    {
        let mut f = b.begin_function(
            "trivial_phi_and_select",
            Linkage::External,
            CallingConv::C,
            vec![("c", i1_ty), ("x", i32_ty)],
            i32_ty,
            false,
        );
        let c = f.param_value(0);
        let x = f.param_value(1);
        let e = f.new_block("entry");
        let l = f.new_block("left");
        let r = f.new_block("right");
        let merge = f.new_block("merge");
        let hdr = f.new_block("hdr");
        let exit = f.new_block("exit");
        f.set_entry(e);
        let sel = f.emit(
            e,
            i32_ty,
            Inst::Select {
                cond: c,
                then_val: x,
                else_val: x,
            },
        );
        f.terminate(
            e,
            Term::CondBr {
                cond: c,
                then_bb: l,
                else_bb: r,
            },
        );
        f.terminate(l, Term::Br(merge));
        f.terminate(r, Term::Br(merge));
        let diamond_phi = f.emit(
            merge,
            i32_ty,
            Inst::Phi {
                incoming: vec![(l, x), (r, x)],
            },
        );
        f.terminate(merge, Term::Br(hdr));
        // Reserve a self-referential loop Phi using raw builder emit + patch
        let self_phi = f.emit(
            hdr,
            i32_ty,
            Inst::Phi {
                incoming: vec![(merge, diamond_phi)],
            },
        );
        f.terminate(
            hdr,
            Term::CondBr {
                cond: c,
                then_bb: hdr,
                else_bb: exit,
            },
        );
        let sum = f.emit(
            exit,
            i32_ty,
            Inst::BinOp {
                op: BinOp::Add,
                lhs: self_phi,
                rhs: sel,
            },
        );
        f.terminate(exit, Term::Ret(Some(sum)));
        let fid = b.finish_function(f);
        let _ = (fid, self_phi);
    }

    // 3. Constant value numbering + signed zero separation (-0.0 vs +0.0)
    {
        let mut f = b.begin_function(
            "const_vn",
            Linkage::External,
            CallingConv::C,
            vec![("c", i1_ty)],
            f64_ty,
            false,
        );
        let c = f.param_value(0);
        let e = f.new_block("entry");
        let d = f.new_block("dom");
        f.set_entry(e);
        let _ci1 = f.emit(
            e,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 42,
            },
        );
        let _cn1 = f.emit(e, ptr_ty, Inst::ConstNull);
        let _ca1 = f.emit(
            e,
            ptr_ty,
            Inst::ConstAddr {
                sym: SymbolRef::Global(g_id),
            },
        );
        let _cf1 = f.emit(
            e,
            f64_ty,
            Inst::ConstFloat {
                ty: f64_ty,
                bits: 1.5_f64.to_bits() as u128,
            },
        );
        let _pos0 = f.emit(
            e,
            f64_ty,
            Inst::ConstFloat {
                ty: f64_ty,
                bits: (0.0_f64).to_bits() as u128,
            },
        );
        let _neg0 = f.emit(
            e,
            f64_ty,
            Inst::ConstFloat {
                ty: f64_ty,
                bits: (-0.0_f64).to_bits() as u128,
            },
        );
        f.terminate(e, Term::Br(d));
        let ci2 = f.emit(
            d,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 42,
            },
        );
        let cn2 = f.emit(d, ptr_ty, Inst::ConstNull);
        let ca2 = f.emit(
            d,
            ptr_ty,
            Inst::ConstAddr {
                sym: SymbolRef::Global(g_id),
            },
        );
        let cf2 = f.emit(
            d,
            f64_ty,
            Inst::ConstFloat {
                ty: f64_ty,
                bits: 1.5_f64.to_bits() as u128,
            },
        );
        let _ = (c, ci2, cn2, ca2);
        let fsum1 = f.emit(
            d,
            f64_ty,
            Inst::BinOp {
                op: BinOp::FAdd,
                lhs: _pos0,
                rhs: _neg0,
            },
        );
        let fsum2 = f.emit(
            d,
            f64_ty,
            Inst::BinOp {
                op: BinOp::FAdd,
                lhs: fsum1,
                rhs: _cf1,
            },
        );
        let fsum3 = f.emit(
            d,
            f64_ty,
            Inst::BinOp {
                op: BinOp::FAdd,
                lhs: fsum2,
                rhs: cf2,
            },
        );
        let eq_ptr1 = f.emit(
            d,
            i1_ty,
            Inst::ICmp {
                pred: ICmpPred::Eq,
                lhs: _cn1,
                rhs: _ca1,
            },
        );
        let eq_ptr2 = f.emit(
            d,
            i1_ty,
            Inst::ICmp {
                pred: ICmpPred::Eq,
                lhs: cn2,
                rhs: ca2,
            },
        );
        let use_ci = f.emit(
            d,
            i32_ty,
            Inst::BinOp {
                op: BinOp::Add,
                lhs: _ci1,
                rhs: ci2,
            },
        );
        let z1 = f.emit(
            d,
            i32_ty,
            Inst::ZExt {
                val: eq_ptr1,
                to: i32_ty,
            },
        );
        let z2 = f.emit(
            d,
            i32_ty,
            Inst::ZExt {
                val: eq_ptr2,
                to: i32_ty,
            },
        );
        let zs = f.emit(
            d,
            i32_ty,
            Inst::BinOp {
                op: BinOp::Add,
                lhs: z1,
                rhs: z2,
            },
        );
        let all_i = f.emit(
            d,
            i32_ty,
            Inst::BinOp {
                op: BinOp::Add,
                lhs: use_ci,
                rhs: zs,
            },
        );
        let all_f = f.emit(
            d,
            f64_ty,
            Inst::FpCast {
                op: utiny_ir::ssa::FpCastOp::SIToFp,
                val: all_i,
                to: f64_ty,
            },
        );
        let ret_val = f.emit(
            d,
            f64_ty,
            Inst::BinOp {
                op: BinOp::FAdd,
                lhs: fsum3,
                rhs: all_f,
            },
        );
        let _ = c;
        f.terminate(d, Term::Ret(Some(ret_val)));
        b.finish_function(f);
    }

    // Patch self-loop Phi incoming edge in `trivial_phi_and_select` and `caller_dyn_selfloop` style.
    let mut unverified = b.finish();
    if let Some(f) = unverified
        .functions_mut()
        .iter_mut()
        .find(|(_, f)| f.name == "trivial_phi_and_select")
        .map(|(_, f)| f)
    {
        let hdr_id = f.blocks.iter().find(|(_, bl)| bl.name == "hdr").unwrap().0;
        let phi_res = f.blocks.get(hdr_id).unwrap().insts[0].result;
        if let Inst::Phi { incoming } = &mut f.blocks.get_mut(hdr_id).unwrap().insts[0].inst {
            incoming.push((utiny_ir::ssa::BlockId(hdr_id), phi_res));
        }
    }

    let verified = verify_ssa(unverified).expect("cse gvn test module verifies");
    let (after_cse, stats) = run_single_pass(CsePass, verified);
    assert!(stats.changed_passes > 0, "CsePass must fold GVN cases");
    let (after_dce, _) = run_single_pass(DcePass, after_cse);

    // 1. Ordered ICmp canonicalization: 4 canonical pairs + 1 distinct Slt(a, b) => 5 total
    let oi = find_fn(&after_dce, "ordered_icmp");
    assert_eq!(
        count_insts_matching(oi, |i| matches!(i, Inst::ICmp { .. })),
        5,
        "4 ordered ICmp pairs must canonicalize and merge, leaving 5 ICmps"
    );

    // 2. Trivial Phi (diamond & self-loop) and trivial Select folded away
    let tp = find_fn(&after_dce, "trivial_phi_and_select");
    assert_eq!(
        count_insts_matching(tp, |i| matches!(i, Inst::Phi { .. })),
        0,
        "diamond and self-loop trivial Phis must fold away"
    );
    assert_eq!(
        count_insts_matching(tp, |i| matches!(i, Inst::Select { .. })),
        0,
        "trivial Select(c, x, x) must fold away"
    );

    // 3. Constant value numbering (duplicates merged, -0.0 vs +0.0 preserved)
    let cvn = find_fn(&after_dce, "const_vn");
    assert_eq!(
        count_insts_matching(cvn, |i| matches!(i, Inst::ConstInt { value: 42, .. })),
        1,
        "duplicate ConstInt(42) must merge across dominated blocks"
    );
    assert_eq!(
        count_insts_matching(cvn, |i| matches!(i, Inst::ConstNull)),
        1,
        "duplicate ConstNull must merge across dominated blocks"
    );
    assert_eq!(
        count_insts_matching(cvn, |i| matches!(i, Inst::ConstAddr { .. })),
        1,
        "duplicate ConstAddr must merge across dominated blocks"
    );
    assert_eq!(
        count_insts_matching(
            cvn,
            |i| matches!(i, Inst::ConstFloat { bits, .. } if *bits == 1.5_f64.to_bits() as u128)
        ),
        1,
        "duplicate ConstFloat(1.5) must merge across dominated blocks"
    );
    assert_eq!(
        count_insts_matching(
            cvn,
            |i| matches!(i, Inst::ConstFloat { bits, .. } if *bits == (0.0_f64).to_bits() as u128 || *bits == (-0.0_f64).to_bits() as u128)
        ),
        2,
        "+0.0 and -0.0 ConstFloat must NEVER be conflated"
    );
}

// TEST-V2-W9-9B-03
#[test]
fn test_v2_w9_9b_03_inline_cross_round_cumulative_budget_and_reset() {
    let i32_ty = SsaTypeTable::I32;
    let mut b = SsaModuleBuilder::new("inline-budget-rounds", X86_64);

    let mut leaf = b.begin_function(
        "tiny_leaf",
        Linkage::Internal,
        CallingConv::C,
        vec![("x", i32_ty)],
        i32_ty,
        false,
    );
    let lb = leaf.new_block("entry");
    leaf.set_entry(lb);
    let lp = leaf.param_value(0);
    let lone = leaf.emit(
        lb,
        i32_ty,
        Inst::ConstInt {
            ty: i32_ty,
            value: 1,
        },
    );
    let lsum = leaf.emit(
        lb,
        i32_ty,
        Inst::BinOp {
            op: BinOp::Add,
            lhs: lp,
            rhs: lone,
        },
    );
    leaf.terminate(lb, Term::Ret(Some(lsum)));
    let leaf_id = b.finish_function(leaf);

    let mut caller = b.begin_function(
        "caller_25",
        Linkage::External,
        CallingConv::C,
        vec![("x", i32_ty)],
        i32_ty,
        false,
    );
    let cb = caller.new_block("entry");
    caller.set_entry(cb);
    let mut acc = caller.param_value(0);
    for _ in 0..25 {
        acc = caller.emit(
            cb,
            i32_ty,
            Inst::Call {
                callee: leaf_id,
                args: vec![acc],
            },
        );
    }
    caller.terminate(cb, Term::Ret(Some(acc)));
    b.finish_function(caller);

    let verified = verify_ssa(b.finish()).expect("module must verify");
    let pm = PassManager::for_opt_level(2);

    // First run across max_rounds = 4 must cap total inlines at MAX_INLINES_PER_CALLER = 16.
    let (out1, _stats1) = pm.run(verified.clone()).expect("first run must verify");
    let c1 = find_fn(&out1, "caller_25");
    assert_eq!(
        count_insts_matching(c1, |i| matches!(i, Inst::Call { .. })),
        9,
        "cumulative cross-round inline budget (16) must leave 9 of 25 calls un-inlined"
    );

    // Second run on a fresh clone must reset budget state and again inline 16 calls.
    let (out2, _stats2) = pm.run(verified).expect("second run must verify");
    let c2 = find_fn(&out2, "caller_25");
    assert_eq!(
        count_insts_matching(c2, |i| matches!(i, Inst::Call { .. })),
        9,
        "PassManager::run must reset InlinePass budget so second run also leaves 9 calls"
    );
}

// TEST-V2-W9-9B-02
#[test]
fn test_v2_w9_9b_02_inline_hint_serde_linker_text_and_pass() {
    use utiny_ir::ssa::InlinePass;

    // 1. Merge precedence: NoInline beats AlwaysInline and None; AlwaysInline beats None.
    assert_eq!(InlineHint::None.merge(InlineHint::None), InlineHint::None);
    assert_eq!(
        InlineHint::None.merge(InlineHint::AlwaysInline),
        InlineHint::AlwaysInline
    );
    assert_eq!(
        InlineHint::AlwaysInline.merge(InlineHint::None),
        InlineHint::AlwaysInline
    );
    assert_eq!(
        InlineHint::AlwaysInline.merge(InlineHint::NoInline),
        InlineHint::NoInline
    );
    assert_eq!(
        InlineHint::NoInline.merge(InlineHint::AlwaysInline),
        InlineHint::NoInline
    );

    // 2. Build module with NoInline and AlwaysInline internal leaves.
    let i32_ty = SsaTypeTable::I32;
    let mut b = SsaModuleBuilder::new("inline-hint-unit", X86_64);

    let mut no_inl = b.begin_function(
        "no_inl",
        Linkage::Internal,
        CallingConv::C,
        vec![("x", i32_ty)],
        i32_ty,
        false,
    );
    no_inl.set_inline_hint(InlineHint::NoInline);
    let nb = no_inl.new_block("entry");
    no_inl.set_entry(nb);
    let np = no_inl.param_value(0);
    no_inl.terminate(nb, Term::Ret(Some(np)));
    let no_inl_id = b.finish_function(no_inl);

    let mut alw_inl = b.begin_function(
        "alw_inl",
        Linkage::Internal,
        CallingConv::C,
        vec![("x", i32_ty)],
        i32_ty,
        false,
    );
    alw_inl.set_inline_hint(InlineHint::AlwaysInline);
    let ab = alw_inl.new_block("entry");
    alw_inl.set_entry(ab);
    let ap = alw_inl.param_value(0);
    alw_inl.terminate(ab, Term::Ret(Some(ap)));
    let alw_inl_id = b.finish_function(alw_inl);

    let mut caller = b.begin_function(
        "caller",
        Linkage::External,
        CallingConv::C,
        vec![("x", i32_ty)],
        i32_ty,
        false,
    );
    let cb = caller.new_block("entry");
    caller.set_entry(cb);
    let cp = caller.param_value(0);
    let c_no = caller.emit(
        cb,
        i32_ty,
        Inst::Call {
            callee: no_inl_id,
            args: vec![cp],
        },
    );
    let c_alw = caller.emit(
        cb,
        i32_ty,
        Inst::Call {
            callee: alw_inl_id,
            args: vec![c_no],
        },
    );
    caller.terminate(cb, Term::Ret(Some(c_alw)));
    b.finish_function(caller);

    let verified = verify_ssa(b.finish()).expect("module must verify");
    let dumped = verified.to_string();
    assert!(
        dumped.contains("func @no_inl") && dumped.contains(" noinline {"),
        "text dump must include `noinline` suffix:\n{dumped}"
    );
    assert!(
        dumped.contains("func @alw_inl") && dumped.contains(" alwaysinline {"),
        "text dump must include `alwaysinline` suffix:\n{dumped}"
    );

    // 3. InlinePass must refuse NoInline leaf and inline AlwaysInline leaf.
    let (after_inl, _) = run_single_pass(InlinePass::new(), verified.clone());
    let caller_fn = find_fn(&after_inl, "caller");
    let remaining_calls: Vec<_> = caller_fn
        .blocks
        .iter()
        .flat_map(|(_, blk)| blk.insts.iter())
        .filter_map(|n| match n.inst {
            Inst::Call { callee, .. } => Some(callee),
            _ => None,
        })
        .collect();
    assert_eq!(
        remaining_calls,
        vec![no_inl_id],
        "InlinePass must skip NoInline callee and inline AlwaysInline callee"
    );

    // 4. Legacy JSON without `inline_hint` defaults to InlineHint::None.
    let mut json_val = serde_json::to_value(find_fn(&verified, "no_inl")).expect("serialize fn");
    let obj = json_val.as_object_mut().expect("fn json must be object");
    assert!(obj.remove("inline_hint").is_some());
    let decoded: SsaFunction =
        serde_json::from_value(json_val).expect("legacy SsaFunction JSON must deserialize");
    assert_eq!(decoded.inline_hint, InlineHint::None);

    // 5. Multi-module linker merges conflicting hints conservatively to NoInline.
    let mut m1 = SsaModuleBuilder::new("m1", X86_64);
    let d_f = m1.declare_function("f_decl_alw", CallingConv::C, vec![i32_ty], i32_ty, false);
    m1.set_func_inline_hint(d_f, InlineHint::AlwaysInline);
    let d_g = m1.declare_function("g_decl_no", CallingConv::C, vec![i32_ty], i32_ty, false);
    m1.set_func_inline_hint(d_g, InlineHint::NoInline);
    let v1 = verify_ssa(m1.finish()).expect("m1 verify");

    let mut m2 = SsaModuleBuilder::new("m2", X86_64);
    let mut fb_f = m2.begin_function(
        "f_decl_alw",
        Linkage::External,
        CallingConv::C,
        vec![("x", i32_ty)],
        i32_ty,
        false,
    );
    fb_f.set_inline_hint(InlineHint::NoInline);
    let b_f = fb_f.new_block("entry");
    fb_f.set_entry(b_f);
    let p_f = fb_f.param_value(0);
    fb_f.terminate(b_f, Term::Ret(Some(p_f)));
    m2.finish_function(fb_f);

    let mut fb_g = m2.begin_function(
        "g_decl_no",
        Linkage::External,
        CallingConv::C,
        vec![("x", i32_ty)],
        i32_ty,
        false,
    );
    fb_g.set_inline_hint(InlineHint::AlwaysInline);
    let b_g = fb_g.new_block("entry");
    fb_g.set_entry(b_g);
    let p_g = fb_g.param_value(0);
    fb_g.terminate(b_g, Term::Ret(Some(p_g)));
    m2.finish_function(fb_g);
    let v2 = verify_ssa(m2.finish()).expect("m2 verify");

    let linked = link_ssa_modules("linked", &[v1, v2]).expect("link must succeed");
    assert_eq!(
        find_fn(&linked, "f_decl_alw").inline_hint,
        InlineHint::NoInline
    );
    assert_eq!(
        find_fn(&linked, "g_decl_no").inline_hint,
        InlineHint::NoInline
    );
}

// TEST-V2-W10-10B-MEMOPT-01
#[test]
fn test_v2_w10_10b_memopt_01_positive_forwarding_l2l_and_dse() {
    use utiny_ir::ssa::GepIndex;

    let mut b = SsaModuleBuilder::new("memopt-pos", X86_64);
    let i16_ty = SsaTypeTable::I16;
    let i32_ty = SsaTypeTable::I32;
    let ptr_ty = SsaTypeTable::PTR;
    let void_ty = SsaTypeTable::VOID;
    let pair_ty = b.intern_type(SsaType::Struct {
        name: Some("Pair".to_owned()),
        fields: vec![i32_ty, i32_ty],
        packed: false,
    });
    let gid = b.add_global(utiny_ir::ssa::GlobalData {
        name: "g_val".to_owned(),
        ty: i32_ty,
        linkage: Linkage::External,
        is_const: false,
        align: 4,
        section: None,
        init: utiny_ir::ssa::GlobalInit::ZeroInit,
        span: None,
    });
    let ext_fn = b.declare_function("ext_side", CallingConv::C, vec![], void_ty, false);

    // 1. Alloca store-to-load forwarding + DSE overwrite + DSE dead store at Ret.
    {
        let mut f = b.begin_function(
            "fwd_alloca_and_dse",
            Linkage::External,
            CallingConv::C,
            vec![("x", i32_ty), ("y", i32_ty)],
            i32_ty,
            false,
        );
        let x = f.param_value(0);
        let y = f.param_value(1);
        let entry = f.new_block("entry");
        f.set_entry(entry);
        let slot = f.emit(
            entry,
            ptr_ty,
            Inst::Alloca {
                ty: i32_ty,
                align: 4,
                count: None,
            },
        );
        f.emit(
            entry,
            void_ty,
            Inst::Store {
                ptr: slot,
                val: x,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        // Non-escaping alloca value must survive unrelated call!
        f.emit(
            entry,
            void_ty,
            Inst::Call {
                callee: ext_fn,
                args: vec![],
            },
        );
        let loaded = f.emit(
            entry,
            i32_ty,
            Inst::Load {
                ptr: slot,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.emit(
            entry,
            void_ty,
            Inst::Store {
                ptr: slot,
                val: y,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(entry, Term::Ret(Some(loaded)));
        b.finish_function(f);
    }

    // 2. Disjoint Gep struct fields on Alloca and Param (store f0, store f1, load f0 -> forwards f0).
    {
        let mut f = b.begin_function(
            "fwd_gep_disjoint_alloca",
            Linkage::External,
            CallingConv::C,
            vec![("a", i32_ty), ("b", i32_ty)],
            i32_ty,
            false,
        );
        let a = f.param_value(0);
        let bv = f.param_value(1);
        let entry = f.new_block("entry");
        f.set_entry(entry);
        let slot = f.emit(
            entry,
            ptr_ty,
            Inst::Alloca {
                ty: pair_ty,
                align: 4,
                count: None,
            },
        );
        let p0 = f.emit(
            entry,
            ptr_ty,
            Inst::Gep {
                base: slot,
                base_ty: pair_ty,
                indices: vec![GepIndex::Field(0)],
            },
        );
        let p1 = f.emit(
            entry,
            ptr_ty,
            Inst::Gep {
                base: slot,
                base_ty: pair_ty,
                indices: vec![GepIndex::Field(1)],
            },
        );
        f.emit(
            entry,
            void_ty,
            Inst::Store {
                ptr: p0,
                val: a,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.emit(
            entry,
            void_ty,
            Inst::Store {
                ptr: p1,
                val: bv,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        let ld = f.emit(
            entry,
            i32_ty,
            Inst::Load {
                ptr: p0,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(entry, Term::Ret(Some(ld)));
        b.finish_function(f);
    }

    {
        let mut f = b.begin_function(
            "fwd_gep_disjoint_param",
            Linkage::External,
            CallingConv::C,
            vec![("p", ptr_ty), ("a", i32_ty), ("b", i32_ty)],
            i32_ty,
            false,
        );
        let p = f.param_value(0);
        let a = f.param_value(1);
        let bv = f.param_value(2);
        let entry = f.new_block("entry");
        f.set_entry(entry);
        let p0 = f.emit(
            entry,
            ptr_ty,
            Inst::Gep {
                base: p,
                base_ty: pair_ty,
                indices: vec![GepIndex::Field(0)],
            },
        );
        let p1 = f.emit(
            entry,
            ptr_ty,
            Inst::Gep {
                base: p,
                base_ty: pair_ty,
                indices: vec![GepIndex::Field(1)],
            },
        );
        f.emit(
            entry,
            void_ty,
            Inst::Store {
                ptr: p0,
                val: a,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.emit(
            entry,
            void_ty,
            Inst::Store {
                ptr: p1,
                val: bv,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        let ld = f.emit(
            entry,
            i32_ty,
            Inst::Load {
                ptr: p0,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(entry, Term::Ret(Some(ld)));
        b.finish_function(f);
    }

    // 3. Global store-to-load forwarding + overwrite DSE (final store survives).
    {
        let mut f = b.begin_function(
            "fwd_global_and_dse_overwrite",
            Linkage::External,
            CallingConv::C,
            vec![("x", i32_ty), ("y", i32_ty)],
            i32_ty,
            false,
        );
        let x = f.param_value(0);
        let y = f.param_value(1);
        let entry = f.new_block("entry");
        f.set_entry(entry);
        let gptr = f.emit(
            entry,
            ptr_ty,
            Inst::ConstAddr {
                sym: utiny_ir::ssa::SymbolRef::Global(gid),
            },
        );
        f.emit(
            entry,
            void_ty,
            Inst::Store {
                ptr: gptr,
                val: x,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        let ld = f.emit(
            entry,
            i32_ty,
            Inst::Load {
                ptr: gptr,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.emit(
            entry,
            void_ty,
            Inst::Store {
                ptr: gptr,
                val: y,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(entry, Term::Ret(Some(ld)));
        b.finish_function(f);
    }

    // 4. Redundant load-to-load elimination on Param ptr.
    {
        let mut f = b.begin_function(
            "l2l_param",
            Linkage::External,
            CallingConv::C,
            vec![("p", ptr_ty)],
            i32_ty,
            false,
        );
        let p = f.param_value(0);
        let entry = f.new_block("entry");
        f.set_entry(entry);
        let l1 = f.emit(
            entry,
            i32_ty,
            Inst::Load {
                ptr: p,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        let l2 = f.emit(
            entry,
            i32_ty,
            Inst::Load {
                ptr: p,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        let sum = f.emit(
            entry,
            i32_ty,
            Inst::BinOp {
                op: BinOp::Add,
                lhs: l1,
                rhs: l2,
            },
        );
        f.terminate(entry, Term::Ret(Some(sum)));
        b.finish_function(f);
    }

    // 5. Store to non-escaping alloca before Term::Unreachable is deleted.
    {
        let mut f = b.begin_function(
            "dse_before_unreachable",
            Linkage::External,
            CallingConv::C,
            vec![("x", i32_ty)],
            void_ty,
            false,
        );
        let x = f.param_value(0);
        let entry = f.new_block("entry");
        f.set_entry(entry);
        let slot = f.emit(
            entry,
            ptr_ty,
            Inst::Alloca {
                ty: i32_ty,
                align: 4,
                count: None,
            },
        );
        f.emit(
            entry,
            void_ty,
            Inst::Store {
                ptr: slot,
                val: x,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(entry, Term::Unreachable);
        b.finish_function(f);
    }

    // 6. Param store-to-load forwarding + wider overwrite covers narrower store.
    {
        let mut f = b.begin_function(
            "dse_wider_overwrite",
            Linkage::External,
            CallingConv::C,
            vec![("p", ptr_ty), ("narrow", i16_ty), ("wide", i32_ty)],
            void_ty,
            false,
        );
        let p = f.param_value(0);
        let narrow = f.param_value(1);
        let wide = f.param_value(2);
        let entry = f.new_block("entry");
        f.set_entry(entry);
        f.emit(
            entry,
            void_ty,
            Inst::Store {
                ptr: p,
                val: narrow,
                align: 2,
                volatile: false,
                atomic: None,
            },
        );
        f.emit(
            entry,
            void_ty,
            Inst::Store {
                ptr: p,
                val: wide,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(entry, Term::Ret(None));
        b.finish_function(f);
    }

    let verified = verify_ssa(b.finish()).expect("initial valid");
    let (opt, stats) = run_single_pass(MemOptPass, verified);
    assert!(stats.changed_passes > 0);

    let count_ops = |name: &str| -> (usize, usize) {
        let f = find_fn(&opt, name);
        let bb = &f.blocks.get(f.entry.unwrap().0).unwrap();
        let loads = bb
            .insts
            .iter()
            .filter(|n| matches!(n.inst, Inst::Load { .. }))
            .count();
        let stores = bb
            .insts
            .iter()
            .filter(|n| matches!(n.inst, Inst::Store { .. }))
            .count();
        (loads, stores)
    };

    assert_eq!(
        count_ops("fwd_alloca_and_dse"),
        (0, 0),
        "load forwarded across unrelated call and both dead stores eliminated"
    );
    assert_eq!(
        find_fn(&opt, "fwd_alloca_and_dse")
            .blocks
            .get(0)
            .unwrap()
            .term,
        Term::Ret(Some(find_fn(&opt, "fwd_alloca_and_dse").params[0].value))
    );
    assert_eq!(
        count_ops("fwd_gep_disjoint_alloca"),
        (0, 0),
        "disjoint struct load forwarded and both non-escaping stores eliminated"
    );
    assert_eq!(
        count_ops("fwd_gep_disjoint_param"),
        (0, 2),
        "disjoint param struct field 0 load forwarded while both param stores kept"
    );
    assert_eq!(
        count_ops("fwd_global_and_dse_overwrite"),
        (0, 1),
        "global load forwarded, overwritten store deleted, final global store kept"
    );
    assert_eq!(
        count_ops("l2l_param"),
        (1, 0),
        "redundant param load eliminated"
    );
    assert_eq!(
        count_ops("dse_before_unreachable"),
        (0, 0),
        "store to non-escaping alloca before Unreachable deleted"
    );
    assert_eq!(
        count_ops("dse_wider_overwrite"),
        (0, 1),
        "narrower store covered by wider store deleted"
    );

    // Ensure PassManager::for_opt_level(1) integrates MemOptPass cleanly.
    let (opt_o1, _) = PassManager::for_opt_level(1)
        .run(opt)
        .expect("for_opt_level(1) must verify");
    assert_eq!(
        find_fn(&opt_o1, "l2l_param")
            .blocks
            .get(0)
            .unwrap()
            .insts
            .iter()
            .filter(|n| matches!(n.inst, Inst::Load { .. }))
            .count(),
        1
    );
}

#[test]
fn test_v2_w10_10b_memopt_01_soundness_negative_guards() {
    let mut b = SsaModuleBuilder::new("memopt-neg", X86_64);
    let i16_ty = SsaTypeTable::I16;
    let i32_ty = SsaTypeTable::I32;
    let i64_ty = SsaTypeTable::I64;
    let f32_ty = SsaTypeTable::F32;
    let ptr_ty = SsaTypeTable::PTR;
    let void_ty = SsaTypeTable::VOID;
    let fn_sig = b.intern_type(SsaType::Func {
        params: vec![ptr_ty],
        ret: void_ty,
        variadic: false,
    });
    let esc_fn = b.declare_function("take_ptr", CallingConv::C, vec![ptr_ty], void_ty, false);

    // 1. volatile Store & Load never forwarded, never deleted.
    {
        let mut f = b.begin_function(
            "volatile_guard",
            Linkage::External,
            CallingConv::C,
            vec![("x", i32_ty)],
            i32_ty,
            false,
        );
        let x = f.param_value(0);
        let entry = f.new_block("entry");
        f.set_entry(entry);
        let slot = f.emit(
            entry,
            ptr_ty,
            Inst::Alloca {
                ty: i32_ty,
                align: 4,
                count: None,
            },
        );
        f.emit(
            entry,
            void_ty,
            Inst::Store {
                ptr: slot,
                val: x,
                align: 4,
                volatile: true,
                atomic: None,
            },
        );
        let l1 = f.emit(
            entry,
            i32_ty,
            Inst::Load {
                ptr: slot,
                ty: i32_ty,
                align: 4,
                volatile: true,
                atomic: None,
            },
        );
        f.emit(
            entry,
            void_ty,
            Inst::Store {
                ptr: slot,
                val: x,
                align: 4,
                volatile: true,
                atomic: None,
            },
        );
        let l2 = f.emit(
            entry,
            i32_ty,
            Inst::Load {
                ptr: slot,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        let sum = f.emit(
            entry,
            i32_ty,
            Inst::BinOp {
                op: BinOp::Add,
                lhs: l1,
                rhs: l2,
            },
        );
        f.terminate(entry, Term::Ret(Some(sum)));
        b.finish_function(f);
    }

    // 2. atomic Store & Load never forwarded, never deleted.
    {
        let mut f = b.begin_function(
            "atomic_guard",
            Linkage::External,
            CallingConv::C,
            vec![("p", ptr_ty), ("x", i32_ty)],
            i32_ty,
            false,
        );
        let p = f.param_value(0);
        let x = f.param_value(1);
        let entry = f.new_block("entry");
        f.set_entry(entry);
        f.emit(
            entry,
            void_ty,
            Inst::Store {
                ptr: p,
                val: x,
                align: 4,
                volatile: false,
                atomic: Some(AtomicOrdering::Release),
            },
        );
        let l1 = f.emit(
            entry,
            i32_ty,
            Inst::Load {
                ptr: p,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: Some(AtomicOrdering::Acquire),
            },
        );
        f.emit(
            entry,
            void_ty,
            Inst::Store {
                ptr: p,
                val: x,
                align: 4,
                volatile: false,
                atomic: Some(AtomicOrdering::SeqCst),
            },
        );
        let l2 = f.emit(
            entry,
            i32_ty,
            Inst::Load {
                ptr: p,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: Some(AtomicOrdering::Relaxed),
            },
        );
        let sum = f.emit(
            entry,
            i32_ty,
            Inst::BinOp {
                op: BinOp::Add,
                lhs: l1,
                rhs: l2,
            },
        );
        f.terminate(entry, Term::Ret(Some(sum)));
        b.finish_function(f);
    }

    // 3. Escaping allocas (Store.val, Call, CallIndirect, InlineAsm, PtrToInt, Phi, Select, Ret).
    let make_esc_case = |b: &mut SsaModuleBuilder, name: &str, mode: u8| {
        let mut f = b.begin_function(
            name,
            Linkage::External,
            CallingConv::C,
            vec![
                ("out", ptr_ty),
                ("fp", ptr_ty),
                ("c", SsaTypeTable::I1),
                ("x", i32_ty),
            ],
            if mode == 7 { ptr_ty } else { i32_ty },
            false,
        );
        let out = f.param_value(0);
        let fp = f.param_value(1);
        let c = f.param_value(2);
        let x = f.param_value(3);
        let entry = f.new_block("entry");
        f.set_entry(entry);
        let slot = f.emit(
            entry,
            ptr_ty,
            Inst::Alloca {
                ty: i32_ty,
                align: 4,
                count: None,
            },
        );
        f.emit(
            entry,
            void_ty,
            Inst::Store {
                ptr: slot,
                val: x,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        match mode {
            0 => {
                f.emit(
                    entry,
                    void_ty,
                    Inst::Store {
                        ptr: out,
                        val: slot,
                        align: 8,
                        volatile: false,
                        atomic: None,
                    },
                );
            }
            1 => {
                f.emit(
                    entry,
                    void_ty,
                    Inst::Call {
                        callee: esc_fn,
                        args: vec![slot],
                    },
                );
            }
            2 => {
                f.emit(
                    entry,
                    void_ty,
                    Inst::CallIndirect {
                        callee: fp,
                        sig: fn_sig,
                        args: vec![slot],
                    },
                );
            }
            3 => {
                f.emit(
                    entry,
                    void_ty,
                    Inst::InlineAsm(InlineAsmPayload {
                        template: "nop".to_owned(),
                        constraints: "r,~{memory}".to_owned(),
                        args: vec![slot],
                        arg_types: vec![ptr_ty],
                        arg_elem_types: vec![None],
                        side_effects: true,
                        align_stack: false,
                        dialect: AsmDialect::Att,
                    }),
                );
            }
            4 => {
                let _ = f.emit(
                    entry,
                    i64_ty,
                    Inst::PtrToInt {
                        val: slot,
                        to: i64_ty,
                    },
                );
            }
            5 => {
                let bb2 = f.new_block("bb2");
                f.terminate(entry, Term::Br(bb2));
                let _phi = f.emit(
                    bb2,
                    ptr_ty,
                    Inst::Phi {
                        incoming: vec![(entry, slot)],
                    },
                );
                f.terminate(bb2, Term::Ret(Some(x)));
                b.finish_function(f);
                return;
            }
            6 => {
                let _ = f.emit(
                    entry,
                    ptr_ty,
                    Inst::Select {
                        cond: c,
                        then_val: slot,
                        else_val: out,
                    },
                );
            }
            _ => {
                f.terminate(entry, Term::Ret(Some(slot)));
                b.finish_function(f);
                return;
            }
        }
        let res = if mode <= 3 {
            f.emit(
                entry,
                i32_ty,
                Inst::Load {
                    ptr: slot,
                    ty: i32_ty,
                    align: 4,
                    volatile: false,
                    atomic: None,
                },
            )
        } else {
            x
        };
        f.terminate(entry, Term::Ret(Some(res)));
        b.finish_function(f);
    };
    for (mode, name) in [
        (0, "esc_store_val"),
        (1, "esc_call"),
        (2, "esc_call_indirect"),
        (3, "esc_asm"),
        (4, "esc_ptrtoint"),
        (5, "esc_phi"),
        (6, "esc_select"),
        (7, "esc_ret"),
    ] {
        make_esc_case(&mut b, name, mode);
    }

    // 4. Potentially aliasing Param pointers.
    {
        let mut f = b.begin_function(
            "alias_params",
            Linkage::External,
            CallingConv::C,
            vec![("p", ptr_ty), ("q", ptr_ty), ("x", i32_ty), ("y", i32_ty)],
            i32_ty,
            false,
        );
        let p = f.param_value(0);
        let q = f.param_value(1);
        let x = f.param_value(2);
        let y = f.param_value(3);
        let entry = f.new_block("entry");
        f.set_entry(entry);
        f.emit(
            entry,
            void_ty,
            Inst::Store {
                ptr: p,
                val: x,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.emit(
            entry,
            void_ty,
            Inst::Store {
                ptr: q,
                val: y,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        let ld = f.emit(
            entry,
            i32_ty,
            Inst::Load {
                ptr: p,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(entry, Term::Ret(Some(ld)));
        b.finish_function(f);
    }

    // 5. Memory barriers invalidate Param entry cleanly.
    let make_barrier = |b: &mut SsaModuleBuilder, name: &str, kind: u8| {
        let mut f = b.begin_function(
            name,
            Linkage::External,
            CallingConv::C,
            vec![("p", ptr_ty), ("q", ptr_ty), ("x", i32_ty), ("n", i64_ty)],
            i32_ty,
            false,
        );
        let p = f.param_value(0);
        let q = f.param_value(1);
        let x = f.param_value(2);
        let n = f.param_value(3);
        let entry = f.new_block("entry");
        f.set_entry(entry);
        f.emit(
            entry,
            void_ty,
            Inst::Store {
                ptr: p,
                val: x,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        match kind {
            0 => {
                f.emit(
                    entry,
                    void_ty,
                    Inst::Fence {
                        ordering: AtomicOrdering::SeqCst,
                    },
                );
            }
            1 => {
                f.emit(
                    entry,
                    i32_ty,
                    Inst::AtomicRmw {
                        op: AtomicRmwOp::Add,
                        ptr: q,
                        val: x,
                        ordering: AtomicOrdering::SeqCst,
                    },
                );
            }
            2 => {
                let pair_t = b.intern_type(SsaType::Struct {
                    name: None,
                    fields: vec![i32_ty, SsaTypeTable::I1],
                    packed: false,
                });
                f.emit(
                    entry,
                    pair_t,
                    Inst::CmpXchg {
                        ptr: q,
                        expected: x,
                        new_val: x,
                        success: AtomicOrdering::SeqCst,
                        failure: AtomicOrdering::Acquire,
                    },
                );
            }
            3 => {
                f.emit(
                    entry,
                    void_ty,
                    Inst::Memcpy {
                        dst: q,
                        src: q,
                        len: n,
                        volatile: false,
                        allow_overlap: true,
                    },
                );
            }
            4 => {
                let z8 = f.emit(
                    entry,
                    SsaTypeTable::I8,
                    Inst::ConstInt {
                        ty: SsaTypeTable::I8,
                        value: 0,
                    },
                );
                f.emit(
                    entry,
                    void_ty,
                    Inst::Memset {
                        dst: q,
                        val: z8,
                        len: n,
                        volatile: false,
                    },
                );
            }
            5 => {
                f.emit(
                    entry,
                    void_ty,
                    Inst::VaCtl {
                        op: VaOp::Start,
                        ap: q,
                        src: None,
                    },
                );
            }
            6 => {
                let _ = f.emit(entry, i32_ty, Inst::VaArg { ap: q, ty: i32_ty });
            }
            7 => {
                f.emit(
                    entry,
                    void_ty,
                    Inst::CallIndirect {
                        callee: q,
                        sig: fn_sig,
                        args: vec![q],
                    },
                );
            }
            _ => {
                f.emit(
                    entry,
                    void_ty,
                    Inst::InlineAsm(InlineAsmPayload {
                        template: "nop".to_owned(),
                        constraints: "~{memory}".to_owned(),
                        args: vec![],
                        arg_types: vec![],
                        arg_elem_types: vec![],
                        side_effects: true,
                        align_stack: false,
                        dialect: AsmDialect::Att,
                    }),
                );
            }
        }
        let ld = f.emit(
            entry,
            i32_ty,
            Inst::Load {
                ptr: p,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(entry, Term::Ret(Some(ld)));
        b.finish_function(f);
    };
    for (k, name) in [
        (0, "bar_fence"),
        (1, "bar_rmw"),
        (2, "bar_cmpxchg"),
        (3, "bar_memcpy"),
        (4, "bar_memset"),
        (5, "bar_vactl"),
        (6, "bar_vaarg"),
        (7, "bar_callind"),
        (8, "bar_asm"),
    ] {
        make_barrier(&mut b, name, k);
    }

    // 6. Type / width mismatch (store i32, load f32 or i16).
    {
        let mut f = b.begin_function(
            "ty_mismatch",
            Linkage::External,
            CallingConv::C,
            vec![("p", ptr_ty), ("x", i32_ty)],
            f32_ty,
            false,
        );
        let p = f.param_value(0);
        let x = f.param_value(1);
        let entry = f.new_block("entry");
        f.set_entry(entry);
        f.emit(
            entry,
            void_ty,
            Inst::Store {
                ptr: p,
                val: x,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        let _narrow = f.emit(
            entry,
            i16_ty,
            Inst::Load {
                ptr: p,
                ty: i16_ty,
                align: 2,
                volatile: false,
                atomic: None,
            },
        );
        let flt = f.emit(
            entry,
            f32_ty,
            Inst::Load {
                ptr: p,
                ty: f32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(entry, Term::Ret(Some(flt)));
        b.finish_function(f);
    }

    // 7. Non-Ret / non-Unreachable terminators must NOT delete store to non-escaping alloca.
    for (kind, name) in [
        (0, "term_trap"),
        (1, "term_br"),
        (2, "term_condbr"),
        (3, "term_switch"),
        (4, "term_callbr"),
    ] {
        let mut f = b.begin_function(
            name,
            Linkage::External,
            CallingConv::C,
            vec![("c", SsaTypeTable::I1), ("x", i32_ty)],
            i32_ty,
            false,
        );
        let c = f.param_value(0);
        let x = f.param_value(1);
        let entry = f.new_block("entry");
        let exit = f.new_block("exit");
        let alt = f.new_block("alt");
        f.set_entry(entry);
        let slot = f.emit(
            entry,
            ptr_ty,
            Inst::Alloca {
                ty: i32_ty,
                align: 4,
                count: None,
            },
        );
        f.emit(
            entry,
            void_ty,
            Inst::Store {
                ptr: slot,
                val: x,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        match kind {
            0 => f.terminate(entry, Term::Trap(utiny_ir::ssa::TrapCode::ExplicitTrap)),
            1 => f.terminate(entry, Term::Br(exit)),
            2 => f.terminate(
                entry,
                Term::CondBr {
                    cond: c,
                    then_bb: exit,
                    else_bb: alt,
                },
            ),
            3 => f.terminate(
                entry,
                Term::Switch {
                    scrutinee: x,
                    default_bb: exit,
                    cases: vec![(1, alt)],
                },
            ),
            _ => {
                let res = f.alloc_value(
                    void_ty,
                    utiny_ir::ssa::ValueKind::CallBrResult { block: entry },
                );
                f.terminate(
                    entry,
                    Term::CallBr {
                        asm: InlineAsmPayload {
                            template: "nop".to_owned(),
                            constraints: String::new(),
                            args: vec![],
                            arg_types: vec![],
                            arg_elem_types: vec![],
                            side_effects: true,
                            align_stack: false,
                            dialect: AsmDialect::Att,
                        },
                        ret_ty: void_ty,
                        result: res,
                        normal: exit,
                        indirect: vec![alt],
                    },
                );
            }
        }
        if kind == 0 {
            f.terminate(exit, Term::Unreachable);
            f.terminate(alt, Term::Unreachable);
        } else {
            let v1 = f.emit(
                exit,
                i32_ty,
                Inst::Load {
                    ptr: slot,
                    ty: i32_ty,
                    align: 4,
                    volatile: false,
                    atomic: None,
                },
            );
            f.terminate(exit, Term::Ret(Some(v1)));
            let v2 = f.emit(
                alt,
                i32_ty,
                Inst::Load {
                    ptr: slot,
                    ty: i32_ty,
                    align: 4,
                    volatile: false,
                    atomic: None,
                },
            );
            f.terminate(alt, Term::Ret(Some(v2)));
        }
        b.finish_function(f);
    }

    let verified = verify_ssa(b.finish()).expect("initial valid");
    let (opt, _stats) = run_single_pass(MemOptPass, verified);

    let count_ops = |name: &str| -> (usize, usize) {
        let f = find_fn(&opt, name);
        let bb = &f.blocks.get(f.entry.unwrap().0).unwrap();
        let loads = bb
            .insts
            .iter()
            .filter(|n| matches!(n.inst, Inst::Load { .. }))
            .count();
        let stores = bb
            .insts
            .iter()
            .filter(|n| matches!(n.inst, Inst::Store { .. }))
            .count();
        (loads, stores)
    };

    assert_eq!(count_ops("volatile_guard"), (2, 2));
    assert_eq!(count_ops("atomic_guard"), (2, 2));
    assert_eq!(count_ops("esc_store_val"), (1, 2));
    assert_eq!(count_ops("esc_call"), (1, 1));
    assert_eq!(count_ops("esc_call_indirect"), (1, 1));
    assert_eq!(count_ops("esc_asm"), (1, 1));
    assert_eq!(count_ops("esc_ptrtoint"), (0, 1));
    assert_eq!(count_ops("esc_phi"), (0, 1));
    assert_eq!(count_ops("esc_select"), (0, 1));
    assert_eq!(count_ops("esc_ret"), (0, 1));
    assert_eq!(count_ops("alias_params"), (1, 2));
    for name in [
        "bar_fence",
        "bar_rmw",
        "bar_cmpxchg",
        "bar_memcpy",
        "bar_memset",
        "bar_vactl",
        "bar_vaarg",
        "bar_callind",
        "bar_asm",
    ] {
        assert_eq!(count_ops(name), (1, 1), "{name} must invalidate param slot");
    }
    assert_eq!(count_ops("ty_mismatch"), (2, 1));
    for name in [
        "term_trap",
        "term_br",
        "term_condbr",
        "term_switch",
        "term_callbr",
    ] {
        assert_eq!(
            count_ops(name).1,
            1,
            "{name} must not delete store at block exit"
        );
    }
}

// TEST-V2-W10-10B-FIX-MEMOPT-01
#[test]
fn test_v2_w10_10b_fix_memopt_01_depth_alias_and_i1_dse() {
    use utiny_ir::ssa::{GlobalData, GlobalInit, SymbolAlias, SymbolRef};

    let i1_ty = SsaTypeTable::I1;
    let i8_ty = SsaTypeTable::I8;
    let i32_ty = SsaTypeTable::I32;
    let ptr_ty = SsaTypeTable::PTR;
    let void_ty = SsaTypeTable::VOID;

    let returned_const = |func: &SsaFunction| -> Option<u128> {
        let bb = func.blocks.get(func.entry.unwrap().0).unwrap();
        let Term::Ret(Some(rv)) = bb.term else {
            return None;
        };
        let def = func.values.get(rv.0)?;
        match def.kind {
            utiny_ir::ssa::ValueKind::Inst { block, index } => {
                match func.blocks.get(block.0)?.insts.get(index as usize)?.inst {
                    Inst::ConstInt { value, .. } => Some(value),
                    _ => None,
                }
            }
            _ => None,
        }
    };
    let count_ops = |func: &SsaFunction| -> (usize, usize) {
        let bb = func.blocks.get(func.entry.unwrap().0).unwrap();
        let loads = bb
            .insts
            .iter()
            .filter(|n| matches!(n.inst, Inst::Load { .. }))
            .count();
        let stores = bb
            .insts
            .iter()
            .filter(|n| matches!(n.inst, Inst::Store { .. }))
            .count();
        (loads, stores)
    };

    // P1-1: 32-step Gep chain from Alloca must not poison ptr_memo or miscompile.
    {
        let mut b = SsaModuleBuilder::new("memopt-fix-depth", X86_64);
        // Case A: forward miscompile repro.
        {
            let mut f = b.begin_function(
                "gep32_fwd",
                Linkage::External,
                CallingConv::C,
                vec![],
                i32_ty,
                false,
            );
            let entry = f.new_block("entry");
            f.set_entry(entry);
            let a = f.emit(
                entry,
                ptr_ty,
                Inst::Alloca {
                    ty: i32_ty,
                    align: 4,
                    count: None,
                },
            );
            let z = f.emit(
                entry,
                i32_ty,
                Inst::ConstInt {
                    ty: i32_ty,
                    value: 0,
                },
            );
            let c1 = f.emit(
                entry,
                i32_ty,
                Inst::ConstInt {
                    ty: i32_ty,
                    value: 1,
                },
            );
            let c2 = f.emit(
                entry,
                i32_ty,
                Inst::ConstInt {
                    ty: i32_ty,
                    value: 2,
                },
            );
            let c99 = f.emit(
                entry,
                i32_ty,
                Inst::ConstInt {
                    ty: i32_ty,
                    value: 99,
                },
            );
            let mut cur = a;
            let mut g1 = a;
            for step in 1..=32 {
                cur = f.emit(
                    entry,
                    ptr_ty,
                    Inst::Gep {
                        base: cur,
                        base_ty: i32_ty,
                        indices: vec![utiny_ir::ssa::GepIndex::Elem(z)],
                    },
                );
                if step == 1 {
                    g1 = cur;
                }
            }
            let g32 = cur;
            f.emit(
                entry,
                void_ty,
                Inst::Store {
                    ptr: g32,
                    val: c99,
                    align: 4,
                    volatile: false,
                    atomic: None,
                },
            );
            f.emit(
                entry,
                void_ty,
                Inst::Store {
                    ptr: a,
                    val: c1,
                    align: 4,
                    volatile: false,
                    atomic: None,
                },
            );
            f.emit(
                entry,
                void_ty,
                Inst::Store {
                    ptr: g1,
                    val: c2,
                    align: 4,
                    volatile: false,
                    atomic: None,
                },
            );
            let r = f.emit(
                entry,
                i32_ty,
                Inst::Load {
                    ptr: a,
                    ty: i32_ty,
                    align: 4,
                    volatile: false,
                    atomic: None,
                },
            );
            f.terminate(entry, Term::Ret(Some(r)));
            b.finish_function(f);
        }

        // Case B: backward DSE miscompile repro.
        {
            let mut f = b.begin_function(
                "gep32_dse",
                Linkage::External,
                CallingConv::C,
                vec![],
                i32_ty,
                false,
            );
            let entry = f.new_block("entry");
            f.set_entry(entry);
            let a = f.emit(
                entry,
                ptr_ty,
                Inst::Alloca {
                    ty: i32_ty,
                    align: 4,
                    count: None,
                },
            );
            let z = f.emit(
                entry,
                i32_ty,
                Inst::ConstInt {
                    ty: i32_ty,
                    value: 0,
                },
            );
            let c1 = f.emit(
                entry,
                i32_ty,
                Inst::ConstInt {
                    ty: i32_ty,
                    value: 1,
                },
            );
            let c99 = f.emit(
                entry,
                i32_ty,
                Inst::ConstInt {
                    ty: i32_ty,
                    value: 99,
                },
            );
            let mut cur = a;
            let mut g1 = a;
            for step in 1..=32 {
                cur = f.emit(
                    entry,
                    ptr_ty,
                    Inst::Gep {
                        base: cur,
                        base_ty: i32_ty,
                        indices: vec![utiny_ir::ssa::GepIndex::Elem(z)],
                    },
                );
                if step == 1 {
                    g1 = cur;
                }
            }
            let g32 = cur;
            f.emit(
                entry,
                void_ty,
                Inst::Store {
                    ptr: g32,
                    val: c99,
                    align: 4,
                    volatile: false,
                    atomic: None,
                },
            );
            f.emit(
                entry,
                void_ty,
                Inst::Store {
                    ptr: a,
                    val: c1,
                    align: 4,
                    volatile: false,
                    atomic: None,
                },
            );
            let r = f.emit(
                entry,
                i32_ty,
                Inst::Load {
                    ptr: g1,
                    ty: i32_ty,
                    align: 4,
                    volatile: false,
                    atomic: None,
                },
            );
            f.terminate(entry, Term::Ret(Some(r)));
            b.finish_function(f);
        }

        let verified = verify_ssa(b.finish()).expect("valid gep32 module");
        let (opt, _) = run_single_pass(MemOptPass, verified);
        let fwd = find_fn(&opt, "gep32_fwd");
        assert_ne!(
            returned_const(fwd),
            Some(1),
            "P1-1 Case A: MemOptPass must not fold load %a to stale 1 across store %g1, 2"
        );
        let (fwd_loads, _) = count_ops(fwd);
        assert!(
            fwd_loads >= 1 || returned_const(fwd) == Some(2),
            "P1-1 Case A: must either keep load %a or forward 2"
        );
        let dse = find_fn(&opt, "gep32_dse");
        let dse_bb = dse.blocks.get(dse.entry.unwrap().0).unwrap();
        let has_store_1 = dse_bb.insts.iter().any(|n| match n.inst {
            Inst::Store { val, .. } => is_const_int(dse, val, 1),
            _ => false,
        });
        assert!(
            has_store_1,
            "P1-1 Case B: MemOptPass must not delete live store %a, 1 read by load %g1"
        );
        assert_ne!(
            returned_const(dse),
            Some(99),
            "P1-1 Case B: must not return overwritten 99"
        );
    }

    // P1-2: SymbolAlias global aliasing (strong alias).
    {
        let mut b = SsaModuleBuilder::new("memopt-fix-alias-strong", X86_64);
        let g0 = b.add_global(GlobalData {
            name: "real_g".to_owned(),
            ty: i32_ty,
            linkage: Linkage::External,
            is_const: false,
            align: 4,
            section: None,
            init: GlobalInit::Int {
                ty: i32_ty,
                value: 0,
            },
            span: None,
        });
        b.add_alias(SymbolAlias {
            name: "alias_g".to_owned(),
            target: SymbolRef::Global(g0),
            linkage: Linkage::External,
            span: None,
        });
        let g1 = b.add_global(GlobalData {
            name: "alias_g".to_owned(),
            ty: i32_ty,
            linkage: Linkage::ExternDecl,
            is_const: false,
            align: 4,
            section: None,
            init: GlobalInit::Extern,
            span: None,
        });

        // Case A: store @real_g, 1; store @alias_g, 2; %r = load @real_g; ret %r
        {
            let mut f = b.begin_function(
                "alias_fwd",
                Linkage::External,
                CallingConv::C,
                vec![],
                i32_ty,
                false,
            );
            let entry = f.new_block("entry");
            f.set_entry(entry);
            let p_real = f.emit(
                entry,
                ptr_ty,
                Inst::ConstAddr {
                    sym: SymbolRef::Global(g0),
                },
            );
            let p_alias = f.emit(
                entry,
                ptr_ty,
                Inst::ConstAddr {
                    sym: SymbolRef::Global(g1),
                },
            );
            let c1 = f.emit(
                entry,
                i32_ty,
                Inst::ConstInt {
                    ty: i32_ty,
                    value: 1,
                },
            );
            let c2 = f.emit(
                entry,
                i32_ty,
                Inst::ConstInt {
                    ty: i32_ty,
                    value: 2,
                },
            );
            f.emit(
                entry,
                void_ty,
                Inst::Store {
                    ptr: p_real,
                    val: c1,
                    align: 4,
                    volatile: false,
                    atomic: None,
                },
            );
            f.emit(
                entry,
                void_ty,
                Inst::Store {
                    ptr: p_alias,
                    val: c2,
                    align: 4,
                    volatile: false,
                    atomic: None,
                },
            );
            let r = f.emit(
                entry,
                i32_ty,
                Inst::Load {
                    ptr: p_real,
                    ty: i32_ty,
                    align: 4,
                    volatile: false,
                    atomic: None,
                },
            );
            f.terminate(entry, Term::Ret(Some(r)));
            b.finish_function(f);
        }

        // Case B: store @real_g, 1; %r = load @alias_g; store @real_g, 2; ret %r
        {
            let mut f = b.begin_function(
                "alias_dse",
                Linkage::External,
                CallingConv::C,
                vec![],
                i32_ty,
                false,
            );
            let entry = f.new_block("entry");
            f.set_entry(entry);
            let p_real = f.emit(
                entry,
                ptr_ty,
                Inst::ConstAddr {
                    sym: SymbolRef::Global(g0),
                },
            );
            let p_alias = f.emit(
                entry,
                ptr_ty,
                Inst::ConstAddr {
                    sym: SymbolRef::Global(g1),
                },
            );
            let c1 = f.emit(
                entry,
                i32_ty,
                Inst::ConstInt {
                    ty: i32_ty,
                    value: 1,
                },
            );
            let c2 = f.emit(
                entry,
                i32_ty,
                Inst::ConstInt {
                    ty: i32_ty,
                    value: 2,
                },
            );
            f.emit(
                entry,
                void_ty,
                Inst::Store {
                    ptr: p_real,
                    val: c1,
                    align: 4,
                    volatile: false,
                    atomic: None,
                },
            );
            let r = f.emit(
                entry,
                i32_ty,
                Inst::Load {
                    ptr: p_alias,
                    ty: i32_ty,
                    align: 4,
                    volatile: false,
                    atomic: None,
                },
            );
            f.emit(
                entry,
                void_ty,
                Inst::Store {
                    ptr: p_real,
                    val: c2,
                    align: 4,
                    volatile: false,
                    atomic: None,
                },
            );
            f.terminate(entry, Term::Ret(Some(r)));
            b.finish_function(f);
        }

        let verified = verify_ssa(b.finish()).expect("valid strong alias module");
        let (opt, _) = run_single_pass(MemOptPass, verified);
        let fwd = find_fn(&opt, "alias_fwd");
        assert_ne!(
            returned_const(fwd),
            Some(1),
            "P1-2 Case A: MemOptPass must not fold load @real_g to stale 1 across store @alias_g, 2"
        );
        let (fwd_loads, _) = count_ops(fwd);
        assert!(
            fwd_loads >= 1 || returned_const(fwd) == Some(2),
            "P1-2 Case A: must either keep load or forward 2"
        );
        let dse = find_fn(&opt, "alias_dse");
        let (dse_loads, dse_stores) = count_ops(dse);
        let dse_bb = dse.blocks.get(dse.entry.unwrap().0).unwrap();
        let has_store_2 = dse_bb.insts.iter().any(|n| match n.inst {
            Inst::Store { val, .. } => is_const_int(dse, val, 2),
            _ => false,
        });
        assert!(
            has_store_2
                && ((dse_loads == 0 && returned_const(dse) == Some(1) && dse_stores == 1)
                    || (dse_loads == 1 && dse_stores == 2)),
            "P1-2 Case B: must either forward load @alias_g to 1 (keeping store 2) or keep load @alias_g and store @real_g, 1 (loads={dse_loads}, stores={dse_stores}, ret={:?})",
            returned_const(dse)
        );
    }

    // P1-2 Case C: weak alias + sibling strong alias targeting same global must be Unknown.
    {
        let mut b = SsaModuleBuilder::new("memopt-fix-alias-weak", X86_64);
        let g0 = b.add_global(GlobalData {
            name: "real_w".to_owned(),
            ty: i32_ty,
            linkage: Linkage::External,
            is_const: false,
            align: 4,
            section: None,
            init: GlobalInit::Int {
                ty: i32_ty,
                value: 0,
            },
            span: None,
        });
        b.add_alias(SymbolAlias {
            name: "weak_alias".to_owned(),
            target: SymbolRef::Global(g0),
            linkage: Linkage::Weak,
            span: None,
        });
        b.add_alias(SymbolAlias {
            name: "strong_sib".to_owned(),
            target: SymbolRef::Global(g0),
            linkage: Linkage::External,
            span: None,
        });
        let g_weak = b.add_global(GlobalData {
            name: "weak_alias".to_owned(),
            ty: i32_ty,
            linkage: Linkage::ExternDecl,
            is_const: false,
            align: 4,
            section: None,
            init: GlobalInit::Extern,
            span: None,
        });
        let g_sib = b.add_global(GlobalData {
            name: "strong_sib".to_owned(),
            ty: i32_ty,
            linkage: Linkage::ExternDecl,
            is_const: false,
            align: 4,
            section: None,
            init: GlobalInit::Extern,
            span: None,
        });
        {
            let mut f = b.begin_function(
                "weak_fwd",
                Linkage::External,
                CallingConv::C,
                vec![],
                i32_ty,
                false,
            );
            let entry = f.new_block("entry");
            f.set_entry(entry);
            let p_real = f.emit(
                entry,
                ptr_ty,
                Inst::ConstAddr {
                    sym: SymbolRef::Global(g0),
                },
            );
            let p_weak = f.emit(
                entry,
                ptr_ty,
                Inst::ConstAddr {
                    sym: SymbolRef::Global(g_weak),
                },
            );
            let c1 = f.emit(
                entry,
                i32_ty,
                Inst::ConstInt {
                    ty: i32_ty,
                    value: 1,
                },
            );
            let c2 = f.emit(
                entry,
                i32_ty,
                Inst::ConstInt {
                    ty: i32_ty,
                    value: 2,
                },
            );
            f.emit(
                entry,
                void_ty,
                Inst::Store {
                    ptr: p_real,
                    val: c1,
                    align: 4,
                    volatile: false,
                    atomic: None,
                },
            );
            f.emit(
                entry,
                void_ty,
                Inst::Store {
                    ptr: p_weak,
                    val: c2,
                    align: 4,
                    volatile: false,
                    atomic: None,
                },
            );
            let r = f.emit(
                entry,
                i32_ty,
                Inst::Load {
                    ptr: p_real,
                    ty: i32_ty,
                    align: 4,
                    volatile: false,
                    atomic: None,
                },
            );
            f.terminate(entry, Term::Ret(Some(r)));
            b.finish_function(f);
        }
        {
            let mut f = b.begin_function(
                "weak_sib_fwd",
                Linkage::External,
                CallingConv::C,
                vec![],
                i32_ty,
                false,
            );
            let entry = f.new_block("entry");
            f.set_entry(entry);
            let p_sib = f.emit(
                entry,
                ptr_ty,
                Inst::ConstAddr {
                    sym: SymbolRef::Global(g_sib),
                },
            );
            let p_weak = f.emit(
                entry,
                ptr_ty,
                Inst::ConstAddr {
                    sym: SymbolRef::Global(g_weak),
                },
            );
            let c1 = f.emit(
                entry,
                i32_ty,
                Inst::ConstInt {
                    ty: i32_ty,
                    value: 1,
                },
            );
            let c2 = f.emit(
                entry,
                i32_ty,
                Inst::ConstInt {
                    ty: i32_ty,
                    value: 2,
                },
            );
            f.emit(
                entry,
                void_ty,
                Inst::Store {
                    ptr: p_sib,
                    val: c1,
                    align: 4,
                    volatile: false,
                    atomic: None,
                },
            );
            f.emit(
                entry,
                void_ty,
                Inst::Store {
                    ptr: p_weak,
                    val: c2,
                    align: 4,
                    volatile: false,
                    atomic: None,
                },
            );
            let r = f.emit(
                entry,
                i32_ty,
                Inst::Load {
                    ptr: p_sib,
                    ty: i32_ty,
                    align: 4,
                    volatile: false,
                    atomic: None,
                },
            );
            f.terminate(entry, Term::Ret(Some(r)));
            b.finish_function(f);
        }

        let verified = verify_ssa(b.finish()).expect("valid weak alias module");
        let (opt, _) = run_single_pass(MemOptPass, verified);
        let wf = find_fn(&opt, "weak_fwd");
        assert_eq!(
            count_ops(wf).0,
            1,
            "P1-2 Case C: weak alias must keep load @real_w (neither identical nor disjoint)"
        );
        let wsf = find_fn(&opt, "weak_sib_fwd");
        assert_eq!(
            count_ops(wsf).0,
            1,
            "P1-2 Case C: sibling strong alias of weak-aliased global must also stay Unknown"
        );
    }

    // P1-2 Case D: strong alias targeting a Weak global must stay Unknown.
    {
        let mut b = SsaModuleBuilder::new("memopt-fix-alias-weak-target", X86_64);
        let g0 = b.add_global(GlobalData {
            name: "weak_target".to_owned(),
            ty: i32_ty,
            linkage: Linkage::Weak,
            is_const: false,
            align: 4,
            section: None,
            init: GlobalInit::Int {
                ty: i32_ty,
                value: 0,
            },
            span: None,
        });
        b.add_alias(SymbolAlias {
            name: "alias_to_weak".to_owned(),
            target: SymbolRef::Global(g0),
            linkage: Linkage::External,
            span: None,
        });
        let g1 = b.add_global(GlobalData {
            name: "alias_to_weak".to_owned(),
            ty: i32_ty,
            linkage: Linkage::ExternDecl,
            is_const: false,
            align: 4,
            section: None,
            init: GlobalInit::Extern,
            span: None,
        });
        let mut f = b.begin_function(
            "weak_target_fwd",
            Linkage::External,
            CallingConv::C,
            vec![],
            i32_ty,
            false,
        );
        let entry = f.new_block("entry");
        f.set_entry(entry);
        let p_real = f.emit(
            entry,
            ptr_ty,
            Inst::ConstAddr {
                sym: SymbolRef::Global(g0),
            },
        );
        let p_alias = f.emit(
            entry,
            ptr_ty,
            Inst::ConstAddr {
                sym: SymbolRef::Global(g1),
            },
        );
        let c1 = f.emit(
            entry,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 1,
            },
        );
        let c2 = f.emit(
            entry,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 2,
            },
        );
        f.emit(
            entry,
            void_ty,
            Inst::Store {
                ptr: p_real,
                val: c1,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.emit(
            entry,
            void_ty,
            Inst::Store {
                ptr: p_alias,
                val: c2,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        let r = f.emit(
            entry,
            i32_ty,
            Inst::Load {
                ptr: p_real,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(entry, Term::Ret(Some(r)));
        b.finish_function(f);

        let verified = verify_ssa(b.finish()).expect("valid weak-target alias module");
        let (opt, _) = run_single_pass(MemOptPass, verified);
        assert_eq!(
            count_ops(find_fn(&opt, "weak_target_fwd")).0,
            1,
            "P1-2 Case D: alias targeting a Weak global must stay Unknown"
        );
    }

    // P2-4: store i1 must NOT kill store i8 at the same offset.
    {
        let mut b = SsaModuleBuilder::new("memopt-fix-i1-dse", X86_64);
        {
            let mut f = b.begin_function(
                "i1_must_not_kill_i8",
                Linkage::External,
                CallingConv::C,
                vec![("p", ptr_ty)],
                void_ty,
                false,
            );
            let p = f.param_value(0);
            let entry = f.new_block("entry");
            f.set_entry(entry);
            let cff = f.emit(
                entry,
                i8_ty,
                Inst::ConstInt {
                    ty: i8_ty,
                    value: 0xff,
                },
            );
            let c1 = f.emit(
                entry,
                i1_ty,
                Inst::ConstInt {
                    ty: i1_ty,
                    value: 1,
                },
            );
            f.emit(
                entry,
                void_ty,
                Inst::Store {
                    ptr: p,
                    val: cff,
                    align: 1,
                    volatile: false,
                    atomic: None,
                },
            );
            f.emit(
                entry,
                void_ty,
                Inst::Store {
                    ptr: p,
                    val: c1,
                    align: 1,
                    volatile: false,
                    atomic: None,
                },
            );
            f.terminate(entry, Term::Ret(None));
            b.finish_function(f);
        }
        {
            let mut f = b.begin_function(
                "i1_kills_i1",
                Linkage::External,
                CallingConv::C,
                vec![("p", ptr_ty)],
                void_ty,
                false,
            );
            let p = f.param_value(0);
            let entry = f.new_block("entry");
            f.set_entry(entry);
            let c0 = f.emit(
                entry,
                i1_ty,
                Inst::ConstInt {
                    ty: i1_ty,
                    value: 0,
                },
            );
            let c1 = f.emit(
                entry,
                i1_ty,
                Inst::ConstInt {
                    ty: i1_ty,
                    value: 1,
                },
            );
            f.emit(
                entry,
                void_ty,
                Inst::Store {
                    ptr: p,
                    val: c0,
                    align: 1,
                    volatile: false,
                    atomic: None,
                },
            );
            f.emit(
                entry,
                void_ty,
                Inst::Store {
                    ptr: p,
                    val: c1,
                    align: 1,
                    volatile: false,
                    atomic: None,
                },
            );
            f.terminate(entry, Term::Ret(None));
            b.finish_function(f);
        }
        let verified = verify_ssa(b.finish()).expect("valid i1 dse module");
        let (opt, _) = run_single_pass(MemOptPass, verified);
        assert_eq!(
            count_ops(find_fn(&opt, "i1_must_not_kill_i8")).1,
            2,
            "P2-4: store i1 must not kill store i8"
        );
        assert_eq!(
            count_ops(find_fn(&opt, "i1_kills_i1")).1,
            1,
            "P2-4: store i1 should still kill earlier store i1 at same offset"
        );
    }
}

// TEST-V2-W10-10D-COV-MEMOPT-01
#[test]
fn test_v2_w10_10d_cov_mem_opt_edges_and_aliases() {
    use utiny_ir::ssa::{GepIndex, GlobalData, GlobalInit, SsaPass, SymbolAlias, SymbolRef};

    let count_ops = |func: &SsaFunction| -> (usize, usize) {
        let mut loads = 0usize;
        let mut stores = 0usize;
        for (_, bb) in func.blocks.iter() {
            for n in &bb.insts {
                match n.inst {
                    Inst::Load { .. } => loads += 1,
                    Inst::Store { .. } => stores += 1,
                    _ => {}
                }
            }
        }
        (loads, stores)
    };

    assert_eq!(MemOptPass.name(), "mem-opt");

    let ptr_ty = SsaTypeTable::PTR;
    let void_ty = SsaTypeTable::VOID;
    let i1_ty = SsaTypeTable::I1;
    let i8_ty = SsaTypeTable::I8;
    let i16_ty = SsaTypeTable::I16;
    let i32_ty = SsaTypeTable::I32;
    let i64_ty = SsaTypeTable::I64;

    // 1. Multi-hop strong alias chain a2 -> a1 -> g0 forwards load and enables DSE.
    {
        let mut b = SsaModuleBuilder::new("memopt-10d-multihop-alias", X86_64);
        let g0 = b.add_global(GlobalData {
            name: "g0".to_owned(),
            ty: i32_ty,
            linkage: Linkage::External,
            is_const: false,
            align: 4,
            section: None,
            init: GlobalInit::Int {
                ty: i32_ty,
                value: 0,
            },
            span: None,
        });
        let g_a1 = b.add_global(GlobalData {
            name: "a1".to_owned(),
            ty: i32_ty,
            linkage: Linkage::ExternDecl,
            is_const: false,
            align: 4,
            section: None,
            init: GlobalInit::Extern,
            span: None,
        });
        let g_a2 = b.add_global(GlobalData {
            name: "a2".to_owned(),
            ty: i32_ty,
            linkage: Linkage::ExternDecl,
            is_const: false,
            align: 4,
            section: None,
            init: GlobalInit::Extern,
            span: None,
        });
        b.add_alias(SymbolAlias {
            name: "a1".to_owned(),
            target: SymbolRef::Global(g0),
            linkage: Linkage::External,
            span: None,
        });
        b.add_alias(SymbolAlias {
            name: "a2".to_owned(),
            target: SymbolRef::Global(g_a1),
            linkage: Linkage::External,
            span: None,
        });
        let mut f = b.begin_function(
            "multihop_fwd_and_dse",
            Linkage::External,
            CallingConv::C,
            vec![],
            i32_ty,
            false,
        );
        let entry = f.new_block("entry");
        f.set_entry(entry);
        let p0 = f.emit(
            entry,
            ptr_ty,
            Inst::ConstAddr {
                sym: SymbolRef::Global(g0),
            },
        );
        let p2 = f.emit(
            entry,
            ptr_ty,
            Inst::ConstAddr {
                sym: SymbolRef::Global(g_a2),
            },
        );
        let c7 = f.emit(
            entry,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 7,
            },
        );
        let c9 = f.emit(
            entry,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 9,
            },
        );
        f.emit(
            entry,
            void_ty,
            Inst::Store {
                ptr: p0,
                val: c7,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.emit(
            entry,
            void_ty,
            Inst::Store {
                ptr: p2,
                val: c9,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        let r = f.emit(
            entry,
            i32_ty,
            Inst::Load {
                ptr: p0,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(entry, Term::Ret(Some(r)));
        b.finish_function(f);
        let mut raw = b.finish();
        assert!(MemOptPass.run_on_module(raw.data_mut()));
        let mf = raw
            .data()
            .functions
            .iter()
            .map(|(_, f)| f)
            .find(|f| f.name == "multihop_fwd_and_dse")
            .unwrap();
        let ops = count_ops(mf);
        assert_eq!(ops.0, 0, "a2 -> a1 -> g0 must forward load @g0");
        assert_eq!(ops.1, 1, "store @a2 must overwrite dead store @g0");
    }

    // 2. ExternWeak alias/target, Func alias colliding with global name, duplicate alias, cyclic alias.
    {
        let mut b = SsaModuleBuilder::new("memopt-10d-poisoned-aliases", X86_64);
        let g_ew_tgt = b.add_global(GlobalData {
            name: "ew_tgt".to_owned(),
            ty: i32_ty,
            linkage: Linkage::ExternWeak,
            is_const: false,
            align: 4,
            section: None,
            init: GlobalInit::Extern,
            span: None,
        });
        let g_ew_alias = b.add_global(GlobalData {
            name: "ew_alias".to_owned(),
            ty: i32_ty,
            linkage: Linkage::ExternDecl,
            is_const: false,
            align: 4,
            section: None,
            init: GlobalInit::Extern,
            span: None,
        });
        b.add_alias(SymbolAlias {
            name: "ew_alias".to_owned(),
            target: SymbolRef::Global(g_ew_tgt),
            linkage: Linkage::External,
            span: None,
        });
        let g_real = b.add_global(GlobalData {
            name: "real_for_ew".to_owned(),
            ty: i32_ty,
            linkage: Linkage::External,
            is_const: false,
            align: 4,
            section: None,
            init: GlobalInit::Int {
                ty: i32_ty,
                value: 0,
            },
            span: None,
        });
        let g_ew_link = b.add_global(GlobalData {
            name: "ew_link".to_owned(),
            ty: i32_ty,
            linkage: Linkage::ExternDecl,
            is_const: false,
            align: 4,
            section: None,
            init: GlobalInit::Extern,
            span: None,
        });
        b.add_alias(SymbolAlias {
            name: "ew_link".to_owned(),
            target: SymbolRef::Global(g_real),
            linkage: Linkage::ExternWeak,
            span: None,
        });
        let g_dup = b.add_global(GlobalData {
            name: "dup_a".to_owned(),
            ty: i32_ty,
            linkage: Linkage::ExternDecl,
            is_const: false,
            align: 4,
            section: None,
            init: GlobalInit::Extern,
            span: None,
        });
        let g_dup_t1 = b.add_global(GlobalData {
            name: "dup_t1".to_owned(),
            ty: i32_ty,
            linkage: Linkage::External,
            is_const: false,
            align: 4,
            section: None,
            init: GlobalInit::Int {
                ty: i32_ty,
                value: 1,
            },
            span: None,
        });
        let g_dup_t2 = b.add_global(GlobalData {
            name: "dup_t2".to_owned(),
            ty: i32_ty,
            linkage: Linkage::External,
            is_const: false,
            align: 4,
            section: None,
            init: GlobalInit::Int {
                ty: i32_ty,
                value: 2,
            },
            span: None,
        });
        b.add_alias(SymbolAlias {
            name: "dup_a".to_owned(),
            target: SymbolRef::Global(g_dup_t1),
            linkage: Linkage::External,
            span: None,
        });
        b.add_alias(SymbolAlias {
            name: "dup_a".to_owned(),
            target: SymbolRef::Global(g_dup_t2),
            linkage: Linkage::External,
            span: None,
        });
        let g_cyc1 = b.add_global(GlobalData {
            name: "cyc1".to_owned(),
            ty: i32_ty,
            linkage: Linkage::ExternDecl,
            is_const: false,
            align: 4,
            section: None,
            init: GlobalInit::Extern,
            span: None,
        });
        let g_cyc2 = b.add_global(GlobalData {
            name: "cyc2".to_owned(),
            ty: i32_ty,
            linkage: Linkage::ExternDecl,
            is_const: false,
            align: 4,
            section: None,
            init: GlobalInit::Extern,
            span: None,
        });
        b.add_alias(SymbolAlias {
            name: "cyc1".to_owned(),
            target: SymbolRef::Global(g_cyc2),
            linkage: Linkage::External,
            span: None,
        });
        b.add_alias(SymbolAlias {
            name: "cyc2".to_owned(),
            target: SymbolRef::Global(g_cyc1),
            linkage: Linkage::External,
            span: None,
        });
        let mut callee = b.begin_function(
            "fn_target",
            Linkage::External,
            CallingConv::C,
            vec![],
            void_ty,
            false,
        );
        let cbb = callee.new_block("entry");
        callee.set_entry(cbb);
        callee.terminate(cbb, Term::Ret(None));
        let callee_fid = b.finish_function(callee);

        let g_fn_collide = b.add_global(GlobalData {
            name: "fn_collide".to_owned(),
            ty: i32_ty,
            linkage: Linkage::ExternDecl,
            is_const: false,
            align: 4,
            section: None,
            init: GlobalInit::Extern,
            span: None,
        });
        b.add_alias(SymbolAlias {
            name: "fn_collide".to_owned(),
            target: SymbolRef::Func(callee_fid),
            linkage: Linkage::External,
            span: None,
        });

        let pairs = [
            ("poison_ew_target", g_ew_tgt, g_ew_alias),
            ("poison_ew_alias", g_real, g_ew_link),
            ("poison_dup", g_dup_t1, g_dup),
            ("poison_cyc", g_cyc1, g_cyc2),
            ("poison_fn_collide", g_real, g_fn_collide),
        ];
        for (fname, ga, gb) in pairs {
            let mut f = b.begin_function(
                fname,
                Linkage::External,
                CallingConv::C,
                vec![],
                i32_ty,
                false,
            );
            let entry = f.new_block("entry");
            f.set_entry(entry);
            let pa = f.emit(
                entry,
                ptr_ty,
                Inst::ConstAddr {
                    sym: SymbolRef::Global(ga),
                },
            );
            let pb = f.emit(
                entry,
                ptr_ty,
                Inst::ConstAddr {
                    sym: SymbolRef::Global(gb),
                },
            );
            let c1 = f.emit(
                entry,
                i32_ty,
                Inst::ConstInt {
                    ty: i32_ty,
                    value: 1,
                },
            );
            let c2 = f.emit(
                entry,
                i32_ty,
                Inst::ConstInt {
                    ty: i32_ty,
                    value: 2,
                },
            );
            f.emit(
                entry,
                void_ty,
                Inst::Store {
                    ptr: pa,
                    val: c1,
                    align: 4,
                    volatile: false,
                    atomic: None,
                },
            );
            f.emit(
                entry,
                void_ty,
                Inst::Store {
                    ptr: pb,
                    val: c2,
                    align: 4,
                    volatile: false,
                    atomic: None,
                },
            );
            let r = f.emit(
                entry,
                i32_ty,
                Inst::Load {
                    ptr: pa,
                    ty: i32_ty,
                    align: 4,
                    volatile: false,
                    atomic: None,
                },
            );
            f.terminate(entry, Term::Ret(Some(r)));
            b.finish_function(f);
        }
        let mut raw = b.finish();
        assert!(!MemOptPass.run_on_module(raw.data_mut()));
        for (fname, _, _) in pairs {
            let f = raw
                .data()
                .functions
                .iter()
                .map(|(_, f)| f)
                .find(|f| f.name == fname)
                .unwrap();
            let ops = count_ops(f);
            assert_eq!(ops.0, 1, "{fname}: poisoned alias must keep load");
            assert_eq!(ops.1, 2, "{fname}: poisoned alias must keep both stores");
        }
    }

    // 3. Pointer trace depth boundary: dist == 31 stays non-escaping, dist == 32 escapes.
    {
        let mut b = SsaModuleBuilder::new("memopt-10d-trace-depth", X86_64);
        for (fname, hops) in [("depth_31_safe", 31usize), ("depth_32_esc", 32)] {
            let mut f = b.begin_function(
                fname,
                Linkage::External,
                CallingConv::C,
                vec![],
                void_ty,
                false,
            );
            let entry = f.new_block("entry");
            f.set_entry(entry);
            let mut cur = f.emit(
                entry,
                ptr_ty,
                Inst::Alloca {
                    ty: i32_ty,
                    align: 4,
                    count: None,
                },
            );
            for _ in 0..hops {
                cur = f.emit(
                    entry,
                    ptr_ty,
                    Inst::BitCast {
                        val: cur,
                        to: ptr_ty,
                    },
                );
            }
            let c42 = f.emit(
                entry,
                i32_ty,
                Inst::ConstInt {
                    ty: i32_ty,
                    value: 42,
                },
            );
            f.emit(
                entry,
                void_ty,
                Inst::Store {
                    ptr: cur,
                    val: c42,
                    align: 4,
                    volatile: false,
                    atomic: None,
                },
            );
            f.terminate(entry, Term::Ret(None));
            b.finish_function(f);
        }
        let verified = verify_ssa(b.finish()).expect("valid trace depth module");
        let (opt, _) = run_single_pass(MemOptPass, verified);
        assert_eq!(
            count_ops(find_fn(&opt, "depth_31_safe")).1,
            0,
            "dist == 31 must stay non-escaping and allow exit DSE"
        );
        assert_eq!(
            count_ops(find_fn(&opt, "depth_32_esc")).1,
            1,
            "dist == 32 must conservatively escape and preserve store"
        );
    }

    // 4. Partial-byte DSE: i2/i4/i7/i12 must NOT kill i8/i16, same width kills itself, i8 kills i1, i16 kills i12.
    {
        let mut b = SsaModuleBuilder::new("memopt-10d-partial-dse", X86_64);
        let i2_ty = b.intern_type(SsaType::Int { bits: 2 });
        let i4_ty = b.intern_type(SsaType::Int { bits: 4 });
        let i7_ty = b.intern_type(SsaType::Int { bits: 7 });
        let i12_ty = b.intern_type(SsaType::Int { bits: 12 });
        let cases = [
            ("i2_no_kill_i8", i8_ty, i2_ty, 2usize),
            ("i4_no_kill_i8", i8_ty, i4_ty, 2),
            ("i7_no_kill_i8", i8_ty, i7_ty, 2),
            ("i12_no_kill_i16", i16_ty, i12_ty, 2),
            ("i7_kills_i7", i7_ty, i7_ty, 1),
            ("i12_kills_i12", i12_ty, i12_ty, 1),
            ("i8_kills_i1", i1_ty, i8_ty, 1),
            ("i16_kills_i12", i12_ty, i16_ty, 1),
        ];
        for (fname, first_ty, second_ty, _) in cases {
            let mut f = b.begin_function(
                fname,
                Linkage::External,
                CallingConv::C,
                vec![("p", ptr_ty)],
                void_ty,
                false,
            );
            let p = f.param_value(0);
            let entry = f.new_block("entry");
            f.set_entry(entry);
            let v1 = f.emit(
                entry,
                first_ty,
                Inst::ConstInt {
                    ty: first_ty,
                    value: 1,
                },
            );
            let v2 = f.emit(
                entry,
                second_ty,
                Inst::ConstInt {
                    ty: second_ty,
                    value: 0,
                },
            );
            f.emit(
                entry,
                void_ty,
                Inst::Store {
                    ptr: p,
                    val: v1,
                    align: 2,
                    volatile: false,
                    atomic: None,
                },
            );
            f.emit(
                entry,
                void_ty,
                Inst::Store {
                    ptr: p,
                    val: v2,
                    align: 2,
                    volatile: false,
                    atomic: None,
                },
            );
            f.terminate(entry, Term::Ret(None));
            b.finish_function(f);
        }
        let verified = verify_ssa(b.finish()).expect("valid partial dse module");
        let (opt, _) = run_single_pass(MemOptPass, verified);
        for (fname, _, _, expect_stores) in cases {
            assert_eq!(
                count_ops(find_fn(&opt, fname)).1,
                expect_stores,
                "{fname}: unexpected store count"
            );
        }
    }

    // 5. Volatile Memcpy/Memset backward DSE barriers + non-array GEP offset fallback.
    {
        let mut b = SsaModuleBuilder::new("memopt-10d-volatile-mem-ops", X86_64);
        let mut f = b.begin_function(
            "vol_memcpy_memset_dse",
            Linkage::External,
            CallingConv::C,
            vec![("dst", ptr_ty), ("src", ptr_ty)],
            void_ty,
            false,
        );
        let dst = f.param_value(0);
        let src = f.param_value(1);
        let entry = f.new_block("entry");
        f.set_entry(entry);
        let loc_a = f.emit(
            entry,
            ptr_ty,
            Inst::Alloca {
                ty: i32_ty,
                align: 4,
                count: None,
            },
        );
        let loc_b = f.emit(
            entry,
            ptr_ty,
            Inst::Alloca {
                ty: i32_ty,
                align: 4,
                count: None,
            },
        );
        let c1 = f.emit(
            entry,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 1,
            },
        );
        let c2 = f.emit(
            entry,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 2,
            },
        );
        let z8 = f.emit(
            entry,
            i8_ty,
            Inst::ConstInt {
                ty: i8_ty,
                value: 0,
            },
        );
        let len4 = f.emit(
            entry,
            i64_ty,
            Inst::ConstInt {
                ty: i64_ty,
                value: 4,
            },
        );
        let idx0 = f.emit(
            entry,
            i64_ty,
            Inst::ConstInt {
                ty: i64_ty,
                value: 0,
            },
        );
        // Store to loc_a observed by volatile memcpy src, store to loc_b observed by volatile memset dst.
        f.emit(
            entry,
            void_ty,
            Inst::Store {
                ptr: loc_a,
                val: c1,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.emit(
            entry,
            void_ty,
            Inst::Memcpy {
                dst,
                src: loc_a,
                len: len4,
                volatile: true,
                allow_overlap: false,
            },
        );
        f.emit(
            entry,
            void_ty,
            Inst::Store {
                ptr: loc_b,
                val: c2,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.emit(
            entry,
            void_ty,
            Inst::Memset {
                dst: loc_b,
                val: z8,
                len: len4,
                volatile: true,
            },
        );
        // Store to param followed by volatile memcpy/memset must stay preserved.
        f.emit(
            entry,
            void_ty,
            Inst::Store {
                ptr: dst,
                val: c1,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.emit(
            entry,
            void_ty,
            Inst::Memcpy {
                dst,
                src,
                len: len4,
                volatile: true,
                allow_overlap: false,
            },
        );
        f.emit(
            entry,
            void_ty,
            Inst::Store {
                ptr: dst,
                val: c2,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        // Non-array second GEP index exercises eval_gep_offset conservative None.
        let weird_gep = f.emit(
            entry,
            ptr_ty,
            Inst::Gep {
                base: dst,
                base_ty: i32_ty,
                indices: vec![GepIndex::Elem(idx0), GepIndex::Elem(idx0)],
            },
        );
        f.emit(
            entry,
            void_ty,
            Inst::Store {
                ptr: weird_gep,
                val: c1,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.emit(
            entry,
            void_ty,
            Inst::Memset {
                dst,
                val: z8,
                len: len4,
                volatile: true,
            },
        );
        f.emit(
            entry,
            void_ty,
            Inst::Store {
                ptr: dst,
                val: c2,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(entry, Term::Ret(None));
        b.finish_function(f);

        let mut raw = b.finish();
        MemOptPass.run_on_module(raw.data_mut());
        let vf = raw
            .data()
            .functions
            .iter()
            .map(|(_, f)| f)
            .find(|f| f.name == "vol_memcpy_memset_dse")
            .unwrap();
        let ops = count_ops(vf);
        assert!(
            ops.1 >= 5,
            "volatile memcpy/memset barriers must preserve preceding stores, got {} stores",
            ops.1
        );
    }
}

// TEST-V2-W11-11B-SROA-01
#[test]
fn test_v2_w11_11b_sroa_memcpy_and_nested_and_array() {
    use utiny_ir::ssa::{GepIndex, Mem2RegPass, SroaPass};

    let i32_ty = SsaTypeTable::I32;
    let i64_ty = SsaTypeTable::I64;
    let f64_ty = SsaTypeTable::F64;
    let ptr_ty = SsaTypeTable::PTR;
    let void_ty = SsaTypeTable::VOID;

    let mut b = SsaModuleBuilder::new("w11b-sroa-pos", X86_64);
    let pair_ty = b.intern_type(SsaType::Struct {
        name: Some("Pair".to_owned()),
        fields: vec![i32_ty, i32_ty],
        packed: false,
    });
    let inner_ty = b.intern_type(SsaType::Struct {
        name: Some("Inner11B".to_owned()),
        fields: vec![i32_ty, f64_ty],
        packed: false,
    });
    let outer_ty = b.intern_type(SsaType::Struct {
        name: Some("Outer11B".to_owned()),
        fields: vec![inner_ty, i32_ty],
        packed: false,
    });
    let l4_ty = b.intern_type(SsaType::Struct {
        name: None,
        fields: vec![i32_ty],
        packed: false,
    });
    let l3_ty = b.intern_type(SsaType::Struct {
        name: None,
        fields: vec![l4_ty],
        packed: false,
    });
    let l2_ty = b.intern_type(SsaType::Struct {
        name: None,
        fields: vec![l3_ty],
        packed: false,
    });
    let l1_ty = b.intern_type(SsaType::Struct {
        name: None,
        fields: vec![l2_ty],
        packed: false,
    });
    let arr4_ty = b.intern_type(SsaType::Array {
        elem: i32_ty,
        len: 4,
    });
    let s32_ty = b.intern_type(SsaType::Struct {
        name: Some("S32".to_owned()),
        fields: vec![i32_ty; 32],
        packed: false,
    });

    // 1. cand -> cand Memcpy (8 bytes)
    {
        let mut f = b.begin_function(
            "memcpy_cand_to_cand",
            Linkage::External,
            CallingConv::C,
            vec![("a", i32_ty), ("b", i32_ty)],
            i32_ty,
            false,
        );
        let a = f.param_value(0);
        let bv = f.param_value(1);
        let e = f.new_block("entry");
        f.set_entry(e);
        let s1 = f.alloca(e, pair_ty, 4);
        let s2 = f.alloca(e, pair_ty, 4);
        let z0 = f.emit(
            e,
            i64_ty,
            Inst::ConstInt {
                ty: i64_ty,
                value: 0,
            },
        );
        let sz8 = f.emit(
            e,
            i64_ty,
            Inst::ConstInt {
                ty: i64_ty,
                value: 8,
            },
        );
        let p0 = f.emit(
            e,
            ptr_ty,
            Inst::Gep {
                base: s1,
                base_ty: pair_ty,
                indices: vec![GepIndex::Elem(z0), GepIndex::Field(0)],
            },
        );
        let p1 = f.emit(
            e,
            ptr_ty,
            Inst::Gep {
                base: s1,
                base_ty: pair_ty,
                indices: vec![GepIndex::Elem(z0), GepIndex::Field(1)],
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Store {
                ptr: p0,
                val: a,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Store {
                ptr: p1,
                val: bv,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Memcpy {
                dst: s2,
                src: s1,
                len: sz8,
                volatile: false,
                allow_overlap: false,
            },
        );
        let q0 = f.emit(
            e,
            ptr_ty,
            Inst::Gep {
                base: s2,
                base_ty: pair_ty,
                indices: vec![GepIndex::Elem(z0), GepIndex::Field(0)],
            },
        );
        let q1 = f.emit(
            e,
            ptr_ty,
            Inst::Gep {
                base: s2,
                base_ty: pair_ty,
                indices: vec![GepIndex::Elem(z0), GepIndex::Field(1)],
            },
        );
        let l0 = f.emit(
            e,
            i32_ty,
            Inst::Load {
                ptr: q0,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        let l1 = f.emit(
            e,
            i32_ty,
            Inst::Load {
                ptr: q1,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        let sum = f.emit(
            e,
            i32_ty,
            Inst::BinOp {
                op: BinOp::Add,
                lhs: l0,
                rhs: l1,
            },
        );
        f.terminate(e, Term::Ret(Some(sum)));
        b.finish_function(f);
    }

    // 2. cand -> non-cand Memcpy (dst is param)
    {
        let mut f = b.begin_function(
            "memcpy_cand_to_param",
            Linkage::External,
            CallingConv::C,
            vec![("dst", ptr_ty), ("a", i32_ty), ("b", i32_ty)],
            void_ty,
            false,
        );
        let dst = f.param_value(0);
        let a = f.param_value(1);
        let bv = f.param_value(2);
        let e = f.new_block("entry");
        f.set_entry(e);
        let s = f.alloca(e, pair_ty, 4);
        let sz8 = f.emit(
            e,
            i64_ty,
            Inst::ConstInt {
                ty: i64_ty,
                value: 8,
            },
        );
        let p0 = f.emit(
            e,
            ptr_ty,
            Inst::Gep {
                base: s,
                base_ty: pair_ty,
                indices: vec![GepIndex::Field(0)],
            },
        );
        let p1 = f.emit(
            e,
            ptr_ty,
            Inst::Gep {
                base: s,
                base_ty: pair_ty,
                indices: vec![GepIndex::Field(1)],
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Store {
                ptr: p0,
                val: a,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Store {
                ptr: p1,
                val: bv,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Memcpy {
                dst,
                src: s,
                len: sz8,
                volatile: false,
                allow_overlap: false,
            },
        );
        f.terminate(e, Term::Ret(None));
        b.finish_function(f);
    }

    // 3. non-cand -> cand Memcpy (src is param)
    {
        let mut f = b.begin_function(
            "memcpy_param_to_cand",
            Linkage::External,
            CallingConv::C,
            vec![("src", ptr_ty)],
            i32_ty,
            false,
        );
        let src = f.param_value(0);
        let e = f.new_block("entry");
        f.set_entry(e);
        let s = f.alloca(e, pair_ty, 4);
        let sz8 = f.emit(
            e,
            i64_ty,
            Inst::ConstInt {
                ty: i64_ty,
                value: 8,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Memcpy {
                dst: s,
                src,
                len: sz8,
                volatile: false,
                allow_overlap: false,
            },
        );
        let p0 = f.emit(
            e,
            ptr_ty,
            Inst::Gep {
                base: s,
                base_ty: pair_ty,
                indices: vec![GepIndex::Field(0)],
            },
        );
        let p1 = f.emit(
            e,
            ptr_ty,
            Inst::Gep {
                base: s,
                base_ty: pair_ty,
                indices: vec![GepIndex::Field(1)],
            },
        );
        let l0 = f.emit(
            e,
            i32_ty,
            Inst::Load {
                ptr: p0,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        let l1 = f.emit(
            e,
            i32_ty,
            Inst::Load {
                ptr: p1,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        let sum = f.emit(
            e,
            i32_ty,
            Inst::BinOp {
                op: BinOp::Add,
                lhs: l0,
                rhs: l1,
            },
        );
        f.terminate(e, Term::Ret(Some(sum)));
        b.finish_function(f);
    }

    // 4. non-volatile self-copy Memcpy(s, s, 8) -> no-op dropped
    {
        let mut f = b.begin_function(
            "memcpy_self_noop",
            Linkage::External,
            CallingConv::C,
            vec![("a", i32_ty)],
            i32_ty,
            false,
        );
        let a = f.param_value(0);
        let e = f.new_block("entry");
        f.set_entry(e);
        let s = f.alloca(e, pair_ty, 4);
        let sz8 = f.emit(
            e,
            i64_ty,
            Inst::ConstInt {
                ty: i64_ty,
                value: 8,
            },
        );
        let p0 = f.emit(
            e,
            ptr_ty,
            Inst::Gep {
                base: s,
                base_ty: pair_ty,
                indices: vec![GepIndex::Field(0)],
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Store {
                ptr: p0,
                val: a,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Memcpy {
                dst: s,
                src: s,
                len: sz8,
                volatile: false,
                allow_overlap: true,
            },
        );
        let l0 = f.emit(
            e,
            i32_ty,
            Inst::Load {
                ptr: p0,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(e, Term::Ret(Some(l0)));
        b.finish_function(f);
    }

    // 5. Nested scalar struct with multi-index & chained GEPs
    {
        let mut f = b.begin_function(
            "nested_struct",
            Linkage::External,
            CallingConv::C,
            vec![("a", i32_ty), ("b", f64_ty), ("c", i32_ty)],
            i32_ty,
            false,
        );
        let a = f.param_value(0);
        let bv = f.param_value(1);
        let cv = f.param_value(2);
        let e = f.new_block("entry");
        f.set_entry(e);
        let s = f.alloca(e, outer_ty, 8);
        let z0 = f.emit(
            e,
            i64_ty,
            Inst::ConstInt {
                ty: i64_ty,
                value: 0,
            },
        );
        let pa = f.emit(
            e,
            ptr_ty,
            Inst::Gep {
                base: s,
                base_ty: outer_ty,
                indices: vec![GepIndex::Elem(z0), GepIndex::Field(0), GepIndex::Field(0)],
            },
        );
        let pin = f.emit(
            e,
            ptr_ty,
            Inst::Gep {
                base: s,
                base_ty: outer_ty,
                indices: vec![GepIndex::Elem(z0), GepIndex::Field(0)],
            },
        );
        let pb = f.emit(
            e,
            ptr_ty,
            Inst::Gep {
                base: pin,
                base_ty: inner_ty,
                indices: vec![GepIndex::Elem(z0), GepIndex::Field(1)],
            },
        );
        let pc = f.emit(
            e,
            ptr_ty,
            Inst::Gep {
                base: s,
                base_ty: outer_ty,
                indices: vec![GepIndex::Field(1)],
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Store {
                ptr: pa,
                val: a,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Store {
                ptr: pb,
                val: bv,
                align: 8,
                volatile: false,
                atomic: None,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Store {
                ptr: pc,
                val: cv,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        let la = f.emit(
            e,
            i32_ty,
            Inst::Load {
                ptr: pa,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        let _lb = f.emit(
            e,
            f64_ty,
            Inst::Load {
                ptr: pb,
                ty: f64_ty,
                align: 8,
                volatile: false,
                atomic: None,
            },
        );
        let lc = f.emit(
            e,
            i32_ty,
            Inst::Load {
                ptr: pc,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        let sum = f.emit(
            e,
            i32_ty,
            Inst::BinOp {
                op: BinOp::Add,
                lhs: la,
                rhs: lc,
            },
        );
        f.terminate(e, Term::Ret(Some(sum)));
        b.finish_function(f);
    }

    // 6. Depth-4 nested struct
    {
        let mut f = b.begin_function(
            "nested_depth4",
            Linkage::External,
            CallingConv::C,
            vec![("x", i32_ty)],
            i32_ty,
            false,
        );
        let x = f.param_value(0);
        let e = f.new_block("entry");
        f.set_entry(e);
        let s = f.alloca(e, l1_ty, 4);
        let p = f.emit(
            e,
            ptr_ty,
            Inst::Gep {
                base: s,
                base_ty: l1_ty,
                indices: vec![
                    GepIndex::Field(0),
                    GepIndex::Field(0),
                    GepIndex::Field(0),
                    GepIndex::Field(0),
                ],
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Store {
                ptr: p,
                val: x,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        let v = f.emit(
            e,
            i32_ty,
            Inst::Load {
                ptr: p,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(e, Term::Ret(Some(v)));
        b.finish_function(f);
    }

    // 7. Small fixed scalar array [4 x i32] with const GEP + Memcpy
    {
        let mut f = b.begin_function(
            "scalar_array_4",
            Linkage::External,
            CallingConv::C,
            vec![("src", ptr_ty), ("v", i32_ty)],
            i32_ty,
            false,
        );
        let src = f.param_value(0);
        let v = f.param_value(1);
        let e = f.new_block("entry");
        f.set_entry(e);
        let arr = f.alloca(e, arr4_ty, 4);
        let z0 = f.emit(
            e,
            i64_ty,
            Inst::ConstInt {
                ty: i64_ty,
                value: 0,
            },
        );
        let i2 = f.emit(
            e,
            i64_ty,
            Inst::ConstInt {
                ty: i64_ty,
                value: 2,
            },
        );
        let sz16 = f.emit(
            e,
            i64_ty,
            Inst::ConstInt {
                ty: i64_ty,
                value: 16,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Memcpy {
                dst: arr,
                src,
                len: sz16,
                volatile: false,
                allow_overlap: false,
            },
        );
        let p2 = f.emit(
            e,
            ptr_ty,
            Inst::Gep {
                base: arr,
                base_ty: arr4_ty,
                indices: vec![GepIndex::Elem(z0), GepIndex::Elem(i2)],
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Store {
                ptr: p2,
                val: v,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        let p0 = f.emit(
            e,
            ptr_ty,
            Inst::Gep {
                base: arr,
                base_ty: i32_ty,
                indices: vec![GepIndex::Elem(z0)],
            },
        );
        let l0 = f.emit(
            e,
            i32_ty,
            Inst::Load {
                ptr: p0,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        let l2 = f.emit(
            e,
            i32_ty,
            Inst::Load {
                ptr: p2,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        let sum = f.emit(
            e,
            i32_ty,
            Inst::BinOp {
                op: BinOp::Add,
                lhs: l0,
                rhs: l2,
            },
        );
        f.terminate(e, Term::Ret(Some(sum)));
        b.finish_function(f);
    }

    // 8. 32-field struct (at MAX_SROA_FIELDS = 32 cap)
    {
        let mut f = b.begin_function(
            "struct_32_fields",
            Linkage::External,
            CallingConv::C,
            vec![("v", i32_ty)],
            i32_ty,
            false,
        );
        let v = f.param_value(0);
        let e = f.new_block("entry");
        f.set_entry(e);
        let s = f.alloca(e, s32_ty, 4);
        let p31 = f.emit(
            e,
            ptr_ty,
            Inst::Gep {
                base: s,
                base_ty: s32_ty,
                indices: vec![GepIndex::Field(31)],
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Store {
                ptr: p31,
                val: v,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        let out = f.emit(
            e,
            i32_ty,
            Inst::Load {
                ptr: p31,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(e, Term::Ret(Some(out)));
        b.finish_function(f);
    }

    let verified = verify_ssa(b.finish()).expect("w11b sroa pos must verify");
    let (sroa_out, stats) = run_single_pass(SroaPass, verified);
    assert!(stats.changed_passes > 0);
    let (m2r_out, _) = run_single_pass(Mem2RegPass, sroa_out.clone());
    let (opt, _) = run_single_pass(DcePass, m2r_out);

    for name in [
        "memcpy_cand_to_cand",
        "memcpy_cand_to_param",
        "memcpy_param_to_cand",
        "memcpy_self_noop",
        "nested_struct",
        "nested_depth4",
        "scalar_array_4",
        "struct_32_fields",
    ] {
        let f = find_fn(&opt, name);
        assert_eq!(
            count_insts_matching(f, |i| matches!(i, Inst::Alloca { .. })),
            0,
            "{name} must have 0 allocas after SROA + Mem2Reg, got IR:\n{opt}"
        );
        assert_eq!(
            count_insts_matching(f, |i| matches!(i, Inst::Memcpy { .. })),
            0,
            "{name} must have 0 memcpys after SROA"
        );
    }
    // Check non-cand Memcpy sides used align=1 for soundness.
    let c2p = find_fn(&sroa_out, "memcpy_cand_to_param");
    assert!(
        c2p.blocks
            .iter()
            .flat_map(|(_, bl)| &bl.insts)
            .any(|n| matches!(n.inst, Inst::Store { align: 1, .. })),
        "cand->param memcpy decomposition must emit align=1 stores to non-candidate ptr"
    );
    let p2c = find_fn(&sroa_out, "memcpy_param_to_cand");
    assert!(
        p2c.blocks
            .iter()
            .flat_map(|(_, bl)| &bl.insts)
            .any(|n| matches!(n.inst, Inst::Load { align: 1, .. })),
        "param->cand memcpy decomposition must emit align=1 loads from non-candidate ptr"
    );
}

// TEST-V2-W11-11B-SROA-02
#[test]
fn test_v2_w11_11b_sroa_soundness_rejections() {
    use utiny_ir::ssa::{GepIndex, SroaPass};

    let i1_ty = SsaTypeTable::I1;
    let i32_ty = SsaTypeTable::I32;
    let i64_ty = SsaTypeTable::I64;
    let f64_ty = SsaTypeTable::F64;
    let ptr_ty = SsaTypeTable::PTR;
    let void_ty = SsaTypeTable::VOID;

    let mut b = SsaModuleBuilder::new("w11b-sroa-neg", X86_64);
    let take_ptr = b.declare_function("take_ptr_11b", CallingConv::C, vec![ptr_ty], void_ty, false);
    let pair_ty = b.intern_type(SsaType::Struct {
        name: Some("PairN".to_owned()),
        fields: vec![i32_ty, i32_ty],
        packed: false,
    });
    let f64_box = b.intern_type(SsaType::Struct {
        name: Some("F64Box".to_owned()),
        fields: vec![f64_ty],
        packed: false,
    });
    let partial_ty = b.intern_type(SsaType::Struct {
        name: Some("PartialInt".to_owned()),
        fields: vec![i1_ty, i32_ty],
        packed: false,
    });
    let arr4_ty = b.intern_type(SsaType::Array {
        elem: i32_ty,
        len: 4,
    });
    let arr9_ty = b.intern_type(SsaType::Array {
        elem: i32_ty,
        len: 9,
    });
    let d5 = {
        let a = b.intern_type(SsaType::Struct {
            name: None,
            fields: vec![i32_ty],
            packed: false,
        });
        let a = b.intern_type(SsaType::Struct {
            name: None,
            fields: vec![a],
            packed: false,
        });
        let a = b.intern_type(SsaType::Struct {
            name: None,
            fields: vec![a],
            packed: false,
        });
        let a = b.intern_type(SsaType::Struct {
            name: None,
            fields: vec![a],
            packed: false,
        });
        b.intern_type(SsaType::Struct {
            name: None,
            fields: vec![a],
            packed: false,
        })
    };
    let big17 = b.intern_type(SsaType::Struct {
        name: None,
        fields: vec![i32_ty; 17],
        packed: false,
    });
    let big16 = b.intern_type(SsaType::Struct {
        name: None,
        fields: vec![i32_ty; 16],
        packed: false,
    });
    let nested_33 = b.intern_type(SsaType::Struct {
        name: Some("Nested33".to_owned()),
        fields: vec![big17, big16],
        packed: false,
    });

    // 1. volatile Memcpy
    {
        let mut f = b.begin_function(
            "rej_vol_memcpy",
            Linkage::External,
            CallingConv::C,
            vec![("src", ptr_ty)],
            i32_ty,
            false,
        );
        let src = f.param_value(0);
        let e = f.new_block("entry");
        f.set_entry(e);
        let s = f.alloca(e, pair_ty, 4);
        let sz8 = f.emit(
            e,
            i64_ty,
            Inst::ConstInt {
                ty: i64_ty,
                value: 8,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Memcpy {
                dst: s,
                src,
                len: sz8,
                volatile: true,
                allow_overlap: false,
            },
        );
        let v = f.emit(
            e,
            i32_ty,
            Inst::Load {
                ptr: s,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(e, Term::Ret(Some(v)));
        b.finish_function(f);
    }

    // 2. mismatched-length Memcpy
    {
        let mut f = b.begin_function(
            "rej_badlen_memcpy",
            Linkage::External,
            CallingConv::C,
            vec![("src", ptr_ty)],
            i32_ty,
            false,
        );
        let src = f.param_value(0);
        let e = f.new_block("entry");
        f.set_entry(e);
        let s = f.alloca(e, pair_ty, 4);
        let sz4 = f.emit(
            e,
            i64_ty,
            Inst::ConstInt {
                ty: i64_ty,
                value: 4,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Memcpy {
                dst: s,
                src,
                len: sz4,
                volatile: false,
                allow_overlap: false,
            },
        );
        let v = f.emit(
            e,
            i32_ty,
            Inst::Load {
                ptr: s,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(e, Term::Ret(Some(v)));
        b.finish_function(f);
    }

    // 3. dynamic-length Memcpy
    {
        let mut f = b.begin_function(
            "rej_dynlen_memcpy",
            Linkage::External,
            CallingConv::C,
            vec![("src", ptr_ty), ("n", i64_ty)],
            i32_ty,
            false,
        );
        let src = f.param_value(0);
        let n = f.param_value(1);
        let e = f.new_block("entry");
        f.set_entry(e);
        let s = f.alloca(e, pair_ty, 4);
        emit_void(
            &mut f,
            e,
            Inst::Memcpy {
                dst: s,
                src,
                len: n,
                volatile: false,
                allow_overlap: false,
            },
        );
        let v = f.emit(
            e,
            i32_ty,
            Inst::Load {
                ptr: s,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(e, Term::Ret(Some(v)));
        b.finish_function(f);
    }

    // 4. cand -> cand mismatched layout Memcpy ({i32, i32} -> {f64})
    {
        let mut f = b.begin_function(
            "rej_mismatched_layout_memcpy",
            Linkage::External,
            CallingConv::C,
            vec![("a", i32_ty)],
            f64_ty,
            false,
        );
        let a = f.param_value(0);
        let e = f.new_block("entry");
        f.set_entry(e);
        let s1 = f.alloca(e, pair_ty, 4);
        let s2 = f.alloca(e, f64_box, 8);
        let sz8 = f.emit(
            e,
            i64_ty,
            Inst::ConstInt {
                ty: i64_ty,
                value: 8,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Store {
                ptr: s1,
                val: a,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Memcpy {
                dst: s2,
                src: s1,
                len: sz8,
                volatile: false,
                allow_overlap: false,
            },
        );
        let v = f.emit(
            e,
            f64_ty,
            Inst::Load {
                ptr: s2,
                ty: f64_ty,
                align: 8,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(e, Term::Ret(Some(v)));
        b.finish_function(f);
    }

    // 5. partial-byte int field in non-cand Memcpy
    {
        let mut f = b.begin_function(
            "rej_partial_int_memcpy",
            Linkage::External,
            CallingConv::C,
            vec![("src", ptr_ty)],
            i32_ty,
            false,
        );
        let src = f.param_value(0);
        let e = f.new_block("entry");
        f.set_entry(e);
        let s = f.alloca(e, partial_ty, 4);
        let sz8 = f.emit(
            e,
            i64_ty,
            Inst::ConstInt {
                ty: i64_ty,
                value: 8,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Memcpy {
                dst: s,
                src,
                len: sz8,
                volatile: false,
                allow_overlap: false,
            },
        );
        let p1 = f.emit(
            e,
            ptr_ty,
            Inst::Gep {
                base: s,
                base_ty: partial_ty,
                indices: vec![GepIndex::Field(1)],
            },
        );
        let v = f.emit(
            e,
            i32_ty,
            Inst::Load {
                ptr: p1,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(e, Term::Ret(Some(v)));
        b.finish_function(f);
    }

    // 6. overlapping i64 load spanning two i32 fields
    {
        let mut f = b.begin_function(
            "rej_spanning_load",
            Linkage::External,
            CallingConv::C,
            vec![("a", i32_ty)],
            i64_ty,
            false,
        );
        let a = f.param_value(0);
        let e = f.new_block("entry");
        f.set_entry(e);
        let s = f.alloca(e, pair_ty, 4);
        emit_void(
            &mut f,
            e,
            Inst::Store {
                ptr: s,
                val: a,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        let v = f.emit(
            e,
            i64_ty,
            Inst::Load {
                ptr: s,
                ty: i64_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(e, Term::Ret(Some(v)));
        b.finish_function(f);
    }

    // 7. dynamic array index
    {
        let mut f = b.begin_function(
            "rej_dyn_array_idx",
            Linkage::External,
            CallingConv::C,
            vec![("i", i64_ty)],
            i32_ty,
            false,
        );
        let idx = f.param_value(0);
        let e = f.new_block("entry");
        f.set_entry(e);
        let arr = f.alloca(e, arr4_ty, 4);
        let z0 = f.emit(
            e,
            i64_ty,
            Inst::ConstInt {
                ty: i64_ty,
                value: 0,
            },
        );
        let p = f.emit(
            e,
            ptr_ty,
            Inst::Gep {
                base: arr,
                base_ty: arr4_ty,
                indices: vec![GepIndex::Elem(z0), GepIndex::Elem(idx)],
            },
        );
        let v = f.emit(
            e,
            i32_ty,
            Inst::Load {
                ptr: p,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(e, Term::Ret(Some(v)));
        b.finish_function(f);
    }

    // 8. OOB array index
    {
        let mut f = b.begin_function(
            "rej_oob_array_idx",
            Linkage::External,
            CallingConv::C,
            vec![],
            i32_ty,
            false,
        );
        let e = f.new_block("entry");
        f.set_entry(e);
        let arr = f.alloca(e, arr4_ty, 4);
        let z0 = f.emit(
            e,
            i64_ty,
            Inst::ConstInt {
                ty: i64_ty,
                value: 0,
            },
        );
        let i4 = f.emit(
            e,
            i64_ty,
            Inst::ConstInt {
                ty: i64_ty,
                value: 4,
            },
        );
        let p = f.emit(
            e,
            ptr_ty,
            Inst::Gep {
                base: arr,
                base_ty: arr4_ty,
                indices: vec![GepIndex::Elem(z0), GepIndex::Elem(i4)],
            },
        );
        let v = f.emit(
            e,
            i32_ty,
            Inst::Load {
                ptr: p,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(e, Term::Ret(Some(v)));
        b.finish_function(f);
    }

    // 9. array len > 8
    {
        let mut f = b.begin_function(
            "rej_array_len9",
            Linkage::External,
            CallingConv::C,
            vec![],
            i32_ty,
            false,
        );
        let e = f.new_block("entry");
        f.set_entry(e);
        let arr = f.alloca(e, arr9_ty, 4);
        let z0 = f.emit(
            e,
            i64_ty,
            Inst::ConstInt {
                ty: i64_ty,
                value: 0,
            },
        );
        let p = f.emit(
            e,
            ptr_ty,
            Inst::Gep {
                base: arr,
                base_ty: arr9_ty,
                indices: vec![GepIndex::Elem(z0), GepIndex::Elem(z0)],
            },
        );
        let v = f.emit(
            e,
            i32_ty,
            Inst::Load {
                ptr: p,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(e, Term::Ret(Some(v)));
        b.finish_function(f);
    }

    // 10. escaped array pointer
    {
        let mut f = b.begin_function(
            "rej_escaped_array",
            Linkage::External,
            CallingConv::C,
            vec![],
            i32_ty,
            false,
        );
        let e = f.new_block("entry");
        f.set_entry(e);
        let arr = f.alloca(e, arr4_ty, 4);
        emit_void(
            &mut f,
            e,
            Inst::Call {
                callee: take_ptr,
                args: vec![arr],
            },
        );
        let v = f.emit(
            e,
            i32_ty,
            Inst::Load {
                ptr: arr,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(e, Term::Ret(Some(v)));
        b.finish_function(f);
    }

    // 11. depth-5 nested struct
    {
        let mut f = b.begin_function(
            "rej_depth5",
            Linkage::External,
            CallingConv::C,
            vec![],
            i32_ty,
            false,
        );
        let e = f.new_block("entry");
        f.set_entry(e);
        let s = f.alloca(e, d5, 4);
        let p = f.emit(
            e,
            ptr_ty,
            Inst::Gep {
                base: s,
                base_ty: d5,
                indices: vec![
                    GepIndex::Field(0),
                    GepIndex::Field(0),
                    GepIndex::Field(0),
                    GepIndex::Field(0),
                    GepIndex::Field(0),
                ],
            },
        );
        let v = f.emit(
            e,
            i32_ty,
            Inst::Load {
                ptr: p,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(e, Term::Ret(Some(v)));
        b.finish_function(f);
    }

    // 12. nested struct with 33 total scalar leaves
    {
        let mut f = b.begin_function(
            "rej_nested_33",
            Linkage::External,
            CallingConv::C,
            vec![],
            i32_ty,
            false,
        );
        let e = f.new_block("entry");
        f.set_entry(e);
        let s = f.alloca(e, nested_33, 4);
        let p = f.emit(
            e,
            ptr_ty,
            Inst::Gep {
                base: s,
                base_ty: nested_33,
                indices: vec![GepIndex::Field(0), GepIndex::Field(0)],
            },
        );
        let v = f.emit(
            e,
            i32_ty,
            Inst::Load {
                ptr: p,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(e, Term::Ret(Some(v)));
        b.finish_function(f);
    }

    // 13. derived interior GEP passed to Memcpy
    {
        let mut f = b.begin_function(
            "rej_derived_gep_memcpy",
            Linkage::External,
            CallingConv::C,
            vec![("src", ptr_ty)],
            i32_ty,
            false,
        );
        let src = f.param_value(0);
        let e = f.new_block("entry");
        f.set_entry(e);
        let s = f.alloca(e, pair_ty, 4);
        let p = f.emit(
            e,
            ptr_ty,
            Inst::Gep {
                base: s,
                base_ty: pair_ty,
                indices: vec![GepIndex::Field(0)],
            },
        );
        let sz8 = f.emit(
            e,
            i64_ty,
            Inst::ConstInt {
                ty: i64_ty,
                value: 8,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Memcpy {
                dst: p,
                src,
                len: sz8,
                volatile: false,
                allow_overlap: false,
            },
        );
        let v = f.emit(
            e,
            i32_ty,
            Inst::Load {
                ptr: p,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(e, Term::Ret(Some(v)));
        b.finish_function(f);
    }

    let verified = verify_ssa(b.finish()).expect("w11b sroa neg must verify");
    let (opt, stats) = run_single_pass(SroaPass, verified);
    assert_eq!(
        stats.changed_passes, 0,
        "SroaPass must reject every unsafe w11b candidate"
    );
    for (name, expected_allocas) in [
        ("rej_vol_memcpy", 1),
        ("rej_badlen_memcpy", 1),
        ("rej_dynlen_memcpy", 1),
        ("rej_mismatched_layout_memcpy", 2),
        ("rej_partial_int_memcpy", 1),
        ("rej_spanning_load", 1),
        ("rej_dyn_array_idx", 1),
        ("rej_oob_array_idx", 1),
        ("rej_array_len9", 1),
        ("rej_escaped_array", 1),
        ("rej_depth5", 1),
        ("rej_nested_33", 1),
        ("rej_derived_gep_memcpy", 1),
    ] {
        assert_eq!(
            count_insts_matching(find_fn(&opt, name), |i| matches!(i, Inst::Alloca { .. })),
            expected_allocas,
            "{name} must preserve its original alloca(s)"
        );
    }
}

// TEST-V2-W11-11B-MEMOPT-01
#[test]
fn test_v2_w11_11b_memopt_cross_block_and_memset_dse() {
    use utiny_ir::ssa::{GepIndex, MemOptPass};

    let i8_ty = SsaTypeTable::I8;
    let i32_ty = SsaTypeTable::I32;
    let i64_ty = SsaTypeTable::I64;
    let f64_ty = SsaTypeTable::F64;
    let ptr_ty = SsaTypeTable::PTR;
    let void_ty = SsaTypeTable::VOID;

    let mut b = SsaModuleBuilder::new("w11b-memopt-pos", X86_64);
    let arr32 = b.intern_type(SsaType::Array {
        elem: i8_ty,
        len: 32,
    });

    // 1. Single-predecessor dominator chain store->load & redundant load forwarding
    {
        let mut f = b.begin_function(
            "dom_chain_fwd",
            Linkage::External,
            CallingConv::C,
            vec![("p", ptr_ty), ("q", ptr_ty), ("v", i32_ty)],
            i32_ty,
            false,
        );
        let p = f.param_value(0);
        let q = f.param_value(1);
        let v = f.param_value(2);
        let entry = f.new_block("entry");
        let mid = f.new_block("mid");
        let exit = f.new_block("exit");
        f.set_entry(entry);
        let c1 = f.emit(
            entry,
            i64_ty,
            Inst::ConstInt {
                ty: i64_ty,
                value: 1,
            },
        );
        let a = f.alloca(entry, i32_ty, 4);
        emit_void(
            &mut f,
            entry,
            Inst::Store {
                ptr: a,
                val: v,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        let ql1 = f.emit(
            entry,
            i32_ty,
            Inst::Load {
                ptr: q,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        emit_void(
            &mut f,
            entry,
            Inst::Store {
                ptr: p,
                val: ql1,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        let _ = c1;
        f.terminate(entry, Term::Br(mid));
        let la = f.emit(
            mid,
            i32_ty,
            Inst::Load {
                ptr: a,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(mid, Term::Br(exit));
        let lp = f.emit(
            exit,
            i32_ty,
            Inst::Load {
                ptr: p,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        let sum = f.emit(
            exit,
            i32_ty,
            Inst::BinOp {
                op: BinOp::Add,
                lhs: la,
                rhs: lp,
            },
        );
        f.terminate(exit, Term::Ret(Some(sum)));
        b.finish_function(f);
    }

    // 2. Memset(0) zero forwarding for int, float, and ptr
    {
        let mut f = b.begin_function(
            "memset_zero_fwd",
            Linkage::External,
            CallingConv::C,
            vec![("p", ptr_ty)],
            i64_ty,
            false,
        );
        let p = f.param_value(0);
        let entry = f.new_block("entry");
        let cont = f.new_block("cont");
        f.set_entry(entry);
        let z8 = f.emit(
            entry,
            i8_ty,
            Inst::ConstInt {
                ty: i8_ty,
                value: 0,
            },
        );
        let sz32 = f.emit(
            entry,
            i64_ty,
            Inst::ConstInt {
                ty: i64_ty,
                value: 32,
            },
        );
        let off8 = f.emit(
            entry,
            i64_ty,
            Inst::ConstInt {
                ty: i64_ty,
                value: 8,
            },
        );
        let off16 = f.emit(
            entry,
            i64_ty,
            Inst::ConstInt {
                ty: i64_ty,
                value: 16,
            },
        );
        emit_void(
            &mut f,
            entry,
            Inst::Memset {
                dst: p,
                val: z8,
                len: sz32,
                volatile: false,
            },
        );
        f.terminate(entry, Term::Br(cont));
        let li = f.emit(
            cont,
            i64_ty,
            Inst::Load {
                ptr: p,
                ty: i64_ty,
                align: 8,
                volatile: false,
                atomic: None,
            },
        );
        let pf = f.emit(
            cont,
            ptr_ty,
            Inst::Gep {
                base: p,
                base_ty: i8_ty,
                indices: vec![GepIndex::Elem(off8)],
            },
        );
        let _lf = f.emit(
            cont,
            f64_ty,
            Inst::Load {
                ptr: pf,
                ty: f64_ty,
                align: 8,
                volatile: false,
                atomic: None,
            },
        );
        let pp = f.emit(
            cont,
            ptr_ty,
            Inst::Gep {
                base: p,
                base_ty: i8_ty,
                indices: vec![GepIndex::Elem(off16)],
            },
        );
        let _lp = f.emit(
            cont,
            ptr_ty,
            Inst::Load {
                ptr: pp,
                ty: ptr_ty,
                align: 8,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(cont, Term::Ret(Some(li)));
        b.finish_function(f);
    }

    // 3. Range-precise Memset/Memcpy does NOT kill sibling field at offset 16
    {
        let mut f = b.begin_function(
            "range_precise_kill",
            Linkage::External,
            CallingConv::C,
            vec![("p", ptr_ty), ("q", ptr_ty), ("v", i32_ty)],
            i32_ty,
            false,
        );
        let p = f.param_value(0);
        let q = f.param_value(1);
        let v = f.param_value(2);
        let e = f.new_block("entry");
        f.set_entry(e);
        let z8 = f.emit(
            e,
            i8_ty,
            Inst::ConstInt {
                ty: i8_ty,
                value: 0,
            },
        );
        let sz8 = f.emit(
            e,
            i64_ty,
            Inst::ConstInt {
                ty: i64_ty,
                value: 8,
            },
        );
        let off16 = f.emit(
            e,
            i64_ty,
            Inst::ConstInt {
                ty: i64_ty,
                value: 16,
            },
        );
        let p16 = f.emit(
            e,
            ptr_ty,
            Inst::Gep {
                base: p,
                base_ty: i8_ty,
                indices: vec![GepIndex::Elem(off16)],
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Store {
                ptr: p16,
                val: v,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Memset {
                dst: p,
                val: z8,
                len: sz8,
                volatile: false,
            },
        );
        let l1 = f.emit(
            e,
            i32_ty,
            Inst::Load {
                ptr: p16,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Memcpy {
                dst: p,
                src: q,
                len: sz8,
                volatile: false,
                allow_overlap: false,
            },
        );
        let l2 = f.emit(
            e,
            i32_ty,
            Inst::Load {
                ptr: p16,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        let sum = f.emit(
            e,
            i32_ty,
            Inst::BinOp {
                op: BinOp::Add,
                lhs: l1,
                rhs: l2,
            },
        );
        f.terminate(e, Term::Ret(Some(sum)));
        b.finish_function(f);
    }

    // 4. Backward DSE for dead Memset/Memcpy before Ret and overwritten by later ops
    {
        let mut f = b.begin_function(
            "dse_dead_memops_ret",
            Linkage::External,
            CallingConv::C,
            vec![("v", i32_ty)],
            void_ty,
            false,
        );
        let v = f.param_value(0);
        let e = f.new_block("entry");
        f.set_entry(e);
        let a = f.alloca(e, arr32, 8);
        let c = f.alloca(e, arr32, 8);
        let z8 = f.emit(
            e,
            i8_ty,
            Inst::ConstInt {
                ty: i8_ty,
                value: 0,
            },
        );
        let sz16 = f.emit(
            e,
            i64_ty,
            Inst::ConstInt {
                ty: i64_ty,
                value: 16,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Store {
                ptr: a,
                val: v,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Memcpy {
                dst: c,
                src: a,
                len: sz16,
                volatile: false,
                allow_overlap: false,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Memset {
                dst: c,
                val: z8,
                len: sz16,
                volatile: false,
            },
        );
        f.terminate(e, Term::Ret(None));
        b.finish_function(f);
    }

    {
        let mut f = b.begin_function(
            "dse_overwrite_memops",
            Linkage::External,
            CallingConv::C,
            vec![("p", ptr_ty), ("q", ptr_ty), ("v", i32_ty)],
            void_ty,
            false,
        );
        let p = f.param_value(0);
        let q = f.param_value(1);
        let v = f.param_value(2);
        let e = f.new_block("entry");
        f.set_entry(e);
        let z8 = f.emit(
            e,
            i8_ty,
            Inst::ConstInt {
                ty: i8_ty,
                value: 0,
            },
        );
        let o8 = f.emit(
            e,
            i8_ty,
            Inst::ConstInt {
                ty: i8_ty,
                value: 1,
            },
        );
        let sz8 = f.emit(
            e,
            i64_ty,
            Inst::ConstInt {
                ty: i64_ty,
                value: 8,
            },
        );
        let sz16 = f.emit(
            e,
            i64_ty,
            Inst::ConstInt {
                ty: i64_ty,
                value: 16,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Store {
                ptr: p,
                val: v,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Memset {
                dst: p,
                val: z8,
                len: sz8,
                volatile: false,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Memcpy {
                dst: p,
                src: q,
                len: sz8,
                volatile: false,
                allow_overlap: false,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Memset {
                dst: p,
                val: o8,
                len: sz16,
                volatile: false,
            },
        );
        f.terminate(e, Term::Ret(None));
        b.finish_function(f);
    }

    let verified = verify_ssa(b.finish()).expect("w11b memopt pos must verify");
    let (opt, _) = run_single_pass(MemOptPass, verified);

    assert_eq!(
        count_insts_matching(find_fn(&opt, "dom_chain_fwd"), |i| matches!(
            i,
            Inst::Load { .. }
        )),
        1,
        "dom_chain_fwd must forward both a and p across single-pred dom chain"
    );
    assert_eq!(
        count_insts_matching(find_fn(&opt, "memset_zero_fwd"), |i| matches!(
            i,
            Inst::Load { .. }
        )),
        0,
        "memset_zero_fwd must fold i64, f64, and ptr loads to 0/0.0/null"
    );
    assert_eq!(
        count_insts_matching(find_fn(&opt, "range_precise_kill"), |i| matches!(
            i,
            Inst::Load { .. }
        )),
        0,
        "range-precise memset/memcpy on [0,8) must preserve store at offset 16"
    );
    assert_eq!(
        count_insts_matching(find_fn(&opt, "dse_dead_memops_ret"), |i| matches!(
            i,
            Inst::Memcpy { .. } | Inst::Memset { .. } | Inst::Store { .. }
        )),
        0,
        "dead memcpy/memset before Ret (and dead src store) must be eliminated"
    );
    let ov = find_fn(&opt, "dse_overwrite_memops");
    assert_eq!(
        count_insts_matching(ov, |i| matches!(
            i,
            Inst::Memcpy { .. } | Inst::Store { .. }
        )),
        0,
        "store/memcpy covered by later wider memset must be eliminated"
    );
    assert_eq!(
        count_insts_matching(ov, |i| matches!(i, Inst::Memset { .. })),
        1,
        "only final covering memset must remain"
    );
}

// TEST-V2-W11-11B-MEMOPT-02
#[test]
fn test_v2_w11_11b_memopt_soundness_guards() {
    use utiny_ir::ssa::MemOptPass;

    let i1_ty = SsaTypeTable::I1;
    let i8_ty = SsaTypeTable::I8;
    let i32_ty = SsaTypeTable::I32;
    let i64_ty = SsaTypeTable::I64;
    let ptr_ty = SsaTypeTable::PTR;
    let void_ty = SsaTypeTable::VOID;

    let mut b = SsaModuleBuilder::new("w11b-memopt-neg", X86_64);
    let arr16 = b.intern_type(SsaType::Array {
        elem: i8_ty,
        len: 16,
    });

    // 1. Diamond: then-branch store must NOT leak into else or merge
    {
        let mut f = b.begin_function(
            "diamond_no_leak",
            Linkage::External,
            CallingConv::C,
            vec![("p", ptr_ty), ("c", i1_ty), ("v", i32_ty)],
            i32_ty,
            false,
        );
        let p = f.param_value(0);
        let cond = f.param_value(1);
        let v = f.param_value(2);
        let entry = f.new_block("entry");
        let then_bb = f.new_block("then");
        let else_bb = f.new_block("else");
        let merge_bb = f.new_block("merge");
        f.set_entry(entry);
        f.terminate(
            entry,
            Term::CondBr {
                cond,
                then_bb,
                else_bb,
            },
        );
        emit_void(
            &mut f,
            then_bb,
            Inst::Store {
                ptr: p,
                val: v,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(then_bb, Term::Br(merge_bb));
        let le = f.emit(
            else_bb,
            i32_ty,
            Inst::Load {
                ptr: p,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        let _ = le;
        f.terminate(else_bb, Term::Br(merge_bb));
        let lm = f.emit(
            merge_bb,
            i32_ty,
            Inst::Load {
                ptr: p,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(merge_bb, Term::Ret(Some(lm)));
        b.finish_function(f);
    }

    // 2. Loop header: pre-loop store must NOT forward across backedge
    {
        let mut f = b.begin_function(
            "loop_no_stale_fwd",
            Linkage::External,
            CallingConv::C,
            vec![("p", ptr_ty), ("c", i1_ty), ("v1", i32_ty), ("v2", i32_ty)],
            i32_ty,
            false,
        );
        let p = f.param_value(0);
        let cond = f.param_value(1);
        let v1 = f.param_value(2);
        let v2 = f.param_value(3);
        let entry = f.new_block("entry");
        let loop_bb = f.new_block("loop");
        let exit_bb = f.new_block("exit");
        f.set_entry(entry);
        emit_void(
            &mut f,
            entry,
            Inst::Store {
                ptr: p,
                val: v1,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(entry, Term::Br(loop_bb));
        let lv = f.emit(
            loop_bb,
            i32_ty,
            Inst::Load {
                ptr: p,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        emit_void(
            &mut f,
            loop_bb,
            Inst::Store {
                ptr: p,
                val: v2,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(
            loop_bb,
            Term::CondBr {
                cond,
                then_bb: loop_bb,
                else_bb: exit_bb,
            },
        );
        f.terminate(exit_bb, Term::Ret(Some(lv)));
        b.finish_function(f);
    }

    // 3. Non-zero memset, partial-byte i1 load, and under-covered i64 load must NOT fold
    {
        let mut f = b.begin_function(
            "memset_no_bad_fold",
            Linkage::External,
            CallingConv::C,
            vec![("p", ptr_ty), ("q", ptr_ty)],
            i64_ty,
            false,
        );
        let p = f.param_value(0);
        let q = f.param_value(1);
        let e = f.new_block("entry");
        f.set_entry(e);
        let z8 = f.emit(
            e,
            i8_ty,
            Inst::ConstInt {
                ty: i8_ty,
                value: 0,
            },
        );
        let o8 = f.emit(
            e,
            i8_ty,
            Inst::ConstInt {
                ty: i8_ty,
                value: 1,
            },
        );
        let sz4 = f.emit(
            e,
            i64_ty,
            Inst::ConstInt {
                ty: i64_ty,
                value: 4,
            },
        );
        let sz8 = f.emit(
            e,
            i64_ty,
            Inst::ConstInt {
                ty: i64_ty,
                value: 8,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Memset {
                dst: p,
                val: o8,
                len: sz8,
                volatile: false,
            },
        );
        let _l_nz = f.emit(
            e,
            i32_ty,
            Inst::Load {
                ptr: p,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Memset {
                dst: q,
                val: z8,
                len: sz4,
                volatile: false,
            },
        );
        let _l_i1 = f.emit(
            e,
            i1_ty,
            Inst::Load {
                ptr: q,
                ty: i1_ty,
                align: 1,
                volatile: false,
                atomic: None,
            },
        );
        let l_wide = f.emit(
            e,
            i64_ty,
            Inst::Load {
                ptr: q,
                ty: i64_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(e, Term::Ret(Some(l_wide)));
        b.finish_function(f);
    }

    // 4. Volatile, live param, partial-byte overwrite, and live memcpy src preserved
    {
        let mut f = b.begin_function(
            "dse_preserve_memops",
            Linkage::External,
            CallingConv::C,
            vec![("p", ptr_ty), ("r", ptr_ty), ("v", i32_ty), ("b1", i1_ty)],
            void_ty,
            false,
        );
        let p = f.param_value(0);
        let r = f.param_value(1);
        let v = f.param_value(2);
        let b1 = f.param_value(3);
        let e = f.new_block("entry");
        f.set_entry(e);
        let a = f.alloca(e, arr16, 8);
        let z8 = f.emit(
            e,
            i8_ty,
            Inst::ConstInt {
                ty: i8_ty,
                value: 0,
            },
        );
        let sz8 = f.emit(
            e,
            i64_ty,
            Inst::ConstInt {
                ty: i64_ty,
                value: 8,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Memset {
                dst: a,
                val: z8,
                len: sz8,
                volatile: true,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Memcpy {
                dst: a,
                src: p,
                len: sz8,
                volatile: true,
                allow_overlap: false,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Store {
                ptr: a,
                val: v,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Memcpy {
                dst: r,
                src: a,
                len: sz8,
                volatile: false,
                allow_overlap: false,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Memset {
                dst: p,
                val: z8,
                len: sz8,
                volatile: false,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Store {
                ptr: p,
                val: b1,
                align: 1,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(e, Term::Ret(None));
        b.finish_function(f);
    }

    // 5. Diamond: entry stores 99, then overwrites with 1, else must still forward 99 (not 1).
    {
        let mut f = b.begin_function(
            "diamond_entry_overwrite",
            Linkage::External,
            CallingConv::C,
            vec![("p", ptr_ty), ("c", i1_ty)],
            i32_ty,
            false,
        );
        let p = f.param_value(0);
        let cond = f.param_value(1);
        let entry = f.new_block("entry");
        let then_bb = f.new_block("then");
        let else_bb = f.new_block("else");
        let merge_bb = f.new_block("merge");
        f.set_entry(entry);
        let c99 = f.emit(
            entry,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 99,
            },
        );
        let c1 = f.emit(
            entry,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 1,
            },
        );
        emit_void(
            &mut f,
            entry,
            Inst::Store {
                ptr: p,
                val: c99,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(
            entry,
            Term::CondBr {
                cond,
                then_bb,
                else_bb,
            },
        );
        emit_void(
            &mut f,
            then_bb,
            Inst::Store {
                ptr: p,
                val: c1,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(then_bb, Term::Br(merge_bb));
        let le = f.emit(
            else_bb,
            i32_ty,
            Inst::Load {
                ptr: p,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(else_bb, Term::Ret(Some(le)));
        let lm = f.emit(
            merge_bb,
            i32_ty,
            Inst::Load {
                ptr: p,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(merge_bb, Term::Ret(Some(lm)));
        b.finish_function(f);
    }

    // 6. CallBr barrier in predecessor invalidates mutable param memory state.
    {
        let mut f = b.begin_function(
            "callbr_barrier",
            Linkage::External,
            CallingConv::C,
            vec![("p", ptr_ty), ("v", i32_ty)],
            i32_ty,
            false,
        );
        let p = f.param_value(0);
        let v = f.param_value(1);
        let entry = f.new_block("entry");
        let cont = f.new_block("cont");
        let ind = f.new_block("ind");
        f.set_entry(entry);
        emit_void(
            &mut f,
            entry,
            Inst::Store {
                ptr: p,
                val: v,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        let callbr_res = f.alloc_value(
            i32_ty,
            utiny_ir::ssa::ValueKind::CallBrResult { block: entry },
        );
        f.terminate(
            entry,
            Term::CallBr {
                asm: InlineAsmPayload {
                    template: "nop".to_owned(),
                    constraints: "=r".to_owned(),
                    args: vec![],
                    arg_types: vec![],
                    arg_elem_types: vec![],
                    side_effects: true,
                    align_stack: false,
                    dialect: AsmDialect::Att,
                },
                ret_ty: i32_ty,
                result: callbr_res,
                normal: cont,
                indirect: vec![ind],
            },
        );
        let lc = f.emit(
            cont,
            i32_ty,
            Inst::Load {
                ptr: p,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(cont, Term::Ret(Some(lc)));
        let li = f.emit(
            ind,
            i32_ty,
            Inst::Load {
                ptr: p,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(ind, Term::Ret(Some(li)));
        b.finish_function(f);
    }

    let verified = verify_ssa(b.finish()).expect("w11b memopt neg must verify");
    let (opt, _) = run_single_pass(MemOptPass, verified);

    assert_eq!(
        count_insts_matching(find_fn(&opt, "diamond_no_leak"), |i| matches!(
            i,
            Inst::Load { .. }
        )),
        2,
        "diamond then-store must NOT leak to else or merge"
    );
    assert_eq!(
        count_insts_matching(find_fn(&opt, "loop_no_stale_fwd"), |i| matches!(
            i,
            Inst::Load { .. }
        )),
        1,
        "pre-loop store must NOT forward across loop header"
    );
    assert_eq!(
        count_insts_matching(find_fn(&opt, "memset_no_bad_fold"), |i| matches!(
            i,
            Inst::Load { .. }
        )),
        3,
        "non-zero memset, i1 load, and under-covered i64 load must all keep Load"
    );
    let pr = find_fn(&opt, "dse_preserve_memops");
    assert_eq!(
        count_insts_matching(pr, |i| matches!(i, Inst::Memset { .. })),
        2
    );
    assert_eq!(
        count_insts_matching(pr, |i| matches!(i, Inst::Memcpy { .. })),
        2
    );
    assert_eq!(
        count_insts_matching(pr, |i| matches!(i, Inst::Store { .. })),
        2
    );
    let deo = find_fn(&opt, "diamond_entry_overwrite");
    let else_blk = deo
        .blocks
        .iter()
        .find(|(_, bl)| bl.name == "else")
        .unwrap()
        .1;
    let Term::Ret(Some(else_rv)) = else_blk.term else {
        panic!("else must return");
    };
    assert!(
        is_const_int(deo, else_rv, 99),
        "else branch must see entry's 99, never then's 1"
    );
    assert_eq!(
        count_insts_matching(find_fn(&opt, "callbr_barrier"), |i| matches!(
            i,
            Inst::Load { .. }
        )),
        2,
        "CallBr terminator barrier must block forwarding of param store into successors"
    );
}

// TEST-V2-W11-11B-INLINE-01
#[test]
fn test_v2_w11_11b_inline_alloca_hoisting_and_opt_levels() {
    use utiny_ir::ssa::{GepIndex, InlinePass};

    let i1_ty = SsaTypeTable::I1;
    let i32_ty = SsaTypeTable::I32;
    let i64_ty = SsaTypeTable::I64;
    let ptr_ty = SsaTypeTable::PTR;
    let void_ty = SsaTypeTable::VOID;

    let mut b = SsaModuleBuilder::new("w11b-inline", X86_64);
    let pair_ty = b.intern_type(SsaType::Struct {
        name: Some("PairInl".to_owned()),
        fields: vec![i32_ty, i32_ty],
        packed: false,
    });

    // 1. Single-block callee with entry-block static alloca (align 16)
    let single_alloca_id = {
        let mut f = b.begin_function(
            "leaf_static_alloca",
            Linkage::Internal,
            CallingConv::C,
            vec![("x", i32_ty)],
            i32_ty,
            false,
        );
        let x = f.param_value(0);
        let e = f.new_block("entry");
        f.set_entry(e);
        let slot = f.alloca(e, i32_ty, 16);
        emit_void(
            &mut f,
            e,
            Inst::Store {
                ptr: slot,
                val: x,
                align: 16,
                volatile: false,
                atomic: None,
            },
        );
        let v = f.emit(
            e,
            i32_ty,
            Inst::Load {
                ptr: slot,
                ty: i32_ty,
                align: 16,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(e, Term::Ret(Some(v)));
        b.finish_function(f)
    };

    // 2. Multi-block callee with entry-block struct alloca (align 8)
    let multi_alloca_id = {
        let mut f = b.begin_function(
            "multi_struct_alloca",
            Linkage::Internal,
            CallingConv::C,
            vec![("x", i32_ty), ("c", i1_ty)],
            i32_ty,
            false,
        );
        let x = f.param_value(0);
        let c = f.param_value(1);
        let e = f.new_block("entry");
        let t = f.new_block("t");
        let fl = f.new_block("f");
        f.set_entry(e);
        let s = f.alloca(e, pair_ty, 8);
        let p0 = f.emit(
            e,
            ptr_ty,
            Inst::Gep {
                base: s,
                base_ty: pair_ty,
                indices: vec![GepIndex::Field(0)],
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Store {
                ptr: p0,
                val: x,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(
            e,
            Term::CondBr {
                cond: c,
                then_bb: t,
                else_bb: fl,
            },
        );
        let lt = f.emit(
            t,
            i32_ty,
            Inst::Load {
                ptr: p0,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(t, Term::Ret(Some(lt)));
        f.terminate(fl, Term::Ret(Some(x)));
        b.finish_function(f)
    };

    // 3. Rejected: dynamic alloca (count: Some(n))
    let dyn_alloca_id = {
        let mut f = b.begin_function(
            "rej_dyn_alloca",
            Linkage::Internal,
            CallingConv::C,
            vec![("n", i64_ty)],
            i32_ty,
            false,
        );
        let n = f.param_value(0);
        let e = f.new_block("entry");
        f.set_entry(e);
        let _slot = f.emit(
            e,
            ptr_ty,
            Inst::Alloca {
                ty: i32_ty,
                align: 4,
                count: Some(n),
            },
        );
        let z = f.emit(
            e,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 0,
            },
        );
        f.terminate(e, Term::Ret(Some(z)));
        b.finish_function(f)
    };

    // 4. Rejected: non-entry static alloca
    let non_entry_alloca_id = {
        let mut f = b.begin_function(
            "rej_non_entry_alloca",
            Linkage::Internal,
            CallingConv::C,
            vec![("x", i32_ty)],
            i32_ty,
            false,
        );
        let x = f.param_value(0);
        let e = f.new_block("entry");
        let b1 = f.new_block("b1");
        f.set_entry(e);
        f.terminate(e, Term::Br(b1));
        let slot = f.alloca(b1, i32_ty, 4);
        emit_void(
            &mut f,
            b1,
            Inst::Store {
                ptr: slot,
                val: x,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        let v = f.emit(
            b1,
            i32_ty,
            Inst::Load {
                ptr: slot,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(b1, Term::Ret(Some(v)));
        b.finish_function(f)
    };

    // 5. Rejected: 9 entry allocas (> cap 8)
    let too_many_allocas_id = {
        let mut f = b.begin_function(
            "rej_many_allocas",
            Linkage::Internal,
            CallingConv::C,
            vec![],
            i32_ty,
            false,
        );
        let e = f.new_block("entry");
        f.set_entry(e);
        for _ in 0..9 {
            let _ = f.alloca(e, i32_ty, 4);
        }
        let z = f.emit(
            e,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 0,
            },
        );
        f.terminate(e, Term::Ret(Some(z)));
        b.finish_function(f)
    };

    // Caller calling single_alloca inside a loop (must hoist to caller entry!)
    {
        let mut f = b.begin_function(
            "caller_loop_hoist",
            Linkage::External,
            CallingConv::C,
            vec![("x", i32_ty), ("c", i1_ty)],
            i32_ty,
            false,
        );
        let x = f.param_value(0);
        let c = f.param_value(1);
        let entry = f.new_block("entry");
        let loop_bb = f.new_block("loop");
        let exit_bb = f.new_block("exit");
        f.set_entry(entry);
        f.terminate(entry, Term::Br(loop_bb));
        let r = f.emit(
            loop_bb,
            i32_ty,
            Inst::Call {
                callee: single_alloca_id,
                args: vec![x],
            },
        );
        f.terminate(
            loop_bb,
            Term::CondBr {
                cond: c,
                then_bb: loop_bb,
                else_bb: exit_bb,
            },
        );
        f.terminate(exit_bb, Term::Ret(Some(r)));
        b.finish_function(f);
    }

    // Caller for multi_alloca + post-inline cleanup check
    {
        let mut f = b.begin_function(
            "caller_multi_cleanup",
            Linkage::External,
            CallingConv::C,
            vec![("x", i32_ty), ("c", i1_ty)],
            i32_ty,
            false,
        );
        let x = f.param_value(0);
        let c = f.param_value(1);
        let e = f.new_block("entry");
        f.set_entry(e);
        let r = f.emit(
            e,
            i32_ty,
            Inst::Call {
                callee: multi_alloca_id,
                args: vec![x, c],
            },
        );
        f.terminate(e, Term::Ret(Some(r)));
        b.finish_function(f);
    }

    // Caller for rejected allocas
    {
        let mut f = b.begin_function(
            "caller_rej_allocas",
            Linkage::External,
            CallingConv::C,
            vec![("x", i32_ty), ("n", i64_ty)],
            i32_ty,
            false,
        );
        let x = f.param_value(0);
        let n = f.param_value(1);
        let e = f.new_block("entry");
        f.set_entry(e);
        let _r1 = f.emit(
            e,
            i32_ty,
            Inst::Call {
                callee: dyn_alloca_id,
                args: vec![n],
            },
        );
        let r2 = f.emit(
            e,
            i32_ty,
            Inst::Call {
                callee: non_entry_alloca_id,
                args: vec![x],
            },
        );
        let _r3 = f.emit(
            e,
            i32_ty,
            Inst::Call {
                callee: too_many_allocas_id,
                args: vec![],
            },
        );
        let _ = void_ty;
        f.terminate(e, Term::Ret(Some(r2)));
        b.finish_function(f);
    }

    let verified = verify_ssa(b.finish()).expect("w11b inline must verify");

    // A. Direct InlinePass check
    let (inlined, _) = run_single_pass(InlinePass::default(), verified.clone());
    let cl = find_fn(&inlined, "caller_loop_hoist");
    assert_eq!(
        count_insts_matching(cl, |i| matches!(i, Inst::Call { .. })),
        0,
        "single-block entry-alloca callee must be inlined"
    );
    let cl_entry = cl.entry.expect("entry");
    let entry_allocas: Vec<_> = cl
        .blocks
        .get(cl_entry.0)
        .unwrap()
        .insts
        .iter()
        .filter_map(|n| match n.inst {
            Inst::Alloca {
                ty,
                align,
                count: None,
            } => Some((ty, align)),
            _ => None,
        })
        .collect();
    assert_eq!(
        entry_allocas,
        vec![(i32_ty, 16)],
        "hoisted alloca must be in caller entry block preserving ty & align=16"
    );
    for (raw_bb, bl) in cl.blocks.iter() {
        if utiny_ir::ssa::BlockId(raw_bb) != cl_entry {
            assert!(
                bl.insts
                    .iter()
                    .all(|n| !matches!(n.inst, Inst::Alloca { .. })),
                "no alloca may remain in loop block"
            );
        }
    }

    let cm = find_fn(&inlined, "caller_multi_cleanup");
    assert_eq!(
        count_insts_matching(cm, |i| matches!(i, Inst::Call { .. })),
        0,
        "multi-block entry-alloca callee must be inlined"
    );
    let cm_entry = cm.entry.expect("entry");
    assert!(
        cm.blocks
            .get(cm_entry.0)
            .unwrap()
            .insts
            .iter()
            .any(|n| matches!(
                n.inst,
                Inst::Alloca { ty, align: 8, count: None } if ty == pair_ty
            )),
        "hoisted struct alloca must be in caller entry block preserving ty & align=8"
    );

    let cr = find_fn(&inlined, "caller_rej_allocas");
    assert_eq!(
        count_insts_matching(cr, |i| matches!(i, Inst::Call { .. })),
        3,
        "dynamic, non-entry, and >8-alloca callees must NOT be inlined"
    );

    // B. Final-round inline triggers lightweight post-inline cleanup (even with max_rounds=1)
    let (r1_opt, _) = PassManager::for_opt_level(2)
        .with_max_rounds(1)
        .run(verified.clone())
        .expect("O2 max_rounds=1 must verify");
    let cm_r1 = find_fn(&r1_opt, "caller_multi_cleanup");
    assert_eq!(
        count_insts_matching(cm_r1, |i| matches!(i, Inst::Call { .. })),
        0
    );
    assert_eq!(
        count_insts_matching(cm_r1, |i| matches!(i, Inst::Alloca { .. })),
        0,
        "post-inline cleanup after final-round inline must SROA+Mem2Reg hoisted pair alloca"
    );

    // C. -O1 skips InlinePass (and max_rounds <= 2); -O2/-O3 inline
    let (o1, o1_stats) = PassManager::for_opt_level(1)
        .run(verified.clone())
        .expect("O1 must verify");
    assert!(o1_stats.rounds <= 2, "-O1 must cap max_rounds=2");
    assert_eq!(
        count_insts_matching(find_fn(&o1, "caller_multi_cleanup"), |i| matches!(
            i,
            Inst::Call { .. }
        )),
        1,
        "-O1 must skip InlinePass"
    );
    let (o2, _) = PassManager::for_opt_level(2)
        .run(verified.clone())
        .expect("O2 must verify");
    let (o3, _) = PassManager::for_opt_level(3)
        .run(verified)
        .expect("O3 must verify");
    assert_eq!(
        count_insts_matching(find_fn(&o2, "caller_multi_cleanup"), |i| matches!(
            i,
            Inst::Call { .. }
        )),
        0
    );
    assert_eq!(
        count_insts_matching(find_fn(&o3, "caller_multi_cleanup"), |i| matches!(
            i,
            Inst::Call { .. }
        )),
        0
    );
}

// TEST-V2-W11-11B-FIX-01
#[test]
fn test_v2_w11_11b_fix_01_sroa_padding_f80_and_zero_memset_soundness() {
    use utiny_abi::{FieldLayout, ScalarAbiKind, TypeLayout};
    use utiny_ir::ssa::{FloatKind, GepIndex, Mem2RegPass, SroaPass};

    let i8_ty = SsaTypeTable::I8;
    let i32_ty = SsaTypeTable::I32;
    let i64_ty = SsaTypeTable::I64;
    let ptr_ty = SsaTypeTable::PTR;
    let void_ty = SsaTypeTable::VOID;

    let mut b = SsaModuleBuilder::new("w11b-fix-01-sroa", X86_64);
    let f80_ty = b.intern_type(SsaType::Float(FloatKind::F80));
    let i24_ty = b.intern_type(SsaType::Int { bits: 24 });
    let pair_ty = b.intern_type(SsaType::Struct {
        name: Some("PairFix01".to_owned()),
        fields: vec![i32_ty, i32_ty],
        packed: false,
    });
    let padded_internal_ty = b.intern_type(SsaType::Struct {
        name: Some("PadInternal01".to_owned()),
        fields: vec![i8_ty, i32_ty],
        packed: false,
    });
    let padded_trailing_ty = b.intern_type(SsaType::Struct {
        name: Some("PadTrailing01".to_owned()),
        fields: vec![i32_ty, i8_ty],
        packed: false,
    });
    let f80_struct_ty = b.intern_type(SsaType::Struct {
        name: Some("F80Box01".to_owned()),
        fields: vec![f80_ty],
        packed: false,
    });
    let nested_padded_ty = b.intern_type(SsaType::Struct {
        name: Some("NestedPad01".to_owned()),
        fields: vec![padded_internal_ty, i64_ty],
        packed: false,
    });
    let i24_struct_ty = b.intern_type(SsaType::Struct {
        name: Some("I24Box01".to_owned()),
        fields: vec![i24_ty],
        packed: false,
    });
    let sink = b.declare_function(
        "escape_sink_ptr",
        CallingConv::C,
        vec![ptr_ty],
        void_ty,
        false,
    );

    // 1. Padded internal struct { i8, /*3B pad*/ i32 } (size=8): cand -> non-cand Memcpy must stay.
    {
        let mut f = b.begin_function(
            "padded_internal_cand_to_out",
            Linkage::External,
            CallingConv::C,
            vec![("out", ptr_ty)],
            void_ty,
            false,
        );
        let out = f.param_value(0);
        let e = f.new_block("entry");
        f.set_entry(e);
        let s = f.alloca(e, padded_internal_ty, 4);
        let z8 = f.emit(
            e,
            i8_ty,
            Inst::ConstInt {
                ty: i8_ty,
                value: 0,
            },
        );
        let c1 = f.emit(
            e,
            i8_ty,
            Inst::ConstInt {
                ty: i8_ty,
                value: 1,
            },
        );
        let c2 = f.emit(
            e,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 2,
            },
        );
        let sz8 = f.emit(
            e,
            i64_ty,
            Inst::ConstInt {
                ty: i64_ty,
                value: 8,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Memset {
                dst: s,
                val: z8,
                len: sz8,
                volatile: false,
            },
        );
        let pa = f.emit(
            e,
            ptr_ty,
            Inst::Gep {
                base: s,
                base_ty: padded_internal_ty,
                indices: vec![GepIndex::Field(0)],
            },
        );
        let pb = f.emit(
            e,
            ptr_ty,
            Inst::Gep {
                base: s,
                base_ty: padded_internal_ty,
                indices: vec![GepIndex::Field(1)],
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Store {
                ptr: pa,
                val: c1,
                align: 1,
                volatile: false,
                atomic: None,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Store {
                ptr: pb,
                val: c2,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Memcpy {
                dst: out,
                src: s,
                len: sz8,
                volatile: false,
                allow_overlap: false,
            },
        );
        f.terminate(e, Term::Ret(None));
        b.finish_function(f);
    }

    // 2. Trailing-padding struct { i32, i8 } (size=8): roundtrip via Memcpy must stay.
    {
        let mut f = b.begin_function(
            "padded_trailing_param_roundtrip",
            Linkage::External,
            CallingConv::C,
            vec![("dst", ptr_ty), ("src", ptr_ty)],
            void_ty,
            false,
        );
        let dst = f.param_value(0);
        let src = f.param_value(1);
        let e = f.new_block("entry");
        f.set_entry(e);
        let s = f.alloca(e, padded_trailing_ty, 4);
        let sz8 = f.emit(
            e,
            i64_ty,
            Inst::ConstInt {
                ty: i64_ty,
                value: 8,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Memcpy {
                dst: s,
                src,
                len: sz8,
                volatile: false,
                allow_overlap: false,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Memcpy {
                dst,
                src: s,
                len: sz8,
                volatile: false,
                allow_overlap: false,
            },
        );
        f.terminate(e, Term::Ret(None));
        b.finish_function(f);
    }

    // 3. Struct containing FloatKind::F80 (size=16): cand -> non-cand Memcpy must stay.
    {
        let mut f = b.begin_function(
            "f80_struct_cand_to_out",
            Linkage::External,
            CallingConv::C,
            vec![("out", ptr_ty), ("v", f80_ty)],
            void_ty,
            false,
        );
        let out = f.param_value(0);
        let v = f.param_value(1);
        let e = f.new_block("entry");
        f.set_entry(e);
        let s = f.alloca(e, f80_struct_ty, 16);
        let z8 = f.emit(
            e,
            i8_ty,
            Inst::ConstInt {
                ty: i8_ty,
                value: 0,
            },
        );
        let sz16 = f.emit(
            e,
            i64_ty,
            Inst::ConstInt {
                ty: i64_ty,
                value: 16,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Memset {
                dst: s,
                val: z8,
                len: sz16,
                volatile: false,
            },
        );
        let p0 = f.emit(
            e,
            ptr_ty,
            Inst::Gep {
                base: s,
                base_ty: f80_struct_ty,
                indices: vec![GepIndex::Field(0)],
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Store {
                ptr: p0,
                val: v,
                align: 16,
                volatile: false,
                atomic: None,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Memcpy {
                dst: out,
                src: s,
                len: sz16,
                volatile: false,
                allow_overlap: false,
            },
        );
        f.terminate(e, Term::Ret(None));
        b.finish_function(f);
    }

    // 4. Nested struct with internal padding: cand -> non-cand Memcpy must stay.
    {
        let mut f = b.begin_function(
            "nested_padded_cand_to_out",
            Linkage::External,
            CallingConv::C,
            vec![("out", ptr_ty), ("x", i64_ty)],
            void_ty,
            false,
        );
        let out = f.param_value(0);
        let x = f.param_value(1);
        let e = f.new_block("entry");
        f.set_entry(e);
        let s = f.alloca(e, nested_padded_ty, 8);
        let sz16 = f.emit(
            e,
            i64_ty,
            Inst::ConstInt {
                ty: i64_ty,
                value: 16,
            },
        );
        let p1 = f.emit(
            e,
            ptr_ty,
            Inst::Gep {
                base: s,
                base_ty: nested_padded_ty,
                indices: vec![GepIndex::Field(1)],
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Store {
                ptr: p1,
                val: x,
                align: 8,
                volatile: false,
                atomic: None,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Memcpy {
                dst: out,
                src: s,
                len: sz16,
                volatile: false,
                allow_overlap: false,
            },
        );
        f.terminate(e, Term::Ret(None));
        b.finish_function(f);
    }

    // 5. Struct containing byte-multiple i24 (size=4, 1 unwritten byte): cand -> non-cand Memcpy must stay.
    {
        let mut f = b.begin_function(
            "i24_struct_cand_to_out",
            Linkage::External,
            CallingConv::C,
            vec![("out", ptr_ty), ("v", i24_ty)],
            void_ty,
            false,
        );
        let out = f.param_value(0);
        let v = f.param_value(1);
        let e = f.new_block("entry");
        f.set_entry(e);
        let s = f.alloca(e, i24_struct_ty, 4);
        let z8 = f.emit(
            e,
            i8_ty,
            Inst::ConstInt {
                ty: i8_ty,
                value: 0,
            },
        );
        let sz4 = f.emit(
            e,
            i64_ty,
            Inst::ConstInt {
                ty: i64_ty,
                value: 4,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Memset {
                dst: s,
                val: z8,
                len: sz4,
                volatile: false,
            },
        );
        let p0 = f.emit(
            e,
            ptr_ty,
            Inst::Gep {
                base: s,
                base_ty: i24_struct_ty,
                indices: vec![GepIndex::Field(0)],
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Store {
                ptr: p0,
                val: v,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Memcpy {
                dst: out,
                src: s,
                len: sz4,
                volatile: false,
                allow_overlap: false,
            },
        );
        f.terminate(e, Term::Ret(None));
        b.finish_function(f);
    }

    // 6. Degraded one-sided cand<->cand Memcpy on padded struct: surviving side must deactivate.
    {
        let mut f = b.begin_function(
            "degraded_padded_cand_to_cand",
            Linkage::External,
            CallingConv::C,
            vec![("a", i8_ty), ("b", i32_ty)],
            void_ty,
            false,
        );
        let a = f.param_value(0);
        let bv = f.param_value(1);
        let e = f.new_block("entry");
        f.set_entry(e);
        let s1 = f.alloca(e, padded_internal_ty, 4);
        let s2 = f.alloca(e, padded_internal_ty, 4);
        let z8 = f.emit(
            e,
            i8_ty,
            Inst::ConstInt {
                ty: i8_ty,
                value: 0,
            },
        );
        let sz8 = f.emit(
            e,
            i64_ty,
            Inst::ConstInt {
                ty: i64_ty,
                value: 8,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Memset {
                dst: s1,
                val: z8,
                len: sz8,
                volatile: false,
            },
        );
        let pa = f.emit(
            e,
            ptr_ty,
            Inst::Gep {
                base: s1,
                base_ty: padded_internal_ty,
                indices: vec![GepIndex::Field(0)],
            },
        );
        let pb = f.emit(
            e,
            ptr_ty,
            Inst::Gep {
                base: s1,
                base_ty: padded_internal_ty,
                indices: vec![GepIndex::Field(1)],
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Store {
                ptr: pa,
                val: a,
                align: 1,
                volatile: false,
                atomic: None,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Store {
                ptr: pb,
                val: bv,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Memcpy {
                dst: s2,
                src: s1,
                len: sz8,
                volatile: false,
                allow_overlap: false,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Call {
                callee: sink,
                args: vec![s2],
            },
        );
        f.terminate(e, Term::Ret(None));
        b.finish_function(f);
    }

    // 7. Positive control: non-padded { i32, i32 } cand -> non-cand Memcpy still decomposes.
    {
        let mut f = b.begin_function(
            "pos_nonpadded_cand_to_out",
            Linkage::External,
            CallingConv::C,
            vec![("out", ptr_ty), ("a", i32_ty), ("b", i32_ty)],
            void_ty,
            false,
        );
        let out = f.param_value(0);
        let a = f.param_value(1);
        let bv = f.param_value(2);
        let e = f.new_block("entry");
        f.set_entry(e);
        let s = f.alloca(e, pair_ty, 4);
        let sz8 = f.emit(
            e,
            i64_ty,
            Inst::ConstInt {
                ty: i64_ty,
                value: 8,
            },
        );
        let p0 = f.emit(
            e,
            ptr_ty,
            Inst::Gep {
                base: s,
                base_ty: pair_ty,
                indices: vec![GepIndex::Field(0)],
            },
        );
        let p1 = f.emit(
            e,
            ptr_ty,
            Inst::Gep {
                base: s,
                base_ty: pair_ty,
                indices: vec![GepIndex::Field(1)],
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Store {
                ptr: p0,
                val: a,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Store {
                ptr: p1,
                val: bv,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Memcpy {
                dst: out,
                src: s,
                len: sz8,
                volatile: false,
                allow_overlap: false,
            },
        );
        f.terminate(e, Term::Ret(None));
        b.finish_function(f);
    }

    // 8. Positive control: padded internal cand <-> cand Memcpy (both survive) still decomposes.
    {
        let mut f = b.begin_function(
            "pos_padded_internal_cand_to_cand",
            Linkage::External,
            CallingConv::C,
            vec![("a", i8_ty), ("b", i32_ty)],
            i32_ty,
            false,
        );
        let a = f.param_value(0);
        let bv = f.param_value(1);
        let e = f.new_block("entry");
        f.set_entry(e);
        let s1 = f.alloca(e, padded_internal_ty, 4);
        let s2 = f.alloca(e, padded_internal_ty, 4);
        let z8 = f.emit(
            e,
            i8_ty,
            Inst::ConstInt {
                ty: i8_ty,
                value: 0,
            },
        );
        let sz8 = f.emit(
            e,
            i64_ty,
            Inst::ConstInt {
                ty: i64_ty,
                value: 8,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Memset {
                dst: s1,
                val: z8,
                len: sz8,
                volatile: false,
            },
        );
        let pa = f.emit(
            e,
            ptr_ty,
            Inst::Gep {
                base: s1,
                base_ty: padded_internal_ty,
                indices: vec![GepIndex::Field(0)],
            },
        );
        let pb = f.emit(
            e,
            ptr_ty,
            Inst::Gep {
                base: s1,
                base_ty: padded_internal_ty,
                indices: vec![GepIndex::Field(1)],
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Store {
                ptr: pa,
                val: a,
                align: 1,
                volatile: false,
                atomic: None,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Store {
                ptr: pb,
                val: bv,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Memcpy {
                dst: s2,
                src: s1,
                len: sz8,
                volatile: false,
                allow_overlap: false,
            },
        );
        let q1 = f.emit(
            e,
            ptr_ty,
            Inst::Gep {
                base: s2,
                base_ty: padded_internal_ty,
                indices: vec![GepIndex::Field(1)],
            },
        );
        let r = f.emit(
            e,
            i32_ty,
            Inst::Load {
                ptr: q1,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(e, Term::Ret(Some(r)));
        b.finish_function(f);
    }

    let verified = verify_ssa(b.finish()).expect("w11b-fix-01 module must verify");
    let (sroa_out, _) = run_single_pass(SroaPass, verified);
    let (m2r_out, _) = run_single_pass(Mem2RegPass, sroa_out);
    let (opt, _) = run_single_pass(DcePass, m2r_out);

    let f1 = find_fn(&opt, "padded_internal_cand_to_out");
    assert_eq!(
        count_insts_matching(f1, |i| matches!(i, Inst::Memcpy { .. })),
        1,
        "padded internal struct cand->non-cand Memcpy must NOT be decomposed"
    );
    assert_eq!(
        count_insts_matching(f1, |i| matches!(i, Inst::Memset { .. })),
        1,
        "padded internal struct Memset must stay intact when candidate is disqualified"
    );
    assert_eq!(
        count_insts_matching(
            f1,
            |i| matches!(i, Inst::Alloca { ty, .. } if *ty == padded_internal_ty)
        ),
        1
    );

    let f2 = find_fn(&opt, "padded_trailing_param_roundtrip");
    assert_eq!(
        count_insts_matching(f2, |i| matches!(i, Inst::Memcpy { .. })),
        2,
        "trailing-padding struct Memcpy roundtrip must stay intact"
    );
    assert_eq!(
        count_insts_matching(
            f2,
            |i| matches!(i, Inst::Alloca { ty, .. } if *ty == padded_trailing_ty)
        ),
        1
    );

    let f3 = find_fn(&opt, "f80_struct_cand_to_out");
    assert_eq!(
        count_insts_matching(f3, |i| matches!(i, Inst::Memcpy { .. })),
        1,
        "F80 struct cand->non-cand Memcpy must NOT be decomposed"
    );
    assert_eq!(
        count_insts_matching(f3, |i| matches!(i, Inst::Memset { .. })),
        1
    );
    assert_eq!(
        count_insts_matching(
            f3,
            |i| matches!(i, Inst::Alloca { ty, .. } if *ty == f80_struct_ty)
        ),
        1
    );

    let f4 = find_fn(&opt, "nested_padded_cand_to_out");
    assert_eq!(
        count_insts_matching(f4, |i| matches!(i, Inst::Memcpy { .. })),
        1,
        "nested padded struct cand->non-cand Memcpy must NOT be decomposed"
    );
    assert_eq!(
        count_insts_matching(
            f4,
            |i| matches!(i, Inst::Alloca { ty, .. } if *ty == nested_padded_ty)
        ),
        1
    );

    let f5 = find_fn(&opt, "i24_struct_cand_to_out");
    assert_eq!(
        count_insts_matching(f5, |i| matches!(i, Inst::Memcpy { .. })),
        1,
        "i24 struct cand->non-cand Memcpy must NOT be decomposed"
    );
    assert_eq!(
        count_insts_matching(f5, |i| matches!(i, Inst::Memset { .. })),
        1
    );
    assert_eq!(
        count_insts_matching(
            f5,
            |i| matches!(i, Inst::Alloca { ty, .. } if *ty == i24_struct_ty)
        ),
        1
    );

    let f6 = find_fn(&opt, "degraded_padded_cand_to_cand");
    assert_eq!(
        count_insts_matching(f6, |i| matches!(i, Inst::Memcpy { .. })),
        1,
        "degraded one-sided padded cand<->cand Memcpy must deactivate surviving candidate"
    );
    assert_eq!(
        count_insts_matching(f6, |i| matches!(i, Inst::Memset { .. })),
        1
    );
    assert_eq!(
        count_insts_matching(
            f6,
            |i| matches!(i, Inst::Alloca { ty, .. } if *ty == padded_internal_ty)
        ),
        2
    );

    let f7 = find_fn(&opt, "pos_nonpadded_cand_to_out");
    assert_eq!(
        count_insts_matching(f7, |i| matches!(
            i,
            Inst::Memcpy { .. } | Inst::Alloca { .. }
        )),
        0,
        "positive control: non-padded {{i32, i32}} cand->out Memcpy must still decompose"
    );

    let f8 = find_fn(&opt, "pos_padded_internal_cand_to_cand");
    assert_eq!(
        count_insts_matching(f8, |i| matches!(
            i,
            Inst::Memcpy { .. } | Inst::Memset { .. } | Inst::Alloca { .. }
        )),
        0,
        "positive control: padded internal cand<->cand Memcpy (both survive) must still decompose"
    );

    // 9. P2 zero_memsets guard: abi_layouts mismatch (offset_to_field == None) must reject Memset decomposition.
    let mut mb = SsaModuleBuilder::new("w11b-fix-01-zero-memset", X86_64);
    let mm_ty = mb.intern_type(SsaType::Struct {
        name: Some("MismatchZero01".to_owned()),
        fields: vec![i32_ty, i32_ty],
        packed: false,
    });
    {
        let mut f = mb.begin_function(
            "rej_zero_memset_layout_mismatch",
            Linkage::External,
            CallingConv::C,
            vec![],
            i32_ty,
            false,
        );
        let e = f.new_block("entry");
        f.set_entry(e);
        let s = f.alloca(e, mm_ty, 4);
        let z8 = f.emit(
            e,
            i8_ty,
            Inst::ConstInt {
                ty: i8_ty,
                value: 0,
            },
        );
        let sz8 = f.emit(
            e,
            i64_ty,
            Inst::ConstInt {
                ty: i64_ty,
                value: 8,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Memset {
                dst: s,
                val: z8,
                len: sz8,
                volatile: false,
            },
        );
        let p0 = f.emit(
            e,
            ptr_ty,
            Inst::Gep {
                base: s,
                base_ty: mm_ty,
                indices: vec![GepIndex::Field(0)],
            },
        );
        let v = f.emit(
            e,
            i32_ty,
            Inst::Load {
                ptr: p0,
                ty: i32_ty,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(e, Term::Ret(Some(v)));
        mb.finish_function(f);
    }
    let mut mm_unverified = mb.finish();
    mm_unverified.data_mut().abi_layouts.insert(
        mm_ty,
        TypeLayout {
            size: 8,
            align: 4,
            fields: vec![
                FieldLayout {
                    offset: 0,
                    size: 4,
                    kind: ScalarAbiKind::Int(32),
                },
                FieldLayout {
                    offset: 0,
                    size: 4,
                    kind: ScalarAbiKind::Int(32),
                },
            ],
        },
    );
    let mm_verified = verify_ssa(mm_unverified).expect("mismatch zero-memset module verifies");
    let (mm_opt, mm_stats) = run_single_pass(SroaPass, mm_verified);
    assert_eq!(
        mm_stats.changed_passes, 0,
        "SroaPass zero_memsets must require offset_to_field.is_some()"
    );
    assert_eq!(
        count_insts_matching(
            find_fn(&mm_opt, "rej_zero_memset_layout_mismatch"),
            |i| matches!(i, Inst::Memset { .. })
        ),
        1
    );
}

// TEST-V2-W11-11B-FIX-02
#[test]
fn test_v2_w11_11b_fix_02_memopt_f80_and_padding_dse_soundness() {
    use utiny_ir::ssa::FloatKind;

    let i8_ty = SsaTypeTable::I8;
    let i32_ty = SsaTypeTable::I32;
    let i64_ty = SsaTypeTable::I64;
    let f64_ty = SsaTypeTable::F64;
    let ptr_ty = SsaTypeTable::PTR;
    let void_ty = SsaTypeTable::VOID;

    let mut b = SsaModuleBuilder::new("w11b-fix-02-memopt", X86_64);
    let f80_ty = b.intern_type(SsaType::Float(FloatKind::F80));
    let i128_ty = b.intern_type(SsaType::Int { bits: 128 });
    let i24_ty = b.intern_type(SsaType::Int { bits: 24 });
    let padded_ty = b.intern_type(SsaType::Struct {
        name: Some("PadDse02".to_owned()),
        fields: vec![i8_ty, i32_ty],
        packed: false,
    });

    // 1. memset(p, 0, 16); store x86_fp80 val, p; ret -> must NOT eliminate memset.
    {
        let mut f = b.begin_function(
            "memset_then_store_f80",
            Linkage::External,
            CallingConv::C,
            vec![("p", ptr_ty), ("val", f80_ty)],
            void_ty,
            false,
        );
        let p = f.param_value(0);
        let val = f.param_value(1);
        let e = f.new_block("entry");
        f.set_entry(e);
        let z8 = f.emit(
            e,
            i8_ty,
            Inst::ConstInt {
                ty: i8_ty,
                value: 0,
            },
        );
        let sz16 = f.emit(
            e,
            i64_ty,
            Inst::ConstInt {
                ty: i64_ty,
                value: 16,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Memset {
                dst: p,
                val: z8,
                len: sz16,
                volatile: false,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Store {
                ptr: p,
                val,
                align: 16,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(e, Term::Ret(None));
        b.finish_function(f);
    }

    // 2. memcpy(p, q, 16); store x86_fp80 val, p; ret -> must NOT eliminate memcpy.
    {
        let mut f = b.begin_function(
            "memcpy_then_store_f80",
            Linkage::External,
            CallingConv::C,
            vec![("p", ptr_ty), ("q", ptr_ty), ("val", f80_ty)],
            void_ty,
            false,
        );
        let p = f.param_value(0);
        let q = f.param_value(1);
        let val = f.param_value(2);
        let e = f.new_block("entry");
        f.set_entry(e);
        let sz16 = f.emit(
            e,
            i64_ty,
            Inst::ConstInt {
                ty: i64_ty,
                value: 16,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Memcpy {
                dst: p,
                src: q,
                len: sz16,
                volatile: false,
                allow_overlap: false,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Store {
                ptr: p,
                val,
                align: 16,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(e, Term::Ret(None));
        b.finish_function(f);
    }

    // 3. store i128 x, p; store x86_fp80 val, p; ret -> must NOT eliminate store i128.
    {
        let mut f = b.begin_function(
            "store_i128_then_store_f80",
            Linkage::External,
            CallingConv::C,
            vec![("p", ptr_ty), ("x", i128_ty), ("val", f80_ty)],
            void_ty,
            false,
        );
        let p = f.param_value(0);
        let x = f.param_value(1);
        let val = f.param_value(2);
        let e = f.new_block("entry");
        f.set_entry(e);
        emit_void(
            &mut f,
            e,
            Inst::Store {
                ptr: p,
                val: x,
                align: 16,
                volatile: false,
                atomic: None,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Store {
                ptr: p,
                val,
                align: 16,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(e, Term::Ret(None));
        b.finish_function(f);
    }

    // 4. memset(p, 0, 4); store i24 val, p; ret -> must NOT eliminate memset.
    {
        let mut f = b.begin_function(
            "memset_then_store_i24",
            Linkage::External,
            CallingConv::C,
            vec![("p", ptr_ty), ("val", i24_ty)],
            void_ty,
            false,
        );
        let p = f.param_value(0);
        let val = f.param_value(1);
        let e = f.new_block("entry");
        f.set_entry(e);
        let z8 = f.emit(
            e,
            i8_ty,
            Inst::ConstInt {
                ty: i8_ty,
                value: 0,
            },
        );
        let sz4 = f.emit(
            e,
            i64_ty,
            Inst::ConstInt {
                ty: i64_ty,
                value: 4,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Memset {
                dst: p,
                val: z8,
                len: sz4,
                volatile: false,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Store {
                ptr: p,
                val,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(e, Term::Ret(None));
        b.finish_function(f);
    }

    // 5. memset(p, 0, 8); store { i8, /*3B pad*/ i32 } s, p; ret -> must NOT eliminate memset.
    {
        let mut f = b.begin_function(
            "memset_then_store_padded_struct",
            Linkage::External,
            CallingConv::C,
            vec![("p", ptr_ty), ("s", padded_ty)],
            void_ty,
            false,
        );
        let p = f.param_value(0);
        let s = f.param_value(1);
        let e = f.new_block("entry");
        f.set_entry(e);
        let z8 = f.emit(
            e,
            i8_ty,
            Inst::ConstInt {
                ty: i8_ty,
                value: 0,
            },
        );
        let sz8 = f.emit(
            e,
            i64_ty,
            Inst::ConstInt {
                ty: i64_ty,
                value: 8,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Memset {
                dst: p,
                val: z8,
                len: sz8,
                volatile: false,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Store {
                ptr: p,
                val: s,
                align: 4,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(e, Term::Ret(None));
        b.finish_function(f);
    }

    // 6. Positive control: memset(p, 0, 8); store f64 val, p -> still eliminates memset.
    {
        let mut f = b.begin_function(
            "pos_memset_then_store_f64",
            Linkage::External,
            CallingConv::C,
            vec![("p", ptr_ty), ("val", f64_ty)],
            void_ty,
            false,
        );
        let p = f.param_value(0);
        let val = f.param_value(1);
        let e = f.new_block("entry");
        f.set_entry(e);
        let z8 = f.emit(
            e,
            i8_ty,
            Inst::ConstInt {
                ty: i8_ty,
                value: 0,
            },
        );
        let sz8 = f.emit(
            e,
            i64_ty,
            Inst::ConstInt {
                ty: i64_ty,
                value: 8,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Memset {
                dst: p,
                val: z8,
                len: sz8,
                volatile: false,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Store {
                ptr: p,
                val,
                align: 8,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(e, Term::Ret(None));
        b.finish_function(f);
    }

    // 7. Positive control: memset(p, 0, 16); load x86_fp80, p -> still forwards 0.0.
    {
        let mut f = b.begin_function(
            "pos_memset_zero_load_f80",
            Linkage::External,
            CallingConv::C,
            vec![("p", ptr_ty)],
            f80_ty,
            false,
        );
        let p = f.param_value(0);
        let e = f.new_block("entry");
        f.set_entry(e);
        let z8 = f.emit(
            e,
            i8_ty,
            Inst::ConstInt {
                ty: i8_ty,
                value: 0,
            },
        );
        let sz16 = f.emit(
            e,
            i64_ty,
            Inst::ConstInt {
                ty: i64_ty,
                value: 16,
            },
        );
        emit_void(
            &mut f,
            e,
            Inst::Memset {
                dst: p,
                val: z8,
                len: sz16,
                volatile: false,
            },
        );
        let lv = f.emit(
            e,
            f80_ty,
            Inst::Load {
                ptr: p,
                ty: f80_ty,
                align: 16,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(e, Term::Ret(Some(lv)));
        b.finish_function(f);
    }

    // 8. Positive control: store x86_fp80 val, p; load x86_fp80, p -> still forwards val.
    {
        let mut f = b.begin_function(
            "pos_store_f80_load_f80",
            Linkage::External,
            CallingConv::C,
            vec![("p", ptr_ty), ("val", f80_ty)],
            f80_ty,
            false,
        );
        let p = f.param_value(0);
        let val = f.param_value(1);
        let e = f.new_block("entry");
        f.set_entry(e);
        emit_void(
            &mut f,
            e,
            Inst::Store {
                ptr: p,
                val,
                align: 16,
                volatile: false,
                atomic: None,
            },
        );
        let lv = f.emit(
            e,
            f80_ty,
            Inst::Load {
                ptr: p,
                ty: f80_ty,
                align: 16,
                volatile: false,
                atomic: None,
            },
        );
        f.terminate(e, Term::Ret(Some(lv)));
        b.finish_function(f);
    }

    let verified = verify_ssa(b.finish()).expect("w11b-fix-02 module must verify");
    let (opt, _) = run_single_pass(MemOptPass, verified);

    let f1 = find_fn(&opt, "memset_then_store_f80");
    assert_eq!(
        count_insts_matching(f1, |i| matches!(i, Inst::Memset { .. })),
        1,
        "store x86_fp80 writes only 10/16 bytes and must NOT eliminate preceding memset"
    );
    assert_eq!(
        count_insts_matching(f1, |i| matches!(i, Inst::Store { .. })),
        1
    );

    let f2 = find_fn(&opt, "memcpy_then_store_f80");
    assert_eq!(
        count_insts_matching(f2, |i| matches!(i, Inst::Memcpy { .. })),
        1,
        "store x86_fp80 writes only 10/16 bytes and must NOT eliminate preceding memcpy"
    );
    assert_eq!(
        count_insts_matching(f2, |i| matches!(i, Inst::Store { .. })),
        1
    );

    let f3 = find_fn(&opt, "store_i128_then_store_f80");
    assert_eq!(
        count_insts_matching(f3, |i| matches!(i, Inst::Store { .. })),
        2,
        "store x86_fp80 writes only 10/16 bytes and must NOT eliminate preceding store i128"
    );

    let f4 = find_fn(&opt, "memset_then_store_i24");
    assert_eq!(
        count_insts_matching(f4, |i| matches!(i, Inst::Memset { .. })),
        1,
        "store i24 writes only 3/4 bytes and must NOT eliminate preceding memset"
    );
    assert_eq!(
        count_insts_matching(f4, |i| matches!(i, Inst::Store { .. })),
        1
    );

    let f5 = find_fn(&opt, "memset_then_store_padded_struct");
    assert_eq!(
        count_insts_matching(f5, |i| matches!(i, Inst::Memset { .. })),
        1,
        "store of padded struct must NOT eliminate preceding memset"
    );
    assert_eq!(
        count_insts_matching(f5, |i| matches!(i, Inst::Store { .. })),
        1
    );

    let f6 = find_fn(&opt, "pos_memset_then_store_f64");
    assert_eq!(
        count_insts_matching(f6, |i| matches!(i, Inst::Memset { .. })),
        0,
        "positive control: store f64 fully overwrites 8 bytes and must still eliminate memset"
    );
    assert_eq!(
        count_insts_matching(f6, |i| matches!(i, Inst::Store { .. })),
        1
    );

    let f7 = find_fn(&opt, "pos_memset_zero_load_f80");
    assert_eq!(
        count_insts_matching(f7, |i| matches!(i, Inst::Load { .. })),
        0,
        "positive control: memset(0, 16) followed by load x86_fp80 must still forward 0.0"
    );
    assert_eq!(
        *ret_inst(f7),
        Inst::ConstFloat {
            ty: f80_ty,
            bits: 0,
        }
    );

    let f8 = find_fn(&opt, "pos_store_f80_load_f80");
    assert_eq!(
        count_insts_matching(f8, |i| matches!(i, Inst::Load { .. })),
        0,
        "positive control: store x86_fp80 followed by load x86_fp80 must still forward val"
    );
    let f8_entry = f8.blocks.get(f8.entry.unwrap().0).unwrap();
    assert_eq!(f8_entry.term, Term::Ret(Some(f8.params[1].value)));
}

// TEST-V2-W12-12B-GDCE-01
#[test]
fn test_v2_w12_12b_gdce_prunes_dead_internal_and_remaps_ids() {
    use utiny_ir::ssa::{GlobalData, GlobalInit, SymbolAlias, SymbolRef};

    let i32_ty = SsaTypeTable::I32;
    let ptr_ty = SsaTypeTable::PTR;
    let void_ty = SsaTypeTable::VOID;
    let make_ret_const = |b: &mut SsaModuleBuilder, name: &str, linkage: Linkage, val: u128| {
        let mut f = b.begin_function(name, linkage, CallingConv::C, vec![], i32_ty, false);
        let e = f.new_block("entry");
        f.set_entry(e);
        let c = f.emit(
            e,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: val,
            },
        );
        f.terminate(e, Term::Ret(Some(c)));
        b.finish_function(f)
    };
    let mut b2 = SsaModuleBuilder::new("w12b-gdce", X86_64);
    let _ = make_ret_const(&mut b2, "dead_solo", Linkage::Internal, 1);
    let mut da = b2.begin_function(
        "dead_a",
        Linkage::Internal,
        CallingConv::C,
        vec![],
        i32_ty,
        false,
    );
    let da_e = da.new_block("entry");
    da.set_entry(da_e);
    // Dead internal call IDs assigned via known next slots (dead_solo=0, dead_a=1, dead_b=2, dead_helper=3).
    let da_r = da.emit(
        da_e,
        i32_ty,
        Inst::Call {
            callee: utiny_ir::ssa::FuncId(2),
            args: vec![],
        },
    );
    da.terminate(da_e, Term::Ret(Some(da_r)));
    let da_id = b2.finish_function(da);
    assert_eq!(da_id, utiny_ir::ssa::FuncId(1));

    let mut db = b2.begin_function(
        "dead_b",
        Linkage::Internal,
        CallingConv::C,
        vec![],
        i32_ty,
        false,
    );
    let db_e = db.new_block("entry");
    db.set_entry(db_e);
    let _dh = db.emit(
        db_e,
        i32_ty,
        Inst::Call {
            callee: utiny_ir::ssa::FuncId(3),
            args: vec![],
        },
    );
    let db_r = db.emit(
        db_e,
        i32_ty,
        Inst::Call {
            callee: da_id,
            args: vec![],
        },
    );
    db.terminate(db_e, Term::Ret(Some(db_r)));
    let db_id = b2.finish_function(db);
    assert_eq!(db_id, utiny_ir::ssa::FuncId(2));

    let dh_id = make_ret_const(&mut b2, "dead_helper", Linkage::Internal, 2);
    assert_eq!(dh_id, utiny_ir::ssa::FuncId(3));

    let live_noinline = {
        let mut f = b2.begin_function(
            "live_noinline",
            Linkage::Internal,
            CallingConv::C,
            vec![("x", i32_ty)],
            i32_ty,
            false,
        );
        f.set_inline_hint(InlineHint::NoInline);
        let x = f.param_value(0);
        let e = f.new_block("entry");
        f.set_entry(e);
        f.terminate(e, Term::Ret(Some(x)));
        b2.finish_function(f)
    };
    let live_inlined_away = {
        let mut f = b2.begin_function(
            "live_inlined_away",
            Linkage::Internal,
            CallingConv::C,
            vec![("x", i32_ty)],
            i32_ty,
            false,
        );
        let x = f.param_value(0);
        let e = f.new_block("entry");
        f.set_entry(e);
        let c1 = f.emit(
            e,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 1,
            },
        );
        let s = f.emit(
            e,
            i32_ty,
            Inst::BinOp {
                op: BinOp::Add,
                lhs: x,
                rhs: c1,
            },
        );
        f.terminate(e, Term::Ret(Some(s)));
        b2.finish_function(f)
    };
    let keep_used = make_ret_const(&mut b2, "keep_used", Linkage::Internal, 10);
    let keep_linker_used = make_ret_const(&mut b2, "keep_linker_used", Linkage::Internal, 11);
    let keep_alias_target = make_ret_const(&mut b2, "keep_alias_target", Linkage::Internal, 12);
    let keep_global_agg = make_ret_const(&mut b2, "keep_global_agg", Linkage::Internal, 13);
    let keep_global_offset = make_ret_const(&mut b2, "keep_global_offset", Linkage::Internal, 14);
    let keep_inline_asm = make_ret_const(&mut b2, "keep_inline_asm", Linkage::Internal, 15);
    let keep_callbr = make_ret_const(&mut b2, "keep_callbr", Linkage::Internal, 16);

    let arr_ty = b2.intern_type(SsaType::Array {
        elem: ptr_ty,
        len: 2,
    });
    b2.add_global(GlobalData {
        name: "fn_table".to_owned(),
        ty: arr_ty,
        linkage: Linkage::External,
        is_const: true,
        align: 8,
        section: None,
        init: GlobalInit::Aggregate(vec![
            GlobalInit::SymbolAddr(SymbolRef::Func(keep_global_agg)),
            GlobalInit::SymbolOffset {
                sym: SymbolRef::Func(keep_global_offset),
                offset: 0,
            },
        ]),
        span: None,
    });
    b2.mark_used(SymbolRef::Func(keep_used));
    b2.add_alias(SymbolAlias {
        name: "exported_alias".to_owned(),
        target: SymbolRef::Func(keep_alias_target),
        linkage: Linkage::External,
        span: None,
    });

    let mut root = b2.begin_function(
        "root_ext",
        Linkage::External,
        CallingConv::C,
        vec![("x", i32_ty)],
        i32_ty,
        false,
    );
    let x = root.param_value(0);
    let e = root.new_block("entry");
    let after_br = root.new_block("after_br");
    let ind_br = root.new_block("ind_br");
    root.set_entry(e);
    let v1 = root.emit(
        e,
        i32_ty,
        Inst::Call {
            callee: live_inlined_away,
            args: vec![x],
        },
    );
    let v2 = root.emit(
        e,
        i32_ty,
        Inst::Call {
            callee: live_noinline,
            args: vec![v1],
        },
    );
    let p_asm = root.emit(
        e,
        ptr_ty,
        Inst::ConstAddr {
            sym: SymbolRef::Func(keep_inline_asm),
        },
    );
    let _ = root.emit(
        e,
        void_ty,
        Inst::InlineAsm(InlineAsmPayload {
            template: "# $0".to_owned(),
            constraints: "r".to_owned(),
            args: vec![p_asm],
            arg_types: vec![ptr_ty],
            arg_elem_types: vec![None],
            side_effects: true,
            align_stack: false,
            dialect: AsmDialect::Att,
        }),
    );
    let p_cb = root.emit(
        e,
        ptr_ty,
        Inst::ConstAddr {
            sym: SymbolRef::Func(keep_callbr),
        },
    );
    let cb_res = root.alloc_value(void_ty, utiny_ir::ssa::ValueKind::CallBrResult { block: e });
    root.terminate(
        e,
        Term::CallBr {
            asm: InlineAsmPayload {
                template: "# $0".to_owned(),
                constraints: "r".to_owned(),
                args: vec![p_cb],
                arg_types: vec![ptr_ty],
                arg_elem_types: vec![None],
                side_effects: true,
                align_stack: false,
                dialect: AsmDialect::Att,
            },
            ret_ty: void_ty,
            result: cb_res,
            normal: after_br,
            indirect: vec![ind_br],
        },
    );
    root.terminate(after_br, Term::Ret(Some(v2)));
    root.terminate(ind_br, Term::Ret(Some(v2)));
    b2.finish_function(root);

    let mut mod_unv = b2.finish();
    mod_unv.set_linker_used_symbol("keep_linker_used", true);
    let _ = keep_linker_used;
    let verified = verify_ssa(mod_unv).expect("gdce fixture must verify");
    let opt = optimize_ssa(verified, 2).expect("O2 with GlobalDCE must verify");

    let names: Vec<&str> = opt
        .functions()
        .iter()
        .map(|(_, f)| f.name.as_str())
        .collect();
    for dead in [
        "dead_solo",
        "dead_a",
        "dead_b",
        "dead_helper",
        "live_inlined_away",
    ] {
        assert!(
            !names.contains(&dead),
            "unreachable internal function `{dead}` must be removed by GlobalDCE; surviving={names:?}"
        );
    }
    for alive in [
        "live_noinline",
        "keep_used",
        "keep_linker_used",
        "keep_alias_target",
        "keep_global_agg",
        "keep_global_offset",
        "keep_inline_asm",
        "keep_callbr",
        "root_ext",
    ] {
        assert!(
            names.contains(&alive),
            "rooted internal/external function `{alive}` must survive GlobalDCE; surviving={names:?}"
        );
    }

    // Verify FuncId remapping stayed consistent across calls, globals, aliases, and used_symbols.
    let root_f = find_fn(&opt, "root_ext");
    let call_targets: Vec<&str> = root_f
        .blocks
        .iter()
        .flat_map(|(_, bl)| bl.insts.iter())
        .filter_map(|n| match n.inst {
            Inst::Call { callee, .. } => Some(opt.functions().get(callee.0).unwrap().name.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(call_targets, vec!["live_noinline"]);
    let alias = &opt.aliases()[0];
    let SymbolRef::Func(afid) = alias.target else {
        panic!("expected func alias");
    };
    assert_eq!(
        opt.functions().get(afid.0).unwrap().name,
        "keep_alias_target"
    );
    let g = opt.globals().get(0).unwrap();
    let GlobalInit::Aggregate(items) = &g.init else {
        panic!("expected aggregate init");
    };
    let GlobalInit::SymbolAddr(SymbolRef::Func(g0)) = items[0] else {
        panic!("expected SymbolAddr func");
    };
    let GlobalInit::SymbolOffset {
        sym: SymbolRef::Func(g1),
        ..
    } = items[1]
    else {
        panic!("expected SymbolOffset func");
    };
    assert_eq!(opt.functions().get(g0.0).unwrap().name, "keep_global_agg");
    assert_eq!(
        opt.functions().get(g1.0).unwrap().name,
        "keep_global_offset"
    );
    let SymbolRef::Func(ufid) = opt.used_symbols()[0] else {
        panic!("expected used func");
    };
    assert_eq!(opt.functions().get(ufid.0).unwrap().name, "keep_used");

    use utiny_ir::ssa::{GlobalDcePass, SsaCfg, SsaPass};
    assert!(!GlobalDcePass.preserves_cfg());
    let mut g_b = SsaModuleBuilder::new("gdce-cfg-cache", X86_64);
    let _dead = make_ret_const(&mut g_b, "dead_cached", Linkage::Internal, 1);
    let _live = make_ret_const(&mut g_b, "live_cached", Linkage::External, 2);
    let mut g_data = verify_ssa(g_b.finish())
        .unwrap()
        .into_unverified()
        .into_data();
    let mut cache = vec![
        Some(SsaCfg::build(g_data.functions.get(0).unwrap())),
        Some(SsaCfg::build(g_data.functions.get(1).unwrap())),
    ];
    assert!(GlobalDcePass.run_on_module_with_cfg(&mut g_data, &mut cache));
    assert_eq!(g_data.functions.len(), 1);
    assert_eq!(cache.len(), 1);
    assert!(
        cache[0].is_none(),
        "GlobalDcePass must clear cfg_cache on removal"
    );
    assert!(verify_ssa(utiny_ir::ssa::SsaModule::from_data(g_data)).is_ok());
}

// TEST-V2-W12-12B-CFG-01
#[test]
fn test_v2_w12_12b_cfg_jump_threading_positive_and_negative() {
    let i1 = SsaTypeTable::I1;
    let i8 = SsaTypeTable::I8;
    let i32_ty = SsaTypeTable::I32;

    let mut b = SsaModuleBuilder::new("w12b-jt", X86_64);

    // 1. Positive CondBr threading with mid staying partially live (dynamic third pred) + Phi forwarding.
    {
        let mut f = b.begin_function(
            "jt_cond_partial",
            Linkage::External,
            CallingConv::C,
            vec![("sel", i32_ty), ("dyn_c", i1), ("x", i32_ty)],
            i32_ty,
            false,
        );
        let sel = f.param_value(0);
        let dyn_c = f.param_value(1);
        let x = f.param_value(2);
        let entry = f.new_block("entry");
        let pt = f.new_block("pt");
        let pf = f.new_block("pf");
        let pd = f.new_block("pd");
        let mid = f.new_block("mid");
        let st = f.new_block("st");
        let sf = f.new_block("sf");
        f.set_entry(entry);
        f.terminate(
            entry,
            Term::Switch {
                scrutinee: sel,
                default_bb: pd,
                cases: vec![(1, pt), (2, pf)],
            },
        );
        let c1 = f.emit(pt, i1, Inst::ConstInt { ty: i1, value: 1 });
        let v10 = f.emit(
            pt,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 10,
            },
        );
        f.terminate(pt, Term::Br(mid));
        let c0 = f.emit(pf, i1, Inst::ConstInt { ty: i1, value: 0 });
        let v20 = f.emit(
            pf,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 20,
            },
        );
        f.terminate(pf, Term::Br(mid));
        f.terminate(pd, Term::Br(mid));

        let p_cond = f.emit(
            mid,
            i1,
            Inst::Phi {
                incoming: vec![(pt, c1), (pf, c0), (pd, dyn_c)],
            },
        );
        let p_val = f.emit(
            mid,
            i32_ty,
            Inst::Phi {
                incoming: vec![(pt, v10), (pf, v20), (pd, x)],
            },
        );
        f.terminate(
            mid,
            Term::CondBr {
                cond: p_cond,
                then_bb: st,
                else_bb: sf,
            },
        );
        let rt = f.emit(
            st,
            i32_ty,
            Inst::Phi {
                incoming: vec![(mid, p_val)],
            },
        );
        f.terminate(st, Term::Ret(Some(rt)));
        let rf = f.emit(
            sf,
            i32_ty,
            Inst::Phi {
                incoming: vec![(mid, p_val)],
            },
        );
        f.terminate(sf, Term::Ret(Some(rf)));
        b.finish_function(f);
    }

    // 2. Positive Switch threading with masked I8 constant (0x102 == 2).
    {
        let mut f = b.begin_function(
            "jt_switch_masked",
            Linkage::External,
            CallingConv::C,
            vec![("flag", i1)],
            i32_ty,
            false,
        );
        let flag = f.param_value(0);
        let entry = f.new_block("entry");
        let p2 = f.new_block("p2");
        let p0 = f.new_block("p0");
        let mid = f.new_block("mid");
        let s2 = f.new_block("s2");
        let sd = f.new_block("sd");
        f.set_entry(entry);
        f.terminate(
            entry,
            Term::CondBr {
                cond: flag,
                then_bb: p2,
                else_bb: p0,
            },
        );
        let c2 = f.emit(p2, i8, Inst::ConstInt { ty: i8, value: 2 });
        f.terminate(p2, Term::Br(mid));
        let c0 = f.emit(p0, i8, Inst::ConstInt { ty: i8, value: 0 });
        f.terminate(p0, Term::Br(mid));
        let p_sw = f.emit(
            mid,
            i8,
            Inst::Phi {
                incoming: vec![(p2, c2), (p0, c0)],
            },
        );
        f.terminate(
            mid,
            Term::Switch {
                scrutinee: p_sw,
                default_bb: sd,
                cases: vec![(2, s2)],
            },
        );
        let r2 = f.emit(
            s2,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 2,
            },
        );
        f.terminate(s2, Term::Ret(Some(r2)));
        let rd = f.emit(
            sd,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 9,
            },
        );
        f.terminate(sd, Term::Ret(Some(rd)));
        b.finish_function(f);
    }

    // 3. Negative: non-Phi instruction in mid -> must NOT thread.
    {
        let mut f = b.begin_function(
            "jt_neg_non_phi",
            Linkage::External,
            CallingConv::C,
            vec![("flag", i1), ("out", SsaTypeTable::PTR)],
            i32_ty,
            false,
        );
        let flag = f.param_value(0);
        let out = f.param_value(1);
        let entry = f.new_block("entry");
        let pt = f.new_block("pt");
        let pf = f.new_block("pf");
        let mid = f.new_block("mid");
        let st = f.new_block("st");
        let sf = f.new_block("sf");
        f.set_entry(entry);
        f.terminate(
            entry,
            Term::CondBr {
                cond: flag,
                then_bb: pt,
                else_bb: pf,
            },
        );
        let c1 = f.emit(pt, i1, Inst::ConstInt { ty: i1, value: 1 });
        f.terminate(pt, Term::Br(mid));
        let c0 = f.emit(pf, i1, Inst::ConstInt { ty: i1, value: 0 });
        f.terminate(pf, Term::Br(mid));
        let p_c = f.emit(
            mid,
            i1,
            Inst::Phi {
                incoming: vec![(pt, c1), (pf, c0)],
            },
        );
        let marker = f.emit(
            mid,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 77,
            },
        );
        emit_void(
            &mut f,
            mid,
            Inst::Store {
                ptr: out,
                val: marker,
                align: 4,
                volatile: true,
                atomic: None,
            },
        );
        f.terminate(
            mid,
            Term::CondBr {
                cond: p_c,
                then_bb: st,
                else_bb: sf,
            },
        );
        let r1 = f.emit(
            st,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 1,
            },
        );
        f.terminate(st, Term::Ret(Some(r1)));
        let r0 = f.emit(
            sf,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 0,
            },
        );
        f.terminate(sf, Term::Ret(Some(r0)));
        b.finish_function(f);
    }

    // 4. Negative: conflicting existing direct edge pred -> succ with different Phi incoming.
    {
        let mut f = b.begin_function(
            "jt_neg_conflict_edge",
            Linkage::External,
            CallingConv::C,
            vec![("flag", i1), ("dyn_c", i1), ("x", i32_ty)],
            i32_ty,
            false,
        );
        let flag = f.param_value(0);
        let dyn_c = f.param_value(1);
        let x = f.param_value(2);
        let entry = f.new_block("entry");
        let pt = f.new_block("pt");
        let pd = f.new_block("pd");
        let mid = f.new_block("mid");
        let st = f.new_block("st");
        let sf = f.new_block("sf");
        f.set_entry(entry);
        f.terminate(
            entry,
            Term::CondBr {
                cond: flag,
                then_bb: pt,
                else_bb: pd,
            },
        );
        let c1 = f.emit(pt, i1, Inst::ConstInt { ty: i1, value: 1 });
        let v10 = f.emit(
            pt,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 10,
            },
        );
        f.terminate(
            pt,
            Term::CondBr {
                cond: dyn_c,
                then_bb: mid,
                else_bb: st,
            },
        );
        f.terminate(pd, Term::Br(mid));
        let p_c = f.emit(
            mid,
            i1,
            Inst::Phi {
                incoming: vec![(pt, c1), (pd, dyn_c)],
            },
        );
        let p_v = f.emit(
            mid,
            i32_ty,
            Inst::Phi {
                incoming: vec![(pt, v10), (pd, x)],
            },
        );
        f.terminate(
            mid,
            Term::CondBr {
                cond: p_c,
                then_bb: st,
                else_bb: sf,
            },
        );
        // pt directly sends x, while pt -> mid -> st would forward v10 (conflict!).
        let rs = f.emit(
            st,
            i32_ty,
            Inst::Phi {
                incoming: vec![(pt, x), (mid, p_v)],
            },
        );
        f.terminate(st, Term::Ret(Some(rs)));
        let rf = f.emit(
            sf,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 0,
            },
        );
        f.terminate(sf, Term::Ret(Some(rf)));
        b.finish_function(f);
    }

    // 5. Negative: mid Phi used in a non-Phi instruction in succ.
    {
        let mut f = b.begin_function(
            "jt_neg_phi_escape",
            Linkage::External,
            CallingConv::C,
            vec![("flag", i1), ("dyn_c", i1), ("x", i32_ty)],
            i32_ty,
            false,
        );
        let flag = f.param_value(0);
        let dyn_c = f.param_value(1);
        let x = f.param_value(2);
        let entry = f.new_block("entry");
        let pt = f.new_block("pt");
        let pd = f.new_block("pd");
        let mid = f.new_block("mid");
        let st = f.new_block("st");
        let sf = f.new_block("sf");
        f.set_entry(entry);
        f.terminate(
            entry,
            Term::CondBr {
                cond: flag,
                then_bb: pt,
                else_bb: pd,
            },
        );
        let c1 = f.emit(pt, i1, Inst::ConstInt { ty: i1, value: 1 });
        let v10 = f.emit(
            pt,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 10,
            },
        );
        f.terminate(pt, Term::Br(mid));
        f.terminate(pd, Term::Br(mid));
        let p_c = f.emit(
            mid,
            i1,
            Inst::Phi {
                incoming: vec![(pt, c1), (pd, dyn_c)],
            },
        );
        let p_v = f.emit(
            mid,
            i32_ty,
            Inst::Phi {
                incoming: vec![(pt, v10), (pd, x)],
            },
        );
        f.terminate(
            mid,
            Term::CondBr {
                cond: p_c,
                then_bb: st,
                else_bb: sf,
            },
        );
        // Non-Phi use of p_v in sf (mid must keep dominating sf!).
        let _r1 = f.emit(
            st,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 1,
            },
        );
        f.terminate(st, Term::Ret(Some(_r1)));
        let one = f.emit(
            sf,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 1,
            },
        );
        let add = f.emit(
            sf,
            i32_ty,
            Inst::BinOp {
                op: BinOp::Add,
                lhs: p_v,
                rhs: one,
            },
        );
        f.terminate(sf, Term::Ret(Some(add)));
        b.finish_function(f);
    }

    // 6. Positive: Switch in pred with duplicate edges targeting mid must not duplicate succ Phi entries.
    {
        let mut f = b.begin_function(
            "jt_switch_dup_edges",
            Linkage::External,
            CallingConv::C,
            vec![("sel", i32_ty), ("dyn_c", i1)],
            i32_ty,
            false,
        );
        let sel = f.param_value(0);
        let dyn_c = f.param_value(1);
        let entry = f.new_block("entry");
        let pd = f.new_block("pd");
        let mid = f.new_block("mid");
        let st = f.new_block("st");
        let sf = f.new_block("sf");
        f.set_entry(entry);
        let c1 = f.emit(entry, i1, Inst::ConstInt { ty: i1, value: 1 });
        let one = f.emit(
            entry,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 1,
            },
        );
        f.terminate(
            entry,
            Term::Switch {
                scrutinee: sel,
                default_bb: pd,
                cases: vec![(1, mid), (2, mid)],
            },
        );
        f.terminate(pd, Term::Br(mid));
        let p_c = f.emit(
            mid,
            i1,
            Inst::Phi {
                incoming: vec![(entry, c1), (pd, dyn_c)],
            },
        );
        f.terminate(
            mid,
            Term::CondBr {
                cond: p_c,
                then_bb: st,
                else_bb: sf,
            },
        );
        let rt = f.emit(
            st,
            i32_ty,
            Inst::Phi {
                incoming: vec![(mid, one)],
            },
        );
        f.terminate(st, Term::Ret(Some(rt)));
        let r0 = f.emit(
            sf,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 0,
            },
        );
        f.terminate(sf, Term::Ret(Some(r0)));
        b.finish_function(f);
    }

    let verified = verify_ssa(b.finish()).expect("jt fixture must verify");
    let (opt, _) = run_single_pass(SimplifyCfgPass, verified);

    let f_dup = find_fn(&opt, "jt_switch_dup_edges");
    let dup_entry = f_dup
        .blocks
        .iter()
        .find(|(_, bl)| bl.name == "entry")
        .unwrap()
        .1;
    let dup_st = utiny_ir::ssa::BlockId(
        f_dup
            .blocks
            .iter()
            .find(|(_, bl)| bl.name == "st")
            .unwrap()
            .0,
    );
    assert!(
        matches!(&dup_entry.term, Term::Switch { cases, .. } if cases.iter().all(|(_, bb)| *bb == dup_st)),
        "duplicate Switch edges to mid must both redirect to st"
    );

    let f_cond = find_fn(&opt, "jt_cond_partial");
    let pt_blk = f_cond
        .blocks
        .iter()
        .find(|(_, bl)| bl.name == "pt")
        .unwrap()
        .1;
    let st_id = utiny_ir::ssa::BlockId(
        f_cond
            .blocks
            .iter()
            .find(|(_, bl)| bl.name == "st")
            .unwrap()
            .0,
    );
    let pf_blk = f_cond
        .blocks
        .iter()
        .find(|(_, bl)| bl.name == "pf")
        .unwrap()
        .1;
    let sf_id = utiny_ir::ssa::BlockId(
        f_cond
            .blocks
            .iter()
            .find(|(_, bl)| bl.name == "sf")
            .unwrap()
            .0,
    );
    assert_eq!(
        pt_blk.term,
        Term::Br(st_id),
        "pt must thread directly through mid to st"
    );
    assert_eq!(
        pf_blk.term,
        Term::Br(sf_id),
        "pf must thread directly through mid to sf"
    );

    let f_sw = find_fn(&opt, "jt_switch_masked");
    assert!(
        f_sw.blocks.iter().all(|(_, bl)| bl.name != "mid"),
        "switch jump threading with masked I8 0x102 must eliminate mid"
    );

    let f_neg_np = find_fn(&opt, "jt_neg_non_phi");
    assert!(f_neg_np.blocks.iter().any(|(_, bl)| bl.name == "mid"));
    let f_neg_cf = find_fn(&opt, "jt_neg_conflict_edge");
    let cf_pt = f_neg_cf
        .blocks
        .iter()
        .find(|(_, bl)| bl.name == "pt")
        .unwrap()
        .1;
    assert!(matches!(cf_pt.term, Term::CondBr { .. }));
    let f_neg_es = find_fn(&opt, "jt_neg_phi_escape");
    let es_pt = f_neg_es
        .blocks
        .iter()
        .find(|(_, bl)| bl.name == "pt")
        .unwrap()
        .1;
    let es_mid = utiny_ir::ssa::BlockId(
        f_neg_es
            .blocks
            .iter()
            .find(|(_, bl)| bl.name == "mid")
            .unwrap()
            .0,
    );
    assert_eq!(es_pt.term, Term::Br(es_mid));
}

// TEST-V2-W12-12B-CFG-02
#[test]
fn test_v2_w12_12b_cfg_edge_sensitive_const_prop() {
    let i1 = SsaTypeTable::I1;
    let i32_ty = SsaTypeTable::I32;

    let mut b = SsaModuleBuilder::new("w12b-edge-cp", X86_64);

    // Positive: ICmp::Eq(x, 42) into then_bb (and chain then_bb -> then_sub), NOT else_bb, NOT join_bb, NOT loop_hdr.
    {
        let mut f = b.begin_function(
            "edge_eq_and_guards",
            Linkage::External,
            CallingConv::C,
            vec![("x", i32_ty), ("lc", i1)],
            i32_ty,
            false,
        );
        let x = f.param_value(0);
        let lc = f.param_value(1);
        let entry = f.new_block("entry");
        let then_bb = f.new_block("then_bb");
        let then_sub = f.new_block("then_sub");
        let loop_hdr = f.new_block("loop_hdr");
        let else_bb = f.new_block("else_bb");
        let join_bb = f.new_block("join_bb");
        f.set_entry(entry);
        let c42 = f.emit(
            entry,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 42,
            },
        );
        let eq = f.emit(
            entry,
            i1,
            Inst::ICmp {
                pred: ICmpPred::Eq,
                lhs: x,
                rhs: c42,
            },
        );
        f.terminate(
            entry,
            Term::CondBr {
                cond: eq,
                then_bb,
                else_bb,
            },
        );
        let c1_t = f.emit(
            then_bb,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 1,
            },
        );
        let _in_then = f.emit(
            then_bb,
            i32_ty,
            Inst::BinOp {
                op: BinOp::Add,
                lhs: x,
                rhs: c1_t,
            },
        );
        let _eq_in_then = f.emit(
            then_bb,
            i32_ty,
            Inst::ZExt {
                val: eq,
                to: i32_ty,
            },
        );
        f.terminate(then_bb, Term::Br(then_sub));
        let c2_s = f.emit(
            then_sub,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 2,
            },
        );
        let _in_sub = f.emit(
            then_sub,
            i32_ty,
            Inst::BinOp {
                op: BinOp::Add,
                lhs: x,
                rhs: c2_s,
            },
        );
        f.terminate(then_sub, Term::Br(loop_hdr));
        // Multi-predecessor loop header dominated by then_sub: MUST clear edge facts!
        let c3_l = f.emit(
            loop_hdr,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 3,
            },
        );
        let in_loop = f.emit(
            loop_hdr,
            i32_ty,
            Inst::BinOp {
                op: BinOp::Add,
                lhs: x,
                rhs: c3_l,
            },
        );
        f.terminate(
            loop_hdr,
            Term::CondBr {
                cond: lc,
                then_bb: loop_hdr,
                else_bb: join_bb,
            },
        );
        let c4_e = f.emit(
            else_bb,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 4,
            },
        );
        let in_else = f.emit(
            else_bb,
            i32_ty,
            Inst::BinOp {
                op: BinOp::Add,
                lhs: x,
                rhs: c4_e,
            },
        );
        let _eq_in_else = f.emit(
            else_bb,
            i32_ty,
            Inst::ZExt {
                val: eq,
                to: i32_ty,
            },
        );
        f.terminate(else_bb, Term::Br(join_bb));
        let pv = f.emit(
            join_bb,
            i32_ty,
            Inst::Phi {
                incoming: vec![(loop_hdr, in_loop), (else_bb, in_else)],
            },
        );
        let c5_j = f.emit(
            join_bb,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 5,
            },
        );
        let in_join = f.emit(
            join_bb,
            i32_ty,
            Inst::BinOp {
                op: BinOp::Add,
                lhs: x,
                rhs: c5_j,
            },
        );
        let sum = f.emit(
            join_bb,
            i32_ty,
            Inst::BinOp {
                op: BinOp::Add,
                lhs: pv,
                rhs: in_join,
            },
        );
        f.terminate(join_bb, Term::Ret(Some(sum)));
        b.finish_function(f);
    }

    // Positive: ICmp::Ne(7, x) propagates x = 7 into else_bb only.
    {
        let mut f = b.begin_function(
            "edge_ne_lhs_const",
            Linkage::External,
            CallingConv::C,
            vec![("x", i32_ty)],
            i32_ty,
            false,
        );
        let x = f.param_value(0);
        let entry = f.new_block("entry");
        let then_bb = f.new_block("then_bb");
        let else_bb = f.new_block("else_bb");
        f.set_entry(entry);
        let c7 = f.emit(
            entry,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 7,
            },
        );
        let ne = f.emit(
            entry,
            i1,
            Inst::ICmp {
                pred: ICmpPred::Ne,
                lhs: c7,
                rhs: x,
            },
        );
        f.terminate(
            entry,
            Term::CondBr {
                cond: ne,
                then_bb,
                else_bb,
            },
        );
        let c1_t = f.emit(
            then_bb,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 1,
            },
        );
        let rt = f.emit(
            then_bb,
            i32_ty,
            Inst::BinOp {
                op: BinOp::Add,
                lhs: x,
                rhs: c1_t,
            },
        );
        f.terminate(then_bb, Term::Ret(Some(rt)));
        let c1_e = f.emit(
            else_bb,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 1,
            },
        );
        let re = f.emit(
            else_bb,
            i32_ty,
            Inst::BinOp {
                op: BinOp::Add,
                lhs: x,
                rhs: c1_e,
            },
        );
        f.terminate(else_bb, Term::Ret(Some(re)));
        b.finish_function(f);
    }

    let verified = verify_ssa(b.finish()).expect("edge cp fixture must verify");
    let (opt, _) = run_single_pass(ConstPropPass, verified);

    let f1 = find_fn(&opt, "edge_eq_and_guards");
    let blk = |name: &str| f1.blocks.iter().find(|(_, b)| b.name == name).unwrap().1;
    assert!(
        matches!(
            blk("then_bb").insts[1].inst,
            Inst::ConstInt { value: 43, .. }
        ),
        "then_bb add(x, 1) must fold to 43 via x==42, got {:?}",
        blk("then_bb").insts[1].inst
    );
    assert!(
        matches!(
            blk("then_bb").insts[2].inst,
            Inst::ConstInt { value: 1, .. }
        ),
        "then_bb zext(cond) must fold to 1 via cond==1, got {:?}",
        blk("then_bb").insts[2].inst
    );
    assert!(
        matches!(
            blk("then_sub").insts[1].inst,
            Inst::ConstInt { value: 44, .. }
        ),
        "single-pred child then_sub add(x, 2) must fold to 44, got {:?}",
        blk("then_sub").insts[1].inst
    );
    assert!(
        matches!(blk("loop_hdr").insts[1].inst, Inst::BinOp { .. }),
        "multi-pred loop_hdr must NOT inherit x==42"
    );
    assert!(
        matches!(blk("else_bb").insts[1].inst, Inst::BinOp { .. }),
        "else_bb must NOT inherit x==42"
    );
    assert!(
        matches!(
            blk("else_bb").insts[2].inst,
            Inst::ConstInt { value: 0, .. }
        ),
        "else_bb zext(cond) must fold to 0 via cond==0"
    );
    assert!(
        matches!(blk("join_bb").insts[2].inst, Inst::BinOp { .. }),
        "multi-pred join_bb must NOT inherit x==42"
    );

    let f2 = find_fn(&opt, "edge_ne_lhs_const");
    let f2_then = f2
        .blocks
        .iter()
        .find(|(_, b)| b.name == "then_bb")
        .unwrap()
        .1;
    let f2_else = f2
        .blocks
        .iter()
        .find(|(_, b)| b.name == "else_bb")
        .unwrap()
        .1;
    assert!(matches!(f2_then.insts[1].inst, Inst::BinOp { .. }));
    assert!(
        matches!(f2_else.insts[1].inst, Inst::ConstInt { value: 8, .. }),
        "else_bb of ICmp::Ne(7, x) must fold add(x, 1) to 8"
    );
}

// TEST-V2-W12-12B-IC-01
#[test]
fn test_v2_w12_12b_ic_masks_casts_select_and_commutativity() {
    use utiny_ir::ssa::{CsePass, InstCombinePass};

    let i1 = SsaTypeTable::I1;
    let i8 = SsaTypeTable::I8;
    let i32_ty = SsaTypeTable::I32;

    let mut b = SsaModuleBuilder::new("w12b-ic", X86_64);
    let i128_ty = b.intern_type(SsaType::Int { bits: 128 });

    let mk1 = |b: &mut SsaModuleBuilder,
               name: &str,
               pty: utiny_ir::ssa::TypeId,
               rty: utiny_ir::ssa::TypeId| {
        let mut f = b.begin_function(
            name,
            Linkage::External,
            CallingConv::C,
            vec![("x", pty)],
            rty,
            false,
        );
        let e = f.new_block("entry");
        f.set_entry(e);
        (f, e)
    };

    // (x & 0xff) & 0x0f -> x & 0x0f ; (x & 0x0f) & 0xf0 -> 0
    {
        let (mut f, e) = mk1(&mut b, "nested_and", i32_ty, i32_ty);
        let x = f.param_value(0);
        let m1 = f.emit(
            e,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 0xff,
            },
        );
        let m2 = f.emit(
            e,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 0x0f,
            },
        );
        let a1 = f.emit(
            e,
            i32_ty,
            Inst::BinOp {
                op: BinOp::And,
                lhs: x,
                rhs: m1,
            },
        );
        let a2 = f.emit(
            e,
            i32_ty,
            Inst::BinOp {
                op: BinOp::And,
                lhs: a1,
                rhs: m2,
            },
        );
        f.terminate(e, Term::Ret(Some(a2)));
        b.finish_function(f);
    }
    {
        let (mut f, e) = mk1(&mut b, "nested_and_zero", i32_ty, i32_ty);
        let x = f.param_value(0);
        let m1 = f.emit(
            e,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 0x0f,
            },
        );
        let m2 = f.emit(
            e,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 0xf0,
            },
        );
        let a1 = f.emit(
            e,
            i32_ty,
            Inst::BinOp {
                op: BinOp::And,
                lhs: x,
                rhs: m1,
            },
        );
        let a2 = f.emit(
            e,
            i32_ty,
            Inst::BinOp {
                op: BinOp::And,
                lhs: a1,
                rhs: m2,
            },
        );
        f.terminate(e, Term::Ret(Some(a2)));
        b.finish_function(f);
    }
    // (x | 0x01) | 0x02 -> x | 0x03 ; (x | 0xf0) | 0x0f -> 0xff (I8)
    {
        let (mut f, e) = mk1(&mut b, "nested_or", i8, i8);
        let x = f.param_value(0);
        let m1 = f.emit(
            e,
            i8,
            Inst::ConstInt {
                ty: i8,
                value: 0x01,
            },
        );
        let m2 = f.emit(
            e,
            i8,
            Inst::ConstInt {
                ty: i8,
                value: 0x02,
            },
        );
        let o1 = f.emit(
            e,
            i8,
            Inst::BinOp {
                op: BinOp::Or,
                lhs: x,
                rhs: m1,
            },
        );
        let o2 = f.emit(
            e,
            i8,
            Inst::BinOp {
                op: BinOp::Or,
                lhs: o1,
                rhs: m2,
            },
        );
        f.terminate(e, Term::Ret(Some(o2)));
        b.finish_function(f);
    }
    {
        let (mut f, e) = mk1(&mut b, "nested_or_all_ones", i8, i8);
        let x = f.param_value(0);
        let m1 = f.emit(
            e,
            i8,
            Inst::ConstInt {
                ty: i8,
                value: 0xf0,
            },
        );
        let m2 = f.emit(
            e,
            i8,
            Inst::ConstInt {
                ty: i8,
                value: 0x0f,
            },
        );
        let o1 = f.emit(
            e,
            i8,
            Inst::BinOp {
                op: BinOp::Or,
                lhs: x,
                rhs: m1,
            },
        );
        let o2 = f.emit(
            e,
            i8,
            Inst::BinOp {
                op: BinOp::Or,
                lhs: o1,
                rhs: m2,
            },
        );
        f.terminate(e, Term::Ret(Some(o2)));
        b.finish_function(f);
    }
    // and(zext(i8), 0x1ff) -> zext(i8) ; negative and(zext(i8), 0x0f) keeps And!
    {
        let (mut f, e) = mk1(&mut b, "and_zext_full", i8, i32_ty);
        let x = f.param_value(0);
        let z = f.emit(e, i32_ty, Inst::ZExt { val: x, to: i32_ty });
        let m = f.emit(
            e,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 0x1ff,
            },
        );
        let a = f.emit(
            e,
            i32_ty,
            Inst::BinOp {
                op: BinOp::And,
                lhs: z,
                rhs: m,
            },
        );
        f.terminate(e, Term::Ret(Some(a)));
        b.finish_function(f);
    }
    {
        let (mut f, e) = mk1(&mut b, "and_zext_partial_neg", i8, i32_ty);
        let x = f.param_value(0);
        let z = f.emit(e, i32_ty, Inst::ZExt { val: x, to: i32_ty });
        let m = f.emit(
            e,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 0x0f,
            },
        );
        let a = f.emit(
            e,
            i32_ty,
            Inst::BinOp {
                op: BinOp::And,
                lhs: z,
                rhs: m,
            },
        );
        f.terminate(e, Term::Ret(Some(a)));
        b.finish_function(f);
    }
    // I128 width check: and(zext(i1->i128), u128::MAX) -> zext ; and(zext(i1->i128), 2) stays And.
    {
        let (mut f, e) = mk1(&mut b, "and_zext_i128", i1, i128_ty);
        let x = f.param_value(0);
        let z = f.emit(
            e,
            i128_ty,
            Inst::ZExt {
                val: x,
                to: i128_ty,
            },
        );
        let m = f.emit(
            e,
            i128_ty,
            Inst::ConstInt {
                ty: i128_ty,
                value: u128::MAX,
            },
        );
        let a = f.emit(
            e,
            i128_ty,
            Inst::BinOp {
                op: BinOp::And,
                lhs: z,
                rhs: m,
            },
        );
        f.terminate(e, Term::Ret(Some(a)));
        b.finish_function(f);
    }
    {
        let (mut f, e) = mk1(&mut b, "and_zext_i128_neg", i1, i128_ty);
        let x = f.param_value(0);
        let z = f.emit(
            e,
            i128_ty,
            Inst::ZExt {
                val: x,
                to: i128_ty,
            },
        );
        let m = f.emit(
            e,
            i128_ty,
            Inst::ConstInt {
                ty: i128_ty,
                value: 2,
            },
        );
        let a = f.emit(
            e,
            i128_ty,
            Inst::BinOp {
                op: BinOp::And,
                lhs: z,
                rhs: m,
            },
        );
        f.terminate(e, Term::Ret(Some(a)));
        b.finish_function(f);
    }
    // Select(cond, 1, 0) -> ZExt(cond)
    {
        let (mut f, e) = mk1(&mut b, "sel_bool_to_zext", i1, i32_ty);
        let c = f.param_value(0);
        let c1 = f.emit(
            e,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 1,
            },
        );
        let c0 = f.emit(
            e,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 0,
            },
        );
        let s = f.emit(
            e,
            i32_ty,
            Inst::Select {
                cond: c,
                then_val: c1,
                else_val: c0,
            },
        );
        f.terminate(e, Term::Ret(Some(s)));
        b.finish_function(f);
    }
    // Commutative canonicalization: add(5, x) -> add(x, 5); add(y, x) == add(x, y) -> CSE hits!
    {
        let mut f = b.begin_function(
            "comm_canon_cse",
            Linkage::External,
            CallingConv::C,
            vec![("x", i32_ty), ("y", i32_ty)],
            i32_ty,
            false,
        );
        let x = f.param_value(0);
        let y = f.param_value(1);
        let e = f.new_block("entry");
        f.set_entry(e);
        let c5 = f.emit(
            e,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 5,
            },
        );
        let a1 = f.emit(
            e,
            i32_ty,
            Inst::BinOp {
                op: BinOp::Add,
                lhs: c5,
                rhs: x,
            },
        );
        let a2 = f.emit(
            e,
            i32_ty,
            Inst::BinOp {
                op: BinOp::Add,
                lhs: y,
                rhs: x,
            },
        );
        let a3 = f.emit(
            e,
            i32_ty,
            Inst::BinOp {
                op: BinOp::Add,
                lhs: x,
                rhs: y,
            },
        );
        let s1 = f.emit(
            e,
            i32_ty,
            Inst::BinOp {
                op: BinOp::Sub,
                lhs: a2,
                rhs: a3,
            },
        );
        let r = f.emit(
            e,
            i32_ty,
            Inst::BinOp {
                op: BinOp::Add,
                lhs: a1,
                rhs: s1,
            },
        );
        f.terminate(e, Term::Ret(Some(r)));
        b.finish_function(f);
    }

    // trunc(zext(x: i8, i32), i8) -> x ; trunc(sext(x: i8, i32), i8) -> x ; select(c, 1:i1, 0:i1) -> c
    {
        let (mut f, e) = mk1(&mut b, "trunc_zext_sext", i8, i8);
        let x = f.param_value(0);
        let z = f.emit(e, i32_ty, Inst::ZExt { val: x, to: i32_ty });
        let tz = f.emit(e, i8, Inst::Trunc { val: z, to: i8 });
        let s = f.emit(e, i32_ty, Inst::SExt { val: x, to: i32_ty });
        let ts = f.emit(e, i8, Inst::Trunc { val: s, to: i8 });
        let sum = f.emit(
            e,
            i8,
            Inst::BinOp {
                op: BinOp::Add,
                lhs: tz,
                rhs: ts,
            },
        );
        f.terminate(e, Term::Ret(Some(sum)));
        b.finish_function(f);
    }
    {
        let (mut f, e) = mk1(&mut b, "sel_i1_to_cond", i1, i1);
        let c = f.param_value(0);
        let c1 = f.emit(e, i1, Inst::ConstInt { ty: i1, value: 1 });
        let c0 = f.emit(e, i1, Inst::ConstInt { ty: i1, value: 0 });
        let s = f.emit(
            e,
            i1,
            Inst::Select {
                cond: c,
                then_val: c1,
                else_val: c0,
            },
        );
        f.terminate(e, Term::Ret(Some(s)));
        b.finish_function(f);
    }
    // Negative select: select(cond, 2, 0) must NOT fold to ZExt.
    {
        let (mut f, e) = mk1(&mut b, "sel_non_bool_neg", i1, i32_ty);
        let c = f.param_value(0);
        let c2 = f.emit(
            e,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 2,
            },
        );
        let c0 = f.emit(
            e,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 0,
            },
        );
        let s = f.emit(
            e,
            i32_ty,
            Inst::Select {
                cond: c,
                then_val: c2,
                else_val: c0,
            },
        );
        f.terminate(e, Term::Ret(Some(s)));
        b.finish_function(f);
    }
    let verified = verify_ssa(b.finish()).expect("ic fixture must verify");
    let (opt, _) = run_single_pass(InstCombinePass, verified);
    // Fixed-point stability check.
    let (_, stats2) = run_single_pass(InstCombinePass, opt.clone());
    assert_eq!(
        stats2.changed_passes, 0,
        "InstCombinePass must reach fixed point in 1 pass"
    );
    let tzs = find_fn(&opt, "trunc_zext_sext");
    assert!(
        matches!(ret_inst(tzs), Inst::BinOp { op: BinOp::Add, lhs, rhs } if *lhs == tzs.params[0].value && *rhs == tzs.params[0].value),
        "trunc(zext/sext) must collapse to original x"
    );
    let si1 = find_fn(&opt, "sel_i1_to_cond");
    assert_eq!(
        si1.blocks.get(0).unwrap().term,
        Term::Ret(Some(si1.params[0].value))
    );
    assert!(matches!(
        ret_inst(find_fn(&opt, "sel_non_bool_neg")),
        Inst::Select { .. }
    ));

    let na = find_fn(&opt, "nested_and");
    assert!(
        matches!(ret_inst(na), Inst::BinOp { op: BinOp::And, lhs, rhs } if *lhs == na.params[0].value && is_const_int(na, *rhs, 0x0f)),
        "nested_and must fold to (x & 0x0f), got {:?}",
        ret_inst(na)
    );
    assert_eq!(
        *ret_inst(find_fn(&opt, "nested_and_zero")),
        Inst::ConstInt {
            ty: i32_ty,
            value: 0
        }
    );
    let no = find_fn(&opt, "nested_or");
    assert!(
        matches!(ret_inst(no), Inst::BinOp { op: BinOp::Or, lhs, rhs } if *lhs == no.params[0].value && is_const_int(no, *rhs, 0x03)),
        "nested_or must fold to (x | 0x03), got {:?}",
        ret_inst(no)
    );
    assert_eq!(
        *ret_inst(find_fn(&opt, "nested_or_all_ones")),
        Inst::ConstInt {
            ty: i8,
            value: 0xff
        }
    );
    assert!(matches!(
        ret_inst(find_fn(&opt, "and_zext_full")),
        Inst::ZExt { .. }
    ));
    assert!(matches!(
        ret_inst(find_fn(&opt, "and_zext_partial_neg")),
        Inst::BinOp { op: BinOp::And, .. }
    ));
    assert!(matches!(
        ret_inst(find_fn(&opt, "and_zext_i128")),
        Inst::ZExt { .. }
    ));
    assert!(matches!(
        ret_inst(find_fn(&opt, "and_zext_i128_neg")),
        Inst::BinOp { op: BinOp::And, .. }
    ));
    assert!(
        matches!(
            ret_inst(find_fn(&opt, "sel_bool_to_zext")),
            Inst::ZExt { .. }
        ),
        "select(cond, 1, 0) must fold to ZExt(cond), got {:?}",
        ret_inst(find_fn(&opt, "sel_bool_to_zext"))
    );

    let (cse_opt, _) = run_single_pass(CsePass, opt);
    let (cse_dce, _) = run_single_pass(DcePass, cse_opt);
    let cc = find_fn(&cse_dce, "comm_canon_cse");
    assert!(
        cc.blocks.get(0).unwrap().insts.iter().any(|n| matches!(
            n.inst,
            Inst::BinOp { op: BinOp::Add, lhs, rhs } if lhs == cc.params[0].value && is_const_int(cc, rhs, 5)
        )),
        "add(5, x) must canonicalize to add(x, 5)"
    );
    assert_eq!(
        cc.blocks.get(0).unwrap().insts.iter().filter(|n| matches!(n.inst, Inst::BinOp { op: BinOp::Add, lhs, rhs } if lhs == cc.params[0].value && rhs == cc.params[1].value)).count(),
        1,
        "canonicalized add(x, y) must allow CSE+DCE deduplication"
    );
}

// TEST-V2-W12-12B-INLINE-01
#[test]
fn test_v2_w12_12b_inline_alloca_byte_cap_and_escape_guard() {
    use utiny_ir::ssa::InlinePass;

    let i32_ty = SsaTypeTable::I32;
    let i64_ty = SsaTypeTable::I64;
    let ptr_ty = SsaTypeTable::PTR;

    let mut b = SsaModuleBuilder::new("w12b-inline-cap", X86_64);
    let i128_ty = b.intern_type(SsaType::Int { bits: 128 });
    let arr_136 = b.intern_type(SsaType::Array {
        elem: SsaTypeTable::I8,
        len: 136,
    });
    let arr_40 = b.intern_type(SsaType::Array {
        elem: SsaTypeTable::I8,
        len: 40,
    });
    let arr_32 = b.intern_type(SsaType::Array {
        elem: SsaTypeTable::I8,
        len: 32,
    });

    // 1. Rejected: > 128 B hoisted alloca (136 B)
    let over_128_id = {
        let mut f = b.begin_function(
            "c_over_128",
            Linkage::Internal,
            CallingConv::C,
            vec![],
            i32_ty,
            false,
        );
        let e = f.new_block("entry");
        f.set_entry(e);
        let _ = f.alloca(e, arr_136, 1);
        let z = f.emit(
            e,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 0,
            },
        );
        f.terminate(e, Term::Ret(Some(z)));
        b.finish_function(f)
    };
    // 2. Accepted: exactly 128 B of promotable scalar allocas (8 * i128)
    let ok_128_promotable_id = {
        let mut f = b.begin_function(
            "c_ok_128_prom",
            Linkage::Internal,
            CallingConv::C,
            vec![("x", i128_ty)],
            i32_ty,
            false,
        );
        let x = f.param_value(0);
        let e = f.new_block("entry");
        f.set_entry(e);
        for _ in 0..8 {
            let s = f.alloca(e, i128_ty, 16);
            emit_void(
                &mut f,
                e,
                Inst::Store {
                    ptr: s,
                    val: x,
                    align: 16,
                    volatile: false,
                    atomic: None,
                },
            );
            let _ = f.emit(
                e,
                i128_ty,
                Inst::Load {
                    ptr: s,
                    ty: i128_ty,
                    align: 16,
                    volatile: false,
                    atomic: None,
                },
            );
        }
        let z = f.emit(
            e,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 1,
            },
        );
        f.terminate(e, Term::Ret(Some(z)));
        b.finish_function(f)
    };
    // 3. Rejected: 2 escaping allocas (each only 4 B, but >1 escaping!)
    let two_esc_id = {
        let mut f = b.begin_function(
            "c_two_esc",
            Linkage::Internal,
            CallingConv::C,
            vec![("o", ptr_ty)],
            i64_ty,
            false,
        );
        let _o = f.param_value(0);
        let e = f.new_block("entry");
        f.set_entry(e);
        let s1 = f.alloca(e, i32_ty, 4);
        let s2 = f.alloca(e, i32_ty, 4);
        let p1 = f.emit(
            e,
            i64_ty,
            Inst::PtrToInt {
                val: s1,
                to: i64_ty,
            },
        );
        let p2 = f.emit(
            e,
            i64_ty,
            Inst::PtrToInt {
                val: s2,
                to: i64_ty,
            },
        );
        let sum = f.emit(
            e,
            i64_ty,
            Inst::BinOp {
                op: BinOp::Add,
                lhs: p1,
                rhs: p2,
            },
        );
        f.terminate(e, Term::Ret(Some(sum)));
        b.finish_function(f)
    };
    // 4. Rejected: 1 escaping alloca > 32 B (40 B)
    let big_esc_id = {
        let mut f = b.begin_function(
            "c_big_esc",
            Linkage::Internal,
            CallingConv::C,
            vec![],
            i64_ty,
            false,
        );
        let e = f.new_block("entry");
        f.set_entry(e);
        let s = f.alloca(e, arr_40, 1);
        let p = f.emit(e, i64_ty, Inst::PtrToInt { val: s, to: i64_ty });
        f.terminate(e, Term::Ret(Some(p)));
        b.finish_function(f)
    };
    // 5. Accepted: 1 escaping alloca == 32 B
    let ok_esc_32_id = {
        let mut f = b.begin_function(
            "c_ok_esc_32",
            Linkage::Internal,
            CallingConv::C,
            vec![],
            i64_ty,
            false,
        );
        let e = f.new_block("entry");
        f.set_entry(e);
        let s = f.alloca(e, arr_32, 1);
        let p = f.emit(e, i64_ty, Inst::PtrToInt { val: s, to: i64_ty });
        f.terminate(e, Term::Ret(Some(p)));
        b.finish_function(f)
    };
    // 6. Accepted: AlwaysInline overrides > 128 B byte cap
    let always_big_id = {
        let mut f = b.begin_function(
            "c_always_big",
            Linkage::Internal,
            CallingConv::C,
            vec![],
            i32_ty,
            false,
        );
        f.set_inline_hint(InlineHint::AlwaysInline);
        let e = f.new_block("entry");
        f.set_entry(e);
        let _ = f.alloca(e, arr_136, 1);
        let z = f.emit(
            e,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 9,
            },
        );
        f.terminate(e, Term::Ret(Some(z)));
        b.finish_function(f)
    };

    let mut caller = b.begin_function(
        "caller_caps",
        Linkage::External,
        CallingConv::C,
        vec![("x", i128_ty), ("o", ptr_ty)],
        i32_ty,
        false,
    );
    let x = caller.param_value(0);
    let o = caller.param_value(1);
    let e = caller.new_block("entry");
    caller.set_entry(e);
    let _r1 = caller.emit(
        e,
        i32_ty,
        Inst::Call {
            callee: over_128_id,
            args: vec![],
        },
    );
    let _r2 = caller.emit(
        e,
        i32_ty,
        Inst::Call {
            callee: ok_128_promotable_id,
            args: vec![x],
        },
    );
    let _r3 = caller.emit(
        e,
        i64_ty,
        Inst::Call {
            callee: two_esc_id,
            args: vec![o],
        },
    );
    let _r4 = caller.emit(
        e,
        i64_ty,
        Inst::Call {
            callee: big_esc_id,
            args: vec![],
        },
    );
    let _r5 = caller.emit(
        e,
        i64_ty,
        Inst::Call {
            callee: ok_esc_32_id,
            args: vec![],
        },
    );
    let r6 = caller.emit(
        e,
        i32_ty,
        Inst::Call {
            callee: always_big_id,
            args: vec![],
        },
    );
    caller.terminate(e, Term::Ret(Some(r6)));
    b.finish_function(caller);

    let verified = verify_ssa(b.finish()).expect("inline cap fixture must verify");
    let (opt, _) = run_single_pass(InlinePass::default(), verified);
    let cf = find_fn(&opt, "caller_caps");
    let remaining: Vec<&str> = cf
        .blocks
        .get(0)
        .unwrap()
        .insts
        .iter()
        .filter_map(|n| match n.inst {
            Inst::Call { callee, .. } => Some(opt.functions().get(callee.0).unwrap().name.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(
        remaining,
        vec!["c_over_128", "c_two_esc", "c_big_esc"],
        "InlinePass must reject >128B total, >1 escaping, and >32B escaping allocas while inlining 128B promotable, 32B escaping, and AlwaysInline"
    );
}

// TEST-V2-W12-12B-FIX-01
#[test]
fn test_v2_w12_12b_fix_01_thread_jumps_loop_carried_mid_phi_and_control() {
    let i1 = SsaTypeTable::I1;
    let i32_ty = SsaTypeTable::I32;

    let mut b = SsaModuleBuilder::new("w12b-fix-01", X86_64);

    // 1. Minimal counterexample: self-referential loop-carried Phi in mid.
    let (self_fid, self_mid, self_p) = {
        let mut f = b.begin_function(
            "loop_self_phi",
            Linkage::External,
            CallingConv::C,
            vec![("sel", i1)],
            i32_ty,
            false,
        );
        let sel = f.param_value(0);
        let entry = f.new_block("entry");
        let pred = f.new_block("pred");
        let other = f.new_block("other");
        let mid = f.new_block("mid");
        let latch = f.new_block("latch");
        let exit = f.new_block("exit");
        f.set_entry(entry);
        f.terminate(
            entry,
            Term::CondBr {
                cond: sel,
                then_bb: pred,
                else_bb: other,
            },
        );
        let c1 = f.emit(pred, i1, Inst::ConstInt { ty: i1, value: 1 });
        f.terminate(pred, Term::Br(mid));
        let c0 = f.emit(other, i1, Inst::ConstInt { ty: i1, value: 0 });
        f.terminate(other, Term::Br(mid));

        let p = f.emit(
            mid,
            i1,
            Inst::Phi {
                incoming: vec![(pred, c1), (other, c0), (latch, c1)],
            },
        );
        f.terminate(
            mid,
            Term::CondBr {
                cond: p,
                then_bb: latch,
                else_bb: exit,
            },
        );
        f.terminate(latch, Term::Br(mid));
        let z = f.emit(
            exit,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 7,
            },
        );
        f.terminate(exit, Term::Ret(Some(z)));
        (b.finish_function(f), mid, p)
    };

    // 2. Mutual cross-Phi loop-carried pair in mid.
    let (mut_fid, mut_mid, mut_p1, mut_p2) = {
        let mut f = b.begin_function(
            "loop_mutual_phi",
            Linkage::External,
            CallingConv::C,
            vec![("sel", i1)],
            i32_ty,
            false,
        );
        let sel = f.param_value(0);
        let entry = f.new_block("entry");
        let pred = f.new_block("pred");
        let other = f.new_block("other");
        let mid = f.new_block("mid");
        let latch = f.new_block("latch");
        let exit = f.new_block("exit");
        f.set_entry(entry);
        f.terminate(
            entry,
            Term::CondBr {
                cond: sel,
                then_bb: pred,
                else_bb: other,
            },
        );
        let c1 = f.emit(pred, i1, Inst::ConstInt { ty: i1, value: 1 });
        let c0p = f.emit(pred, i1, Inst::ConstInt { ty: i1, value: 0 });
        f.terminate(pred, Term::Br(mid));
        let c0 = f.emit(other, i1, Inst::ConstInt { ty: i1, value: 0 });
        let c1o = f.emit(other, i1, Inst::ConstInt { ty: i1, value: 1 });
        f.terminate(other, Term::Br(mid));

        let p1 = f.emit(
            mid,
            i1,
            Inst::Phi {
                incoming: vec![(pred, c1), (other, c0), (latch, c1)],
            },
        );
        let p2 = f.emit(
            mid,
            i1,
            Inst::Phi {
                incoming: vec![(pred, c0p), (other, c1o), (latch, c0p)],
            },
        );
        f.terminate(
            mid,
            Term::CondBr {
                cond: p1,
                then_bb: latch,
                else_bb: exit,
            },
        );
        f.terminate(latch, Term::Br(mid));
        let z = f.emit(
            exit,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 9,
            },
        );
        f.terminate(exit, Term::Ret(Some(z)));
        (b.finish_function(f), mid, p1, p2)
    };

    // 3. Control: non-self-referential mid Phi must still jump-thread pred -> st.
    {
        let mut f = b.begin_function(
            "control_threads",
            Linkage::External,
            CallingConv::C,
            vec![("sel", i1), ("dyn_c", i1)],
            i32_ty,
            false,
        );
        let sel = f.param_value(0);
        let dyn_c = f.param_value(1);
        let entry = f.new_block("entry");
        let pred = f.new_block("pred");
        let other = f.new_block("other");
        let mid = f.new_block("mid");
        let st = f.new_block("st");
        let sf = f.new_block("sf");
        f.set_entry(entry);
        f.terminate(
            entry,
            Term::CondBr {
                cond: sel,
                then_bb: pred,
                else_bb: other,
            },
        );
        let c1 = f.emit(pred, i1, Inst::ConstInt { ty: i1, value: 1 });
        f.terminate(pred, Term::Br(mid));
        f.terminate(other, Term::Br(mid));
        let p = f.emit(
            mid,
            i1,
            Inst::Phi {
                incoming: vec![(pred, c1), (other, dyn_c)],
            },
        );
        f.terminate(
            mid,
            Term::CondBr {
                cond: p,
                then_bb: st,
                else_bb: sf,
            },
        );
        let v10 = f.emit(
            st,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 10,
            },
        );
        f.terminate(st, Term::Ret(Some(v10)));
        let v20 = f.emit(
            sf,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: 20,
            },
        );
        f.terminate(sf, Term::Ret(Some(v20)));
        b.finish_function(f);
    }

    let mut data = b.finish().into_data();
    {
        let sf = data.functions.get_mut(self_fid.0).unwrap();
        let Inst::Phi { incoming } = &mut sf.blocks.get_mut(self_mid.0).unwrap().insts[0].inst
        else {
            panic!("expected phi");
        };
        incoming[2].1 = self_p;
    }
    {
        let mf = data.functions.get_mut(mut_fid.0).unwrap();
        let mid_blk = mf.blocks.get_mut(mut_mid.0).unwrap();
        let Inst::Phi { incoming: inc1 } = &mut mid_blk.insts[0].inst else {
            panic!("expected phi1");
        };
        inc1[2].1 = mut_p2;
        let Inst::Phi { incoming: inc2 } = &mut mid_blk.insts[1].inst else {
            panic!("expected phi2");
        };
        inc2[2].1 = mut_p1;
    }

    let verified = verify_ssa(utiny_ir::ssa::SsaModule::from_data(data))
        .expect("w12b-fix-01 fixture must verify");

    let (opt_cfg, _) = run_single_pass(SimplifyCfgPass, verified.clone());
    // Loop-carried self/mutual mid Phis must not break mid's dominance over latch.
    let sf = find_fn(&opt_cfg, "loop_self_phi");
    let pred_blk = sf
        .blocks
        .iter()
        .find(|(_, blk)| blk.name == "pred")
        .map(|(_, blk)| blk)
        .expect("pred survives");
    let mid_id = sf
        .blocks
        .iter()
        .find(|(_, blk)| blk.name == "mid")
        .map(|(id, _)| utiny_ir::ssa::BlockId(id))
        .expect("mid survives");
    assert_eq!(
        pred_blk.term,
        Term::Br(mid_id),
        "pred must remain branching to mid when mid holds a self-referential loop-carried Phi"
    );

    let mf = find_fn(&opt_cfg, "loop_mutual_phi");
    let m_pred = mf
        .blocks
        .iter()
        .find(|(_, blk)| blk.name == "pred")
        .map(|(_, blk)| blk)
        .expect("mutual pred survives");
    let m_mid_id = mf
        .blocks
        .iter()
        .find(|(_, blk)| blk.name == "mid")
        .map(|(id, _)| utiny_ir::ssa::BlockId(id))
        .expect("mutual mid survives");
    assert_eq!(
        m_pred.term,
        Term::Br(m_mid_id),
        "pred must remain branching to mid when mid holds mutually referencing loop-carried Phis"
    );

    // Control: non-self-referential mid Phi must still thread pred directly to st.
    let cf = find_fn(&opt_cfg, "control_threads");
    let c_pred = cf
        .blocks
        .iter()
        .find(|(_, blk)| blk.name == "pred")
        .map(|(_, blk)| blk)
        .expect("control pred exists");
    let c_st_id = cf
        .blocks
        .iter()
        .find(|(_, blk)| blk.name == "st")
        .map(|(id, _)| utiny_ir::ssa::BlockId(id))
        .expect("control st exists");
    assert_eq!(
        c_pred.term,
        Term::Br(c_st_id),
        "non-self-referential mid Phi control must still thread pred -> st"
    );

    let (opt_o2, _) = PassManager::for_opt_level(2)
        .run(verified)
        .expect("PassManager::for_opt_level(2) must verify cleanly without E-SSA-DOMINANCE");
    let sf_o2 = find_fn(&opt_o2, "loop_self_phi");
    assert!(
        sf_o2
            .blocks
            .iter()
            .any(|(_, blk)| matches!(blk.term, Term::Ret(Some(_)))),
        "exit return must remain reachable after -O2"
    );
}

// TEST-V2-W12-12B-FIX-02
#[test]
fn test_v2_w12_12b_fix_02_gdce_scans_asm_tokens_and_att_dollar() {
    use std::collections::BTreeSet;
    use utiny_ir::ssa::{GlobalDcePass, ValueKind};

    let void_ty = SsaTypeTable::VOID;
    let i32_ty = SsaTypeTable::I32;

    let mut b = SsaModuleBuilder::new("w12b-fix-02", X86_64);
    b.push_module_asm("movq $mod_att_fn, %rax\ncall my_static_fn_suffix");

    let mk_ret = |b: &mut SsaModuleBuilder, name: &str, linkage: Linkage, val: u128| {
        let mut f = b.begin_function(name, linkage, CallingConv::C, vec![], i32_ty, false);
        let e = f.new_block("entry");
        f.set_entry(e);
        let c = f.emit(
            e,
            i32_ty,
            Inst::ConstInt {
                ty: i32_ty,
                value: val,
            },
        );
        f.terminate(e, Term::Ret(Some(c)));
        b.finish_function(f)
    };
    let mk_asm = |template: &str| InlineAsmPayload {
        template: template.to_owned(),
        constraints: String::new(),
        args: Vec::new(),
        arg_types: Vec::new(),
        arg_elem_types: Vec::new(),
        side_effects: true,
        align_stack: false,
        dialect: AsmDialect::Att,
    };

    // Live root references helper_a and AT&T immediate $inline_att_fn via Inst::InlineAsm.
    {
        let mut f = b.begin_function(
            "root_fn",
            Linkage::External,
            CallingConv::C,
            vec![],
            void_ty,
            false,
        );
        let e = f.new_block("entry");
        f.set_entry(e);
        f.emit(
            e,
            void_ty,
            Inst::InlineAsm(mk_asm("call helper_a\nmovq $inline_att_fn, %rbx")),
        );
        f.terminate(e, Term::Ret(None));
        b.finish_function(f);
    }

    // helper_a (Internal) transitively references helper_b via Term::CallBr.
    {
        let mut f = b.begin_function(
            "helper_a",
            Linkage::Internal,
            CallingConv::C,
            vec![],
            void_ty,
            false,
        );
        let e = f.new_block("entry");
        let n = f.new_block("normal");
        f.set_entry(e);
        let res = f.alloc_value(void_ty, ValueKind::CallBrResult { block: e });
        f.terminate(
            e,
            Term::CallBr {
                asm: mk_asm("jmp helper_b"),
                ret_ty: void_ty,
                result: res,
                normal: n,
                indirect: Vec::new(),
            },
        );
        f.terminate(n, Term::Ret(None));
        b.finish_function(f);
    }

    mk_ret(&mut b, "helper_b", Linkage::Internal, 2);
    mk_ret(&mut b, "inline_att_fn", Linkage::Internal, 3);
    mk_ret(&mut b, "mod_att_fn", Linkage::Internal, 4);
    mk_ret(&mut b, "my_static_fn", Linkage::Internal, 5);
    mk_ret(&mut b, "my_static_fn_suffix", Linkage::Internal, 6);
    mk_ret(&mut b, "dead_fn", Linkage::Internal, 7);
    mk_ret(&mut b, "dead_via_dead", Linkage::Internal, 8);

    // Unreachable Internal holder referencing dead_via_dead via InlineAsm must not keep either live.
    {
        let mut f = b.begin_function(
            "dead_holder",
            Linkage::Internal,
            CallingConv::C,
            vec![],
            void_ty,
            false,
        );
        let e = f.new_block("entry");
        f.set_entry(e);
        f.emit(e, void_ty, Inst::InlineAsm(mk_asm("call dead_via_dead")));
        f.terminate(e, Term::Ret(None));
        b.finish_function(f);
    }

    let verified = verify_ssa(b.finish()).expect("w12b-fix-02 fixture must verify");
    let (opt, _) = run_single_pass(GlobalDcePass, verified);
    let kept: BTreeSet<&str> = opt
        .functions()
        .iter()
        .map(|(_, f)| f.name.as_str())
        .collect();

    for expected_live in [
        "root_fn",
        "helper_a",
        "helper_b",
        "inline_att_fn",
        "mod_att_fn",
        "my_static_fn_suffix",
    ] {
        assert!(
            kept.contains(expected_live),
            "expected `{expected_live}` to survive GlobalDcePass; kept={kept:?}"
        );
    }
    for expected_dead in ["my_static_fn", "dead_fn", "dead_holder", "dead_via_dead"] {
        assert!(
            !kept.contains(expected_dead),
            "expected `{expected_dead}` to be eliminated by GlobalDcePass; kept={kept:?}"
        );
    }
}
