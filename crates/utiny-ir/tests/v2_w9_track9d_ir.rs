//! Wave 9 Track 9D (`TEST-V2-W9-9D-IR-*`): genuine error-path and edge-case
//! tests for `SsaTypeTable::validate()` and `link_ssa_modules()`.

use serde_json::{Value, json};
use utiny_ir::ssa::arena::{SymbolRef, TypeId};
use utiny_ir::ssa::builder::SsaModuleBuilder;
use utiny_ir::ssa::inst::{CallingConv, Inst, Linkage, Term};
use utiny_ir::ssa::linker::link_ssa_modules;
use utiny_ir::ssa::module::{GlobalData, GlobalInit, SymbolAlias};
use utiny_ir::ssa::types::{MAX_SSA_TYPE_DEPTH, SsaType, SsaTypeTable};
use utiny_ir::ssa::verify::verify_ssa;

fn table_with_extra(extras: Vec<Value>) -> SsaTypeTable {
    let mut base: Value = serde_json::to_value(SsaTypeTable::new()).expect("serialize base table");
    let items = base
        .pointer_mut("/types/items")
        .and_then(Value::as_array_mut)
        .expect("Arena items array");
    items.extend(extras);
    serde_json::from_value(base).expect("deserialize mutated type table")
}

// TEST-V2-W9-9D-IR-TYPES-01
#[test]
fn test_v2_w9_9d_ir_type_table_validation_errors() {
    let empty_default = SsaTypeTable::default();
    assert!(!empty_default.is_empty());
    assert!(empty_default.validate().is_ok());

    // Corrupted builtin slot t0.
    let mut corrupted: Value =
        serde_json::to_value(SsaTypeTable::new()).expect("serialize base table");
    corrupted["types"]["items"][0] = json!({ "Int": { "bits": 32 } });
    let tt: SsaTypeTable = serde_json::from_value(corrupted).expect("deserialize corrupted table");
    assert!(tt.validate().is_err(), "corrupted builtin slot must fail");

    // Integer width out of bounds (0 and 129).
    let tt_zero = table_with_extra(vec![json!({ "Int": { "bits": 0 } })]);
    assert!(tt_zero.validate().is_err());
    let tt_wide = table_with_extra(vec![json!({ "Int": { "bits": 129 } })]);
    assert!(tt_wide.validate().is_err());

    // Out-of-bounds children for array, struct, func param, and func return.
    let tt_arr_oob = table_with_extra(vec![json!({ "Array": { "elem": 999, "len": 4 } })]);
    assert!(tt_arr_oob.validate().is_err());
    let tt_struct_oob = table_with_extra(vec![
        json!({ "Struct": { "name": null, "fields": [999], "packed": false } }),
    ]);
    assert!(tt_struct_oob.validate().is_err());
    let tt_fn_param_oob = table_with_extra(vec![
        json!({ "Func": { "params": [999], "ret": 0, "variadic": false } }),
    ]);
    assert!(tt_fn_param_oob.validate().is_err());
    let tt_fn_ret_oob = table_with_extra(vec![
        json!({ "Func": { "params": [], "ret": 999, "variadic": false } }),
    ]);
    assert!(tt_fn_ret_oob.validate().is_err());

    // Unsized void/func children and func returning func.
    let tt_void_arr = table_with_extra(vec![json!({ "Array": { "elem": 0, "len": 2 } })]);
    assert!(tt_void_arr.validate().is_err());
    let tt_fn_ret_fn = table_with_extra(vec![
        json!({ "Func": { "params": [], "ret": 0, "variadic": false } }),
        json!({ "Func": { "params": [], "ret": 9, "variadic": false } }),
    ]);
    assert!(tt_fn_ret_fn.validate().is_err());

    // Recursive by-value struct cycle.
    let tt_cycle = table_with_extra(vec![json!({
        "Struct": { "name": "Loop", "fields": [9], "packed": false }
    })]);
    assert!(tt_cycle.validate().is_err(), "recursive cycle must fail");

    // Exceeding MAX_SSA_TYPE_DEPTH.
    let mut chain = Vec::new();
    let base_len = SsaTypeTable::new().len();
    for i in 0..=(MAX_SSA_TYPE_DEPTH + 1) {
        let prev = if i == 0 {
            SsaTypeTable::I8.0
        } else {
            (base_len + i - 1) as u32
        };
        chain.push(json!({ "Array": { "elem": prev, "len": 1 } }));
    }
    let tt_deep = table_with_extra(chain);
    assert!(tt_deep.validate().is_err(), "over-deep nesting must fail");

    // Confirm valid f80 / struct / array interning stays accepted.
    let mut ok_tt = SsaTypeTable::new();
    let f80 = ok_tt.f80();
    let st = ok_tt.intern(SsaType::Struct {
        name: Some("Pair".to_owned()),
        fields: vec![f80, TypeId(SsaTypeTable::I64.0)],
        packed: false,
    });
    assert!(ok_tt.is_float(f80));
    assert_eq!(ok_tt.float_bits(f80), Some(80));
    assert!(ok_tt.is_sized(st));
    assert!(ok_tt.validate().is_ok());
}

