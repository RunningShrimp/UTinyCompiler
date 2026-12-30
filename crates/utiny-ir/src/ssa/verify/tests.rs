use utiny_abi::{FieldLayout, ScalarAbiKind, TypeLayout};

use crate::ssa::module::{SsaModule, SsaModuleData};
use crate::ssa::types::{SsaType, SsaTypeTable};
use crate::ssa::verify::verify_ssa;

fn make_byte_struct_module(size: u64, layout: TypeLayout) -> SsaModuleData {
    let mut data = SsaModuleData::new("abi_verify_test", "x86_64-unknown-linux-gnu");
    let arr = data.types.intern(SsaType::Array {
        elem: SsaTypeTable::I8,
        len: size,
    });
    let sty = data.types.intern(SsaType::Struct {
        name: Some("test_abi_rec".to_owned()),
        fields: vec![arr],
        packed: true,
    });
    data.abi_layouts.insert(sty, layout);
    data
}

#[test]
fn test_v2_w4_verify_abi_layouts_bounds_and_align() {
    let non_pow2 = make_byte_struct_module(
        8,
        TypeLayout {
            size: 8,
            align: 6,
            fields: Vec::new(),
        },
    );
    assert!(verify_ssa(SsaModule::from_data(non_pow2)).is_err());

    let zero_field = make_byte_struct_module(
        8,
        TypeLayout {
            size: 8,
            align: 4,
            fields: vec![FieldLayout {
                offset: 0,
                size: 0,
                kind: ScalarAbiKind::Int(8),
            }],
        },
    );
    assert!(verify_ssa(SsaModule::from_data(zero_field)).is_err());

    let oob_field = make_byte_struct_module(
        3,
        TypeLayout {
            size: 3,
            align: 1,
            fields: vec![FieldLayout {
                offset: 1,
                size: 4,
                kind: ScalarAbiKind::Int(32),
            }],
        },
    );
    assert!(verify_ssa(SsaModule::from_data(oob_field)).is_err());

    let overflow_field = make_byte_struct_module(
        8,
        TypeLayout {
            size: 8,
            align: 8,
            fields: vec![FieldLayout {
                offset: u64::MAX - 1,
                size: 4,
                kind: ScalarAbiKind::Int(32),
            }],
        },
    );
    assert!(verify_ssa(SsaModule::from_data(overflow_field)).is_err());

    let valid = make_byte_struct_module(
        8,
        TypeLayout {
            size: 8,
            align: 8,
            fields: vec![FieldLayout {
                offset: 0,
                size: 8,
                kind: ScalarAbiKind::Float(64),
            }],
        },
    );
    assert!(verify_ssa(SsaModule::from_data(valid)).is_ok());
}

