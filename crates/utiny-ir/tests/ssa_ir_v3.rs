//! Wave 2 Task 2.2 TDD tests for orthogonal SSA register IR v3 (`utiny_ir::ssa`).
//!
//! - `TEST-V2-IR-VERIFY-01`: undefined / undominated register in terminator rejected.
//! - `TEST-V2-IR-VERIFY-02`: Phi placement, predecessor, duplicate & dominance violations rejected.
//! - `TEST-V2-IR-VERIFY-03`: dangling `CallBr` / `Br` / `CondBr` / `Switch` block targets rejected.
//! - `TEST-V2-IR-VERIFY-04`: `InlineAsm` and `CallBr` operand count/type mismatches rejected.
//! - `TEST-V2-IR-VISITOR-01`: multi-module linking relocates `TypeId`, `FuncId`, `GlobalId`
//!   across `InlineAsm`, `CallBr`, and `GlobalData` while isolating `Linkage::Internal` symbols.
//! - `TEST-V2-IR-TYPESTATE-01`: valid diamond Phi, atomics, `CallBr`, `SSA_INST_VARIANT_COUNT <= 35`,
//!   and `TargetSpec`-driven pointer/struct layout (`x86_64` vs `wasm32`).

use utiny_abi::TargetSpec;
use utiny_ir::ssa::{
    AsmDialect, AtomicOrdering, AtomicRmwOp, BinOp, BlockId, CallingConv, DebugLoc, FuncId,
    GepIndex, GlobalData, GlobalId, GlobalInit, ICmpPred, InlineAsmPayload, Inst, InstNode,
    Linkage, MAX_SSA_INST_VARIANTS, SSA_INST_VARIANT_COUNT, SsaBlock, SsaModuleBuilder, SsaType,
    SsaTypeTable, SymbolRef, Term, TrapCode, ValueDef, ValueId, ValueKind, link_ssa_modules,
    verify_ssa,
};

const X86_64: &str = "x86_64-unknown-linux-gnu";
const WASM32: &str = "wasm32-unknown-unknown";

fn codes(bag: &utiny_base::diagnostic_bag::DiagnosticBag) -> Vec<&str> {
    bag.items().iter().map(|d| d.code.as_str()).collect()
}

fn empty_asm(args: Vec<ValueId>, arg_types: Vec<utiny_ir::ssa::TypeId>) -> InlineAsmPayload {
    InlineAsmPayload {
        template: "nop".to_owned(),
        constraints: "=r,r".to_owned(),
        args,
        arg_types,
        side_effects: true,
        align_stack: false,
        dialect: AsmDialect::Att,
    }
}

#[test]
fn test_v2_ir_verify_01_undef_and_undominated_register_in_terminator() {
    // 1. Terminator references out-of-bounds ValueId.
    let mut b = SsaModuleBuilder::new("undef-term", X86_64);
    let mut f = b.begin_function(
        "main",
        Linkage::External,
        CallingConv::C,
        vec![],
        SsaTypeTable::I32,
        false,
    );
    let bb = f.new_block("entry");
    f.set_entry(bb);
    f.terminate(bb, Term::Ret(Some(ValueId(999))));
    b.finish_function(f);
    let err = verify_ssa(b.finish()).expect_err("undef value in Ret must fail");
    assert!(
        codes(&err).contains(&"E-SSA-UNDEF-VALUE"),
        "expected E-SSA-UNDEF-VALUE, got {:?}",
        codes(&err)
    );

    // 2. Value defined in `then` branch used in `else` branch terminator (not dominated).
    let mut b2 = SsaModuleBuilder::new("undom-term", X86_64);
    let mut f2 = b2.begin_function(
        "branch_bad",
        Linkage::External,
        CallingConv::C,
        vec![("cond", SsaTypeTable::I1)],
        SsaTypeTable::I32,
        false,
    );
    let cond = f2.param_value(0);
    let entry = f2.new_block("entry");
    let then_bb = f2.new_block("then");
    let else_bb = f2.new_block("else");
    f2.set_entry(entry);
    f2.terminate(
        entry,
        Term::CondBr {
            cond,
            then_bb,
            else_bb,
        },
    );
    let only_in_then = f2.emit(
        then_bb,
        SsaTypeTable::I32,
        Inst::ConstInt {
            ty: SsaTypeTable::I32,
            value: 7,
        },
    );
    f2.terminate(then_bb, Term::Ret(Some(only_in_then)));
    // Illegal cross-branch use!
    f2.terminate(else_bb, Term::Ret(Some(only_in_then)));
    b2.finish_function(f2);

    let err2 = verify_ssa(b2.finish()).expect_err("undominated value in terminator must fail");
    assert!(
        codes(&err2).contains(&"E-SSA-DOMINANCE"),
        "expected E-SSA-DOMINANCE, got {:?}",
        codes(&err2)
    );
}

