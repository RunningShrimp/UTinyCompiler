//! M1 Strict TDD Suite for ADR-017: Polyglot `utiny.ir.v2` & `utiny-vm64-v2` Extensions
//! and `utiny-core` Offline Workspace Discovery (`pyproject.toml`, `CMakeLists.txt`, `Cargo.toml`).

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use utiny_core::diagnostic::SourceSpan;
use utiny_core::numerics::{DATA_MODEL_VERSION, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION};
use utiny_core::project::{
    CPP20_PROFILE, PY3_PROFILE, ProjectInput, RUST2024_PROFILE, TARGET_VM64_V2,
};
use utiny_core::workspace::DiscoveryMode;
use utiny_ir::v2::{
    BlockIrV2, DetBigInt, DynBinaryOp, DynContainerOp, DynLiteral, DynUnaryOp, DynVal, ExportFunc,
    FunctionIrV2, ImportFunc, InstructionV2, IntOp, ModuleIrV2, NominalId, OverflowMode,
    ProgramIrV2, Qualifiers, RunLimitsV2, StdlibBuiltinOp, TaggedVariantDef, TerminatorV2,
    TypeKind, TypeTable, VmValue, execute_v2_with_output, link_modules_v2, verify_ir_v2,
    verify_module_ir_v2,
};

fn span(file: &str, start: usize, end: usize) -> SourceSpan {
    SourceSpan {
        file: file.to_owned(),
        start,
        end,
    }
}

fn nominal(name: &str) -> NominalId {
    NominalId {
        profile: "c11/0.3".to_owned(),
        file: "test.src".to_owned(),
        name: name.to_owned(),
        def_digest: format!("sha256:def-{name}"),
    }
}

fn wrap_program(table: TypeTable, functions: Vec<FunctionIrV2>) -> ProgramIrV2 {
    let type_table_digest = table.digest();
    let aggregate_layout_digest = table.aggregate_layout_digest();
    ProgramIrV2 {
        target: TARGET_VM64_V2.to_owned(),
        snapshot_id: "sha256:0000000000000000000000000000000000000000000000000000000000000001"
            .to_owned(),
        data_model_version: DATA_MODEL_VERSION.to_owned(),
        type_rules_version: TYPE_RULES_VERSION.to_owned(),
        numeric_semantics_version: NUMERIC_SEMANTICS_VERSION.to_owned(),
        type_table_digest,
        aggregate_layout_digest,
        type_table: table,
        functions,
        itables: Vec::new(),
        asm_units: Vec::new(),
        extern_imports: Vec::new(),
        lazy_functions: BTreeMap::new(),
        exports: Default::default(),
    }
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let dir = std::env::temp_dir().join(format!(
            "utiny-m1-polyglot-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }

    fn write(&self, rel: &str, content: &str) -> PathBuf {
        let p = self.0.join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).expect("create parent");
        }
        fs::write(&p, content).expect("write file");
        p
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

// ============================================================================
// 1. TaggedEnum: positive execution + verifier negatives (V-01..V-05, V-14)
// ============================================================================

#[test]
fn test_ir_v2_tagged_enum_positive_and_negative() {
    let mut table = TypeTable::new_v2();
    let i32_ty = table.i32_id();
    let u32_ty = table.u32_id();
    let str_ty = table.string_id();
    let res_ty = table.intern(TypeKind::TaggedEnum {
        nominal_id: nominal("ResultI32"),
        variants: vec![
            TaggedVariantDef {
                name: "Ok".to_owned(),
                tag: 0,
                payload: vec![i32_ty],
            },
            TaggedVariantDef {
                name: "Err".to_owned(),
                tag: 1,
                payload: vec![str_ty],
            },
        ],
    });
    assert!(table.is_comparable(res_ty));

    // Positive: construct Ok(42), inspect tag (0), extract payload (42), return 42 + tag
    let main_fn = FunctionIrV2 {
        name: "main".to_owned(),
        params: vec![],
        results: vec![i32_ty],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::Local(0, res_ty),
                InstructionV2::ConstInt {
                    ty: i32_ty,
                    bits: 42,
                },
                InstructionV2::MakeTaggedEnum {
                    ty: res_ty,
                    variant_idx: 0,
                },
                InstructionV2::StoreLocal(0),
                InstructionV2::LoadLocal(0),
                InstructionV2::TaggedEnumTag { ty: res_ty },
                InstructionV2::CastAt {
                    from: u32_ty,
                    to: i32_ty,
                    mode: utiny_ir::v2::CastMode::IntToInt,
                    source: span("a.rs", 1, 2),
                },
                InstructionV2::LoadLocal(0),
                InstructionV2::TaggedEnumPayloadAt {
                    ty: res_ty,
                    variant_idx: 0,
                    field_idx: 0,
                    source: span("a.rs", 3, 4),
                },
                InstructionV2::IntOpAt {
                    ty: i32_ty,
                    op: IntOp::Add,
                    overflow: OverflowMode::Checked,
                    source: span("a.rs", 4, 5),
                },
            ],
            terminator: TerminatorV2::Return { count: 1 },
        }],
    };
    let prog = wrap_program(table.clone(), vec![main_fn]);
    let verified = verify_ir_v2(prog, "c11/0.3").expect("valid tagged enum IR");
    let exec = execute_v2_with_output(&verified, RunLimitsV2::default()).expect("exec ok");
    assert_eq!(exec.values[0].display_cli(), "42");

    // V-14: Runtime tag mismatch -> E-VM-ENUM-TAG
    let bad_tag_fn = FunctionIrV2 {
        name: "main".to_owned(),
        params: vec![],
        results: vec![i32_ty],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::ConstString(b"boom".to_vec()),
                InstructionV2::MakeTaggedEnum {
                    ty: res_ty,
                    variant_idx: 1,
                },
                InstructionV2::TaggedEnumPayloadAt {
                    ty: res_ty,
                    variant_idx: 0,
                    field_idx: 0,
                    source: span("a.rs", 10, 14),
                },
            ],
            terminator: TerminatorV2::Return { count: 1 },
        }],
    };
    let v_bad = verify_ir_v2(wrap_program(table.clone(), vec![bad_tag_fn]), "c11/0.3")
        .expect("statically well-typed");
    let err = execute_v2_with_output(&v_bad, RunLimitsV2::default()).unwrap_err();
    assert_eq!(err.code, "E-VM-ENUM-TAG");

    // V-01: Empty variants / duplicate tags -> E-IR-TAGGED-ENUM
    let mut t_empty = TypeTable::new_v2();
    t_empty.intern(TypeKind::TaggedEnum {
        nominal_id: nominal("Empty"),
        variants: vec![],
    });
    assert_eq!(t_empty.validate().unwrap_err().code, "E-IR-TAGGED-ENUM");

    let mut t_dup = TypeTable::new_v2();
    t_dup.intern(TypeKind::TaggedEnum {
        nominal_id: nominal("Dup"),
        variants: vec![
            TaggedVariantDef {
                name: "A".to_owned(),
                tag: 7,
                payload: vec![],
            },
            TaggedVariantDef {
                name: "B".to_owned(),
                tag: 7,
                payload: vec![],
            },
        ],
    });
    assert_eq!(t_dup.validate().unwrap_err().code, "E-IR-TAGGED-ENUM");

    // V-03: Direct by-value cycle in TaggedEnum -> E-IR-TYPE-CYCLE
    let mut t_cyc = TypeTable::new_v2();
    let cyc_id = t_cyc.push_raw(TypeKind::Unit);
    t_cyc.set_entry(
        cyc_id,
        TypeKind::TaggedEnum {
            nominal_id: nominal("Cycle"),
            variants: vec![TaggedVariantDef {
                name: "SelfWrap".to_owned(),
                tag: 0,
                payload: vec![cyc_id],
            }],
        },
    );
    assert_eq!(t_cyc.validate().unwrap_err().code, "E-IR-TYPE-CYCLE");

    // Indirect recursive TaggedEnum via Pointer MUST succeed!
    let mut t_rec = TypeTable::new_v2();
    let list_id = t_rec.push_raw(TypeKind::Unit);
    let ptr_list = t_rec.intern(TypeKind::Pointer {
        target: list_id,
        qualifiers: Qualifiers::default(),
        allow_arithmetic: false,
    });
    t_rec.set_entry(
        list_id,
        TypeKind::TaggedEnum {
            nominal_id: nominal("List"),
            variants: vec![
                TaggedVariantDef {
                    name: "Nil".to_owned(),
                    tag: 0,
                    payload: vec![],
                },
                TaggedVariantDef {
                    name: "Cons".to_owned(),
                    tag: 1,
                    payload: vec![t_rec.i32_id(), ptr_list],
                },
            ],
        },
    );
    t_rec
        .validate()
        .expect("pointer-indirected TaggedEnum is valid");

    // V-04: Out-of-bounds variant_idx -> E-IR-TAGGED-ENUM
    let oob_fn = FunctionIrV2 {
        name: "main".to_owned(),
        params: vec![],
        results: vec![i32_ty],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::MakeTaggedEnum {
                    ty: res_ty,
                    variant_idx: 9,
                },
                InstructionV2::Drop,
                InstructionV2::ConstInt {
                    ty: i32_ty,
                    bits: 0,
                },
            ],
            terminator: TerminatorV2::Return { count: 1 },
        }],
    };
    let err = verify_ir_v2(wrap_program(table, vec![oob_fn]), "c11/0.3").unwrap_err();
    assert_eq!(err.code, "E-IR-TAGGED-ENUM");
}

