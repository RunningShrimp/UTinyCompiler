//! Wave 5 Track 5E strict TDD tests for `utiny_ir::ssa::passes`.
//!
//! Covers:
//! - `TEST-V2-W5-PASS-01`: Constant propagation, folding, identities, and UB safety locks.
//! - `TEST-V2-W5-PASS-02`: Dead code elimination and exhaustive side-effect preservation.
//! - `TEST-V2-W5-PASS-03`: CFG simplification, Phi pruning, linear merge, and `CallBr` compaction.

use utiny_ir::ssa::{
    AsmDialect, AtomicOrdering, AtomicRmwOp, BinOp, CallingConv, ConstPropPass, DcePass, FCmpPred,
    ICmpPred, InlineAsmPayload, Inst, Linkage, PassManager, PassStats, SimplifyCfgPass,
    SsaFunction, SsaModuleBuilder, SsaType, SsaTypeTable, Term, VaOp, optimize_ssa, verify_ssa,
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