#[test]
fn test_v2_ir_verify_02_phi_placement_predecessor_and_dominance_errors() {
    // 1. Phi after a non-Phi instruction.
    let mut b = SsaModuleBuilder::new("phi-place", X86_64);
    let mut f = b.begin_function(
        "bad_place",
        Linkage::External,
        CallingConv::C,
        vec![],
        SsaTypeTable::I32,
        false,
    );
    let entry = f.new_block("entry");
    let bb = f.new_block("merge");
    f.set_entry(entry);
    let c = f.emit(
        entry,
        SsaTypeTable::I32,
        Inst::ConstInt {
            ty: SsaTypeTable::I32,
            value: 1,
        },
    );
    f.terminate(entry, Term::Br(bb));
    let _non_phi = f.emit(
        bb,
        SsaTypeTable::I32,
        Inst::ConstInt {
            ty: SsaTypeTable::I32,
            value: 2,
        },
    );
    let p = f.emit(
        bb,
        SsaTypeTable::I32,
        Inst::Phi {
            incoming: vec![(entry, c)],
        },
    );
    f.terminate(bb, Term::Ret(Some(p)));
    b.finish_function(f);
    let err = verify_ssa(b.finish()).expect_err("Phi after non-Phi must fail");
    assert!(
        codes(&err).contains(&"E-SSA-PHI-PLACEMENT"),
        "got {:?}",
        codes(&err)
    );

    // 2. Wrong predecessor, missing predecessor, and duplicate predecessor.
    let mut b2 = SsaModuleBuilder::new("phi-pred", X86_64);
    let mut f2 = b2.begin_function(
        "bad_pred",
        Linkage::External,
        CallingConv::C,
        vec![("cond", SsaTypeTable::I1)],
        SsaTypeTable::I32,
        false,
    );
    let cond = f2.param_value(0);
    let entry = f2.new_block("entry");
    let left = f2.new_block("left");
    let right = f2.new_block("right");
    let merge = f2.new_block("merge");
    f2.set_entry(entry);
    f2.terminate(
        entry,
        Term::CondBr {
            cond,
            then_bb: left,
            else_bb: right,
        },
    );
    let v1 = f2.emit(
        left,
        SsaTypeTable::I32,
        Inst::ConstInt {
            ty: SsaTypeTable::I32,
            value: 10,
        },
    );
    f2.terminate(left, Term::Br(merge));
    let _v2 = f2.emit(
        right,
        SsaTypeTable::I32,
        Inst::ConstInt {
            ty: SsaTypeTable::I32,
            value: 20,
        },
    );
    f2.terminate(right, Term::Br(merge));
    let phi = f2.emit(
        merge,
        SsaTypeTable::I32,
        Inst::Phi {
            incoming: vec![(left, v1), (left, v1), (entry, v1)],
        },
    );
    f2.terminate(merge, Term::Ret(Some(phi)));
    b2.finish_function(f2);
    let err2 = verify_ssa(b2.finish()).expect_err("bad Phi preds must fail");
    let c2 = codes(&err2);
    assert!(c2.contains(&"E-SSA-PHI-PRED"), "got {c2:?}");
    assert!(c2.contains(&"E-SSA-PHI-DUP-PRED"), "got {c2:?}");
    assert!(c2.contains(&"E-SSA-PHI-MISSING-PRED"), "got {c2:?}");

    // 3. Incoming value does not dominate the end of its predecessor block.
    let mut b3 = SsaModuleBuilder::new("phi-dom", X86_64);
    let mut f3 = b3.begin_function(
        "bad_dom",
        Linkage::External,
        CallingConv::C,
        vec![("cond", SsaTypeTable::I1)],
        SsaTypeTable::I32,
        false,
    );
    let cond = f3.param_value(0);
    let entry = f3.new_block("entry");
    let left = f3.new_block("left");
    let right = f3.new_block("right");
    let merge = f3.new_block("merge");
    f3.set_entry(entry);
    f3.terminate(
        entry,
        Term::CondBr {
            cond,
            then_bb: left,
            else_bb: right,
        },
    );
    let v_left = f3.emit(
        left,
        SsaTypeTable::I32,
        Inst::ConstInt {
            ty: SsaTypeTable::I32,
            value: 1,
        },
    );
    f3.terminate(left, Term::Br(merge));
    f3.terminate(right, Term::Br(merge));
    // Uses v_left for edge from `right` where v_left does NOT dominate `right`.
    let phi = f3.emit(
        merge,
        SsaTypeTable::I32,
        Inst::Phi {
            incoming: vec![(left, v_left), (right, v_left)],
        },
    );
    f3.terminate(merge, Term::Ret(Some(phi)));
    b3.finish_function(f3);
    let err3 = verify_ssa(b3.finish()).expect_err("undominated Phi operand must fail");
    assert!(
        codes(&err3).contains(&"E-SSA-DOMINANCE"),
        "got {:?}",
        codes(&err3)
    );
}