// ============================================================================
// 2. DynValue + DetBigInt: arbitrary precision, insertion-ordered dict, objects, CallDyn
// ============================================================================

#[test]
fn test_ir_v2_dyn_value_bigint_containers_and_negatives() {
    // Pure std DetBigInt unit sanity: 10^30 + 10^30 and Python floor division (-7 // 2 == -4, -7 % 2 == 1)
    let a = DetBigInt::parse_decimal("1000000000000000000000000000000").unwrap();
    let b = DetBigInt::parse_decimal("234567890123456789012345678901").unwrap();
    assert_eq!(
        a.checked_add(&b).unwrap().to_decimal(),
        "1234567890123456789012345678901"
    );
    let neg7 = DetBigInt::from_i64(-7);
    let two = DetBigInt::from_i64(2);
    let (q, r) = neg7.floor_div_mod(&two).unwrap();
    assert_eq!(q.to_decimal(), "-4");
    assert_eq!(r.to_decimal(), "1");

    let mut table = TypeTable::new_v2();
    let i32_ty = table.i32_id();
    let dyn_ty = table.intern(TypeKind::DynValue);
    assert!(!table.is_comparable(dyn_ty));

    // Helper function fn(x: DynValue) -> DynValue { x * 3 }
    let triple_fn = FunctionIrV2 {
        name: "triple".to_owned(),
        params: vec![dyn_ty],
        results: vec![dyn_ty],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::LoadLocal(0),
                InstructionV2::DynConst {
                    lit: DynLiteral::BigInt("3".to_owned()),
                },
                InstructionV2::DynBinaryAt {
                    op: DynBinaryOp::Mul,
                    source: span("p.py", 1, 5),
                },
            ],
            terminator: TerminatorV2::Return { count: 1 },
        }],
    };
    let func_ty = table.intern(TypeKind::Func {
        params: vec![dyn_ty],
        results: vec![dyn_ty],
        is_closure: false,
    });

    // main: build big int, call boxed func, build insertion-ordered dict {"b": 1, "a": 2},
    // print str(keys), return unboxed i32(triple(14)) == 42
    let main_fn = FunctionIrV2 {
        name: "main".to_owned(),
        params: vec![],
        results: vec![i32_ty],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                // Dict insertion order check: {"b": 1, "a": 2} -> keys == ['b', 'a']
                InstructionV2::DynConst {
                    lit: DynLiteral::Str(b"b".to_vec()),
                },
                InstructionV2::DynConst {
                    lit: DynLiteral::BigInt("1".to_owned()),
                },
                InstructionV2::DynConst {
                    lit: DynLiteral::Str(b"a".to_vec()),
                },
                InstructionV2::DynConst {
                    lit: DynLiteral::BigInt("2".to_owned()),
                },
                InstructionV2::DynContainerAt {
                    op: DynContainerOp::MakeDict,
                    arity: 2,
                    source: span("p.py", 10, 20),
                },
                InstructionV2::DynContainerAt {
                    op: DynContainerOp::DictKeys,
                    arity: 0,
                    source: span("p.py", 21, 25),
                },
                InstructionV2::DynUnaryAt {
                    op: DynUnaryOp::ToStr,
                    source: span("p.py", 26, 30),
                },
                InstructionV2::BuiltinAt {
                    op: StdlibBuiltinOp::WriteStdoutStr,
                    aux_ty: None,
                    source: span("p.py", 31, 35),
                },
                InstructionV2::Drop,
                // Box callable triple & CallDyn(14) -> 42
                InstructionV2::ConstFunc {
                    ty: func_ty,
                    function: 1,
                },
                InstructionV2::DynBox { from_ty: func_ty },
                InstructionV2::DynConst {
                    lit: DynLiteral::BigInt("14".to_owned()),
                },
                InstructionV2::DynContainerAt {
                    op: DynContainerOp::CallDyn,
                    arity: 1,
                    source: span("p.py", 40, 48),
                },
                InstructionV2::DynUnboxAt {
                    to_ty: i32_ty,
                    source: span("p.py", 49, 52),
                },
            ],
            terminator: TerminatorV2::Return { count: 1 },
        }],
    };

    let verified = verify_ir_v2(
        wrap_program(table.clone(), vec![main_fn, triple_fn]),
        "c11/0.3",
    )
    .expect("valid DynValue IR");
    let exec = execute_v2_with_output(&verified, RunLimitsV2::default()).expect("exec dyn");
    assert_eq!(exec.values[0].display_cli(), "42");
    assert_eq!(String::from_utf8_lossy(&exec.stdout), "['b', 'a']");

    // Runtime unboxing mismatch -> E-VM-DYN-TYPE
    let bad_unbox = FunctionIrV2 {
        name: "main".to_owned(),
        params: vec![],
        results: vec![i32_ty],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::DynConst {
                    lit: DynLiteral::Str(b"not-an-int".to_vec()),
                },
                InstructionV2::DynUnboxAt {
                    to_ty: i32_ty,
                    source: span("p.py", 1, 5),
                },
            ],
            terminator: TerminatorV2::Return { count: 1 },
        }],
    };
    let v_bad = verify_ir_v2(wrap_program(table.clone(), vec![bad_unbox]), "c11/0.3").unwrap();
    let err = execute_v2_with_output(&v_bad, RunLimitsV2::default()).unwrap_err();
    assert_eq!(err.code, "E-VM-DYN-TYPE");

    // V-06: DynBox Unit -> E-IR-DYN
    let bad_box = FunctionIrV2 {
        name: "main".to_owned(),
        params: vec![],
        results: vec![i32_ty],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::ConstUnit,
                InstructionV2::DynBox {
                    from_ty: table.unit_id(),
                },
                InstructionV2::Drop,
                InstructionV2::ConstInt {
                    ty: i32_ty,
                    bits: 0,
                },
            ],
            terminator: TerminatorV2::Return { count: 1 },
        }],
    };
    let err = verify_ir_v2(wrap_program(table, vec![bad_box]), "c11/0.3").unwrap_err();
    assert_eq!(err.code, "E-IR-DYN");
    let _ = DynVal::Null;
}