fn make_verified_fn_module(
    mod_id: &str,
    triple: &str,
    fn_name: &str,
    linkage: Linkage,
    alias: Option<(&str, Linkage)>,
) -> utiny_ir::ssa::SsaModule<utiny_ir::ssa::Verified> {
    let mut b = SsaModuleBuilder::new(mod_id, triple);
    let mut fb = b.begin_function(
        fn_name,
        linkage,
        CallingConv::C,
        vec![("x", SsaTypeTable::I32), ("y", SsaTypeTable::I32)],
        SsaTypeTable::I32,
        false,
    );
    let bb = fb.new_block("entry");
    fb.set_entry(bb);
    let x = fb.param_value(0);
    let y = fb.param_value(1);
    let sum = fb.emit(
        bb,
        SsaTypeTable::I32,
        Inst::BinOp {
            op: utiny_ir::ssa::inst::BinOp::Add,
            lhs: x,
            rhs: y,
        },
    );
    fb.terminate(bb, Term::Ret(Some(sum)));
    let fid = b.finish_function(fb);
    if let Some((aname, alink)) = alias {
        b.add_alias(SymbolAlias {
            name: aname.to_owned(),
            target: SymbolRef::Func(fid),
            linkage: alink,
            span: None,
        });
    }
    verify_ssa(b.finish()).expect("verify module")
}