#[test]
fn test_v2_ir_verify_03_dangling_callbr_and_branch_block_targets() {
    let mut b = SsaModuleBuilder::new("dangling-bb", X86_64);
    let mut f = b.begin_function(
        "asm_goto_bad",
        Linkage::External,
        CallingConv::C,
        vec![],
        SsaTypeTable::VOID,
        false,
    );
    let entry = f.new_block("entry");
    let normal = f.new_block("normal");
    f.set_entry(entry);
    let asm = InlineAsmPayload {
        template: "jmp ${0:l}".to_owned(),
        constraints: "X".to_owned(),
        args: vec![],
        arg_types: vec![],
        side_effects: true,
        align_stack: false,
        dialect: AsmDialect::Att,
    };
    let res = f.alloc_value(SsaTypeTable::VOID, ValueKind::CallBrResult { block: entry });
    f.terminate(
        entry,
        Term::CallBr {
            asm,
            ret_ty: SsaTypeTable::VOID,
            result: res,
            normal,
            indirect: vec![BlockId(77)],
        },
    );
    f.terminate(normal, Term::Br(BlockId(88)));
    b.finish_function(f);

    let err = verify_ssa(b.finish()).expect_err("dangling CallBr and Br blocks must fail");
    let c = codes(&err);
    assert!(
        c.iter().filter(|&&k| k == "E-SSA-BLOCK-OOB").count() >= 2,
        "expected >=2 E-SSA-BLOCK-OOB errors, got {c:?}"
    );
}

#[test]
fn test_v2_ir_verify_04_inline_asm_and_callbr_operand_type_mismatch() {
    let mut b = SsaModuleBuilder::new("asm-type-bad", X86_64);
    let mut f = b.begin_function(
        "asm_bad",
        Linkage::External,
        CallingConv::C,
        vec![("x", SsaTypeTable::I32)],
        SsaTypeTable::I32,
        false,
    );
    let x = f.param_value(0);
    let entry = f.new_block("entry");
    let normal = f.new_block("normal");
    f.set_entry(entry);
    // Declares I64 operand type for an I32 value.
    let bad_asm = empty_asm(vec![x], vec![SsaTypeTable::I64]);
    let _v = f.emit(entry, SsaTypeTable::I32, Inst::InlineAsm(bad_asm));
    // CallBr has mismatched args.len() vs arg_types.len().
    let bad_callbr_asm = empty_asm(vec![x], vec![]);
    let cb_res = f.alloc_value(SsaTypeTable::I32, ValueKind::CallBrResult { block: entry });
    f.terminate(
        entry,
        Term::CallBr {
            asm: bad_callbr_asm,
            ret_ty: SsaTypeTable::I32,
            result: cb_res,
            normal,
            indirect: vec![],
        },
    );
    f.terminate(normal, Term::Ret(Some(cb_res)));
    b.finish_function(f);

    let err = verify_ssa(b.finish()).expect_err("InlineAsm/CallBr type mismatches must fail");
    let c = codes(&err);
    assert!(
        c.iter().filter(|&&k| k == "E-SSA-ASM-TYPE").count() >= 2,
        "expected >=2 E-SSA-ASM-TYPE errors, got {c:?}"
    );
}