// ============================================================================
// 3. Structured Exceptions + RAII LIFO CleanupPush + Verifier Negatives (V-08..V-11, V-15)
// ============================================================================

#[test]
fn test_ir_v2_raii_cleanup_lifo_and_exception_unwinding() {
    let mut table = TypeTable::new_v2();
    let i32_ty = table.i32_id();
    let str_ty = table.string_id();
    let cleanup_ty = table.intern(TypeKind::Func {
        params: vec![],
        results: vec![],
        is_closure: false,
    });

    // dtor_a prints "~A;", dtor_b prints "~B;"
    let dtor_a = FunctionIrV2 {
        name: "dtor_a".to_owned(),
        params: vec![],
        results: vec![],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::ConstString(b"~A;".to_vec()),
                InstructionV2::BuiltinAt {
                    op: StdlibBuiltinOp::WriteStdoutStr,
                    aux_ty: None,
                    source: span("raii.cpp", 1, 5),
                },
                InstructionV2::Drop,
            ],
            terminator: TerminatorV2::Return { count: 0 },
        }],
    };
    let dtor_b = FunctionIrV2 {
        name: "dtor_b".to_owned(),
        params: vec![],
        results: vec![],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::ConstString(b"~B;".to_vec()),
                InstructionV2::BuiltinAt {
                    op: StdlibBuiltinOp::WriteStdoutStr,
                    aux_ty: None,
                    source: span("raii.cpp", 6, 10),
                },
                InstructionV2::Drop,
            ],
            terminator: TerminatorV2::Return { count: 0 },
        }],
    };

    // inner() registers dtor_a then dtor_b in a scope, then throws "boom"
    let inner_fn = FunctionIrV2 {
        name: "inner".to_owned(),
        params: vec![],
        results: vec![],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::ScopeEnter,
                InstructionV2::ConstFunc {
                    ty: cleanup_ty,
                    function: 2, // dtor_a
                },
                InstructionV2::CleanupPush {
                    func_ty: cleanup_ty,
                },
                InstructionV2::ConstFunc {
                    ty: cleanup_ty,
                    function: 3, // dtor_b
                },
                InstructionV2::CleanupPush {
                    func_ty: cleanup_ty,
                },
                InstructionV2::ConstString(b"boom".to_vec()),
                InstructionV2::ThrowAt {
                    exc_ty: str_ty,
                    source: span("raii.cpp", 20, 30),
                },
                InstructionV2::ScopeExit,
            ],
            terminator: TerminatorV2::Return { count: 0 },
        }],
    };

    // main(): try { inner(); } catch (str e) { print("caught:" + e); return 7; }
    let main_fn = FunctionIrV2 {
        name: "main".to_owned(),
        params: vec![],
        results: vec![i32_ty],
        entry: 0,
        blocks: vec![
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::TryPush {
                        catch_block: 1,
                        exc_ty: str_ty,
                    },
                    InstructionV2::CallDirect { function: 1 }, // inner
                    InstructionV2::TryPop,
                    InstructionV2::ConstInt {
                        ty: i32_ty,
                        bits: 0,
                    },
                ],
                terminator: TerminatorV2::Return { count: 1 },
            },
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::ConstString(b"caught:".to_vec()),
                    InstructionV2::CatchValue { exc_ty: str_ty },
                    InstructionV2::StringConcatAt {
                        source: span("raii.cpp", 40, 45),
                    },
                    InstructionV2::BuiltinAt {
                        op: StdlibBuiltinOp::WriteStdoutStr,
                        aux_ty: None,
                        source: span("raii.cpp", 46, 50),
                    },
                    InstructionV2::Drop,
                    InstructionV2::ClearException,
                    InstructionV2::ConstInt {
                        ty: i32_ty,
                        bits: 7,
                    },
                ],
                terminator: TerminatorV2::Return { count: 1 },
            },
        ],
    };

    let verified = verify_ir_v2(
        wrap_program(table.clone(), vec![main_fn, inner_fn, dtor_a, dtor_b]),
        "c11/0.3",
    )
    .expect("valid exception + RAII cleanup IR");
    let exec = execute_v2_with_output(&verified, RunLimitsV2::default()).expect("exec ok");
    assert_eq!(exec.values[0].display_cli(), "7");
    // Reverse construction order (~B then ~A) BEFORE entering catch block!
    assert_eq!(String::from_utf8_lossy(&exec.stdout), "~B;~A;caught:boom");

    // V-15: Uncaught exception -> E-VM-UNCAUGHT-EXCEPTION
    let uncaught = FunctionIrV2 {
        name: "main".to_owned(),
        params: vec![],
        results: vec![i32_ty],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::ConstString(b"fatal".to_vec()),
                InstructionV2::ThrowAt {
                    exc_ty: str_ty,
                    source: span("raii.cpp", 99, 105),
                },
                InstructionV2::ConstInt {
                    ty: i32_ty,
                    bits: 0,
                },
            ],
            terminator: TerminatorV2::Return { count: 1 },
        }],
    };
    let v_uncaught = verify_ir_v2(wrap_program(table.clone(), vec![uncaught]), "c11/0.3").unwrap();
    let err = execute_v2_with_output(&v_uncaught, RunLimitsV2::default()).unwrap_err();
    assert_eq!(err.code, "E-VM-UNCAUGHT-EXCEPTION");
    assert_eq!(err.primary.as_ref().unwrap().start, 99);

    // V-15: Double throw inside destructor during unwinding -> E-VM-DOUBLE-THROW
    let throwing_dtor = FunctionIrV2 {
        name: "bad_dtor".to_owned(),
        params: vec![],
        results: vec![],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::ConstString(b"second".to_vec()),
                InstructionV2::ThrowAt {
                    exc_ty: str_ty,
                    source: span("raii.cpp", 200, 210),
                },
            ],
            terminator: TerminatorV2::Return { count: 0 },
        }],
    };
    let double_main = FunctionIrV2 {
        name: "main".to_owned(),
        params: vec![],
        results: vec![i32_ty],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::ScopeEnter,
                InstructionV2::ConstFunc {
                    ty: cleanup_ty,
                    function: 1,
                },
                InstructionV2::CleanupPush {
                    func_ty: cleanup_ty,
                },
                InstructionV2::ConstString(b"first".to_vec()),
                InstructionV2::ThrowAt {
                    exc_ty: str_ty,
                    source: span("raii.cpp", 220, 230),
                },
                InstructionV2::ScopeExit,
                InstructionV2::ConstInt {
                    ty: i32_ty,
                    bits: 0,
                },
            ],
            terminator: TerminatorV2::Return { count: 1 },
        }],
    };
    let v_dbl = verify_ir_v2(
        wrap_program(table.clone(), vec![double_main, throwing_dtor]),
        "c11/0.3",
    )
    .unwrap();
    let err = execute_v2_with_output(&v_dbl, RunLimitsV2::default()).unwrap_err();
    assert_eq!(err.code, "E-VM-DOUBLE-THROW");

    // V-08: CleanupPush with non-void func signature -> E-IR-CLEANUP
    let bad_cleanup_ty = table.intern(TypeKind::Func {
        params: vec![i32_ty],
        results: vec![],
        is_closure: false,
    });
    let helper_i32 = FunctionIrV2 {
        name: "takes_i32".to_owned(),
        params: vec![i32_ty],
        results: vec![],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![],
            terminator: TerminatorV2::Return { count: 0 },
        }],
    };
    let bad_cleanup_main = FunctionIrV2 {
        name: "main".to_owned(),
        params: vec![],
        results: vec![i32_ty],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::ConstFunc {
                    ty: bad_cleanup_ty,
                    function: 1,
                },
                InstructionV2::CleanupPush {
                    func_ty: bad_cleanup_ty,
                },
                InstructionV2::ConstInt {
                    ty: i32_ty,
                    bits: 0,
                },
            ],
            terminator: TerminatorV2::Return { count: 1 },
        }],
    };
    let err = verify_ir_v2(
        wrap_program(table.clone(), vec![bad_cleanup_main, helper_i32]),
        "c11/0.3",
    )
    .unwrap_err();
    assert_eq!(err.code, "E-IR-CLEANUP");

    // V-09: TryPush with OOB catch_block -> E-IR-EXCEPTION
    let bad_try_oob = FunctionIrV2 {
        name: "main".to_owned(),
        params: vec![],
        results: vec![i32_ty],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::TryPush {
                    catch_block: 99,
                    exc_ty: str_ty,
                },
                InstructionV2::ConstInt {
                    ty: i32_ty,
                    bits: 0,
                },
            ],
            terminator: TerminatorV2::Return { count: 1 },
        }],
    };
    assert_eq!(
        verify_ir_v2(wrap_program(table.clone(), vec![bad_try_oob]), "c11/0.3")
            .unwrap_err()
            .code,
        "E-IR-EXCEPTION"
    );

    // V-11: Loading local initialized only AFTER TryPush inside catch_block -> E-IR-UNINITIALIZED
    let bad_try_uninit = FunctionIrV2 {
        name: "main".to_owned(),
        params: vec![],
        results: vec![i32_ty],
        entry: 0,
        blocks: vec![
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::Local(0, i32_ty),
                    InstructionV2::TryPush {
                        catch_block: 1,
                        exc_ty: str_ty,
                    },
                    InstructionV2::ConstInt {
                        ty: i32_ty,
                        bits: 5,
                    },
                    InstructionV2::StoreLocal(0),
                    InstructionV2::TryPop,
                    InstructionV2::LoadLocal(0),
                ],
                terminator: TerminatorV2::Return { count: 1 },
            },
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::CatchValue { exc_ty: str_ty },
                    InstructionV2::Drop,
                    InstructionV2::ClearException,
                    InstructionV2::LoadLocal(0), // NOT initialized before TryPush!
                ],
                terminator: TerminatorV2::Return { count: 1 },
            },
        ],
    };
    assert_eq!(
        verify_ir_v2(wrap_program(table, vec![bad_try_uninit]), "c11/0.3")
            .unwrap_err()
            .code,
        "E-IR-UNINITIALIZED"
    );
}