// TEST-V2-W9-9D-IR-LINKER-01
#[test]
fn test_v2_w9_9d_ir_linker_errors_and_alias_overrides() {
    let x86 = "x86_64-unknown-linux-gnu";
    let arm = "aarch64-unknown-linux-gnu";

    // Empty module slice.
    let err_empty = link_ssa_modules("empty", &[]).expect_err("empty link must fail");
    assert!(
        err_empty
            .items()
            .iter()
            .any(|d| d.code == "E-SSA-LINK-EMPTY")
    );

    // Target triple mismatch.
    let m1 = make_verified_fn_module("m1", x86, "f1", Linkage::External, None);
    let m2 = make_verified_fn_module("m2", arm, "f2", Linkage::External, None);
    let err_target =
        link_ssa_modules("mismatch", &[m1, m2]).expect_err("target mismatch must fail");
    assert!(
        err_target
            .items()
            .iter()
            .any(|d| d.code == "E-SSA-LINK-TARGET")
    );

    // Duplicate external alias.
    let a1 = make_verified_fn_module(
        "a1",
        x86,
        "impl1",
        Linkage::External,
        Some(("dup_a", Linkage::External)),
    );
    let a2 = make_verified_fn_module(
        "a2",
        x86,
        "impl2",
        Linkage::External,
        Some(("dup_a", Linkage::External)),
    );
    let err_dup = link_ssa_modules("dup", &[a1, a2]).expect_err("dup external alias must fail");
    assert!(err_dup.items().iter().any(|d| d.code == "E-SSA-LINK-DUP"));

    // Strong alias overriding a weak function definition (with parameters) and a weak alias.
    let weak_fn = make_verified_fn_module(
        "wf",
        x86,
        "target_sym",
        Linkage::Weak,
        Some(("wa_sym", Linkage::Weak)),
    );
    let strong_alias = make_verified_fn_module(
        "sa",
        x86,
        "strong_impl",
        Linkage::External,
        Some(("target_sym", Linkage::External)),
    );
    let strong_over_weak_alias = make_verified_fn_module(
        "sowa",
        x86,
        "strong_impl2",
        Linkage::External,
        Some(("wa_sym", Linkage::External)),
    );
    let linked = link_ssa_modules("override", &[weak_fn, strong_alias, strong_over_weak_alias])
        .expect("strong alias overrides weak fn and weak alias");
    assert!(
        linked
            .aliases()
            .iter()
            .any(|a| a.name == "target_sym" && a.linkage == Linkage::External)
    );
    assert!(
        linked
            .aliases()
            .iter()
            .any(|a| a.name == "wa_sym" && a.linkage == Linkage::External)
    );
    let weak_slot = linked
        .functions()
        .iter()
        .find(|(_, f)| f.name == "target_sym")
        .map(|(_, f)| f)
        .expect("kept weak slot as decl");
    assert!(weak_slot.is_declaration);
    assert_eq!(weak_slot.linkage, Linkage::ExternDecl);
    assert_eq!(weak_slot.params.len(), 2);

    // Weak global overridden by strong alias.
    let mut gb = SsaModuleBuilder::new("wg", x86);
    gb.add_global(GlobalData {
        name: "g_sym".to_owned(),
        ty: SsaTypeTable::I32,
        linkage: Linkage::Weak,
        is_const: false,
        align: 4,
        section: None,
        init: GlobalInit::Int {
            ty: SsaTypeTable::I32,
            value: 7,
        },
        span: None,
    });
    let wg = verify_ssa(gb.finish()).expect("verify weak global");
    let mut sb = SsaModuleBuilder::new("sg", x86);
    let sg_id = sb.add_global(GlobalData {
        name: "g_strong".to_owned(),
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
    sb.add_alias(SymbolAlias {
        name: "g_sym".to_owned(),
        target: SymbolRef::Global(sg_id),
        linkage: Linkage::External,
        span: None,
    });
    let sg = verify_ssa(sb.finish()).expect("verify strong alias");
    let linked_g = link_ssa_modules("g_override", &[wg, sg]).expect("link global override");
    let g_decl = linked_g
        .globals()
        .iter()
        .find(|(_, g)| g.name == "g_sym")
        .map(|(_, g)| g)
        .expect("weak global slot downgraded");
    assert_eq!(g_decl.linkage, Linkage::ExternDecl);
    assert!(matches!(g_decl.init, GlobalInit::Extern));
}

// TEST-V2-W10-10D-COV-IR-VERIFY-01
#[test]
fn test_v2_w10_10d_cov_verify_variadic_unsized() {
    let x86 = "x86_64-unknown-linux-gnu";
    let mut b = SsaModuleBuilder::new("vararg-unsized", x86);
    let callee = b.begin_function(
        "vf",
        Linkage::ExternDecl,
        CallingConv::C,
        vec![("n", SsaTypeTable::I32)],
        SsaTypeTable::VOID,
        true,
    );
    let callee_id = b.finish_function(callee);
    let mut f = b.begin_function(
        "caller",
        Linkage::External,
        CallingConv::C,
        vec![],
        SsaTypeTable::VOID,
        false,
    );
    let entry = f.new_block("entry");
    f.set_entry(entry);
    let n = f.emit(
        entry,
        SsaTypeTable::I32,
        utiny_ir::ssa::Inst::ConstInt {
            ty: SsaTypeTable::I32,
            value: 1,
        },
    );
    let bad = f.emit(
        entry,
        SsaTypeTable::VOID,
        utiny_ir::ssa::Inst::Call {
            callee: callee_id,
            args: vec![n],
        },
    );
    f.emit(
        entry,
        SsaTypeTable::VOID,
        utiny_ir::ssa::Inst::Call {
            callee: callee_id,
            args: vec![n, bad],
        },
    );
    f.terminate(entry, utiny_ir::ssa::Term::Ret(None));
    b.finish_function(f);
    let err = verify_ssa(b.finish()).expect_err("unsized variadic arg must fail");
    assert!(
        err.items()
            .iter()
            .any(|d| d.code == "E-SSA-CALL" && d.message.contains("variadic arg")),
        "expected E-SSA-CALL variadic arg diagnostic, got {:?}",
        err.items()
    );
}