#[test]
fn test_v2_ir_visitor_01_multi_module_relocation_covers_inline_asm_global_data_and_internal_isolation()
 {
    // Module A defines custom struct { i32, ptr }, static global `g = 1`, external `fa()`.
    let mut ma = SsaModuleBuilder::new("mod_a", X86_64);
    let s_a = ma.intern_type(SsaType::Struct {
        name: Some("PairA".to_owned()),
        fields: vec![SsaTypeTable::I32, SsaTypeTable::PTR],
        packed: false,
    });
    let g_a = ma.add_global(GlobalData {
        name: "g".to_owned(),
        ty: SsaTypeTable::I32,
        linkage: Linkage::Internal,
        is_const: false,
        align: 4,
        section: None,
        init: GlobalInit::Int {
            ty: SsaTypeTable::I32,
            value: 1,
        },
        span: None,
    });
    let mut fa = ma.begin_function(
        "fa",
        Linkage::External,
        CallingConv::C,
        vec![],
        SsaTypeTable::I32,
        false,
    );
    let bb = fa.new_block("entry");
    fa.set_entry(bb);
    let slot = fa.emit(bb, SsaTypeTable::PTR, Inst::Alloca { ty: s_a, align: 8 });
    let fp = fa.emit(
        bb,
        SsaTypeTable::PTR,
        Inst::Gep {
            base: slot,
            base_ty: s_a,
            indices: vec![GepIndex::Field(0)],
        },
    );
    let _asm_a = fa.emit(
        bb,
        SsaTypeTable::VOID,
        Inst::InlineAsm(empty_asm(vec![fp], vec![SsaTypeTable::PTR])),
    );
    let gaddr = fa.emit(
        bb,
        SsaTypeTable::PTR,
        Inst::ConstAddr {
            sym: SymbolRef::Global(g_a),
        },
    );
    let val = fa.emit(
        bb,
        SsaTypeTable::I32,
        Inst::Load {
            ptr: gaddr,
            ty: SsaTypeTable::I32,
            align: 4,
            volatile: false,
            atomic: None,
        },
    );
    fa.terminate(bb, Term::Ret(Some(val)));
    ma.finish_function(fa);
    let va = verify_ssa(ma.finish()).expect("mod_a must verify");

    // Module B defines DIFFERENT struct { i64, f64 }, static global `g = 100`,
    // `GlobalInit::SymbolAddr` pointing to its own internal `helper`, and `fb()` using `CallBr` + `InlineAsm`.
    let mut mb = SsaModuleBuilder::new("mod_b", X86_64);
    let s_b = mb.intern_type(SsaType::Struct {
        name: Some("PairB".to_owned()),
        fields: vec![SsaTypeTable::I64, SsaTypeTable::F64],
        packed: false,
    });
    let g_b = mb.add_global(GlobalData {
        name: "g".to_owned(),
        ty: SsaTypeTable::I32,
        linkage: Linkage::Internal,
        is_const: false,
        align: 4,
        section: None,
        init: GlobalInit::Int {
            ty: SsaTypeTable::I32,
            value: 100,
        },
        span: None,
    });
    let _g_ptr = mb.add_global(GlobalData {
        name: "g_ref".to_owned(),
        ty: SsaTypeTable::PTR,
        linkage: Linkage::Internal,
        is_const: true,
        align: 8,
        section: None,
        init: GlobalInit::SymbolAddr(SymbolRef::Global(g_b)),
        span: None,
    });
    let _g_struct = mb.add_global(GlobalData {
        name: "g_pair".to_owned(),
        ty: s_b,
        linkage: Linkage::Internal,
        is_const: true,
        align: 8,
        section: None,
        init: GlobalInit::ZeroInit,
        span: None,
    });
    let mut fb = mb.begin_function(
        "fb",
        Linkage::External,
        CallingConv::C,
        vec![],
        SsaTypeTable::I32,
        false,
    );
    let bb = fb.new_block("entry");
    let normal = fb.new_block("normal");
    fb.set_entry(bb);
    let sslot = fb.emit(bb, SsaTypeTable::PTR, Inst::Alloca { ty: s_b, align: 8 });
    let s_res = fb.alloc_value(SsaTypeTable::I32, ValueKind::CallBrResult { block: bb });
    fb.terminate(
        bb,
        Term::CallBr {
            asm: InlineAsmPayload {
                template: "nop".to_owned(),
                constraints: "=r,r".to_owned(),
                args: vec![sslot],
                arg_types: vec![SsaTypeTable::PTR],
                side_effects: true,
                align_stack: false,
                dialect: AsmDialect::Intel,
            },
            ret_ty: SsaTypeTable::I32,
            result: s_res,
            normal,
            indirect: vec![],
        },
    );
    let gaddr_b = fb.emit(
        normal,
        SsaTypeTable::PTR,
        Inst::ConstAddr {
            sym: SymbolRef::Global(g_b),
        },
    );
    let val_b = fb.emit(
        normal,
        SsaTypeTable::I32,
        Inst::Load {
            ptr: gaddr_b,
            ty: SsaTypeTable::I32,
            align: 4,
            volatile: false,
            atomic: None,
        },
    );
    let sum = fb.emit(
        normal,
        SsaTypeTable::I32,
        Inst::BinOp {
            op: BinOp::Add,
            lhs: val_b,
            rhs: s_res,
        },
    );
    fb.terminate(normal, Term::Ret(Some(sum)));
    mb.finish_function(fb);
    let vb = verify_ssa(mb.finish()).expect("mod_b must verify");

    let linked = link_ssa_modules("linked", &[va, vb]).expect("link must verify");
    let g_names: Vec<&str> = linked
        .globals()
        .iter()
        .map(|(_, g)| g.name.as_str())
        .collect();
    // Both TU-local `static int g` globals remain distinct and isolated!
    assert_eq!(
        g_names.iter().filter(|n| n.ends_with("_g")).count(),
        2,
        "expected 2 isolated internal globals, got {g_names:?}"
    );
    assert_ne!(
        g_names[0], g_names[1],
        "alpha-renamed internal globals must differ"
    );
    // Verify the relocated g_ref points to mod_b's renamed `g` (value 100), not mod_a's (value 1).
    let (_, g_ref) = linked
        .globals()
        .iter()
        .find(|(_, g)| g.name.ends_with("g_ref"))
        .expect("g_ref present");
    let GlobalInit::SymbolAddr(SymbolRef::Global(target_gid)) = g_ref.init else {
        panic!("expected SymbolAddr(Global(_))");
    };
    let target_g = linked
        .globals()
        .get(target_gid.0)
        .expect("relocated global");
    assert_eq!(
        target_g.init,
        GlobalInit::Int {
            ty: SsaTypeTable::I32,
            value: 100
        }
    );
    // Confirm PairB struct type was remapped to a distinct TypeId in linked table.
    let (_, g_pair) = linked
        .globals()
        .iter()
        .find(|(_, g)| g.name.ends_with("g_pair"))
        .expect("g_pair present");
    assert!(matches!(
        linked.types().get(g_pair.ty),
        Some(SsaType::Struct { name: Some(n), .. }) if n == "PairB"
    ));
}