// ============================================================================
// 4. Rc & RefCell: strong_count, AsPtr, dangling after drop, borrow conflicts (V-12..V-13, V-15)
// ============================================================================

#[test]
fn test_ir_v2_rc_and_refcell_positive_and_negatives() {
    let mut table = TypeTable::new_v2();
    let i32_ty = table.i32_id();
    let u64_ty = table.u64_id();
    let rc_i32 = table.intern(TypeKind::Rc { elem: i32_ty });
    let ptr_i32 = table.intern(TypeKind::Pointer {
        target: i32_ty,
        qualifiers: Qualifiers::default(),
        allow_arithmetic: false,
    });
    let const_ptr_i32 = table.intern(TypeKind::Pointer {
        target: i32_ty,
        qualifiers: Qualifiers {
            is_const: true,
            ..Qualifiers::default()
        },
        allow_arithmetic: false,
    });
    let cell_i32 = table.intern(TypeKind::RefCell { elem: i32_ty });

    // Positive: RcNew(10) -> clone (strong==2) -> AsPtr & mutate to 30 -> drop clone (strong==1) -> deref (30) + RefCell borrow_mut (+12) -> 42
    let main_fn = FunctionIrV2 {
        name: "main".to_owned(),
        params: vec![],
        results: vec![i32_ty],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::Local(0, rc_i32),
                InstructionV2::Local(1, rc_i32),
                InstructionV2::Local(2, cell_i32),
                InstructionV2::ConstInt {
                    ty: i32_ty,
                    bits: 10,
                },
                InstructionV2::RcNewAt {
                    rc_ty: rc_i32,
                    mutable: true,
                    source: span("rc.rs", 1, 5),
                },
                InstructionV2::StoreLocal(0),
                InstructionV2::LoadLocal(0),
                InstructionV2::RcClone { rc_ty: rc_i32 },
                InstructionV2::StoreLocal(1),
                // Mutate via RcAsPtrAt
                InstructionV2::LoadLocal(1),
                InstructionV2::RcAsPtrAt {
                    rc_ty: rc_i32,
                    out_ptr_ty: ptr_i32,
                    source: span("rc.rs", 6, 10),
                },
                InstructionV2::ConstInt {
                    ty: i32_ty,
                    bits: 28,
                },
                InstructionV2::StorePtrAt {
                    ptr_ty: ptr_i32,
                    volatile: false,
                    atomic: false,
                    source: span("rc.rs", 11, 15),
                },
                // Strong count is 2 -> cast to i32
                InstructionV2::LoadLocal(0),
                InstructionV2::RcStrongCount { rc_ty: rc_i32 },
                InstructionV2::CastAt {
                    from: u64_ty,
                    to: i32_ty,
                    mode: utiny_ir::v2::CastMode::IntToInt,
                    source: span("rc.rs", 16, 20),
                },
                // Drop clone
                InstructionV2::LoadLocal(1),
                InstructionV2::RcDropAt {
                    rc_ty: rc_i32,
                    source: span("rc.rs", 21, 25),
                },
                // Deref remaining Rc (28) + strong_count (2) = 30
                InstructionV2::LoadLocal(0),
                InstructionV2::RcDerefAt {
                    rc_ty: rc_i32,
                    source: span("rc.rs", 26, 30),
                },
                InstructionV2::IntOpAt {
                    ty: i32_ty,
                    op: IntOp::Add,
                    overflow: OverflowMode::Checked,
                    source: span("rc.rs", 31, 35),
                },
                // RefCellNew(12) -> borrow_mut -> read 12 -> release
                InstructionV2::ConstInt {
                    ty: i32_ty,
                    bits: 12,
                },
                InstructionV2::RefCellNewAt {
                    cell_ty: cell_i32,
                    source: span("rc.rs", 40, 45),
                },
                InstructionV2::StoreLocal(2),
                InstructionV2::LoadLocal(2),
                InstructionV2::RefCellBorrowAt {
                    cell_ty: cell_i32,
                    ptr_ty: const_ptr_i32,
                    mutable: false,
                    source: span("rc.rs", 46, 50),
                },
                InstructionV2::LoadPtrAt {
                    ptr_ty: const_ptr_i32,
                    volatile: false,
                    atomic: false,
                    source: span("rc.rs", 51, 55),
                },
                InstructionV2::LoadLocal(2),
                InstructionV2::RefCellReleaseAt {
                    cell_ty: cell_i32,
                    mutable: false,
                    source: span("rc.rs", 56, 60),
                },
                InstructionV2::IntOpAt {
                    ty: i32_ty,
                    op: IntOp::Add,
                    overflow: OverflowMode::Checked,
                    source: span("rc.rs", 61, 65),
                },
            ],
            terminator: TerminatorV2::Return { count: 1 },
        }],
    };
    let verified = verify_ir_v2(wrap_program(table.clone(), vec![main_fn]), "c11/0.3").unwrap();
    let exec = execute_v2_with_output(&verified, RunLimitsV2::default()).unwrap();
    assert_eq!(exec.values[0].display_cli(), "42");

    // V-15: RefCell overlapping shared + mutable borrow -> E-VM-REFCELL-BORROW
    let borrow_conflict = FunctionIrV2 {
        name: "main".to_owned(),
        params: vec![],
        results: vec![i32_ty],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::Local(0, cell_i32),
                InstructionV2::ConstInt {
                    ty: i32_ty,
                    bits: 1,
                },
                InstructionV2::RefCellNewAt {
                    cell_ty: cell_i32,
                    source: span("rc.rs", 1, 5),
                },
                InstructionV2::StoreLocal(0),
                InstructionV2::LoadLocal(0),
                InstructionV2::RefCellBorrowAt {
                    cell_ty: cell_i32,
                    ptr_ty: const_ptr_i32,
                    mutable: false,
                    source: span("rc.rs", 6, 10),
                },
                InstructionV2::Drop,
                InstructionV2::LoadLocal(0),
                InstructionV2::RefCellBorrowAt {
                    cell_ty: cell_i32,
                    ptr_ty: ptr_i32,
                    mutable: true,
                    source: span("rc.rs", 11, 15),
                },
                InstructionV2::Drop,
                InstructionV2::ConstInt {
                    ty: i32_ty,
                    bits: 0,
                },
            ],
            terminator: TerminatorV2::Return { count: 1 },
        }],
    };
    let v_bc = verify_ir_v2(
        wrap_program(table.clone(), vec![borrow_conflict]),
        "c11/0.3",
    )
    .unwrap();
    assert_eq!(
        execute_v2_with_output(&v_bc, RunLimitsV2::default())
            .unwrap_err()
            .code,
        "E-VM-REFCELL-BORROW"
    );

    // V-15: Dangling pointer obtained from RcAsPtrAt after RcDropAt hits 0 -> E-VM-DANGLING-PTR
    let rc_dangling = FunctionIrV2 {
        name: "main".to_owned(),
        params: vec![],
        results: vec![i32_ty],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::Local(0, rc_i32),
                InstructionV2::Local(1, ptr_i32),
                InstructionV2::ConstInt {
                    ty: i32_ty,
                    bits: 9,
                },
                InstructionV2::RcNewAt {
                    rc_ty: rc_i32,
                    mutable: true,
                    source: span("rc.rs", 1, 5),
                },
                InstructionV2::StoreLocal(0),
                InstructionV2::LoadLocal(0),
                InstructionV2::RcAsPtrAt {
                    rc_ty: rc_i32,
                    out_ptr_ty: ptr_i32,
                    source: span("rc.rs", 6, 10),
                },
                InstructionV2::StoreLocal(1),
                InstructionV2::LoadLocal(0),
                InstructionV2::RcDropAt {
                    rc_ty: rc_i32,
                    source: span("rc.rs", 11, 15),
                },
                InstructionV2::LoadLocal(1),
                InstructionV2::LoadPtrAt {
                    ptr_ty: ptr_i32,
                    volatile: false,
                    atomic: false,
                    source: span("rc.rs", 16, 20),
                },
            ],
            terminator: TerminatorV2::Return { count: 1 },
        }],
    };
    let v_dang = verify_ir_v2(wrap_program(table.clone(), vec![rc_dangling]), "c11/0.3").unwrap();
    assert_eq!(
        execute_v2_with_output(&v_dang, RunLimitsV2::default())
            .unwrap_err()
            .code,
        "E-VM-DANGLING-PTR"
    );

    // V-12: Rc<Unit> -> E-IR-RC
    let mut t_rc_unit = TypeTable::new_v2();
    let unit = t_rc_unit.unit_id();
    t_rc_unit.intern(TypeKind::Rc { elem: unit });
    assert_eq!(t_rc_unit.validate().unwrap_err().code, "E-IR-RC");

    // V-13: RefCellBorrowAt with mismatched ptr target type -> E-IR-REFCELL
    let ptr_f64 = table.intern(TypeKind::Pointer {
        target: table.f64_id(),
        qualifiers: Qualifiers::default(),
        allow_arithmetic: false,
    });
    let bad_rc_ptr = FunctionIrV2 {
        name: "main".to_owned(),
        params: vec![],
        results: vec![i32_ty],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::ConstInt {
                    ty: i32_ty,
                    bits: 1,
                },
                InstructionV2::RefCellNewAt {
                    cell_ty: cell_i32,
                    source: span("rc.rs", 1, 5),
                },
                InstructionV2::RefCellBorrowAt {
                    cell_ty: cell_i32,
                    ptr_ty: ptr_f64,
                    mutable: true,
                    source: span("rc.rs", 6, 10),
                },
                InstructionV2::Drop,
                InstructionV2::ConstInt {
                    ty: i32_ty,
                    bits: 0,
                },
            ],
            terminator: TerminatorV2::Return { count: 1 },
        }],
    };
    assert_eq!(
        verify_ir_v2(wrap_program(table, vec![bad_rc_ptr]), "c11/0.3")
            .unwrap_err()
            .code,
        "E-IR-REFCELL"
    );
}