#[test]
fn test_v2_w5_5d_verify_01_adversarial_invariants() {
    use crate::ssa::arena::{Arena, BlockId, FuncId, GlobalId, SymbolRef, TypeId, ValueId};
    use crate::ssa::inst::{
        AtomicOrdering, AtomicRmwOp, BinOp, FCmpPred, FpCastOp, GepIndex, ICmpPred,
        InlineAsmPayload, Inst, InstNode, Linkage, Term, TrapCode, UnaryOp, VaOp,
    };
    use crate::ssa::module::{
        GlobalData, GlobalInit, SsaBlock, SsaFunction, SsaParam, SymbolAlias, SymbolVisibility,
        ValueDef, ValueKind,
    };

    fn has_code(
        res: Result<
            crate::ssa::module::SsaModule<crate::ssa::module::Verified>,
            utiny_base::diagnostic_bag::DiagnosticBag,
        >,
        code: &str,
    ) -> bool {
        let bag = res.expect_err("expected verify_ssa error");
        bag.items().iter().any(|d| d.code == code)
    }

    fn make_func_data(name: &str, ret_ty: TypeId, params: Vec<TypeId>) -> SsaFunction {
        let mut f = SsaFunction {
            name: name.to_owned(),
            linkage: Linkage::External,
            calling_conv: crate::ssa::inst::CallingConv::C,
            params: Vec::new(),
            ret_ty,
            variadic: false,
            section: None,
            is_declaration: false,
            blocks: Arena::new(),
            values: Arena::new(),
            entry: None,
            span: None,
            debug_subprogram: None,
            is_noreturn: false,
            inline_hint: crate::ssa::module::InlineHint::None,
        };
        for (i, ty) in params.into_iter().enumerate() {
            let v = ValueId(f.values.alloc(ValueDef {
                ty,
                kind: ValueKind::Param { index: i as u32 },
            }));
            f.params.push(SsaParam {
                value: v,
                ty,
                name: format!("p{i}"),
                byval_align: None,
            });
        }
        let bb = BlockId(f.blocks.alloc(SsaBlock {
            name: "entry".to_owned(),
            insts: Vec::new(),
            term: Term::Unreachable,
        }));
        f.entry = Some(bb);
        f
    }

    fn push_inst(f: &mut SsaFunction, bb: BlockId, result_ty: TypeId, inst: Inst) -> ValueId {
        let index = f.blocks.get(bb.0).expect("bb").insts.len() as u32;
        let v = ValueId(f.values.alloc(ValueDef {
            ty: result_ty,
            kind: ValueKind::Inst { block: bb, index },
        }));
        f.blocks.get_mut(bb.0).expect("bb").insts.push(InstNode {
            result: v,
            result_ty,
            inst,
            debug_loc: None,
            span: None,
        });
        v
    }

    // 1. Bad target triple
    let bad_target = SsaModuleData::new("m", "no-such-arch-unknown-os");
    assert!(has_code(
        verify_ssa(SsaModule::from_data(bad_target)),
        "E-SSA-TARGET"
    ));

    // 2. Module-level: duplicate func, visibility, used_symbols, aliases, abi_layouts
    let mut d = SsaModuleData::new("m_mod", "x86_64-unknown-linux-gnu");
    let f_int = make_func_data("f_int", SsaTypeTable::I32, vec![SsaTypeTable::I32]);
    let mut f_priv = make_func_data("f_priv", SsaTypeTable::VOID, vec![]);
    f_priv.linkage = Linkage::Internal;
    f_priv.blocks.get_mut(0).unwrap().term = Term::Ret(None);
    let mut f_dup = make_func_data("f_int", SsaTypeTable::VOID, vec![]);
    f_dup.blocks.get_mut(0).unwrap().term = Term::Ret(None);
    let mut f_decl = make_func_data("f_decl", SsaTypeTable::VOID, vec![]);
    f_decl.linkage = Linkage::ExternDecl;
    f_decl.is_declaration = true;
    let fid_int = FuncId(d.functions.alloc(f_int));
    let fid_priv = FuncId(d.functions.alloc(f_priv));
    let _fid_dup = FuncId(d.functions.alloc(f_dup));
    let fid_decl = FuncId(d.functions.alloc(f_decl));
    d.functions
        .get_mut(fid_int.0)
        .unwrap()
        .blocks
        .get_mut(0)
        .unwrap()
        .term = Term::Ret(Some(ValueId(0)));

    let gid_priv = GlobalId(d.globals.alloc(GlobalData {
        name: "g_priv".to_owned(),
        ty: SsaTypeTable::I32,
        linkage: Linkage::Internal,
        is_const: false,
        align: 4,
        section: None,
        init: GlobalInit::ZeroInit,
        span: None,
    }));
    let gid_ext = GlobalId(d.globals.alloc(GlobalData {
        name: "g_ext".to_owned(),
        ty: SsaTypeTable::I32,
        linkage: Linkage::ExternDecl,
        is_const: false,
        align: 4,
        section: None,
        init: GlobalInit::Extern,
        span: None,
    }));
    d.abi_layouts.insert(
        TypeId(9999),
        TypeLayout {
            size: 4,
            align: 4,
            fields: vec![],
        },
    );
    d.abi_layouts.insert(
        SsaTypeTable::I32,
        TypeLayout {
            size: 8,
            align: 4,
            fields: vec![],
        },
    );
    d.symbol_visibilities
        .push((SymbolRef::Global(gid_priv), SymbolVisibility::Hidden));
    d.symbol_visibilities
        .push((SymbolRef::Global(gid_priv), SymbolVisibility::Default));
    d.symbol_visibilities
        .push((SymbolRef::Global(GlobalId(99)), SymbolVisibility::Hidden));
    d.symbol_visibilities
        .push((SymbolRef::Func(fid_priv), SymbolVisibility::Hidden));
    d.symbol_visibilities
        .push((SymbolRef::Func(FuncId(99)), SymbolVisibility::Hidden));
    d.alias_visibilities
        .insert("ghost_alias".to_owned(), SymbolVisibility::Hidden);
    d.alias_visibilities
        .insert("a_priv".to_owned(), SymbolVisibility::Hidden);
    d.used_symbols.push(SymbolRef::Global(GlobalId(99)));
    d.used_symbols.push(SymbolRef::Func(FuncId(99)));
    d.aliases.push(SymbolAlias {
        name: String::new(),
        target: SymbolRef::Func(fid_int),
        linkage: Linkage::External,
        span: None,
    });
    d.aliases.push(SymbolAlias {
        name: "a_priv".to_owned(),
        target: SymbolRef::Func(fid_int),
        linkage: Linkage::Internal,
        span: None,
    });
    d.aliases.push(SymbolAlias {
        name: "a_priv".to_owned(),
        target: SymbolRef::Global(gid_ext),
        linkage: Linkage::ExternDecl,
        span: None,
    });
    d.aliases.push(SymbolAlias {
        name: "f_int".to_owned(),
        target: SymbolRef::Func(fid_decl),
        linkage: Linkage::External,
        span: None,
    });
    let bag = verify_ssa(SsaModule::from_data(d)).expect_err("module errors");
    for code in [
        "E-SSA-FUNC",
        "E-SSA-TYPE",
        "E-SSA-VISIBILITY",
        "E-SSA-GLOBAL",
        "E-SSA-ALIAS",
    ] {
        assert!(bag.items().iter().any(|x| x.code == code), "missing {code}");
    }

    // 3. Globals and GlobalInit mismatches
    let mut gmod = SsaModuleData::new("m_glob", "x86_64-unknown-linux-gnu");
    let arr2_i8 = gmod.types.intern(SsaType::Array {
        elem: SsaTypeTable::I8,
        len: 2,
    });
    let arr2_i32 = gmod.types.intern(SsaType::Array {
        elem: SsaTypeTable::I32,
        len: 2,
    });
    let st_pair = gmod.types.intern(SsaType::Struct {
        name: Some("pair".to_owned()),
        fields: vec![SsaTypeTable::I32, SsaTypeTable::F32],
        packed: false,
    });
    for (name, ty, align, init) in [
        ("g_dup", SsaTypeTable::I32, 4, GlobalInit::ZeroInit),
        ("g_dup", SsaTypeTable::I32, 3, GlobalInit::Extern),
        ("g_void", SsaTypeTable::VOID, 1, GlobalInit::ZeroInit),
        (
            "g_ext_in_agg",
            arr2_i32,
            4,
            GlobalInit::Aggregate(vec![GlobalInit::Extern]),
        ),
        ("g_bytes", arr2_i8, 1, GlobalInit::Bytes(vec![1, 2, 3])),
        (
            "g_int",
            SsaTypeTable::I8,
            1,
            GlobalInit::Int {
                ty: SsaTypeTable::I8,
                value: 999,
            },
        ),
        (
            "g_flt",
            SsaTypeTable::F32,
            4,
            GlobalInit::Float {
                ty: SsaTypeTable::F64,
                bits: 0,
            },
        ),
        (
            "g_sym",
            SsaTypeTable::I8,
            1,
            GlobalInit::SymbolAddr(SymbolRef::Func(FuncId(77))),
        ),
        (
            "g_struct",
            st_pair,
            4,
            GlobalInit::Aggregate(vec![GlobalInit::Int {
                ty: SsaTypeTable::I32,
                value: 1,
            }]),
        ),
        (
            "g_agg_bad",
            SsaTypeTable::I32,
            4,
            GlobalInit::Aggregate(vec![]),
        ),
        (
            "g_ptr_int",
            SsaTypeTable::PTR,
            8,
            GlobalInit::Int {
                ty: SsaTypeTable::PTR,
                value: 0x1_0000_0000_0000_0000,
            },
        ),
    ] {
        gmod.globals.alloc(GlobalData {
            name: name.to_owned(),
            ty,
            linkage: Linkage::External,
            is_const: false,
            align,
            section: None,
            init,
            span: None,
        });
    }
    assert!(has_code(
        verify_ssa(SsaModule::from_data(gmod)),
        "E-SSA-GLOBAL"
    ));

    // 4. Function-level structural errors (bad ret/param/linkage/entry/orphan/CallBr/Phi)
    let mut fmod = SsaModuleData::new("m_fn", "x86_64-unknown-linux-gnu");
    let fn_ty = fmod.types.intern(SsaType::Func {
        params: vec![],
        ret: SsaTypeTable::VOID,
        variadic: false,
    });
    let mut bad_ret = make_func_data("bad_ret", fn_ty, vec![SsaTypeTable::VOID]);
    bad_ret.linkage = Linkage::ExternDecl;
    bad_ret.values.alloc(ValueDef {
        ty: SsaTypeTable::I32,
        kind: ValueKind::Param { index: 99 },
    });
    fmod.functions.alloc(bad_ret);

    let mut no_entry = make_func_data("no_entry", SsaTypeTable::VOID, vec![]);
    no_entry.entry = None;
    fmod.functions.alloc(no_entry);

    let mut oob_entry = make_func_data("oob_entry", SsaTypeTable::VOID, vec![]);
    oob_entry.entry = Some(BlockId(99));
    fmod.functions.alloc(oob_entry);

    let mut dup_def = make_func_data("dup_def", SsaTypeTable::VOID, vec![]);
    let bb0 = BlockId(0);
    let bb1 = BlockId(dup_def.blocks.alloc(SsaBlock {
        name: "b1".to_owned(),
        insts: Vec::new(),
        term: Term::Ret(None),
    }));
    let p_i32 = ValueId(dup_def.values.alloc(ValueDef {
        ty: SsaTypeTable::I32,
        kind: ValueKind::Param { index: 0 },
    }));
    dup_def.params.push(SsaParam {
        name: "p0".to_owned(),
        ty: SsaTypeTable::I32,
        value: p_i32,
        byval_align: None,
    });
    dup_def.blocks.get_mut(0).unwrap().insts.push(InstNode {
        result: p_i32,
        result_ty: SsaTypeTable::F32,
        inst: Inst::ConstInt {
            ty: SsaTypeTable::I32,
            value: 0,
        },
        debug_loc: None,
        span: None,
    });
    dup_def.blocks.get_mut(0).unwrap().insts.push(InstNode {
        result: ValueId(999),
        result_ty: fn_ty,
        inst: Inst::ConstNull,
        debug_loc: None,
        span: None,
    });
    dup_def.blocks.get_mut(0).unwrap().term = Term::CallBr {
        asm: InlineAsmPayload {
            template: String::new(),
            constraints: String::new(),
            args: vec![p_i32],
            arg_types: vec![],
            arg_elem_types: vec![],
            side_effects: false,
            align_stack: false,
            dialect: crate::ssa::inst::AsmDialect::Att,
        },
        ret_ty: fn_ty,
        result: ValueId(888),
        normal: bb1,
        indirect: vec![BlockId(55)],
    };
    dup_def.blocks.get_mut(1).unwrap().insts.push(InstNode {
        result: ValueId(dup_def.values.alloc(ValueDef {
            ty: SsaTypeTable::VOID,
            kind: ValueKind::Inst {
                block: bb1,
                index: 0,
            },
        })),
        result_ty: SsaTypeTable::VOID,
        inst: Inst::Phi {
            incoming: vec![(bb0, p_i32), (bb0, p_i32), (BlockId(77), ValueId(666))],
        },
        debug_loc: None,
        span: None,
    });
    // Non-phi followed by phi, missing pred, wrong type, dominance fail
    let bb2 = BlockId(dup_def.blocks.alloc(SsaBlock {
        name: "b2".to_owned(),
        insts: Vec::new(),
        term: Term::Ret(None),
    }));
    let fval = push_inst(
        &mut dup_def,
        bb0,
        SsaTypeTable::F32,
        Inst::ConstFloat {
            ty: SsaTypeTable::F32,
            bits: 0,
        },
    );
    dup_def.blocks.get_mut(1).unwrap().term = Term::Br(bb2);
    let nonphi_res = push_inst(
        &mut dup_def,
        bb2,
        SsaTypeTable::I32,
        Inst::ConstInt {
            ty: SsaTypeTable::I32,
            value: 1,
        },
    );
    let late_phi = ValueId(dup_def.values.alloc(ValueDef {
        ty: SsaTypeTable::I32,
        kind: ValueKind::Inst {
            block: bb2,
            index: 1,
        },
    }));
    dup_def.blocks.get_mut(2).unwrap().insts.push(InstNode {
        result: late_phi,
        result_ty: SsaTypeTable::I32,
        inst: Inst::Phi {
            incoming: vec![(bb1, fval)],
        },
        debug_loc: None,
        span: None,
    });
    let _ = nonphi_res;
    fmod.functions.alloc(dup_def);
    let fbag = verify_ssa(SsaModule::from_data(fmod)).expect_err("func errors");
    for code in [
        "E-SSA-FUNC",
        "E-SSA-BLOCK-OOB",
        "E-SSA-PHI-PLACEMENT",
        "E-SSA-PHI-DUP-PRED",
        "E-SSA-PHI-PRED",
        "E-SSA-UNDEF-VALUE",
        "E-SSA-ASM",
        "E-SSA-ASM-TYPE",
    ] {
        assert!(
            fbag.items().iter().any(|x| x.code == code),
            "missing {code}"
        );
    }

    // 5. Exhaustive verify_inst_types + verify_gep_indices + verify_call_sig + verify_term_types
    let mut imod = SsaModuleData::new("m_inst", "x86_64-unknown-linux-gnu");
    let st_cmpx = imod.types.intern(SsaType::Struct {
        name: None,
        fields: vec![SsaTypeTable::I32, SsaTypeTable::I1],
        packed: false,
    });
    let arr_i32 = imod.types.intern(SsaType::Array {
        elem: SsaTypeTable::I32,
        len: 2,
    });
    let st_rec = imod.types.intern(SsaType::Struct {
        name: Some("rec".to_owned()),
        fields: vec![SsaTypeTable::I32, arr_i32],
        packed: false,
    });
    let callee_fn = make_func_data("callee", SsaTypeTable::I32, vec![SsaTypeTable::I32]);
    let mut callee_var = make_func_data("callee_var", SsaTypeTable::VOID, vec![SsaTypeTable::I32]);
    callee_var.variadic = true;
    let callee_id = FuncId(imod.functions.alloc(callee_fn));
    let callee_var_id = FuncId(imod.functions.alloc(callee_var));
    imod.functions
        .get_mut(callee_id.0)
        .unwrap()
        .blocks
        .get_mut(0)
        .unwrap()
        .term = Term::Ret(Some(ValueId(0)));
    imod.functions
        .get_mut(callee_var_id.0)
        .unwrap()
        .blocks
        .get_mut(0)
        .unwrap()
        .term = Term::Ret(None);

    let mut f = make_func_data(
        "bad_insts",
        SsaTypeTable::I32,
        vec![SsaTypeTable::I32, SsaTypeTable::F32, SsaTypeTable::PTR],
    );
    let (vi, vf, vp) = (ValueId(0), ValueId(1), ValueId(2));
    let bb = BlockId(0);
    let bad_insts: Vec<(TypeId, Inst)> = vec![
        (
            SsaTypeTable::I8,
            Inst::ConstInt {
                ty: SsaTypeTable::I8,
                value: 999,
            },
        ),
        (
            SsaTypeTable::I32,
            Inst::ConstFloat {
                ty: SsaTypeTable::F32,
                bits: 0,
            },
        ),
        (SsaTypeTable::I32, Inst::ConstNull),
        (
            SsaTypeTable::I32,
            Inst::ConstAddr {
                sym: SymbolRef::Func(FuncId(99)),
            },
        ),
        (
            SsaTypeTable::I32,
            Inst::BinOp {
                op: BinOp::FAdd,
                lhs: vi,
                rhs: vf,
            },
        ),
        (
            SsaTypeTable::I32,
            Inst::UnaryOp {
                op: UnaryOp::FNeg,
                operand: vi,
            },
        ),
        (
            SsaTypeTable::I32,
            Inst::ICmp {
                pred: ICmpPred::Eq,
                lhs: vi,
                rhs: vf,
            },
        ),
        (
            SsaTypeTable::I32,
            Inst::FCmp {
                pred: FCmpPred::Oeq,
                lhs: vi,
                rhs: vf,
            },
        ),
        (
            SsaTypeTable::I32,
            Inst::Select {
                cond: vi,
                then_val: vf,
                else_val: vi,
            },
        ),
        (
            SsaTypeTable::I64,
            Inst::Trunc {
                val: vi,
                to: SsaTypeTable::I64,
            },
        ),
        (
            SsaTypeTable::I8,
            Inst::ZExt {
                val: vi,
                to: SsaTypeTable::I8,
            },
        ),
        (
            SsaTypeTable::I32,
            Inst::FpCast {
                op: FpCastOp::FpExt,
                val: vf,
                to: SsaTypeTable::F32,
            },
        ),
        (
            SsaTypeTable::I64,
            Inst::BitCast {
                val: vi,
                to: SsaTypeTable::I64,
            },
        ),
        (
            SsaTypeTable::F32,
            Inst::PtrToInt {
                val: vi,
                to: SsaTypeTable::F32,
            },
        ),
        (
            SsaTypeTable::I32,
            Inst::IntToPtr {
                val: vf,
                to: SsaTypeTable::I32,
            },
        ),
        (
            SsaTypeTable::I32,
            Inst::Alloca {
                ty: SsaTypeTable::VOID,
                align: 3,
                count: Some(vf),
            },
        ),
        (
            SsaTypeTable::I32,
            Inst::Load {
                ptr: vi,
                ty: SsaTypeTable::I32,
                align: 3,
                volatile: false,
                atomic: Some(AtomicOrdering::Release),
            },
        ),
        (
            SsaTypeTable::I32,
            Inst::Store {
                ptr: vi,
                val: vi,
                align: 3,
                volatile: false,
                atomic: Some(AtomicOrdering::Acquire),
            },
        ),
        (
            SsaTypeTable::F32,
            Inst::AtomicRmw {
                op: AtomicRmwOp::Add,
                ptr: vi,
                val: vf,
                ordering: AtomicOrdering::Relaxed,
            },
        ),
        (
            st_cmpx,
            Inst::CmpXchg {
                ptr: vi,
                expected: vi,
                new_val: vf,
                success: AtomicOrdering::Relaxed,
                failure: AtomicOrdering::SeqCst,
            },
        ),
        (
            SsaTypeTable::I32,
            Inst::Fence {
                ordering: AtomicOrdering::Relaxed,
            },
        ),
        (
            SsaTypeTable::I32,
            Inst::Gep {
                base: vi,
                base_ty: SsaTypeTable::VOID,
                indices: vec![],
            },
        ),
        (
            SsaTypeTable::PTR,
            Inst::Gep {
                base: vp,
                base_ty: st_rec,
                indices: vec![GepIndex::Elem(vf), GepIndex::Field(9), GepIndex::Elem(vi)],
            },
        ),
        (
            SsaTypeTable::PTR,
            Inst::Gep {
                base: vp,
                base_ty: SsaTypeTable::I32,
                indices: vec![GepIndex::Elem(vi), GepIndex::Field(0)],
            },
        ),
        (
            SsaTypeTable::F32,
            Inst::ExtractValue {
                agg: vi,
                agg_ty: st_rec,
                indices: vec![],
            },
        ),
        (
            SsaTypeTable::I32,
            Inst::InsertValue {
                agg: vi,
                agg_ty: st_rec,
                val: vf,
                indices: vec![0],
            },
        ),
        (
            SsaTypeTable::I32,
            Inst::Memcpy {
                dst: vi,
                src: vp,
                len: vf,
                volatile: false,
                allow_overlap: false,
            },
        ),
        (
            SsaTypeTable::I32,
            Inst::Memset {
                dst: vi,
                val: vi,
                len: vf,
                volatile: false,
            },
        ),
        (
            SsaTypeTable::VOID,
            Inst::Call {
                callee: FuncId(99),
                args: vec![],
            },
        ),
        (
            SsaTypeTable::I32,
            Inst::Call {
                callee: callee_id,
                args: vec![vf, vi],
            },
        ),
        (
            SsaTypeTable::I32,
            Inst::Call {
                callee: callee_id,
                args: vec![vf],
            },
        ),
        (
            SsaTypeTable::I32,
            Inst::CallIndirect {
                callee: vi,
                sig: SsaTypeTable::I32,
                args: vec![],
            },
        ),
        (
            SsaTypeTable::I32,
            Inst::VaCtl {
                op: VaOp::Copy,
                ap: vi,
                src: None,
            },
        ),
        (
            SsaTypeTable::VOID,
            Inst::VaArg {
                ap: vi,
                ty: SsaTypeTable::VOID,
            },
        ),
        (
            SsaTypeTable::VOID,
            Inst::InlineAsm(InlineAsmPayload {
                template: "nop".to_owned(),
                constraints: String::new(),
                args: vec![vi],
                arg_types: vec![SsaTypeTable::F32],
                arg_elem_types: vec![Some(SsaTypeTable::VOID), None],
                side_effects: false,
                align_stack: false,
                dialect: crate::ssa::inst::AsmDialect::Att,
            }),
        ),
        (
            SsaTypeTable::VOID,
            Inst::InlineAsm(InlineAsmPayload {
                template: "nop".to_owned(),
                constraints: String::new(),
                args: vec![vi],
                arg_types: vec![SsaTypeTable::I32],
                arg_elem_types: vec![Some(SsaTypeTable::VOID)],
                side_effects: false,
                align_stack: false,
                dialect: crate::ssa::inst::AsmDialect::Att,
            }),
        ),
    ];
    for (rty, inst) in bad_insts {
        push_inst(&mut f, bb, rty, inst);
    }
    // Also cover Switch bad scrutinee / CondBr / Ret / Trap / missing Phi pred
    let v_i8 = push_inst(
        &mut f,
        bb,
        SsaTypeTable::I8,
        Inst::ConstInt {
            ty: SsaTypeTable::I8,
            value: 0,
        },
    );
    let bb_t1 = BlockId(f.blocks.alloc(SsaBlock {
        name: "t1".to_owned(),
        insts: Vec::new(),
        term: Term::CondBr {
            cond: vi,
            then_bb: bb,
            else_bb: bb,
        },
    }));
    let bb_t2 = BlockId(f.blocks.alloc(SsaBlock {
        name: "t2".to_owned(),
        insts: Vec::new(),
        term: Term::Switch {
            scrutinee: vf,
            default_bb: bb,
            cases: vec![],
        },
    }));
    let bb_t3 = BlockId(f.blocks.alloc(SsaBlock {
        name: "t3".to_owned(),
        insts: Vec::new(),
        term: Term::Switch {
            scrutinee: v_i8,
            default_bb: bb,
            cases: vec![(1, bb), (1, bb), (999, bb)],
        },
    }));
    let bb_t4 = BlockId(f.blocks.alloc(SsaBlock {
        name: "t4".to_owned(),
        insts: Vec::new(),
        term: Term::Trap(TrapCode::Unreachable),
    }));
    let _ = (bb_t1, bb_t2, bb_t3, bb_t4);
    f.blocks.get_mut(0).unwrap().term = Term::Ret(Some(vf));
    imod.functions.alloc(f);
    let ibag = verify_ssa(SsaModule::from_data(imod)).expect_err("inst errors");
    for code in [
        "E-SSA-TYPE",
        "E-SSA-GEP",
        "E-SSA-CALL",
        "E-SSA-RET",
        "E-SSA-ASM-TYPE",
    ] {
        assert!(
            ibag.items().iter().any(|x| x.code == code),
            "missing {code}"
        );
    }
}