#[test]
fn test_v2_ir_typestate_01_valid_ssa_diamond_atomics_callbr_and_target_layout_parity() {
    const {
        assert!(
            SSA_INST_VARIANT_COUNT <= MAX_SSA_INST_VARIANTS,
            "SSA IR v3 must stay orthogonal (<= 35 inst variants)"
        );
    }

    // TargetSpec-driven pointer and struct layout (x86_64 = 8B ptr vs wasm32 = 4B ptr).
    let mut tt = SsaTypeTable::new();
    let st = tt.intern(SsaType::Struct {
        name: Some("Node".to_owned()),
        fields: vec![SsaTypeTable::I8, SsaTypeTable::PTR, SsaTypeTable::I32],
        packed: false,
    });
    let x86 = TargetSpec::from_triple(X86_64).unwrap();
    let wasm = TargetSpec::from_triple(WASM32).unwrap();
    assert_eq!(tt.size_of(&x86, SsaTypeTable::PTR), Some(8));
    assert_eq!(tt.size_of(&wasm, SsaTypeTable::PTR), Some(4));
    assert_eq!(tt.size_of(&x86, st), Some(24));
    assert_eq!(tt.field_offset(&x86, st, 1), Some(8));
    assert_eq!(tt.size_of(&wasm, st), Some(12));
    assert_eq!(tt.field_offset(&wasm, st, 1), Some(4));

    // Valid function exercising diamond Phi, AtomicRmw, CmpXchg, CallBr, Switch, Trap, DebugLoc.
    let mut b = SsaModuleBuilder::new("full-valid", X86_64);
    b.set_source_file("demo.c");
    let cmpxchg_ty = b.intern_type(SsaType::Struct {
        name: None,
        fields: vec![SsaTypeTable::I32, SsaTypeTable::I1],
        packed: false,
    });
    let mut f = b.begin_function(
        "compute",
        Linkage::External,
        CallingConv::C,
        vec![("p", SsaTypeTable::PTR), ("n", SsaTypeTable::I32)],
        SsaTypeTable::I32,
        false,
    );
    let p = f.param_value(0);
    let n = f.param_value(1);
    let entry = f.new_block("entry");
    let then_bb = f.new_block("then");
    let else_bb = f.new_block("else");
    let merge = f.new_block("merge");
    let trap_bb = f.new_block("trap");
    f.set_entry(entry);

    let zero = f.emit_with_loc(
        entry,
        SsaTypeTable::I32,
        Inst::ConstInt {
            ty: SsaTypeTable::I32,
            value: 0,
        },
        None,
        Some(DebugLoc {
            file: "demo.c".to_owned(),
            line: 2,
            column: 5,
        }),
    );
    let cmp = f.emit(
        entry,
        SsaTypeTable::I1,
        Inst::ICmp {
            pred: ICmpPred::Sgt,
            lhs: n,
            rhs: zero,
        },
    );
    f.terminate(
        entry,
        Term::CondBr {
            cond: cmp,
            then_bb,
            else_bb,
        },
    );

    let one = f.emit(
        then_bb,
        SsaTypeTable::I32,
        Inst::ConstInt {
            ty: SsaTypeTable::I32,
            value: 1,
        },
    );
    let old = f.emit(
        then_bb,
        SsaTypeTable::I32,
        Inst::AtomicRmw {
            op: AtomicRmwOp::Add,
            ptr: p,
            val: one,
            ordering: AtomicOrdering::SeqCst,
        },
    );
    let _cx = f.emit(
        then_bb,
        cmpxchg_ty,
        Inst::CmpXchg {
            ptr: p,
            expected: old,
            new_val: n,
            success: AtomicOrdering::AcqRel,
            failure: AtomicOrdering::Acquire,
        },
    );
    f.terminate(then_bb, Term::Br(merge));

    let neg = f.emit(
        else_bb,
        SsaTypeTable::I32,
        Inst::BinOp {
            op: BinOp::Sub,
            lhs: zero,
            rhs: n,
        },
    );
    f.terminate(else_bb, Term::Br(merge));

    let phi = f.emit(
        merge,
        SsaTypeTable::I32,
        Inst::Phi {
            incoming: vec![(then_bb, old), (else_bb, neg)],
        },
    );
    let _chk = f.emit(
        merge,
        SsaTypeTable::I1,
        Inst::ICmp {
            pred: ICmpPred::Eq,
            lhs: phi,
            rhs: zero,
        },
    );
    let out_bb = f.new_block("out");
    f.terminate(
        merge,
        Term::Switch {
            scrutinee: phi,
            default_bb: out_bb,
            cases: vec![(99, trap_bb)],
        },
    );
    f.terminate(trap_bb, Term::Trap(TrapCode::ExplicitTrap));
    f.terminate(out_bb, Term::Ret(Some(phi)));
    b.finish_function(f);

    let verified = verify_ssa(b.finish()).expect("valid SSA module must verify");
    let text = verified.to_string();
    assert!(text.contains("func @compute"), "text dump:\n{text}");
    assert!(text.contains("phi i32"), "text dump:\n{text}");

    // Ensure raw structs exist as expected in unit sanity (zero unreachable).
    let _ = (
        FuncId(0),
        GlobalId(0),
        InstNode {
            inst: Inst::ConstNull,
            result: ValueId(0),
            result_ty: SsaTypeTable::PTR,
            span: None,
            debug_loc: None,
        },
        SsaBlock {
            name: String::new(),
            insts: Vec::new(),
            term: Term::Unreachable,
        },
        ValueDef {
            ty: SsaTypeTable::I32,
            kind: ValueKind::Param { index: 0 },
        },
    );
}