// ============================================================================
// 5. Extended StdlibBuiltinOp + Cross-Module Linker with New Types
// ============================================================================

#[test]
fn test_ir_v2_extended_builtins_and_linker_relocation() {
    // Module A exports make_some(i32) -> OptI32 (TaggedEnum)
    let mut ta = TypeTable::new_v2();
    let i32_a = ta.i32_id();
    let opt_a = ta.intern(TypeKind::TaggedEnum {
        nominal_id: nominal("OptI32"),
        variants: vec![
            TaggedVariantDef {
                name: "None".to_owned(),
                tag: 0,
                payload: vec![],
            },
            TaggedVariantDef {
                name: "Some".to_owned(),
                tag: 1,
                payload: vec![i32_a],
            },
        ],
    });
    let mut mod_a = ModuleIrV2 {
        module_id: "mod_a".to_owned(),
        language_profile: "c11/0.3".to_owned(),
        target: TARGET_VM64_V2.to_owned(),
        snapshot_id: "sha256:0000000000000000000000000000000000000000000000000000000000000002"
            .to_owned(),
        data_model_version: DATA_MODEL_VERSION.to_owned(),
        type_rules_version: TYPE_RULES_VERSION.to_owned(),
        numeric_semantics_version: NUMERIC_SEMANTICS_VERSION.to_owned(),
        interface_digest: String::new(),
        local_type_table: ta,
        exports: vec![ExportFunc {
            symbol: "make_some".to_owned(),
            local_fn_idx: 0,
            params: vec![i32_a],
            results: vec![opt_a],
            is_public: true,
            // A tagged enum cannot cross the C ABI boundary by value (ABI-LAYOUT-07);
            // this fixture pins module linking, not the C ABI face.
            is_hidden: true,
            source: None,
        }],
        imports: vec![],
        functions: vec![FunctionIrV2 {
            name: "make_some".to_owned(),
            params: vec![i32_a],
            results: vec![opt_a],
            entry: 0,
            blocks: vec![BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(0),
                    InstructionV2::MakeTaggedEnum {
                        ty: opt_a,
                        variant_idx: 1,
                    },
                ],
                terminator: TerminatorV2::Return { count: 1 },
            }],
        }],
        init_functions: vec![],
        itables: vec![],
        data_exports: Vec::new(),
        asm_units: Vec::new(),
    };
    mod_a.interface_digest = mod_a.compute_interface_digest();
    let va = verify_module_ir_v2(mod_a).expect("verify mod_a");

    // Module B imports make_some, calls FormatF64Prec + MathRound, returns unwrapped Some(42)
    let mut tb = TypeTable::new_v2();
    let i32_b = tb.i32_id();
    let f64_b = tb.f64_id();
    let opt_b = tb.intern(TypeKind::TaggedEnum {
        nominal_id: nominal("OptI32"),
        variants: vec![
            TaggedVariantDef {
                name: "None".to_owned(),
                tag: 0,
                payload: vec![],
            },
            TaggedVariantDef {
                name: "Some".to_owned(),
                tag: 1,
                payload: vec![i32_b],
            },
        ],
    });
    let mut mod_b = ModuleIrV2 {
        module_id: "mod_b".to_owned(),
        language_profile: "c11/0.3".to_owned(),
        target: TARGET_VM64_V2.to_owned(),
        snapshot_id: "sha256:0000000000000000000000000000000000000000000000000000000000000002"
            .to_owned(),
        data_model_version: DATA_MODEL_VERSION.to_owned(),
        type_rules_version: TYPE_RULES_VERSION.to_owned(),
        numeric_semantics_version: NUMERIC_SEMANTICS_VERSION.to_owned(),
        interface_digest: String::new(),
        local_type_table: tb,
        exports: vec![ExportFunc {
            symbol: "main".to_owned(),
            local_fn_idx: 0,
            params: vec![],
            results: vec![i32_b],
            is_public: true,
            is_hidden: false,
            source: None,
        }],
        imports: vec![ImportFunc {
            symbol: "make_some".to_owned(),
            params: vec![i32_b],
            results: vec![opt_b],
            source: span("b.rs", 1, 10),
        }],
        functions: vec![FunctionIrV2 {
            name: "main".to_owned(),
            params: vec![],
            results: vec![i32_b],
            entry: 0,
            blocks: vec![BlockIrV2 {
                instructions: vec![
                    InstructionV2::ConstFloat {
                        ty: f64_b,
                        bits: std::f64::consts::PI.to_bits(),
                    },
                    InstructionV2::ConstInt { ty: i32_b, bits: 2 },
                    InstructionV2::BuiltinAt {
                        op: StdlibBuiltinOp::FormatF64Prec,
                        aux_ty: None,
                        source: span("b.rs", 11, 20),
                    },
                    InstructionV2::BuiltinAt {
                        op: StdlibBuiltinOp::WriteStdoutStr,
                        aux_ty: None,
                        source: span("b.rs", 21, 25),
                    },
                    InstructionV2::Drop,
                    InstructionV2::ConstInt {
                        ty: i32_b,
                        bits: 42,
                    },
                    InstructionV2::CallExtern { import_idx: 0 },
                    InstructionV2::TaggedEnumPayloadAt {
                        ty: opt_b,
                        variant_idx: 1,
                        field_idx: 0,
                        source: span("b.rs", 30, 35),
                    },
                ],
                terminator: TerminatorV2::Return { count: 1 },
            }],
        }],
        init_functions: vec![],
        itables: vec![],
        data_exports: Vec::new(),
        asm_units: Vec::new(),
    };
    mod_b.interface_digest = mod_b.compute_interface_digest();
    let vb = verify_module_ir_v2(mod_b).expect("verify mod_b");

    let linked = link_modules_v2(
        "c11/0.3",
        TARGET_VM64_V2,
        "sha256:0000000000000000000000000000000000000000000000000000000000000002",
        "main",
        &[va, vb],
        &[],
    )
    .expect("link tagged enum modules");
    let exec = execute_v2_with_output(&linked, RunLimitsV2::default()).expect("exec linked");
    assert_eq!(exec.values[0].display_cli(), "42");
    assert_eq!(String::from_utf8_lossy(&exec.stdout), "3.14");
    let _ = VmValue::Bool { value: true };
}

