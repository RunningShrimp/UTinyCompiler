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
    SsaTypeTable, SymbolAlias, SymbolRef, SymbolVisibility, Term, TrapCode, ValueDef, ValueId,
    ValueKind, dump_ssa_module, link_ssa_modules, verify_ssa,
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
        arg_elem_types: Vec::new(),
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
        arg_elem_types: Vec::new(),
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
    let slot = fa.emit(
        bb,
        SsaTypeTable::PTR,
        Inst::Alloca {
            ty: s_a,
            align: 8,
            count: None,
        },
    );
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
    let sslot = fb.emit(
        bb,
        SsaTypeTable::PTR,
        Inst::Alloca {
            ty: s_b,
            align: 8,
            count: None,
        },
    );
    let s_res = fb.alloc_value(SsaTypeTable::I32, ValueKind::CallBrResult { block: bb });
    fb.terminate(
        bb,
        Term::CallBr {
            asm: InlineAsmPayload {
                template: "nop".to_owned(),
                constraints: "=r,r".to_owned(),
                args: vec![sslot],
                arg_types: vec![SsaTypeTable::PTR],
                arg_elem_types: Vec::new(),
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

#[test]
fn test_v2_ir_verify_05_callbr_dominance_orphan_defs_atomics_bitcast_switch_gep_and_dag_types() {
    // 1. i128 alignment == 16 across all 4 supported TargetSpecs (matches i128:128 datalayout).
    let mut tt = SsaTypeTable::new();
    let i128_ty = tt.intern(SsaType::Int { bits: 128 });
    for triple in [
        "x86_64-unknown-linux-gnu",
        "aarch64-apple-darwin",
        "aarch64-unknown-linux-gnu",
        "wasm32-unknown-unknown",
    ] {
        let spec = TargetSpec::from_triple(triple).unwrap();
        assert_eq!(tt.size_of(&spec, i128_ty), Some(16), "{triple}");
        assert_eq!(tt.align_of(&spec, i128_ty), Some(16), "{triple}");
    }

    // 2. Depth-40 binary-DAG struct validates and lays out instantaneously (O(V+E) memoization).
    let mut dag_cur = SsaTypeTable::I8;
    for _ in 0..40 {
        dag_cur = tt.intern(SsaType::Struct {
            name: None,
            fields: vec![dag_cur, dag_cur],
            packed: false,
        });
    }
    tt.validate().expect("depth-40 DAG must validate quickly");
    let x86 = TargetSpec::from_triple(X86_64).unwrap();
    assert_eq!(tt.size_of(&x86, dag_cur), Some(1_u64 << 40));

    // 3. Struct containing SsaType::Func is rejected.
    let mut bad_t = SsaModuleBuilder::new("func-field", X86_64);
    let fn_ty = bad_t.intern_type(SsaType::Func {
        params: vec![],
        ret: SsaTypeTable::VOID,
        variadic: false,
    });
    let _bad_s = bad_t.intern_type(SsaType::Struct {
        name: Some("BadFn".to_owned()),
        fields: vec![fn_ty],
        packed: false,
    });
    assert!(codes(&verify_ssa(bad_t.finish()).unwrap_err()).contains(&"E-SSA-TYPE-TABLE"));

    // 4. CallBr critical-edge non-Phi use rejected; Phi on (cb_bb, merge) accepted.
    let make_cb = |use_phi: bool, normal_in_indirect: bool| {
        let mut b = SsaModuleBuilder::new("cb-crit", X86_64);
        let mut f = b.begin_function(
            "f",
            Linkage::External,
            CallingConv::C,
            vec![("c", SsaTypeTable::I1)],
            SsaTypeTable::I32,
            false,
        );
        let c = f.param_value(0);
        let entry = f.new_block("entry");
        let cb_bb = f.new_block("cb");
        let other = f.new_block("other");
        let merge = f.new_block("merge");
        f.set_entry(entry);
        f.terminate(
            entry,
            Term::CondBr {
                cond: c,
                then_bb: cb_bb,
                else_bb: other,
            },
        );
        let res = f.alloc_value(SsaTypeTable::I32, ValueKind::CallBrResult { block: cb_bb });
        f.terminate(
            cb_bb,
            Term::CallBr {
                asm: empty_asm(vec![], vec![]),
                ret_ty: SsaTypeTable::I32,
                result: res,
                normal: merge,
                indirect: if normal_in_indirect {
                    vec![merge]
                } else {
                    vec![]
                },
            },
        );
        let fallback = f.emit(
            other,
            SsaTypeTable::I32,
            Inst::ConstInt {
                ty: SsaTypeTable::I32,
                value: 0,
            },
        );
        f.terminate(other, Term::Br(merge));
        if use_phi {
            let p = f.emit(
                merge,
                SsaTypeTable::I32,
                Inst::Phi {
                    incoming: vec![(cb_bb, res), (other, fallback)],
                },
            );
            f.terminate(merge, Term::Ret(Some(p)));
        } else {
            f.terminate(merge, Term::Ret(Some(res)));
        }
        b.finish_function(f);
        verify_ssa(b.finish())
    };
    assert!(make_cb(true, false).is_ok(), "valid Phi at CallBr merge");
    assert!(
        codes(&make_cb(false, false).unwrap_err()).contains(&"E-SSA-DOMINANCE"),
        "non-Phi use on critical CallBr merge must fail"
    );
    assert!(
        codes(&make_cb(true, true).unwrap_err()).contains(&"E-SSA-DOMINANCE"),
        "CallBr with normal also in indirect must fail"
    );

    // 4b. CallBr -> indirect -> normal bypass: non-Phi use in `normal` (and downstream Phi on
    // edge normal -> join) must fail; Phi merging (cb, ind) at `normal` must pass.
    let make_cb_bypass = |use_phi: bool| {
        let mut b = SsaModuleBuilder::new("cb-ind-bypass", X86_64);
        let mut f = b.begin_function(
            "f",
            Linkage::External,
            CallingConv::C,
            vec![],
            SsaTypeTable::I32,
            false,
        );
        let entry = f.new_block("entry");
        let cb_bb = f.new_block("cb");
        let ind = f.new_block("ind");
        let normal = f.new_block("normal");
        f.set_entry(entry);
        f.terminate(entry, Term::Br(cb_bb));
        let res = f.alloc_value(SsaTypeTable::I32, ValueKind::CallBrResult { block: cb_bb });
        f.terminate(
            cb_bb,
            Term::CallBr {
                asm: empty_asm(vec![], vec![]),
                ret_ty: SsaTypeTable::I32,
                result: res,
                normal,
                indirect: vec![ind],
            },
        );
        let fallback = f.emit(
            ind,
            SsaTypeTable::I32,
            Inst::ConstInt {
                ty: SsaTypeTable::I32,
                value: 0,
            },
        );
        f.terminate(ind, Term::Br(normal));
        if use_phi {
            let p = f.emit(
                normal,
                SsaTypeTable::I32,
                Inst::Phi {
                    incoming: vec![(cb_bb, res), (ind, fallback)],
                },
            );
            f.terminate(normal, Term::Ret(Some(p)));
        } else {
            f.terminate(normal, Term::Ret(Some(res)));
        }
        b.finish_function(f);
        verify_ssa(b.finish())
    };
    assert!(
        make_cb_bypass(true).is_ok(),
        "valid Phi merging cb and indirect at normal must pass"
    );
    assert!(
        codes(&make_cb_bypass(false).unwrap_err()).contains(&"E-SSA-DOMINANCE"),
        "non-Phi use after cb -> indirect -> normal bypass must fail with E-SSA-DOMINANCE"
    );

    // 5. Orphan ValueDef, BitCast size mismatch, Switch dup/overflow, bad atomics/align/GEP, global checks.
    let mut b = SsaModuleBuilder::new("bad-ops", X86_64);
    b.add_global(GlobalData {
        name: "bad_bytes".to_owned(),
        ty: SsaTypeTable::I32,
        linkage: Linkage::External,
        is_const: true,
        align: 3,
        section: None,
        init: GlobalInit::Bytes(vec![1, 2]),
        span: None,
    });
    b.add_global(GlobalData {
        name: "bad_ext".to_owned(),
        ty: SsaTypeTable::I32,
        linkage: Linkage::External,
        is_const: false,
        align: 4,
        section: None,
        init: GlobalInit::Extern,
        span: None,
    });
    let i3_ty = b.intern_type(SsaType::Int { bits: 3 });
    let mut f = b.begin_function(
        "bad",
        Linkage::External,
        CallingConv::C,
        vec![("p", SsaTypeTable::PTR), ("x", SsaTypeTable::I8)],
        SsaTypeTable::I32,
        false,
    );
    let p = f.param_value(0);
    let x = f.param_value(1);
    let entry = f.new_block("entry");
    let def = f.new_block("def");
    f.set_entry(entry);
    // Orphan ValueDef never emitted in any block!
    let _orphan = f.alloc_value(
        SsaTypeTable::I32,
        ValueKind::Inst {
            block: entry,
            index: 0,
        },
    );
    let _bc = f.emit(
        entry,
        SsaTypeTable::I64,
        Inst::BitCast {
            val: x,
            to: SsaTypeTable::I64,
        },
    );
    let x3 = f.emit(entry, i3_ty, Inst::Trunc { val: x, to: i3_ty });
    let _bad_bc_bits = f.emit(
        entry,
        SsaTypeTable::I8,
        Inst::BitCast {
            val: x3,
            to: SsaTypeTable::I8,
        },
    );
    let _bad_fence = f.emit(
        entry,
        SsaTypeTable::VOID,
        Inst::Fence {
            ordering: AtomicOrdering::Relaxed,
        },
    );
    let _ld = f.emit(
        entry,
        SsaTypeTable::I32,
        Inst::Load {
            ptr: p,
            ty: SsaTypeTable::I32,
            align: 3,
            volatile: false,
            atomic: Some(AtomicOrdering::Release),
        },
    );
    let _gep = f.emit(
        entry,
        SsaTypeTable::PTR,
        Inst::Gep {
            base: p,
            base_ty: SsaTypeTable::I32,
            indices: vec![GepIndex::Elem(x), GepIndex::Elem(x)],
        },
    );
    f.terminate(
        entry,
        Term::Switch {
            scrutinee: x,
            default_bb: def,
            cases: vec![(1, def), (1, def), (300, def)],
        },
    );
    let z = f.emit(
        def,
        SsaTypeTable::I32,
        Inst::ConstInt {
            ty: SsaTypeTable::I32,
            value: 0,
        },
    );
    f.terminate(def, Term::Ret(Some(z)));
    b.finish_function(f);
    let err = verify_ssa(b.finish()).unwrap_err();
    let cs = codes(&err);
    assert!(cs.contains(&"E-SSA-GLOBAL"), "got {cs:?}");
    assert!(cs.contains(&"E-SSA-FUNC"), "got {cs:?}");
    assert!(cs.contains(&"E-SSA-GEP"), "got {cs:?}");
    assert!(
        cs.iter().filter(|&&c| c == "E-SSA-TYPE").count() >= 6,
        "got {cs:?}"
    );

    // 6. IrRewriter remaps BlockId inside ValueDef.kind.
    let mut rb = SsaModuleBuilder::new("rewrite-bb", X86_64);
    let mut rf = rb.begin_function(
        "r",
        Linkage::External,
        CallingConv::C,
        vec![],
        SsaTypeTable::VOID,
        false,
    );
    let bb0 = rf.new_block("bb0");
    rf.set_entry(bb0);
    let v = rf.emit(bb0, SsaTypeTable::PTR, Inst::ConstNull);
    rf.terminate(bb0, Term::Ret(None));
    rb.finish_function(rf);
    let mut data = rb.finish().into_data();
    struct BumpBlock;
    impl utiny_ir::ssa::IrRewriter for BumpBlock {
        fn rewrite_block_ref(&mut self, block: BlockId) -> BlockId {
            BlockId(block.0 + 10)
        }
    }
    utiny_ir::ssa::rewrite_module(&mut BumpBlock, &mut data);
    assert_eq!(
        data.functions.get(0).unwrap().values.get(v.0).unwrap().kind,
        ValueKind::Inst {
            block: BlockId(10),
            index: 0
        }
    );
}

#[test]
fn test_v2_ir_visitor_02_linker_externdecl_global_weak_precedence_and_internal_collision() {
    // Module 0: Weak global `w = 11`, Internal global `g = 1`.
    let mut m0 = SsaModuleBuilder::new("m0", X86_64);
    m0.set_source_file("m0.c");
    m0.add_global(GlobalData {
        name: "w".to_owned(),
        ty: SsaTypeTable::I32,
        linkage: Linkage::Weak,
        is_const: false,
        align: 4,
        section: None,
        init: GlobalInit::Int {
            ty: SsaTypeTable::I32,
            value: 11,
        },
        span: None,
    });
    m0.add_global(GlobalData {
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
    let s0 = m0.intern_type(SsaType::Struct {
        name: Some("OnlyM0".to_owned()),
        fields: vec![SsaTypeTable::I64],
        packed: false,
    });
    m0.add_global(GlobalData {
        name: "filler".to_owned(),
        ty: s0,
        linkage: Linkage::External,
        is_const: true,
        align: 8,
        section: None,
        init: GlobalInit::ZeroInit,
        span: None,
    });
    let v0 = verify_ssa(m0.finish()).expect("m0 verifies");

    // Module 1: Weak global `w = 22` (must lose to m0's Weak), External global literally named
    // `__utiny_int_0_g` (must not collide with m0's renamed Internal `g`), and ExternDecl global
    // referencing custom struct `ExtStruct` whose TypeId shifts after merging!
    let mut m1 = SsaModuleBuilder::new("m1", X86_64);
    let ext_s = m1.intern_type(SsaType::Struct {
        name: Some("ExtStruct".to_owned()),
        fields: vec![SsaTypeTable::I32, SsaTypeTable::I32],
        packed: false,
    });
    m1.add_global(GlobalData {
        name: "w".to_owned(),
        ty: SsaTypeTable::I32,
        linkage: Linkage::Weak,
        is_const: false,
        align: 4,
        section: None,
        init: GlobalInit::Int {
            ty: SsaTypeTable::I32,
            value: 22,
        },
        span: None,
    });
    m1.add_global(GlobalData {
        name: "__utiny_int_0_g".to_owned(),
        ty: SsaTypeTable::I32,
        linkage: Linkage::External,
        is_const: false,
        align: 4,
        section: None,
        init: GlobalInit::Int {
            ty: SsaTypeTable::I32,
            value: 99,
        },
        span: None,
    });
    m1.add_global(GlobalData {
        name: "ext_sym".to_owned(),
        ty: ext_s,
        linkage: Linkage::ExternDecl,
        is_const: true,
        align: 4,
        section: None,
        init: GlobalInit::Extern,
        span: None,
    });
    let v1 = verify_ssa(m1.finish()).expect("m1 verifies");

    // Module 2: External global `w = 33` (must beat both Weak definitions!).
    let mut m2 = SsaModuleBuilder::new("m2", X86_64);
    m2.add_global(GlobalData {
        name: "w".to_owned(),
        ty: SsaTypeTable::I32,
        linkage: Linkage::External,
        is_const: false,
        align: 4,
        section: None,
        init: GlobalInit::Int {
            ty: SsaTypeTable::I32,
            value: 33,
        },
        span: None,
    });
    let v2 = verify_ssa(m2.finish()).expect("m2 verifies");

    let linked_weak = link_ssa_modules("weak-tie", &[v0.clone(), v1.clone()]).expect("weak tie");
    let (_, w_tie) = linked_weak
        .globals()
        .iter()
        .find(|(_, g)| g.name == "w")
        .unwrap();
    assert_eq!(
        w_tie.init,
        GlobalInit::Int {
            ty: SsaTypeTable::I32,
            value: 11
        }
    );
    assert_eq!(linked_weak.source_file(), Some("m0.c"));

    // Confirm ExternDecl global relocated its TypeId to ExtStruct (NOT m0's OnlyM0!).
    let (_, ext_g) = linked_weak
        .globals()
        .iter()
        .find(|(_, g)| g.name == "ext_sym")
        .unwrap();
    assert!(matches!(
        linked_weak.types().get(ext_g.ty),
        Some(SsaType::Struct { name: Some(n), .. }) if n == "ExtStruct"
    ));

    // Confirm m0's Internal `g` and m1's External `__utiny_int_0_g` are both present and distinct.
    assert_eq!(
        linked_weak
            .globals()
            .iter()
            .filter(|(_, g)| g.name.contains("_g"))
            .count(),
        2
    );

    // Confirm External overrides Weak regardless of order.
    let linked_strong = link_ssa_modules("ext-wins", &[v0, v1, v2]).expect("ext wins");
    let (_, w_strong) = linked_strong
        .globals()
        .iter()
        .find(|(_, g)| g.name == "w")
        .unwrap();
    assert_eq!(w_strong.linkage, Linkage::External);
    assert_eq!(
        w_strong.init,
        GlobalInit::Int {
            ty: SsaTypeTable::I32,
            value: 33
        }
    );
}

#[test]
fn test_v2_ir_hardening_deep_type_chain_and_calling_conv_mismatch() {
    // 1. Deep non-cyclic array chain exceeding MAX_SSA_TYPE_DEPTH is rejected cleanly without stack overflow.
    let mut b = SsaModuleBuilder::new("deep-chain", X86_64);
    let mut cur = SsaTypeTable::I8;
    for _ in 0..=utiny_ir::ssa::MAX_SSA_TYPE_DEPTH + 10 {
        cur = b.intern_type(SsaType::Array { elem: cur, len: 1 });
    }
    let err = verify_ssa(b.finish()).expect_err("deep non-cyclic type chain must fail");
    assert!(
        codes(&err).contains(&"E-SSA-TYPE-TABLE"),
        "expected E-SSA-TYPE-TABLE, got {:?}",
        codes(&err)
    );

    // 2. Cross-module calling convention mismatch emits E-SSA-CALL.
    let mut ma = SsaModuleBuilder::new("cc-a", X86_64);
    let _da = ma.declare_function(
        "target_fn",
        CallingConv::C,
        vec![],
        SsaTypeTable::I32,
        false,
    );
    let va = verify_ssa(ma.finish()).expect("cc-a verifies");

    let mut mb = SsaModuleBuilder::new("cc-b", X86_64);
    let _db = mb.declare_function(
        "target_fn",
        CallingConv::Fast,
        vec![],
        SsaTypeTable::I32,
        false,
    );
    let vb = verify_ssa(mb.finish()).expect("cc-b verifies");

    let link_err = link_ssa_modules("cc-mismatch", &[va, vb])
        .expect_err("cross-module CallingConv mismatch must fail");
    assert!(
        codes(&link_err).contains(&"E-SSA-CALL"),
        "expected E-SSA-CALL, got {:?}",
        codes(&link_err)
    );
}

#[test]
fn test_v2_ir_v3_alloca_dyn_memmove_va_and_module_asm() {
    use utiny_ir::ssa::{IrRewriter, IrVisitor, VaOp, rewrite_module, walk_module};

    const {
        assert!(SSA_INST_VARIANT_COUNT == 33);
        assert!(SSA_INST_VARIANT_COUNT <= MAX_SSA_INST_VARIANTS);
    }

    // 1. Valid module exercising alloca_dyn, memmove, va_ctl (Start/Copy/End), va_arg, module_asm.
    let mut b = SsaModuleBuilder::new("ir-v3-ext", X86_64);
    b.push_module_asm(".text");
    b.push_module_asm(".globl utiny_asm_hook");
    let va_buf_ty = b.intern_type(SsaType::Array {
        elem: SsaTypeTable::I8,
        len: 24,
    });
    let mut f = b.begin_function(
        "variadic_ops",
        Linkage::External,
        CallingConv::C,
        vec![
            ("n", SsaTypeTable::I64),
            ("dst", SsaTypeTable::PTR),
            ("src", SsaTypeTable::PTR),
        ],
        SsaTypeTable::I32,
        true,
    );
    let n = f.param_value(0);
    let dst = f.param_value(1);
    let src = f.param_value(2);
    let entry = f.new_block("entry");
    f.set_entry(entry);

    let dyn_buf = f.alloca_dyn(entry, SsaTypeTable::I32, 4, n);
    let ap = f.alloca(entry, va_buf_ty, 8);
    let ap2 = f.alloca(entry, va_buf_ty, 8);
    f.memcpy(entry, dst, src, n, false);
    f.memmove(entry, dst, src, n, true);
    f.va_ctl(entry, VaOp::Start, ap, None);
    f.va_ctl(entry, VaOp::Copy, ap2, Some(ap));
    let arg = f.va_arg(entry, ap2, SsaTypeTable::I32);
    f.va_ctl(entry, VaOp::End, ap2, None);
    f.va_ctl(entry, VaOp::End, ap, None);
    f.emit(
        entry,
        SsaTypeTable::VOID,
        Inst::Store {
            ptr: dyn_buf,
            val: arg,
            align: 4,
            volatile: false,
            atomic: None,
        },
    );
    f.terminate(entry, Term::Ret(Some(arg)));
    b.finish_function(f);

    let verified = verify_ssa(b.finish()).expect("valid SSA IR v3 module must verify");
    assert_eq!(verified.module_asm(), &[".text", ".globl utiny_asm_hook"]);
    let dump = verified.to_string();
    assert!(dump.contains("module_asm"), "dump:\n{dump}");
    assert!(dump.contains("alloca"), "dump:\n{dump}");
    assert!(dump.contains("memmove"), "dump:\n{dump}");
    assert!(dump.contains("va_start"), "dump:\n{dump}");
    assert!(dump.contains("va_copy"), "dump:\n{dump}");
    assert!(dump.contains("va_end"), "dump:\n{dump}");
    assert!(dump.contains("va_arg"), "dump:\n{dump}");

    // 2. IrVisitor visits Alloca.count, VaCtl.ap, VaCtl.src, VaArg.ap and VaArg.ty.
    struct Collector {
        vals: Vec<ValueId>,
        tys: Vec<utiny_ir::ssa::TypeId>,
    }
    impl IrVisitor for Collector {
        fn visit_value(&mut self, val: ValueId) {
            self.vals.push(val);
        }
        fn visit_type(&mut self, ty: utiny_ir::ssa::TypeId) {
            self.tys.push(ty);
        }
    }
    let mut col = Collector {
        vals: Vec::new(),
        tys: Vec::new(),
    };
    walk_module(&mut col, verified.data());
    assert!(col.vals.contains(&n), "must visit Alloca.count");
    assert!(col.vals.contains(&ap), "must visit VaCtl.ap / VaArg.ap");
    assert!(col.vals.contains(&ap2), "must visit VaCtl.ap");

    // 3. IrRewriter rewrites Alloca.count, VaCtl.{ap,src}, VaArg.{ap,ty}.
    struct BumpVal;
    impl IrRewriter for BumpVal {
        fn rewrite_value(&mut self, val: ValueId) -> ValueId {
            ValueId(val.0 + 100)
        }
    }
    let mut cloned = verified.data().clone();
    rewrite_module(&mut BumpVal, &mut cloned);
    let insts = &cloned
        .functions
        .get(0)
        .unwrap()
        .blocks
        .get(0)
        .unwrap()
        .insts;
    assert!(matches!(
        insts[0].inst,
        Inst::Alloca {
            count: Some(ValueId(c)),
            ..
        } if c == n.0 + 100
    ));
    assert!(matches!(
        insts[6].inst,
        Inst::VaCtl {
            op: VaOp::Copy,
            ap: ValueId(a),
            src: Some(ValueId(s)),
        } if a == ap2.0 + 100 && s == ap.0 + 100
    ));
    assert!(matches!(
        insts[7].inst,
        Inst::VaArg {
            ap: ValueId(a),
            ty: SsaTypeTable::I32,
        } if a == ap2.0 + 100
    ));

    // 4. Linker concatenates module_asm deterministically in module order.
    let mut m2 = SsaModuleBuilder::new("ir-v3-ext-2", X86_64);
    m2.push_module_asm(".data");
    let v2 = verify_ssa(m2.finish()).expect("m2 verifies");
    let linked = link_ssa_modules("linked-v3", &[verified, v2]).expect("link succeeds");
    assert_eq!(
        linked.module_asm(),
        &[".text", ".globl utiny_asm_hook", ".data"]
    );
}

#[test]
fn test_v2_ir_v3_verify_rejects_invalid_alloca_count_vactl_and_vaarg() {
    use utiny_ir::ssa::VaOp;

    // Alloca.count non-integer rejected.
    let mut b = SsaModuleBuilder::new("bad-alloca-cnt", X86_64);
    let mut f = b.begin_function(
        "f",
        Linkage::External,
        CallingConv::C,
        vec![("p", SsaTypeTable::PTR)],
        SsaTypeTable::VOID,
        false,
    );
    let p = f.param_value(0);
    let entry = f.new_block("entry");
    f.set_entry(entry);
    f.alloca_dyn(entry, SsaTypeTable::I32, 4, p);
    f.terminate(entry, Term::Ret(None));
    b.finish_function(f);
    assert!(codes(&verify_ssa(b.finish()).unwrap_err()).contains(&"E-SSA-TYPE"));

    // VaCtl Start with Some(src) rejected.
    let mut b = SsaModuleBuilder::new("bad-va-start", X86_64);
    let mut f = b.begin_function(
        "f",
        Linkage::External,
        CallingConv::C,
        vec![("ap", SsaTypeTable::PTR)],
        SsaTypeTable::VOID,
        false,
    );
    let ap = f.param_value(0);
    let entry = f.new_block("entry");
    f.set_entry(entry);
    f.va_ctl(entry, VaOp::Start, ap, Some(ap));
    f.terminate(entry, Term::Ret(None));
    b.finish_function(f);
    assert!(codes(&verify_ssa(b.finish()).unwrap_err()).contains(&"E-SSA-TYPE"));

    // VaCtl Copy with None src rejected.
    let mut b = SsaModuleBuilder::new("bad-va-copy-none", X86_64);
    let mut f = b.begin_function(
        "f",
        Linkage::External,
        CallingConv::C,
        vec![("ap", SsaTypeTable::PTR)],
        SsaTypeTable::VOID,
        false,
    );
    let ap = f.param_value(0);
    let entry = f.new_block("entry");
    f.set_entry(entry);
    f.va_ctl(entry, VaOp::Copy, ap, None);
    f.terminate(entry, Term::Ret(None));
    b.finish_function(f);
    assert!(codes(&verify_ssa(b.finish()).unwrap_err()).contains(&"E-SSA-TYPE"));

    // VaCtl Copy with non-ptr src rejected.
    let mut b = SsaModuleBuilder::new("bad-va-copy-ty", X86_64);
    let mut f = b.begin_function(
        "f",
        Linkage::External,
        CallingConv::C,
        vec![("ap", SsaTypeTable::PTR), ("x", SsaTypeTable::I32)],
        SsaTypeTable::VOID,
        false,
    );
    let ap = f.param_value(0);
    let x = f.param_value(1);
    let entry = f.new_block("entry");
    f.set_entry(entry);
    f.va_ctl(entry, VaOp::Copy, ap, Some(x));
    f.terminate(entry, Term::Ret(None));
    b.finish_function(f);
    assert!(codes(&verify_ssa(b.finish()).unwrap_err()).contains(&"E-SSA-TYPE"));

    // VaCtl non-void result rejected.
    let mut b = SsaModuleBuilder::new("bad-va-res", X86_64);
    let mut f = b.begin_function(
        "f",
        Linkage::External,
        CallingConv::C,
        vec![("ap", SsaTypeTable::PTR)],
        SsaTypeTable::VOID,
        false,
    );
    let ap = f.param_value(0);
    let entry = f.new_block("entry");
    f.set_entry(entry);
    f.emit(
        entry,
        SsaTypeTable::I32,
        Inst::VaCtl {
            op: VaOp::End,
            ap,
            src: None,
        },
    );
    f.terminate(entry, Term::Ret(None));
    b.finish_function(f);
    assert!(codes(&verify_ssa(b.finish()).unwrap_err()).contains(&"E-SSA-TYPE"));

    // VaArg void type rejected.
    let mut b = SsaModuleBuilder::new("bad-va-arg-void", X86_64);
    let mut f = b.begin_function(
        "f",
        Linkage::External,
        CallingConv::C,
        vec![("ap", SsaTypeTable::PTR)],
        SsaTypeTable::VOID,
        false,
    );
    let ap = f.param_value(0);
    let entry = f.new_block("entry");
    f.set_entry(entry);
    f.va_arg(entry, ap, SsaTypeTable::VOID);
    f.terminate(entry, Term::Ret(None));
    b.finish_function(f);
    assert!(codes(&verify_ssa(b.finish()).unwrap_err()).contains(&"E-SSA-TYPE"));

    // VaArg non-ptr ap rejected.
    let mut b = SsaModuleBuilder::new("bad-va-arg-ap", X86_64);
    let mut f = b.begin_function(
        "f",
        Linkage::External,
        CallingConv::C,
        vec![("x", SsaTypeTable::I32)],
        SsaTypeTable::VOID,
        false,
    );
    let x = f.param_value(0);
    let entry = f.new_block("entry");
    f.set_entry(entry);
    f.va_arg(entry, x, SsaTypeTable::I32);
    f.terminate(entry, Term::Ret(None));
    b.finish_function(f);
    assert!(codes(&verify_ssa(b.finish()).unwrap_err()).contains(&"E-SSA-TYPE"));

    // VaArg result_ty mismatch rejected.
    let mut b = SsaModuleBuilder::new("bad-va-arg-mismatch", X86_64);
    let mut f = b.begin_function(
        "f",
        Linkage::External,
        CallingConv::C,
        vec![("ap", SsaTypeTable::PTR)],
        SsaTypeTable::VOID,
        false,
    );
    let ap = f.param_value(0);
    let entry = f.new_block("entry");
    f.set_entry(entry);
    f.emit(
        entry,
        SsaTypeTable::I64,
        Inst::VaArg {
            ap,
            ty: SsaTypeTable::I32,
        },
    );
    f.terminate(entry, Term::Ret(None));
    b.finish_function(f);
    assert!(codes(&verify_ssa(b.finish()).unwrap_err()).contains(&"E-SSA-TYPE"));
}

#[test]
fn test_v2_3a3_15_extern_weak_and_symbol_alias_verify_and_link() {
    // 1. Valid ExternWeak global/func + Internal/Weak/External aliases (including placeholder decl name reuse).
    let mut b = SsaModuleBuilder::new("alias-ok", X86_64);
    let dyn_g = b.add_global(GlobalData {
        name: "_DYNAMIC".to_owned(),
        ty: SsaTypeTable::I64,
        linkage: Linkage::ExternWeak,
        is_const: true,
        align: 8,
        section: None,
        init: GlobalInit::Extern,
        span: None,
    });
    let base_g = b.add_global(GlobalData {
        name: "base_g".to_owned(),
        ty: SsaTypeTable::I32,
        linkage: Linkage::Internal,
        is_const: false,
        align: 4,
        section: None,
        init: GlobalInit::Int {
            ty: SsaTypeTable::I32,
            value: 7,
        },
        span: None,
    });
    let mut tf = b.begin_function(
        "dummy_static",
        Linkage::Internal,
        CallingConv::C,
        vec![("x", SsaTypeTable::I32)],
        SsaTypeTable::I32,
        false,
    );
    let te = tf.new_block("entry");
    tf.set_entry(te);
    let tx = tf.param_value(0);
    tf.terminate(te, Term::Ret(Some(tx)));
    let tf_id = b.finish_function(tf);
    let _decl_placeholder = b.declare_function(
        "weak_fn_alias",
        CallingConv::C,
        vec![SsaTypeTable::I32],
        SsaTypeTable::I32,
        false,
    );
    let decl_ew = b.declare_function(
        "opt_hook",
        CallingConv::C,
        vec![],
        SsaTypeTable::VOID,
        false,
    );
    b.add_alias(SymbolAlias {
        name: "weak_fn_alias".to_owned(),
        target: SymbolRef::Func(tf_id),
        linkage: Linkage::Weak,
        span: None,
    });
    b.add_alias(SymbolAlias {
        name: "strong_g_alias".to_owned(),
        target: SymbolRef::Global(base_g),
        linkage: Linkage::External,
        span: None,
    });
    b.add_alias(SymbolAlias {
        name: "int_g_alias".to_owned(),
        target: SymbolRef::Global(base_g),
        linkage: Linkage::Internal,
        span: None,
    });
    let mut m_ok = b.finish();
    m_ok.functions_mut().get_mut(decl_ew.0).unwrap().linkage = Linkage::ExternWeak;
    let verified = verify_ssa(m_ok).expect("valid ExternWeak + aliases must verify");
    let _ = dyn_g;
    let dumped = utiny_ir::ssa::dump_ssa_module(verified.data());
    assert!(dumped.contains("extern_weak"), "{dumped}");
    assert!(dumped.contains("alias @weak_fn_alias"), "{dumped}");

    // 2. Reject alias targeting extern declaration.
    let mut bad1 = SsaModuleBuilder::new("alias-ext-target", X86_64);
    let ext_f = bad1.declare_function("ext_f", CallingConv::C, vec![], SsaTypeTable::VOID, false);
    bad1.add_alias(SymbolAlias {
        name: "bad_alias".to_owned(),
        target: SymbolRef::Func(ext_f),
        linkage: Linkage::Weak,
        span: None,
    });
    assert!(codes(&verify_ssa(bad1.finish()).unwrap_err()).contains(&"E-SSA-ALIAS"));

    // 3. Reject duplicate alias name.
    let mut bad2 = SsaModuleBuilder::new("alias-dup", X86_64);
    let g2 = bad2.add_global(GlobalData {
        name: "g2".to_owned(),
        ty: SsaTypeTable::I32,
        linkage: Linkage::External,
        is_const: false,
        align: 4,
        section: None,
        init: GlobalInit::ZeroInit,
        span: None,
    });
    bad2.add_alias(SymbolAlias {
        name: "dup_a".to_owned(),
        target: SymbolRef::Global(g2),
        linkage: Linkage::Weak,
        span: None,
    });
    bad2.add_alias(SymbolAlias {
        name: "dup_a".to_owned(),
        target: SymbolRef::Global(g2),
        linkage: Linkage::External,
        span: None,
    });
    assert!(codes(&verify_ssa(bad2.finish()).unwrap_err()).contains(&"E-SSA-ALIAS"));

    // 4. Reject alias colliding with concrete definition.
    let mut bad3 = SsaModuleBuilder::new("alias-collide-def", X86_64);
    let g3 = bad3.add_global(GlobalData {
        name: "g3".to_owned(),
        ty: SsaTypeTable::I32,
        linkage: Linkage::External,
        is_const: false,
        align: 4,
        section: None,
        init: GlobalInit::ZeroInit,
        span: None,
    });
    bad3.add_alias(SymbolAlias {
        name: "g3".to_owned(),
        target: SymbolRef::Global(g3),
        linkage: Linkage::Weak,
        span: None,
    });
    assert!(codes(&verify_ssa(bad3.finish()).unwrap_err()).contains(&"E-SSA-ALIAS"));

    // 5. Reject ExternWeak paired with concrete initializer or is_declaration=false.
    let mut bad4 = SsaModuleBuilder::new("ew-bad-global", X86_64);
    bad4.add_global(GlobalData {
        name: "ewg".to_owned(),
        ty: SsaTypeTable::I32,
        linkage: Linkage::ExternWeak,
        is_const: false,
        align: 4,
        section: None,
        init: GlobalInit::ZeroInit,
        span: None,
    });
    assert!(codes(&verify_ssa(bad4.finish()).unwrap_err()).contains(&"E-SSA-GLOBAL"));

    // 6. Multi-TU linker precedence for ExternWeak and SymbolAlias.
    let mut m0b = SsaModuleBuilder::new("m0", X86_64);
    m0b.add_global(GlobalData {
        name: "ew_vs_def".to_owned(),
        ty: SsaTypeTable::I32,
        linkage: Linkage::ExternWeak,
        is_const: false,
        align: 4,
        section: None,
        init: GlobalInit::Extern,
        span: None,
    });
    m0b.add_global(GlobalData {
        name: "ew_vs_decl".to_owned(),
        ty: SsaTypeTable::I32,
        linkage: Linkage::ExternWeak,
        is_const: false,
        align: 4,
        section: None,
        init: GlobalInit::Extern,
        span: None,
    });
    let mut st0 = m0b.begin_function(
        "helper",
        Linkage::Internal,
        CallingConv::C,
        vec![],
        SsaTypeTable::I32,
        false,
    );
    let e0 = st0.new_block("entry");
    st0.set_entry(e0);
    let c10 = st0.emit(
        e0,
        SsaTypeTable::I32,
        Inst::ConstInt {
            ty: SsaTypeTable::I32,
            value: 10,
        },
    );
    st0.terminate(e0, Term::Ret(Some(c10)));
    let st0_id = m0b.finish_function(st0);
    m0b.add_alias(SymbolAlias {
        name: "overridden_alias".to_owned(),
        target: SymbolRef::Func(st0_id),
        linkage: Linkage::Weak,
        span: None,
    });
    m0b.add_alias(SymbolAlias {
        name: "kept_weak_alias".to_owned(),
        target: SymbolRef::Func(st0_id),
        linkage: Linkage::Weak,
        span: None,
    });
    m0b.add_alias(SymbolAlias {
        name: "strong_alias_wins".to_owned(),
        target: SymbolRef::Func(st0_id),
        linkage: Linkage::External,
        span: None,
    });
    let m0 = verify_ssa(m0b.finish()).unwrap();

    let mut m1b = SsaModuleBuilder::new("m1", X86_64);
    m1b.add_global(GlobalData {
        name: "ew_vs_def".to_owned(),
        ty: SsaTypeTable::I32,
        linkage: Linkage::External,
        is_const: false,
        align: 4,
        section: None,
        init: GlobalInit::Int {
            ty: SsaTypeTable::I32,
            value: 55,
        },
        span: None,
    });
    m1b.add_global(GlobalData {
        name: "ew_vs_decl".to_owned(),
        ty: SsaTypeTable::I32,
        linkage: Linkage::ExternDecl,
        is_const: false,
        align: 4,
        section: None,
        init: GlobalInit::Extern,
        span: None,
    });
    let mut ov = m1b.begin_function(
        "overridden_alias",
        Linkage::External,
        CallingConv::C,
        vec![],
        SsaTypeTable::I32,
        false,
    );
    let eo = ov.new_block("entry");
    ov.set_entry(eo);
    let c99 = ov.emit(
        eo,
        SsaTypeTable::I32,
        Inst::ConstInt {
            ty: SsaTypeTable::I32,
            value: 99,
        },
    );
    ov.terminate(eo, Term::Ret(Some(c99)));
    m1b.finish_function(ov);

    let mut wk = m1b.begin_function(
        "strong_alias_wins",
        Linkage::Weak,
        CallingConv::C,
        vec![],
        SsaTypeTable::I32,
        false,
    );
    let ew = wk.new_block("entry");
    wk.set_entry(ew);
    let c2 = wk.emit(
        ew,
        SsaTypeTable::I32,
        Inst::ConstInt {
            ty: SsaTypeTable::I32,
            value: 2,
        },
    );
    wk.terminate(ew, Term::Ret(Some(c2)));
    m1b.finish_function(wk);
    let m1 = verify_ssa(m1b.finish()).unwrap();

    let linked = link_ssa_modules("linked-alias", &[m0, m1]).expect("link alias modules");
    let g_def = linked
        .globals()
        .iter()
        .find(|(_, g)| g.name == "ew_vs_def")
        .unwrap()
        .1;
    assert_eq!(g_def.linkage, Linkage::External);
    let g_decl = linked
        .globals()
        .iter()
        .find(|(_, g)| g.name == "ew_vs_decl")
        .unwrap()
        .1;
    assert_eq!(g_decl.linkage, Linkage::ExternDecl);
    assert!(
        linked
            .aliases()
            .iter()
            .all(|a| a.name != "overridden_alias"),
        "strong def must drop weak alias"
    );
    assert!(
        linked.aliases().iter().any(|a| a.name == "kept_weak_alias"),
        "unoverridden weak alias must survive"
    );
    assert!(
        linked
            .aliases()
            .iter()
            .any(|a| a.name == "strong_alias_wins" && a.linkage == Linkage::External),
        "strong alias must beat weak def"
    );
}

#[test]
fn test_v2_3a3_20_f80_ssa_type_layout_constants_casts_and_dump() {
    use utiny_ir::ssa::{FCmpPred, FloatKind, FpCastOp, dump_ssa_module};

    const { assert!(SSA_INST_VARIANT_COUNT <= MAX_SSA_INST_VARIANTS) };
    let x64 = TargetSpec::from_triple(X86_64).unwrap();
    let mut x86_32 = TargetSpec::from_triple(X86_64).unwrap();
    x86_32.pointer_width = 4;

    let mut tt_check = SsaTypeTable::new();
    let f80_direct = tt_check.f80();
    assert_eq!(
        tt_check.get(f80_direct),
        Some(&SsaType::Float(FloatKind::F80))
    );
    assert_eq!(tt_check.size_of(&x64, f80_direct), Some(16));
    assert_eq!(tt_check.align_of(&x64, f80_direct), Some(16));
    assert_eq!(tt_check.size_of(&x86_32, f80_direct), Some(12));
    assert_eq!(tt_check.align_of(&x86_32, f80_direct), Some(4));
    assert!(tt_check.is_float(f80_direct));
    assert!(tt_check.is_sized(f80_direct));
    assert!(f80_direct.0 >= 9);

    let mut b = SsaModuleBuilder::new("f80-ir", X86_64);
    let f80_ty = b.intern_type(SsaType::Float(FloatKind::F80));

    // Builtin type slots 0..=8 remain unchanged.
    assert_eq!(SsaTypeTable::VOID.0, 0);
    assert_eq!(SsaTypeTable::F64.0, 7);
    assert_eq!(SsaTypeTable::PTR.0, 8);
    assert!(f80_ty.0 >= 9);

    let pi_f80_bits: u128 = 0x4000_C90F_DAA2_2168_C235;
    b.add_global(GlobalData {
        name: "g_pi_ld".to_owned(),
        ty: f80_ty,
        linkage: Linkage::External,
        is_const: true,
        align: 16,
        section: None,
        init: GlobalInit::Float {
            ty: f80_ty,
            bits: pi_f80_bits,
        },
        span: None,
    });

    let mut f = b.begin_function(
        "f80_ops",
        Linkage::External,
        CallingConv::C,
        vec![("a", SsaTypeTable::F32), ("b", SsaTypeTable::F64)],
        SsaTypeTable::F32,
        false,
    );
    let e = f.new_block("entry");
    f.set_entry(e);
    let a = f.param_value(0);
    let bv = f.param_value(1);
    let a80 = f.emit(
        e,
        f80_ty,
        Inst::FpCast {
            op: FpCastOp::FpExt,
            val: a,
            to: f80_ty,
        },
    );
    let b80 = f.emit(
        e,
        f80_ty,
        Inst::FpCast {
            op: FpCastOp::FpExt,
            val: bv,
            to: f80_ty,
        },
    );
    let pi = f.emit(
        e,
        f80_ty,
        Inst::ConstFloat {
            ty: f80_ty,
            bits: pi_f80_bits,
        },
    );
    let sum = f.emit(
        e,
        f80_ty,
        Inst::BinOp {
            op: BinOp::FAdd,
            lhs: a80,
            rhs: b80,
        },
    );
    let prod = f.emit(
        e,
        f80_ty,
        Inst::BinOp {
            op: BinOp::FMul,
            lhs: sum,
            rhs: pi,
        },
    );
    let _gt = f.emit(
        e,
        SsaTypeTable::I1,
        Inst::FCmp {
            pred: FCmpPred::Ogt,
            lhs: prod,
            rhs: pi,
        },
    );
    let _d = f.emit(
        e,
        SsaTypeTable::F64,
        Inst::FpCast {
            op: FpCastOp::FpTrunc,
            val: prod,
            to: SsaTypeTable::F64,
        },
    );
    let r32 = f.emit(
        e,
        SsaTypeTable::F32,
        Inst::FpCast {
            op: FpCastOp::FpTrunc,
            val: prod,
            to: SsaTypeTable::F32,
        },
    );
    f.terminate(e, Term::Ret(Some(r32)));
    b.finish_function(f);

    let verified = verify_ssa(b.finish()).expect("valid f80 SSA module must verify");
    let dumped = dump_ssa_module(verified.data());
    assert!(
        dumped.contains("f80"),
        "SSA textual dump must contain f80:\n{dumped}"
    );
    assert!(
        dumped.contains("4000c90fdaa22168c235"),
        "SSA textual dump must preserve full 80-bit constant:\n{dumped}"
    );

    // Invalid FpExt direction (f80 -> f64) must be rejected.
    let mut bad1 = SsaModuleBuilder::new("bad-fpext", X86_64);
    let f80_1 = bad1.intern_type(SsaType::Float(FloatKind::F80));
    let mut bf1 = bad1.begin_function(
        "bad_ext",
        Linkage::External,
        CallingConv::C,
        vec![("x", f80_1)],
        SsaTypeTable::F64,
        false,
    );
    let be1 = bf1.new_block("entry");
    bf1.set_entry(be1);
    let x1 = bf1.param_value(0);
    let cast1 = bf1.emit(
        be1,
        SsaTypeTable::F64,
        Inst::FpCast {
            op: FpCastOp::FpExt,
            val: x1,
            to: SsaTypeTable::F64,
        },
    );
    bf1.terminate(be1, Term::Ret(Some(cast1)));
    bad1.finish_function(bf1);
    let err1 = verify_ssa(bad1.finish()).expect_err("FpExt f80->f64 must fail verification");
    assert!(codes(&err1).contains(&"E-SSA-TYPE"));

    // Invalid BitCast (f80 -> i128) must be rejected because 80 != 128.
    let mut bad2 = SsaModuleBuilder::new("bad-bitcast", X86_64);
    let f80_2 = bad2.intern_type(SsaType::Float(FloatKind::F80));
    let i128_ty = bad2.intern_type(SsaType::Int { bits: 128 });
    let mut bf2 = bad2.begin_function(
        "bad_bc",
        Linkage::External,
        CallingConv::C,
        vec![("x", f80_2)],
        i128_ty,
        false,
    );
    let be2 = bf2.new_block("entry");
    bf2.set_entry(be2);
    let x2 = bf2.param_value(0);
    let bc2 = bf2.emit(
        be2,
        i128_ty,
        Inst::BitCast {
            val: x2,
            to: i128_ty,
        },
    );
    bf2.terminate(be2, Term::Ret(Some(bc2)));
    bad2.finish_function(bf2);
    let err2 = verify_ssa(bad2.finish()).expect_err("BitCast f80->i128 must fail verification");
    assert!(codes(&err2).contains(&"E-SSA-TYPE"));
}

#[test]
fn test_v2_3a3_30_linker_alias_override_forwarding_and_collision() {
    // 1. TU 0 defines weak global `wg` + external alias `ag -> wg`, and weak func `wf` + external alias `af -> wf`.
    //    TU 1 defines strong external alias `wg -> real_g` and `wf -> real_f`.
    let mut b0 = SsaModuleBuilder::new("tu0", X86_64);
    let wg0 = b0.add_global(GlobalData {
        name: "wg".to_owned(),
        ty: SsaTypeTable::I32,
        linkage: Linkage::Weak,
        is_const: false,
        align: 4,
        section: None,
        init: GlobalInit::Int {
            ty: SsaTypeTable::I32,
            value: 1,
        },
        span: None,
    });
    b0.add_alias(SymbolAlias {
        name: "ag".to_owned(),
        target: SymbolRef::Global(wg0),
        linkage: Linkage::External,
        span: None,
    });
    let mut wf0 = b0.begin_function(
        "wf",
        Linkage::Weak,
        CallingConv::C,
        vec![],
        SsaTypeTable::I32,
        false,
    );
    let we0 = wf0.new_block("entry");
    wf0.set_entry(we0);
    let c1 = wf0.emit(
        we0,
        SsaTypeTable::I32,
        Inst::ConstInt {
            ty: SsaTypeTable::I32,
            value: 1,
        },
    );
    wf0.terminate(we0, Term::Ret(Some(c1)));
    let wf0_id = b0.finish_function(wf0);
    b0.add_alias(SymbolAlias {
        name: "af".to_owned(),
        target: SymbolRef::Func(wf0_id),
        linkage: Linkage::External,
        span: None,
    });
    let m0 = verify_ssa(b0.finish()).expect("verify tu0");

    let mut b1 = SsaModuleBuilder::new("tu1", X86_64);
    let real_g = b1.add_global(GlobalData {
        name: "real_g".to_owned(),
        ty: SsaTypeTable::I32,
        linkage: Linkage::External,
        is_const: false,
        align: 4,
        section: None,
        init: GlobalInit::Int {
            ty: SsaTypeTable::I32,
            value: 2,
        },
        span: None,
    });
    b1.add_alias(SymbolAlias {
        name: "wg".to_owned(),
        target: SymbolRef::Global(real_g),
        linkage: Linkage::External,
        span: None,
    });
    let mut rf1 = b1.begin_function(
        "real_f",
        Linkage::External,
        CallingConv::C,
        vec![],
        SsaTypeTable::I32,
        false,
    );
    let re1 = rf1.new_block("entry");
    rf1.set_entry(re1);
    let c2 = rf1.emit(
        re1,
        SsaTypeTable::I32,
        Inst::ConstInt {
            ty: SsaTypeTable::I32,
            value: 2,
        },
    );
    rf1.terminate(re1, Term::Ret(Some(c2)));
    let rf1_id = b1.finish_function(rf1);
    b1.add_alias(SymbolAlias {
        name: "wf".to_owned(),
        target: SymbolRef::Func(rf1_id),
        linkage: Linkage::External,
        span: None,
    });
    let m1 = verify_ssa(b1.finish()).expect("verify tu1");

    let linked = link_ssa_modules("linked_alias_fwd", &[m0, m1])
        .expect("linking weak symbol overridden by strong alias must pass verify_ssa");
    let ag = linked
        .aliases()
        .iter()
        .find(|a| a.name == "ag")
        .expect("ag alias");
    match ag.target {
        SymbolRef::Global(gid) => {
            assert_eq!(
                linked.globals().get(gid.0).unwrap().name,
                "real_g",
                "ag must forward to real_g"
            );
        }
        other => panic!("expected global target for ag, got {other:?}"),
    }
    let af = linked
        .aliases()
        .iter()
        .find(|a| a.name == "af")
        .expect("af alias");
    match af.target {
        SymbolRef::Func(fid) => {
            assert_eq!(
                linked.functions().get(fid.0).unwrap().name,
                "real_f",
                "af must forward to real_f"
            );
        }
        other => panic!("expected func target for af, got {other:?}"),
    }

    // 2. Concrete symbol `__utiny_int_0_foo` AND internal alias `foo -> target` must not collide.
    let mut bc = SsaModuleBuilder::new("collide_tu", X86_64);
    let tgt = bc.add_global(GlobalData {
        name: "target_sym".to_owned(),
        ty: SsaTypeTable::I32,
        linkage: Linkage::External,
        is_const: false,
        align: 4,
        section: None,
        init: GlobalInit::Int {
            ty: SsaTypeTable::I32,
            value: 9,
        },
        span: None,
    });
    bc.add_global(GlobalData {
        name: "__utiny_int_0_foo".to_owned(),
        ty: SsaTypeTable::I32,
        linkage: Linkage::External,
        is_const: false,
        align: 4,
        section: None,
        init: GlobalInit::Int {
            ty: SsaTypeTable::I32,
            value: 10,
        },
        span: None,
    });
    bc.add_alias(SymbolAlias {
        name: "foo".to_owned(),
        target: SymbolRef::Global(tgt),
        linkage: Linkage::Internal,
        span: None,
    });
    let mc = verify_ssa(bc.finish()).expect("verify collide_tu");
    let linked_c = link_ssa_modules("linked_collide", &[mc])
        .expect("internal alias name must not collide with concrete global");
    let int_alias = linked_c.aliases().first().expect("internal alias present");
    assert_ne!(
        int_alias.name, "__utiny_int_0_foo",
        "internal alias must pick collision-free name"
    );
}

#[test]
fn test_v2_3a4_20_used_symbols_and_noreturn_ir_and_link() {
    // 1. Out-of-bounds used_symbols rejected by verify_ssa.
    let mut bad_g = SsaModuleBuilder::new("bad_used_g", X86_64);
    bad_g.mark_used(SymbolRef::Global(GlobalId(99)));
    let err_g = verify_ssa(bad_g.finish()).expect_err("oob global in used_symbols must fail");
    assert!(
        codes(&err_g)
            .iter()
            .any(|c| *c == "E-SSA-GLOBAL" || *c == "E-SSA-MODULE"),
        "expected E-SSA-GLOBAL/E-SSA-MODULE, got {:?}",
        codes(&err_g)
    );

    let mut bad_f = SsaModuleBuilder::new("bad_used_f", X86_64);
    bad_f.mark_used(SymbolRef::Func(FuncId(99)));
    let err_f = verify_ssa(bad_f.finish()).expect_err("oob func in used_symbols must fail");
    assert!(
        codes(&err_f)
            .iter()
            .any(|c| *c == "E-SSA-GLOBAL" || *c == "E-SSA-MODULE"),
        "expected E-SSA-GLOBAL/E-SSA-MODULE, got {:?}",
        codes(&err_f)
    );

    // 2. Linker remaps used_symbols and preserves is_noreturn.
    let mut b1 = SsaModuleBuilder::new("u_tu1", X86_64);
    let g1 = b1.add_global(GlobalData {
        name: "kept_g1".to_owned(),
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
    b1.mark_used(SymbolRef::Global(g1));
    b1.mark_used(SymbolRef::Global(g1)); // duplicate should dedup
    let decl_die = b1.declare_function("die", CallingConv::C, vec![], SsaTypeTable::VOID, false);
    b1.set_func_noreturn(decl_die, true);
    let m1 = verify_ssa(b1.finish()).expect("verify u_tu1");

    let mut b2 = SsaModuleBuilder::new("u_tu2", X86_64);
    let mut f2 = b2.begin_function(
        "die",
        Linkage::External,
        CallingConv::C,
        vec![],
        SsaTypeTable::VOID,
        false,
    );
    let bb = f2.new_block("entry");
    f2.set_entry(bb);
    f2.terminate(bb, Term::Trap(TrapCode::Unreachable));
    let f2_id = b2.finish_function(f2);
    b2.mark_used(SymbolRef::Func(f2_id));
    let mut f2_nr = b2.begin_function(
        "die_self",
        Linkage::Internal,
        CallingConv::C,
        vec![],
        SsaTypeTable::VOID,
        false,
    );
    f2_nr.set_noreturn(true);
    let bb2 = f2_nr.new_block("entry");
    f2_nr.set_entry(bb2);
    f2_nr.terminate(bb2, Term::Trap(TrapCode::Unreachable));
    let f2_nr_id = b2.finish_function(f2_nr);
    b2.mark_used(SymbolRef::Func(f2_nr_id));
    let m2 = verify_ssa(b2.finish()).expect("verify u_tu2");

    let linked = link_ssa_modules("u_linked", &[m1, m2]).expect("link used_symbols modules");
    assert_eq!(
        linked.data().used_symbols.len(),
        3,
        "expected 3 deduped used symbols, got {:?}",
        linked.data().used_symbols
    );
    let die_fn = linked
        .functions()
        .iter()
        .map(|(_, f)| f)
        .find(|f| f.name == "die")
        .expect("die");
    assert!(
        die_fn.is_noreturn,
        "linked die must preserve is_noreturn from decl"
    );
    let die_self_fn = linked
        .functions()
        .iter()
        .map(|(_, f)| f)
        .find(|f| f.name.ends_with("die_self"))
        .expect("die_self");
    assert!(
        die_self_fn.is_noreturn,
        "die_self must preserve is_noreturn"
    );
}

#[test]
fn test_v2_3a4_24_symbol_visibility_verify_serde_and_link() {
    // 1. Valid globals, functions, and aliases with Default/Hidden/Protected visibilities.
    let mut b1 = SsaModuleBuilder::new("vis_tu1", X86_64);
    let g_def = b1.add_global(GlobalData {
        name: "g_def".to_owned(),
        ty: SsaTypeTable::I32,
        linkage: Linkage::External,
        is_const: false,
        align: 4,
        section: None,
        init: GlobalInit::Int {
            ty: SsaTypeTable::I32,
            value: 1,
        },
        span: None,
    });
    let g_hid = b1.add_global(GlobalData {
        name: "g_hid".to_owned(),
        ty: SsaTypeTable::I32,
        linkage: Linkage::ExternDecl,
        is_const: false,
        align: 4,
        section: None,
        init: GlobalInit::Extern,
        span: None,
    });
    b1.set_symbol_visibility(SymbolRef::Global(g_hid), SymbolVisibility::Hidden);
    let g_prot = b1.add_global(GlobalData {
        name: "g_prot".to_owned(),
        ty: SsaTypeTable::I32,
        linkage: Linkage::ExternDecl,
        is_const: false,
        align: 4,
        section: None,
        init: GlobalInit::Extern,
        span: None,
    });
    b1.set_symbol_visibility(SymbolRef::Global(g_prot), SymbolVisibility::Protected);
    let g_int = b1.add_global(GlobalData {
        name: "g_int".to_owned(),
        ty: SsaTypeTable::I32,
        linkage: Linkage::Internal,
        is_const: false,
        align: 4,
        section: None,
        init: GlobalInit::Int {
            ty: SsaTypeTable::I32,
            value: 9,
        },
        span: None,
    });
    b1.set_symbol_visibility(SymbolRef::Global(g_int), SymbolVisibility::Default);

    let f_ext = b1.declare_function("f_ext", CallingConv::C, vec![], SsaTypeTable::I32, false);
    b1.set_symbol_visibility(SymbolRef::Func(f_ext), SymbolVisibility::Protected);

    let mut f_def = b1.begin_function(
        "f_def",
        Linkage::External,
        CallingConv::C,
        vec![],
        SsaTypeTable::I32,
        false,
    );
    let bb = f_def.new_block("entry");
    f_def.set_entry(bb);
    let c0 = f_def.emit(
        bb,
        SsaTypeTable::I32,
        Inst::ConstInt {
            ty: SsaTypeTable::I32,
            value: 7,
        },
    );
    f_def.terminate(bb, Term::Ret(Some(c0)));
    let f_def_id = b1.finish_function(f_def);
    b1.set_symbol_visibility(SymbolRef::Func(f_def_id), SymbolVisibility::Hidden);

    b1.add_alias(SymbolAlias {
        name: "a_hid".to_owned(),
        target: SymbolRef::Func(f_def_id),
        linkage: Linkage::External,
        span: None,
    });
    b1.set_alias_visibility("a_hid", SymbolVisibility::Hidden);

    let m1 = verify_ssa(b1.finish()).expect("verify vis_tu1");
    assert_eq!(
        m1.symbol_visibility(SymbolRef::Global(g_def)),
        SymbolVisibility::Default
    );
    assert_eq!(
        m1.symbol_visibility(SymbolRef::Global(g_hid)),
        SymbolVisibility::Hidden
    );
    assert_eq!(
        m1.symbol_visibility(SymbolRef::Global(g_prot)),
        SymbolVisibility::Protected
    );
    assert_eq!(
        m1.symbol_visibility(SymbolRef::Func(f_ext)),
        SymbolVisibility::Protected
    );
    assert_eq!(
        m1.symbol_visibility(SymbolRef::Func(f_def_id)),
        SymbolVisibility::Hidden
    );
    assert_eq!(m1.alias_visibility("a_hid"), SymbolVisibility::Hidden);

    // 2. dump_ssa_module keeps default unchanged, prints hidden/protected for non-default.
    let dump = dump_ssa_module(m1.data());
    assert!(
        dump.contains("global @g_def (g0) External i32\n"),
        "default global dump must be unchanged, got:\n{dump}"
    );
    assert!(
        dump.contains("hidden") && dump.contains("protected"),
        "expected hidden/protected in dump:\n{dump}"
    );
    assert!(
        dump.contains("alias @a_hid = external hidden"),
        "expected hidden alias in dump:\n{dump}"
    );

    // 3. JSON serde round-trip (matches utiny-db/src/disk.rs).
    let json_bytes = serde_json::to_vec(m1.data()).expect("serialize SsaModuleData to JSON");
    let decoded: utiny_ir::ssa::SsaModuleData =
        serde_json::from_slice(&json_bytes).expect("deserialize SsaModuleData from JSON");
    let m1_rt = verify_ssa(utiny_ir::ssa::SsaModule::from_data(decoded))
        .expect("re-verify round-tripped module");
    assert_eq!(
        m1_rt.symbol_visibility(SymbolRef::Global(g_hid)),
        SymbolVisibility::Hidden
    );
    assert_eq!(
        m1_rt.symbol_visibility(SymbolRef::Global(g_prot)),
        SymbolVisibility::Protected
    );
    assert_eq!(m1_rt.alias_visibility("a_hid"), SymbolVisibility::Hidden);

    // 4. Cross-module link merging: Hidden > Protected > Default.
    let mut b2 = SsaModuleBuilder::new("vis_tu2", X86_64);
    let g_hid_def = b2.add_global(GlobalData {
        name: "g_hid".to_owned(),
        ty: SsaTypeTable::I32,
        linkage: Linkage::External,
        is_const: false,
        align: 4,
        section: None,
        init: GlobalInit::Int {
            ty: SsaTypeTable::I32,
            value: 2,
        },
        span: None,
    });
    b2.set_symbol_visibility(SymbolRef::Global(g_hid_def), SymbolVisibility::Protected);
    let g_prot_def = b2.add_global(GlobalData {
        name: "g_prot".to_owned(),
        ty: SsaTypeTable::I32,
        linkage: Linkage::External,
        is_const: false,
        align: 4,
        section: None,
        init: GlobalInit::Int {
            ty: SsaTypeTable::I32,
            value: 3,
        },
        span: None,
    });
    let mut f_ext_def = b2.begin_function(
        "f_ext",
        Linkage::External,
        CallingConv::C,
        vec![],
        SsaTypeTable::I32,
        false,
    );
    let bb2 = f_ext_def.new_block("entry");
    f_ext_def.set_entry(bb2);
    let c1 = f_ext_def.emit(
        bb2,
        SsaTypeTable::I32,
        Inst::ConstInt {
            ty: SsaTypeTable::I32,
            value: 1,
        },
    );
    f_ext_def.terminate(bb2, Term::Ret(Some(c1)));
    let f_ext_def_id = b2.finish_function(f_ext_def);
    b2.set_symbol_visibility(SymbolRef::Func(f_ext_def_id), SymbolVisibility::Hidden);
    let m2 = verify_ssa(b2.finish()).expect("verify vis_tu2");
    let _ = g_prot_def;

    let linked = link_ssa_modules("vis_linked", &[m1_rt, m2]).expect("link vis modules");
    let lg_hid = linked
        .globals()
        .iter()
        .find(|(_, g)| g.name == "g_hid")
        .map(|(id, _)| SymbolRef::Global(GlobalId(id)))
        .expect("g_hid");
    let lg_prot = linked
        .globals()
        .iter()
        .find(|(_, g)| g.name == "g_prot")
        .map(|(id, _)| SymbolRef::Global(GlobalId(id)))
        .expect("g_prot");
    let lg_def = linked
        .globals()
        .iter()
        .find(|(_, g)| g.name == "g_def")
        .map(|(id, _)| SymbolRef::Global(GlobalId(id)))
        .expect("g_def");
    let lf_ext = linked
        .functions()
        .iter()
        .find(|(_, f)| f.name == "f_ext")
        .map(|(id, _)| SymbolRef::Func(FuncId(id)))
        .expect("f_ext");
    assert_eq!(linked.symbol_visibility(lg_hid), SymbolVisibility::Hidden);
    assert_eq!(
        linked.symbol_visibility(lg_prot),
        SymbolVisibility::Protected
    );
    assert_eq!(linked.symbol_visibility(lg_def), SymbolVisibility::Default);
    assert_eq!(linked.symbol_visibility(lf_ext), SymbolVisibility::Hidden);
    assert_eq!(linked.alias_visibility("a_hid"), SymbolVisibility::Hidden);

    // 5. verify_ssa rejects non-default visibility on Internal symbol, Internal alias, and OOB SymbolRef.
    let mut bad_int_g = SsaModuleBuilder::new("bad_int_g", X86_64);
    let bi = bad_int_g.add_global(GlobalData {
        name: "bi".to_owned(),
        ty: SsaTypeTable::I32,
        linkage: Linkage::Internal,
        is_const: false,
        align: 4,
        section: None,
        init: GlobalInit::ZeroInit,
        span: None,
    });
    bad_int_g.set_symbol_visibility(SymbolRef::Global(bi), SymbolVisibility::Hidden);
    let e_int_g = verify_ssa(bad_int_g.finish()).expect_err("internal hidden global must fail");
    assert!(
        codes(&e_int_g).contains(&"E-SSA-VISIBILITY"),
        "expected E-SSA-VISIBILITY, got {:?}",
        codes(&e_int_g)
    );

    let mut bad_int_a = SsaModuleBuilder::new("bad_int_a", X86_64);
    let ag = bad_int_a.add_global(GlobalData {
        name: "ag".to_owned(),
        ty: SsaTypeTable::I32,
        linkage: Linkage::External,
        is_const: false,
        align: 4,
        section: None,
        init: GlobalInit::ZeroInit,
        span: None,
    });
    bad_int_a.add_alias(SymbolAlias {
        name: "ai".to_owned(),
        target: SymbolRef::Global(ag),
        linkage: Linkage::Internal,
        span: None,
    });
    bad_int_a.set_alias_visibility("ai", SymbolVisibility::Protected);
    let e_int_a = verify_ssa(bad_int_a.finish()).expect_err("internal protected alias must fail");
    assert!(
        codes(&e_int_a).contains(&"E-SSA-VISIBILITY"),
        "expected E-SSA-VISIBILITY, got {:?}",
        codes(&e_int_a)
    );

    let mut bad_oob = SsaModuleBuilder::new("bad_oob_vis", X86_64);
    bad_oob.set_symbol_visibility(SymbolRef::Global(GlobalId(42)), SymbolVisibility::Hidden);
    let e_oob = verify_ssa(bad_oob.finish()).expect_err("OOB SymbolRef visibility must fail");
    assert!(
        codes(&e_oob).contains(&"E-SSA-VISIBILITY"),
        "expected E-SSA-VISIBILITY, got {:?}",
        codes(&e_oob)
    );
}

#[test]
fn test_v2_3a4_25_int_global_symbol_addr_and_offset_verify() {
    // TEST-V2-3A4-25: Pointer-width integer globals/struct fields accept SymbolAddr/SymbolOffset,
    // while non-pointer-width integers (i32 on x86_64) are rejected with E-SSA-GLOBAL.
    let mut b = SsaModuleBuilder::new("int-sym-ok", X86_64);
    let target_g = b.add_global(GlobalData {
        name: "target_sym".to_owned(),
        ty: SsaTypeTable::I8,
        linkage: Linkage::External,
        is_const: false,
        align: 1,
        section: None,
        init: GlobalInit::ZeroInit,
        span: None,
    });
    b.add_global(GlobalData {
        name: "addr_as_i64".to_owned(),
        ty: SsaTypeTable::I64,
        linkage: Linkage::External,
        is_const: false,
        align: 8,
        section: None,
        init: GlobalInit::SymbolAddr(SymbolRef::Global(target_g)),
        span: None,
    });
    let st = b.intern_type(SsaType::Struct {
        name: Some("IntReloc".to_owned()),
        fields: vec![SsaTypeTable::I64, SsaTypeTable::I64],
        packed: false,
    });
    b.add_global(GlobalData {
        name: "struct_as_i64".to_owned(),
        ty: st,
        linkage: Linkage::External,
        is_const: false,
        align: 8,
        section: None,
        init: GlobalInit::Aggregate(vec![
            GlobalInit::SymbolOffset {
                sym: SymbolRef::Global(target_g),
                offset: -168,
            },
            GlobalInit::SymbolOffset {
                sym: SymbolRef::Global(target_g),
                offset: 16384,
            },
        ]),
        span: None,
    });
    verify_ssa(b.finish()).expect("I64 SymbolAddr/SymbolOffset on x86_64 must pass verify_ssa");

    let mut bad = SsaModuleBuilder::new("int-sym-bad-i32", X86_64);
    let bad_t = bad.add_global(GlobalData {
        name: "target_sym".to_owned(),
        ty: SsaTypeTable::I8,
        linkage: Linkage::External,
        is_const: false,
        align: 1,
        section: None,
        init: GlobalInit::ZeroInit,
        span: None,
    });
    bad.add_global(GlobalData {
        name: "addr_as_i32".to_owned(),
        ty: SsaTypeTable::I32,
        linkage: Linkage::External,
        is_const: false,
        align: 4,
        section: None,
        init: GlobalInit::SymbolAddr(SymbolRef::Global(bad_t)),
        span: None,
    });
    let err = verify_ssa(bad.finish()).expect_err("I32 SymbolAddr on x86_64 must fail verify_ssa");
    assert!(
        codes(&err).contains(&"E-SSA-GLOBAL"),
        "expected E-SSA-GLOBAL, got {:?}",
        codes(&err)
    );
    let mut bad2 = SsaModuleBuilder::new("int-sym-off-bad-i32", X86_64);
    let bad_t2 = bad2.add_global(GlobalData {
        name: "target_sym".to_owned(),
        ty: SsaTypeTable::I8,
        linkage: Linkage::External,
        is_const: false,
        align: 1,
        section: None,
        init: GlobalInit::ZeroInit,
        span: None,
    });
    bad2.add_global(GlobalData {
        name: "off_as_i32".to_owned(),
        ty: SsaTypeTable::I32,
        linkage: Linkage::External,
        is_const: false,
        align: 4,
        section: None,
        init: GlobalInit::SymbolOffset {
            sym: SymbolRef::Global(bad_t2),
            offset: 8,
        },
        span: None,
    });
    let err2 =
        verify_ssa(bad2.finish()).expect_err("I32 SymbolOffset on x86_64 must fail verify_ssa");
    assert!(
        codes(&err2).contains(&"E-SSA-GLOBAL"),
        "expected E-SSA-GLOBAL, got {:?}",
        codes(&err2)
    );
}

#[test]
fn test_v2_3a4_28_linker_cross_namespace_visibility_merge() {
    // Direction A: strong Default alias @foo overriding weak hidden func foo (+ extern hidden decl).
    let mut a1 = SsaModuleBuilder::new("xns_a1", X86_64);
    let mut f_weak = a1.begin_function(
        "foo",
        Linkage::Weak,
        CallingConv::C,
        vec![],
        SsaTypeTable::I32,
        false,
    );
    let bb = f_weak.new_block("entry");
    f_weak.set_entry(bb);
    let c0 = f_weak.emit(
        bb,
        SsaTypeTable::I32,
        Inst::ConstInt {
            ty: SsaTypeTable::I32,
            value: 0,
        },
    );
    f_weak.terminate(bb, Term::Ret(Some(c0)));
    let f_weak_id = a1.finish_function(f_weak);
    a1.set_symbol_visibility(SymbolRef::Func(f_weak_id), SymbolVisibility::Hidden);
    let m_a1 = verify_ssa(a1.finish()).expect("verify xns_a1");

    let mut a2 = SsaModuleBuilder::new("xns_a2", X86_64);
    let f_ext_decl = a2.declare_function("foo", CallingConv::C, vec![], SsaTypeTable::I32, false);
    a2.set_symbol_visibility(SymbolRef::Func(f_ext_decl), SymbolVisibility::Hidden);
    let mut f_tgt = a2.begin_function(
        "target_a",
        Linkage::External,
        CallingConv::C,
        vec![],
        SsaTypeTable::I32,
        false,
    );
    let bb2 = f_tgt.new_block("entry");
    f_tgt.set_entry(bb2);
    let c1 = f_tgt.emit(
        bb2,
        SsaTypeTable::I32,
        Inst::ConstInt {
            ty: SsaTypeTable::I32,
            value: 1,
        },
    );
    f_tgt.terminate(bb2, Term::Ret(Some(c1)));
    let f_tgt_id = a2.finish_function(f_tgt);
    a2.add_alias(SymbolAlias {
        name: "foo".to_owned(),
        target: SymbolRef::Func(f_tgt_id),
        linkage: Linkage::External,
        span: None,
    });
    let m_a2 = verify_ssa(a2.finish()).expect("verify xns_a2");

    let linked_a = link_ssa_modules("xns_a_out", &[m_a1, m_a2]).expect("link direction A");
    assert_eq!(
        linked_a.alias_visibility("foo"),
        SymbolVisibility::Hidden,
        "Direction A: strong Default alias @foo must inherit Hidden from weak/extern func foo"
    );

    // Direction B: strong Default func foo overriding weak hidden alias @foo.
    let mut b1 = SsaModuleBuilder::new("xns_b1", X86_64);
    let mut f_tgt_b = b1.begin_function(
        "target_b",
        Linkage::External,
        CallingConv::C,
        vec![],
        SsaTypeTable::I32,
        false,
    );
    let bb3 = f_tgt_b.new_block("entry");
    f_tgt_b.set_entry(bb3);
    let c2 = f_tgt_b.emit(
        bb3,
        SsaTypeTable::I32,
        Inst::ConstInt {
            ty: SsaTypeTable::I32,
            value: 2,
        },
    );
    f_tgt_b.terminate(bb3, Term::Ret(Some(c2)));
    let f_tgt_b_id = b1.finish_function(f_tgt_b);
    b1.add_alias(SymbolAlias {
        name: "foo".to_owned(),
        target: SymbolRef::Func(f_tgt_b_id),
        linkage: Linkage::Weak,
        span: None,
    });
    b1.set_alias_visibility("foo", SymbolVisibility::Hidden);
    let m_b1 = verify_ssa(b1.finish()).expect("verify xns_b1");

    let mut b2 = SsaModuleBuilder::new("xns_b2", X86_64);
    let mut f_strong = b2.begin_function(
        "foo",
        Linkage::External,
        CallingConv::C,
        vec![],
        SsaTypeTable::I32,
        false,
    );
    let bb4 = f_strong.new_block("entry");
    f_strong.set_entry(bb4);
    let c3 = f_strong.emit(
        bb4,
        SsaTypeTable::I32,
        Inst::ConstInt {
            ty: SsaTypeTable::I32,
            value: 3,
        },
    );
    f_strong.terminate(bb4, Term::Ret(Some(c3)));
    b2.finish_function(f_strong);
    let m_b2 = verify_ssa(b2.finish()).expect("verify xns_b2");

    let linked_b = link_ssa_modules("xns_b_out", &[m_b1, m_b2]).expect("link direction B");
    let foo_fid = linked_b
        .functions()
        .iter()
        .find(|(_, f)| f.name == "foo" && !f.is_declaration)
        .map(|(id, _)| utiny_ir::ssa::FuncId(id))
        .expect("strong func foo must exist in linked_b");
    assert_eq!(
        linked_b.symbol_visibility(SymbolRef::Func(foo_fid)),
        SymbolVisibility::Hidden,
        "Direction B: strong Default func foo must inherit Hidden from weak hidden alias @foo"
    );
}

#[test]
fn test_v2_w4b2_natural_struct_matches() {
    let target = TargetSpec::from_triple("x86_64-unknown-linux-gnu").expect("x86_64 target");
    let mut table = SsaTypeTable::new();
    let fields = vec![SsaTypeTable::I8, SsaTypeTable::I64, SsaTypeTable::I32];
    let nat_id = table.intern(SsaType::Struct {
        name: None,
        fields: fields.clone(),
        packed: false,
    });
    let nat_size = table.size_of(&target, nat_id).expect("nat size");
    let nat_offs: Vec<u64> = (0..fields.len())
        .map(|i| table.field_offset(&target, nat_id, i).expect("nat off"))
        .collect();
    assert!(table.natural_struct_matches(&target, &fields, false, &nat_offs, nat_size));
    assert!(!table.natural_struct_matches(&target, &fields, false, &nat_offs, nat_size + 1));
    assert!(!table.natural_struct_matches(&target, &fields, false, &[0, 4, 12], nat_size));
    assert!(!table.natural_struct_matches(&target, &fields, false, &[0, 8], nat_size));

    let pk_id = table.intern(SsaType::Struct {
        name: None,
        fields: fields.clone(),
        packed: true,
    });
    let pk_size = table.size_of(&target, pk_id).expect("pk size");
    let pk_offs: Vec<u64> = (0..fields.len())
        .map(|i| table.field_offset(&target, pk_id, i).expect("pk off"))
        .collect();
    assert!(table.natural_struct_matches(&target, &fields, true, &pk_offs, pk_size));
    assert!(!table.natural_struct_matches(&target, &fields, true, &nat_offs, nat_size));

    // Nested struct + array parity.
    let arr_id = table.intern(SsaType::Array {
        elem: SsaTypeTable::I16,
        len: 3,
    });
    let nested_fields = vec![nat_id, arr_id, SsaTypeTable::PTR];
    let nested_id = table.intern(SsaType::Struct {
        name: None,
        fields: nested_fields.clone(),
        packed: false,
    });
    let nested_size = table.size_of(&target, nested_id).expect("nested size");
    let nested_offs: Vec<u64> = (0..nested_fields.len())
        .map(|i| {
            table
                .field_offset(&target, nested_id, i)
                .expect("nested off")
        })
        .collect();
    assert!(table.natural_struct_matches(
        &target,
        &nested_fields,
        false,
        &nested_offs,
        nested_size
    ));
}

#[test]
fn test_v2_w8_8d_link_incomplete_array_extern_global() {
    let make_decl =
        |id: &str, name: &str, elem: utiny_ir::ssa::TypeId, len: u64, linkage: Linkage| {
            let mut mb = SsaModuleBuilder::new(id, "x86_64-unknown-linux-gnu");
            let arr_ty = mb.intern_type(SsaType::Array { elem, len });
            let gid = mb.add_global(GlobalData {
                name: name.to_owned(),
                ty: arr_ty,
                linkage,
                is_const: true,
                align: 1,
                section: None,
                init: if matches!(linkage, Linkage::ExternDecl | Linkage::ExternWeak) {
                    GlobalInit::Extern
                } else {
                    GlobalInit::Bytes(vec![1, 2, 3, 4])
                },
                span: None,
            });
            let _ = gid;
            verify_ssa(mb.finish()).expect("verify module")
        };

    // ExternDecl [0 x i8] followed by External [4 x i8]
    let m_decl_i8 = make_decl("decl", "tbl", SsaTypeTable::I8, 0, Linkage::ExternDecl);
    let m_def_i8 = make_decl("def", "tbl", SsaTypeTable::I8, 4, Linkage::External);
    let linked_fwd =
        link_ssa_modules("fwd", &[m_decl_i8.clone(), m_def_i8.clone()]).expect("decl then def");
    let (_, g_fwd) = linked_fwd
        .globals()
        .iter()
        .find(|(_, g)| g.name == "tbl")
        .expect("tbl present");
    assert_eq!(g_fwd.linkage, Linkage::External);
    assert_eq!(
        linked_fwd.types().get(g_fwd.ty),
        Some(&SsaType::Array {
            elem: SsaTypeTable::I8,
            len: 4
        })
    );

    // External [4 x i8] followed by ExternDecl [0 x i8]
    let linked_rev =
        link_ssa_modules("rev", &[m_def_i8.clone(), m_decl_i8.clone()]).expect("def then decl");
    let (_, g_rev) = linked_rev
        .globals()
        .iter()
        .find(|(_, g)| g.name == "tbl")
        .expect("tbl present");
    assert_eq!(g_rev.linkage, Linkage::External);
    assert_eq!(
        linked_rev.types().get(g_rev.ty),
        Some(&SsaType::Array {
            elem: SsaTypeTable::I8,
            len: 4
        })
    );

    // ExternDecl [0 x i8] followed by ExternDecl [4 x i8] upgrades to complete array type
    let m_decl4_i8 = make_decl("decl4", "tbl", SsaTypeTable::I8, 4, Linkage::ExternDecl);
    let linked_d =
        link_ssa_modules("dd", &[m_decl_i8.clone(), m_decl4_i8]).expect("decl0 then decl4");
    let (_, g_d) = linked_d
        .globals()
        .iter()
        .find(|(_, g)| g.name == "tbl")
        .expect("tbl present");
    assert_eq!(
        linked_d.types().get(g_d.ty),
        Some(&SsaType::Array {
            elem: SsaTypeTable::I8,
            len: 4
        })
    );

    // ExternDecl [0 x i8] + ExternWeak [4 x i8] in both orders must keep ExternDecl and [4 x i8].
    let m_weak4_i8 = make_decl("weak4", "tbl", SsaTypeTable::I8, 4, Linkage::ExternWeak);
    let linked_dw =
        link_ssa_modules("dw", &[m_decl_i8.clone(), m_weak4_i8.clone()]).expect("decl0 then weak4");
    let (_, g_dw) = linked_dw
        .globals()
        .iter()
        .find(|(_, g)| g.name == "tbl")
        .expect("tbl present");
    assert_eq!(g_dw.linkage, Linkage::ExternDecl);
    assert_eq!(
        linked_dw.types().get(g_dw.ty),
        Some(&SsaType::Array {
            elem: SsaTypeTable::I8,
            len: 4
        })
    );

    let linked_wd =
        link_ssa_modules("wd", &[m_weak4_i8, m_decl_i8.clone()]).expect("weak4 then decl0");
    let (_, g_wd) = linked_wd
        .globals()
        .iter()
        .find(|(_, g)| g.name == "tbl")
        .expect("tbl present");
    assert_eq!(g_wd.linkage, Linkage::ExternDecl);
    assert_eq!(
        linked_wd.types().get(g_wd.ty),
        Some(&SsaType::Array {
            elem: SsaTypeTable::I8,
            len: 4
        })
    );

    // Negative: element mismatch [0 x i32] vs [4 x i8] must still fail with E-SSA-GLOBAL
    let m_decl_i32 = make_decl("decl32", "tbl", SsaTypeTable::I32, 0, Linkage::ExternDecl);
    let err_elem = link_ssa_modules("bad_elem", &[m_decl_i32, m_def_i8.clone()])
        .expect_err("elem mismatch must fail")
        .finalize(&std::collections::BTreeMap::new());
    assert!(
        err_elem
            .diagnostics
            .iter()
            .any(|d| d.code == "E-SSA-GLOBAL"),
        "expected E-SSA-GLOBAL, got {:?}",
        err_elem.diagnostics
    );

    // Negative: non-zero length mismatch [2 x i8] vs [4 x i8] must still fail with E-SSA-GLOBAL
    let m_decl2_i8 = make_decl("decl2", "tbl", SsaTypeTable::I8, 2, Linkage::ExternDecl);
    let err_len = link_ssa_modules("bad_len", &[m_decl2_i8, m_def_i8])
        .expect_err("non-zero len mismatch must fail")
        .finalize(&std::collections::BTreeMap::new());
    assert!(
        err_len.diagnostics.iter().any(|d| d.code == "E-SSA-GLOBAL"),
        "expected E-SSA-GLOBAL, got {:?}",
        err_len.diagnostics
    );
}

#[test]
fn test_v2_w10_10c_thread_local_globals_serde_roundtrip() {
    let mut b = SsaModuleBuilder::new("tls_serde", "x86_64-unknown-linux-gnu");
    let g_tls = b.add_global(GlobalData {
        name: "tls_slot".to_owned(),
        ty: SsaTypeTable::I8,
        linkage: Linkage::ExternDecl,
        is_const: false,
        align: 1,
        section: None,
        init: GlobalInit::Extern,
        span: None,
    });
    let mut m = b.finish();
    m.set_global_thread_local(g_tls, true);
    let json = serde_json::to_vec(m.data()).expect("serialize tls module");
    let decoded: utiny_ir::ssa::SsaModuleData =
        serde_json::from_slice(&json).expect("deserialize tls module");
    let m_rt = utiny_ir::ssa::SsaModule::from_data(decoded);
    assert!(m_rt.is_global_thread_local(g_tls));

    let mut val = serde_json::to_value(m.data()).expect("to_value");
    if let Some(obj) = val.as_object_mut() {
        obj.remove("thread_local_globals");
    }
    let legacy: utiny_ir::ssa::SsaModuleData =
        serde_json::from_value(val).expect("deserialize legacy without thread_local_globals");
    assert!(legacy.thread_local_globals.is_empty());
}

// TEST-V2-W12-12A-LLVM-USED-01 (serde round-trip + legacy default)
#[test]
fn test_v2_w12_12a_linker_used_symbols_serde_roundtrip() {
    let mut b = SsaModuleBuilder::new("lu_serde", "x86_64-unknown-linux-gnu");
    b.add_global(GlobalData {
        name: "lu_slot".to_owned(),
        ty: SsaTypeTable::I32,
        linkage: Linkage::External,
        is_const: true,
        align: 4,
        section: None,
        init: GlobalInit::Int {
            ty: SsaTypeTable::I32,
            value: 5,
        },
        span: None,
    });
    let mut m = b.finish();
    m.set_linker_used_symbol("lu_slot", true);
    let json = serde_json::to_vec(m.data()).expect("serialize linker_used module");
    let decoded: utiny_ir::ssa::SsaModuleData =
        serde_json::from_slice(&json).expect("deserialize linker_used module");
    let m_rt = utiny_ir::ssa::SsaModule::from_data(decoded);
    assert!(m_rt.linker_used_symbols().contains("lu_slot"));

    let mut val = serde_json::to_value(m.data()).expect("to_value");
    if let Some(obj) = val.as_object_mut() {
        obj.remove("linker_used_symbols");
    }
    let legacy: utiny_ir::ssa::SsaModuleData =
        serde_json::from_value(val).expect("deserialize legacy without linker_used_symbols");
    assert!(legacy.linker_used_symbols.is_empty());
}