// ============================================================================
// 6. Offline Workspace Discovery (pyproject.toml / CMakeLists.txt / Cargo.toml / C++ compile_commands)
// ============================================================================

#[test]
fn test_core_offline_discovery_polyglot_manifests() {
    // 1. Python pyproject.toml offline discovery
    let py_dir = TempDir::new("py");
    py_dir.write(
        "pyproject.toml",
        "[project]\nname = \"demo_py\"\nversion = \"0.1.0\"\n",
    );
    py_dir.write("src/demo_py/__init__.py", "");
    py_dir.write(
        "src/demo_py/mathx.py",
        "def add(a: int, b: int) -> int:\n    return a + b\n",
    );
    py_dir.write(
        "src/demo_py/main.py",
        "from demo_py.mathx import add\nprint(add(2, 3))\n",
    );
    let py_proj = ProjectInput::from_auto_root(py_dir.0.clone()).expect("discover pyproject.toml");
    assert_eq!(py_proj.manifest.language_profile, PY3_PROFILE);
    assert_eq!(
        py_proj.workspace.as_ref().unwrap().discovery,
        DiscoveryMode::PyProject
    );
    assert_eq!(py_proj.manifest.files.len(), 3);

    // 2. C++ CMakeLists.txt offline discovery
    let cpp_dir = TempDir::new("cpp");
    cpp_dir.write(
        "CMakeLists.txt",
        "cmake_minimum_required(VERSION 3.16)\nproject(demo_cpp CXX)\ninclude_directories(include)\nadd_executable(app src/main.cpp src/util.cpp)\n",
    );
    cpp_dir.write("include/util.hpp", "int add(int a, int b);\n");
    cpp_dir.write(
        "src/util.cpp",
        "#include \"util.hpp\"\nint add(int a, int b) { return a + b; }\n",
    );
    cpp_dir.write(
        "src/main.cpp",
        "#include \"util.hpp\"\nint main() { return add(1, 2); }\n",
    );
    let cpp_proj =
        ProjectInput::from_auto_root(cpp_dir.0.clone()).expect("discover CMakeLists.txt");
    assert_eq!(cpp_proj.manifest.language_profile, CPP20_PROFILE);
    assert_eq!(
        cpp_proj.workspace.as_ref().unwrap().discovery,
        DiscoveryMode::CMake
    );
    assert_eq!(
        cpp_proj.manifest.files,
        vec!["src/main.cpp".to_owned(), "src/util.cpp".to_owned()]
    );
    assert_eq!(
        cpp_proj.workspace.as_ref().unwrap().include_dirs,
        vec!["include".to_owned()]
    );

    // 3. C++ compile_commands.json auto-selects cpp20/0.1 when .cpp TUs are listed
    let cc_dir = TempDir::new("cpp-ccdb");
    cc_dir.write("main.cpp", "int main() { return 0; }\n");
    let cc_json = serde_json::json!([{
        "directory": cc_dir.0.to_str().unwrap(),
        "file": "main.cpp",
        "arguments": ["clang++", "-std=c++20", "-c", "main.cpp"]
    }]);
    cc_dir.write("compile_commands.json", &cc_json.to_string());
    let cc_proj = ProjectInput::from_auto_root(cc_dir.0.clone()).expect("discover cpp ccdb");
    assert_eq!(cc_proj.manifest.language_profile, CPP20_PROFILE);

    // 4. Rust Cargo.toml offline discovery (single crate)
    let rs_dir = TempDir::new("rust");
    rs_dir.write(
        "Cargo.toml",
        "[package]\nname = \"demo_rs\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    );
    rs_dir.write("src/lib.rs", "pub fn answer() -> i32 { 42 }\n");
    rs_dir.write("src/main.rs", "fn main() { println!(\"{}\", 42); }\n");
    let rs_proj = ProjectInput::from_auto_root(rs_dir.0.clone()).expect("discover Cargo.toml");
    assert_eq!(rs_proj.manifest.language_profile, RUST2024_PROFILE);
    assert_eq!(
        rs_proj.workspace.as_ref().unwrap().discovery,
        DiscoveryMode::CargoToml
    );
    assert_eq!(
        rs_proj.manifest.files,
        vec!["src/lib.rs".to_owned(), "src/main.rs".to_owned()]
    );
    let _ = BTreeMap::<String, String>::new();
}

#[test]
fn test_ir_v2_rethrow_early_return_cleanup_and_dyn_ops() {
    // 1. DetBigInt arithmetic, bitwise, shift, pow, negative shift, div-by-zero
    let a = DetBigInt::parse_decimal("-123456789012345678901234567890").unwrap();
    let b = DetBigInt::parse_decimal("98765432109876543210987654321").unwrap();
    let prod = a.checked_mul(&b).unwrap();
    let (q, r) = prod.trunc_div_mod(&b).unwrap();
    assert_eq!(q, a);
    assert!(r.is_zero());
    assert_eq!(
        DetBigInt::from_i64(2)
            .checked_pow(100)
            .unwrap()
            .to_decimal(),
        "1267650600228229401496703205376"
    );
    assert_eq!(
        DetBigInt::from_i64(-15)
            .checked_shr(&DetBigInt::from_i64(2))
            .unwrap()
            .to_decimal(),
        "-4"
    );
    assert_eq!(
        DetBigInt::from_i64(0b1100)
            .bitand(&DetBigInt::from_i64(0b1010))
            .unwrap()
            .to_decimal(),
        "8"
    );
    assert_eq!(
        DetBigInt::from_i64(0b1100)
            .bitor(&DetBigInt::from_i64(0b1010))
            .unwrap()
            .to_decimal(),
        "14"
    );
    assert_eq!(
        DetBigInt::from_i64(0b1100)
            .bitxor(&DetBigInt::from_i64(0b1010))
            .unwrap()
            .to_decimal(),
        "6"
    );
    assert_eq!(DetBigInt::from_i64(5).bitnot().unwrap().to_decimal(), "-6");
    assert!(
        DetBigInt::from_i64(1)
            .checked_shl(&DetBigInt::from_i64(-1))
            .is_err()
    );
    assert!(
        DetBigInt::from_i64(1)
            .floor_div_mod(&DetBigInt::zero())
            .is_err()
    );

    // 2. Early Return LIFO cleanup & RethrowAt propagation + DynValue list/slice/set/object
    let mut table = TypeTable::new_v2();
    let i32_ty = table.i32_id();
    let str_ty = table.string_id();
    let dyn_ty = table.intern(TypeKind::DynValue);
    let cleanup_ty = table.intern(TypeKind::Func {
        params: vec![],
        results: vec![],
        is_closure: false,
    });
    let dtor1 = FunctionIrV2 {
        name: "d1".to_owned(),
        params: vec![],
        results: vec![],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::ConstString(b"1".to_vec()),
                InstructionV2::BuiltinAt {
                    op: StdlibBuiltinOp::WriteStdoutStr,
                    aux_ty: None,
                    source: span("x.cpp", 1, 2),
                },
                InstructionV2::Drop,
            ],
            terminator: TerminatorV2::Return { count: 0 },
        }],
    };
    let dtor2 = FunctionIrV2 {
        name: "d2".to_owned(),
        params: vec![],
        results: vec![],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::ConstString(b"2".to_vec()),
                InstructionV2::BuiltinAt {
                    op: StdlibBuiltinOp::WriteStdoutStr,
                    aux_ty: None,
                    source: span("x.cpp", 3, 4),
                },
                InstructionV2::Drop,
            ],
            terminator: TerminatorV2::Return { count: 0 },
        }],
    };
    let early_ret_fn = FunctionIrV2 {
        name: "early".to_owned(),
        params: vec![],
        results: vec![i32_ty],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::ScopeEnter,
                InstructionV2::ConstFunc {
                    ty: cleanup_ty,
                    function: 2,
                },
                InstructionV2::CleanupPush {
                    func_ty: cleanup_ty,
                },
                InstructionV2::ConstFunc {
                    ty: cleanup_ty,
                    function: 3,
                },
                InstructionV2::CleanupPush {
                    func_ty: cleanup_ty,
                },
                InstructionV2::ConstInt {
                    ty: i32_ty,
                    bits: 10,
                },
            ],
            terminator: TerminatorV2::Return { count: 1 },
        }],
    };
    // main: calls early() (prints "21" on return!), tests list slice + set + object attrs + rethrow
    let main_fn = FunctionIrV2 {
        name: "main".to_owned(),
        params: vec![],
        results: vec![i32_ty],
        entry: 0,
        blocks: vec![
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::Local(0, i32_ty),
                    InstructionV2::Local(1, dyn_ty),
                    InstructionV2::CallDirect { function: 1 }, // early() -> 10, stdout "21"
                    InstructionV2::StoreLocal(0),
                    // Make list [10, 20, 30], reverse slice [::-1], take index 0 -> 30
                    InstructionV2::DynConst {
                        lit: DynLiteral::BigInt("10".to_owned()),
                    },
                    InstructionV2::DynConst {
                        lit: DynLiteral::BigInt("20".to_owned()),
                    },
                    InstructionV2::DynConst {
                        lit: DynLiteral::BigInt("30".to_owned()),
                    },
                    InstructionV2::DynContainerAt {
                        op: DynContainerOp::MakeList,
                        arity: 3,
                        source: span("p.py", 1, 5),
                    },
                    InstructionV2::DynConst {
                        lit: DynLiteral::Null,
                    },
                    InstructionV2::DynConst {
                        lit: DynLiteral::Null,
                    },
                    InstructionV2::DynConst {
                        lit: DynLiteral::BigInt("-1".to_owned()),
                    },
                    InstructionV2::DynContainerAt {
                        op: DynContainerOp::SliceGet,
                        arity: 0,
                        source: span("p.py", 6, 10),
                    },
                    InstructionV2::DynConst {
                        lit: DynLiteral::BigInt("0".to_owned()),
                    },
                    InstructionV2::DynBinaryAt {
                        op: DynBinaryOp::GetItem,
                        source: span("p.py", 11, 15),
                    },
                    InstructionV2::DynUnboxAt {
                        to_ty: i32_ty,
                        source: span("p.py", 16, 20),
                    },
                    InstructionV2::LoadLocal(0),
                    InstructionV2::IntOpAt {
                        ty: i32_ty,
                        op: IntOp::Add,
                        overflow: OverflowMode::Checked,
                        source: span("p.py", 21, 25),
                    },
                    InstructionV2::StoreLocal(0), // 40
                    // MakeObject(class_id=7), set attr "k" = 2, get attr "k" -> 2
                    InstructionV2::DynContainerAt {
                        op: DynContainerOp::MakeObject { class_id: 7 },
                        arity: 0,
                        source: span("p.py", 30, 35),
                    },
                    InstructionV2::StoreLocal(1),
                    InstructionV2::LoadLocal(1),
                    InstructionV2::DynConst {
                        lit: DynLiteral::Str(b"k".to_vec()),
                    },
                    InstructionV2::DynConst {
                        lit: DynLiteral::BigInt("2".to_owned()),
                    },
                    InstructionV2::DynContainerAt {
                        op: DynContainerOp::ObjSetAttr,
                        arity: 0,
                        source: span("p.py", 36, 40),
                    },
                    InstructionV2::LoadLocal(1),
                    InstructionV2::DynConst {
                        lit: DynLiteral::Str(b"k".to_vec()),
                    },
                    InstructionV2::DynContainerAt {
                        op: DynContainerOp::ObjGetAttr,
                        arity: 0,
                        source: span("p.py", 41, 45),
                    },
                    InstructionV2::DynUnboxAt {
                        to_ty: i32_ty,
                        source: span("p.py", 46, 50),
                    },
                    InstructionV2::LoadLocal(0),
                    InstructionV2::IntOpAt {
                        ty: i32_ty,
                        op: IntOp::Add,
                        overflow: OverflowMode::Checked,
                        source: span("p.py", 51, 55),
                    },
                    InstructionV2::StoreLocal(0), // 42
                    // Nested try -> inner catches & rethrows -> outer catches
                    InstructionV2::TryPush {
                        catch_block: 2,
                        exc_ty: str_ty,
                    },
                    InstructionV2::TryPush {
                        catch_block: 1,
                        exc_ty: str_ty,
                    },
                    InstructionV2::ConstString(b":ok".to_vec()),
                    InstructionV2::ThrowAt {
                        exc_ty: str_ty,
                        source: span("p.py", 60, 65),
                    },
                    InstructionV2::TryPop,
                    InstructionV2::TryPop,
                    InstructionV2::LoadLocal(0),
                ],
                terminator: TerminatorV2::Return { count: 1 },
            },
            // Inner catch: rethrow!
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::RethrowAt {
                        source: span("p.py", 70, 75),
                    },
                    InstructionV2::LoadLocal(0),
                ],
                terminator: TerminatorV2::Return { count: 1 },
            },
            // Outer catch: prints ":ok" and returns 42
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::CatchValue { exc_ty: str_ty },
                    InstructionV2::BuiltinAt {
                        op: StdlibBuiltinOp::WriteStdoutStr,
                        aux_ty: None,
                        source: span("p.py", 80, 85),
                    },
                    InstructionV2::Drop,
                    InstructionV2::ClearException,
                    InstructionV2::LoadLocal(0),
                ],
                terminator: TerminatorV2::Return { count: 1 },
            },
        ],
    };
    let verified = verify_ir_v2(
        wrap_program(table.clone(), vec![main_fn, early_ret_fn, dtor1, dtor2]),
        "c11/0.3",
    )
    .expect("valid rethrow + early return + dyn IR");
    let exec = execute_v2_with_output(&verified, RunLimitsV2::default()).expect("exec ok");
    assert_eq!(exec.values[0].display_cli(), "42");
    assert_eq!(String::from_utf8_lossy(&exec.stdout), "21:ok");

    // V-10: CatchValue outside any catch block -> E-IR-EXCEPTION
    let bad_catch = FunctionIrV2 {
        name: "main".to_owned(),
        params: vec![],
        results: vec![i32_ty],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::CatchValue { exc_ty: str_ty },
                InstructionV2::Drop,
                InstructionV2::ConstInt {
                    ty: i32_ty,
                    bits: 0,
                },
            ],
            terminator: TerminatorV2::Return { count: 1 },
        }],
    };
    assert_eq!(
        verify_ir_v2(wrap_program(table, vec![bad_catch]), "c11/0.3")
            .unwrap_err()
            .code,
        "E-IR-EXCEPTION"
    );
}
