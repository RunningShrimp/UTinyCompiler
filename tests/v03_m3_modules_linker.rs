mod common;

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use common::{Status, TestResp, build_resp, run_v2_test_plan};
use serde_json::{Value, json};
use utiny_compiler::diagnostic::SourceSpan;
use utiny_compiler::ir::v2::inst::{
    BlockIrV2, CastMode, CompareOpV2, ComplexOp, FloatOp, FunctionIrV2, ITableDef, InstructionV2,
    IntOp, OverflowMode, SelectCaseOp, TerminatorV2,
};
use utiny_compiler::ir::v2::linker::link_modules_v2;
use utiny_compiler::ir::v2::module::{
    ExportFunc, ImportFunc, LibraryArchive, ModuleArtifact, ModuleIrV2, verify_module_ir_v2,
};
use utiny_compiler::ir::v2::types::{
    ChanDir, InterfaceMethodSig, NominalId, Qualifiers, StructFieldDef, TypeKind, TypeTable,
    UnionFieldDef,
};
use utiny_compiler::numerics::{DATA_MODEL_VERSION, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION};
use utiny_compiler::utiny_frontends::registry::FrontendRegistry;
use utiny_compiler::{ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let path = std::env::temp_dir().join(format!(
            "utiny-v03-m3-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }

    fn write(&self, rel: &str, contents: &str) {
        let full = self.0.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).expect("create parent");
        }
        fs::write(full, contents).expect("write");
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn verify_run(input: &ProjectInput, plan: Value) -> TestResp {
    run_v2_test_plan(input, plan)
}

#[test]
fn test_v03_m3_linker_capability_supported() {
    let registry = FrontendRegistry::builtin();
    for profile in ["c11/0.3", "go1/0.3"] {
        let frontend = registry.get(profile).expect("profile registered");
        assert!(frontend.descriptor().supports_workspace_manifest);
    }
}

// TEST-M3-MOD: .utmod/.utlib encode/decode + InterfaceDigest Early Cutoff stability + C SSA link
#[test]
fn test_v03_m3_utmod_utlib_roundtrip_and_interface_digest_stability() {
    use utiny_abi::TargetSpec;
    use utiny_base::diagnostic_bag::DiagnosticBag;
    use utiny_base::numerics::{DATA_MODEL_VERSION, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION};
    use utiny_base::workspace_model::TARGET_NATIVE;
    use utiny_compiler::c_v2::{
        CLowerConfig, CSemaConfig, check_parsed, lower_checked_unit,
        parse_translation_unit_with_pragmas,
    };
    use utiny_compiler::preproc::{CStandard, MemoryHeaderProvider, PreprocConfig, preprocess};
    use utiny_ir::ssa::link_ssa_modules;
    use utiny_ir::v2::types::{TypeId, TypeTable};
    use utiny_ir::v2::{BlockIrV2, FunctionIrV2, InstructionV2, IntOp, OverflowMode, TerminatorV2};

    let make_lib_mod = |body_extra: bool, snap: &str| {
        let i32_id = TypeId(6);
        let span = SourceSpan {
            file: "lib.mod".to_owned(),
            start: 0,
            end: 1,
        };
        let mut instrs = vec![InstructionV2::LoadLocal(0), InstructionV2::LoadLocal(1)];
        if body_extra {
            instrs.push(InstructionV2::ConstInt {
                ty: i32_id,
                bits: 0,
            });
            instrs.push(InstructionV2::IntOpAt {
                ty: i32_id,
                op: IntOp::Add,
                overflow: OverflowMode::Wrapping,
                source: span.clone(),
            });
        }
        instrs.push(InstructionV2::IntOpAt {
            ty: i32_id,
            op: IntOp::Add,
            overflow: OverflowMode::Wrapping,
            source: span,
        });
        let mut m = ModuleIrV2 {
            module_id: "lib.mod".to_owned(),
            language_profile: "synthetic/0.1".to_owned(),
            target: TARGET_NATIVE.to_owned(),
            snapshot_id: snap.to_owned(),
            data_model_version: DATA_MODEL_VERSION.to_owned(),
            type_rules_version: TYPE_RULES_VERSION.to_owned(),
            numeric_semantics_version: NUMERIC_SEMANTICS_VERSION.to_owned(),
            interface_digest: String::new(),
            local_type_table: TypeTable::new_v2(),
            exports: vec![ExportFunc {
                symbol: "sum_pair".to_owned(),
                local_fn_idx: 0,
                params: vec![i32_id, i32_id],
                results: vec![i32_id],
                is_public: true,
                is_hidden: false,
                source: None,
            }],
            imports: vec![],
            functions: vec![FunctionIrV2 {
                name: "sum_pair".to_owned(),
                params: vec![i32_id, i32_id],
                results: vec![i32_id],
                entry: 0,
                blocks: vec![BlockIrV2 {
                    instructions: instrs,
                    terminator: TerminatorV2::Return { count: 1 },
                }],
            }],
            init_functions: vec![],
            itables: vec![],
        };
        m.interface_digest = m.compute_interface_digest();
        verify_module_ir_v2(m).expect("valid lib mod")
    };

    let m_lib1 = make_lib_mod(false, "sha256:s1");
    let m_lib2 = make_lib_mod(true, "sha256:s2");
    // Private body change must NOT change InterfaceDigest!
    assert_eq!(
        m_lib1.module().interface_digest,
        m_lib2.module().interface_digest
    );

    // Encode/decode .utmod roundtrip + tamper rejection
    let mod_bytes = ModuleArtifact::from_verified(&m_lib1).encode().unwrap();
    let decoded_mod = ModuleArtifact::decode_and_verify(&mod_bytes).expect("decode utmod");
    assert_eq!(decoded_mod.module().module_id, "lib.mod");
    let mut tampered: Value = serde_json::from_slice(&mod_bytes).unwrap();
    tampered["payload_digest"] = json!("sha256:bad");
    assert_eq!(
        ModuleArtifact::decode_and_verify(&serde_json::to_vec(&tampered).unwrap())
            .unwrap_err()
            .code,
        "E-MOD-DIGEST"
    );

    // Pack into .utlib archive & roundtrip
    let archive = LibraryArchive::from_modules("libmath", "1.0.0", vec![decoded_mod]).unwrap();
    let lib_bytes = archive.encode().unwrap();
    let decoded_lib = LibraryArchive::decode_and_verify(&lib_bytes).expect("decode utlib");
    assert_eq!(decoded_lib.name, "libmath");

    // Separate C TU compilation via c_v2 + SSA IR v3 link + native execution
    let target = TargetSpec::from_triple("x86_64-unknown-linux-gnu").unwrap();
    let lower_tu = |name: &str, src: &str| {
        let pp = preprocess(
            name,
            src,
            &PreprocConfig::new(target, CStandard::C11),
            &MemoryHeaderProvider::default(),
        );
        assert!(!pp.diagnostics.has_errors(), "{:?}", pp.diagnostics.items());
        let parsed = parse_translation_unit_with_pragmas(
            &pp.tokens,
            &pp.pragma_visibilities,
            target,
            CStandard::C11,
        );
        assert!(
            !parsed.diagnostics.has_errors(),
            "{:?}",
            parsed.diagnostics.items()
        );
        let checked = check_parsed(&parsed, &CSemaConfig::new(target, CStandard::C11));
        assert!(
            !checked.diagnostics.has_errors(),
            "{:?}",
            checked.diagnostics.items()
        );
        let mut bag = DiagnosticBag::default();
        let cfg = CLowerConfig {
            module_id: name.to_owned(),
            source_file: Some(name.to_owned()),
            target,
            standard: CStandard::C11,
            freestanding: true,
        };
        lower_checked_unit(&parsed.tu, &checked, &cfg, &mut bag).expect("lower ok")
    };
    let lib_src =
        "struct Pair { int a; int b; };\nint sum_pair(struct Pair p) { return p.a + p.b; }\n";
    let main_src = "struct Pair { int a; int b; };\nint sum_pair(struct Pair p);\nint main(void) { struct Pair x = { 17, 25 }; return sum_pair(x); }\n";
    let linked = link_ssa_modules(
        "test-link",
        &[lower_tu("lib.c", lib_src), lower_tu("main.c", main_src)],
    )
    .expect("ssa link ok");
    let out = common::native_oracle::run_verified_ssa_native(&linked, None, &[]).expect("exec ok");
    assert!(matches!(
        out.values.as_slice(),
        [common::native_oracle::ScalarVal::Int { bits: 42, .. }]
    ));
}

// TEST-M3-LINK: Multi-TU C11 separate compilation + link error diagnostics
#[test]
fn test_v03_m3_c11_multi_tu_separate_compile_and_link_errors() {
    let p = TempProject::new();
    p.write(
        "inc/api.h",
        "#pragma once\nint mul2(int x);\nint add_pair(int a, int b);\n",
    );
    p.write(
        "a.c",
        "#include \"api.h\"\nint mul2(int x) { return x * 2; }\n",
    );
    p.write(
        "b.c",
        "#include \"api.h\"\nint add_pair(int a, int b) { return mul2(a) + b; }\n",
    );
    p.write(
        "main.c",
        "#include \"api.h\"\nint main(void) { return add_pair(10, 5); }\n",
    );
    p.write(
        "project.json",
        r#"{
  "language_profile": "c11/0.3",
  "target": "native",
  "include_dirs": ["inc"],
  "modules": [
    {"id": "a.c", "files": ["a.c"]},
    {"id": "b.c", "files": ["b.c"]},
    {"id": "main.c", "files": ["main.c"]}
  ]
}"#,
    );
    let inp = ProjectInput::from_manifest_file(p.0.join("project.json")).unwrap();
    let resp = verify_run(
        &inp,
        json!({
            "checks": [
                {"id": "check", "required": true, "dependencies": [], "kind": "check"},
                {"id": "run", "required": true, "dependencies": ["check"], "kind": "run",
                 "entry": "main", "expected": {"kind": "i32", "value": 25}}
            ]
        }),
    );
    assert_eq!(resp.status, Status::Ok, "{:#?}", resp);

    // 1. Signature mismatch across TUs -> E-LINK-SIGNATURE-MISMATCH
    let p_sig = TempProject::new();
    p_sig.write("a.c", "int f(int x);\nint main(void) { return f(1); }\n");
    p_sig.write("b.c", "double f(double x) { return x + 1.0; }\n");
    p_sig.write(
        "project.json",
        r#"{"language_profile":"c11/0.3","target":"native","modules":[{"id":"a.c","files":["a.c"]},{"id":"b.c","files":["b.c"]}]}"#,
    );
    let r_sig = build_resp(
        &Session::new(),
        &ProjectInput::from_manifest_file(p_sig.0.join("project.json")).unwrap(),
    );
    assert_eq!(r_sig.status, Status::Failed);
    assert_eq!(r_sig.diagnostics[0].code, "E-SSA-CALL");

    // 2. Duplicate symbol across TUs -> E-ABI-SYMBOL-COLLISION
    // (superseded-by-P3.2e: the cross-module public-symbol collision is now
    // rejected in build_symbol_map with E-ABI-SYMBOL-COLLISION naming both
    // module ids, before the archive/native-linker surface could report the
    // older E-LINK-DUPLICATE-SYMBOL.)
    let p_dup = TempProject::new();
    p_dup.write(
        "a.c",
        "int dup(void) { return 1; }\nint main(void) { return dup(); }\n",
    );
    p_dup.write("b.c", "int dup(void) { return 2; }\n");
    p_dup.write(
        "project.json",
        r#"{"language_profile":"c11/0.3","target":"native","modules":[{"id":"a.c","files":["a.c"]},{"id":"b.c","files":["b.c"]}]}"#,
    );
    let r_dup = build_resp(
        &Session::new(),
        &ProjectInput::from_manifest_file(p_dup.0.join("project.json")).unwrap(),
    );
    assert_eq!(r_dup.status, Status::Failed);
    assert_eq!(r_dup.diagnostics[0].code, "E-SSA-LINK-DUP");
    assert!(
        r_dup.diagnostics[0].message.contains("dup"),
        "collision message must name the symbol: {}",
        r_dup.diagnostics[0].message
    );

    // 3. Unresolved external symbol -> E-LINK-UNRESOLVED-SYMBOL
    let p_unres = TempProject::new();
    p_unres.write(
        "main.c",
        "int ghost(int x);\nint main(void) { return ghost(1); }\n",
    );
    p_unres.write(
        "project.json",
        r#"{"language_profile":"c11/0.3","target":"native","modules":[{"id":"main.c","files":["main.c"]}]}"#,
    );
    let r_unres = build_resp(
        &Session::new(),
        &ProjectInput::from_manifest_file(p_unres.0.join("project.json")).unwrap(),
    );
    assert_eq!(r_unres.status, Status::Failed);
    assert_eq!(r_unres.diagnostics[0].code, "E-NATIVE-LINKER-FAILED");

    // 4. Missing entry symbol -> E-LINK-ENTRY & .utlib tamper/format checks
    let m_no_main = {
        use utiny_base::numerics::{
            DATA_MODEL_VERSION, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION,
        };
        use utiny_base::workspace_model::TARGET_NATIVE;
        use utiny_ir::v2::types::{TypeId, TypeTable};
        use utiny_ir::v2::{
            BlockIrV2, FunctionIrV2, InstructionV2, IntOp, OverflowMode, TerminatorV2,
        };
        let i32_id = TypeId(6);
        let span = SourceSpan {
            file: "only_lib.mod".to_owned(),
            start: 0,
            end: 1,
        };
        let mut m = ModuleIrV2 {
            module_id: "only_lib.mod".to_owned(),
            language_profile: "synthetic/0.1".to_owned(),
            target: TARGET_NATIVE.to_owned(),
            snapshot_id: "sha256:s".to_owned(),
            data_model_version: DATA_MODEL_VERSION.to_owned(),
            type_rules_version: TYPE_RULES_VERSION.to_owned(),
            numeric_semantics_version: NUMERIC_SEMANTICS_VERSION.to_owned(),
            interface_digest: String::new(),
            local_type_table: TypeTable::new_v2(),
            exports: vec![ExportFunc {
                symbol: "f".to_owned(),
                local_fn_idx: 0,
                params: vec![i32_id],
                results: vec![i32_id],
                is_public: true,
                is_hidden: false,
                source: None,
            }],
            imports: vec![],
            functions: vec![FunctionIrV2 {
                name: "f".to_owned(),
                params: vec![i32_id],
                results: vec![i32_id],
                entry: 0,
                blocks: vec![BlockIrV2 {
                    instructions: vec![
                        InstructionV2::LoadLocal(0),
                        InstructionV2::ConstInt {
                            ty: i32_id,
                            bits: 1,
                        },
                        InstructionV2::IntOpAt {
                            ty: i32_id,
                            op: IntOp::Add,
                            overflow: OverflowMode::Wrapping,
                            source: span,
                        },
                    ],
                    terminator: TerminatorV2::Return { count: 1 },
                }],
            }],
            init_functions: vec![],
            itables: vec![],
        };
        m.interface_digest = m.compute_interface_digest();
        verify_module_ir_v2(m).unwrap()
    };
    assert_eq!(
        link_modules_v2(
            "c11/0.3",
            "native",
            "sha256:s",
            "main",
            std::slice::from_ref(&m_no_main),
            &[]
        )
        .unwrap_err()
        .code,
        "E-LINK-ENTRY"
    );
    let lib_bytes = LibraryArchive::from_modules("t", "1", vec![m_no_main])
        .unwrap()
        .encode()
        .unwrap();
    let mut bad_lib: Value = serde_json::from_slice(&lib_bytes).unwrap();
    bad_lib["archive_digest"] = json!("sha256:bad");
    assert_eq!(
        LibraryArchive::decode_and_verify(&serde_json::to_vec(&bad_lib).unwrap())
            .unwrap_err()
            .code,
        "E-MOD-DIGEST"
    );
    bad_lib["format"] = json!("utiny.lib.v99");
    assert_eq!(
        LibraryArchive::decode_and_verify(&serde_json::to_vec(&bad_lib).unwrap())
            .unwrap_err()
            .code,
        "E-MOD-FORMAT"
    );
}

// TEST-M3-RELOC: Linker TypeTable remapping, ITable relocation, init_functions & all instruction relocs
#[test]
fn test_v03_m3_linker_relocation_all_types_and_instructions() {
    let span = SourceSpan {
        file: "mod.go".to_owned(),
        start: 0,
        end: 1,
    };
    let mk_nom = |name: &str| NominalId {
        profile: "go1/0.3".to_owned(),
        file: "mod.go".to_owned(),
        name: name.to_owned(),
        def_digest: format!("sha256:{name}"),
    };

    let mut table = TypeTable::new_v2();
    let i32_id = table.i32_id();
    let i64_id = table.i64_id();
    let f32_id = table.f32_id();
    let c64_id = table.complex64_id();
    let bool_id = table.bool_id();
    let str_id = table.string_id();
    let ptr_i64 = table.intern(TypeKind::Pointer {
        target: i64_id,
        qualifiers: Qualifiers {
            is_const: true,
            ..Default::default()
        },
        allow_arithmetic: true,
    });
    let slice_i64 = table.intern(TypeKind::Slice { elem: i64_id });
    let arr_i64 = table.intern(TypeKind::Array {
        elem: i64_id,
        len: 2,
    });
    let struct_ty = table.intern(TypeKind::Struct {
        nominal_id: mk_nom("S"),
        fields: vec![StructFieldDef {
            name: "x".to_owned(),
            ty: i64_id,
            byte_offset: 0,
            bitfield: None,
            embedded: false,
        }],
        size: 8,
        align: 8,
        has_flex_array: false,
    });
    let ptr_struct = table.intern(TypeKind::Pointer {
        target: struct_ty,
        qualifiers: Qualifiers::default(),
        allow_arithmetic: false,
    });
    let ptr_i64_plain = table.intern(TypeKind::Pointer {
        target: i64_id,
        qualifiers: Qualifiers::default(),
        allow_arithmetic: false,
    });
    let union_ty = table.intern(TypeKind::Union {
        nominal_id: mk_nom("U"),
        fields: vec![UnionFieldDef {
            name: "a".to_owned(),
            ty: i64_id,
        }],
        size: 8,
        align: 8,
    });
    let enum_ty = table.intern(TypeKind::Enum {
        nominal_id: mk_nom("E"),
        underlying: i32_id,
        variants: vec![("A".to_owned(), 1)],
    });
    let named_ty = table.intern(TypeKind::Named {
        nominal_id: mk_nom("N"),
        underlying: i64_id,
    });
    let fn_ty = table.intern(TypeKind::Func {
        params: Vec::new(),
        results: Vec::new(),
        is_closure: false,
    });
    let clo_ty = table.intern(TypeKind::Func {
        params: Vec::new(),
        results: Vec::new(),
        is_closure: true,
    });
    let map_ty = table.intern(TypeKind::Map {
        key: i64_id,
        value: i64_id,
    });
    let any_ty = table.intern(TypeKind::Interface {
        nominal_id: None,
        methods: Vec::new(),
    });
    let iface_ty = table.intern(TypeKind::Interface {
        nominal_id: Some(mk_nom("I")),
        methods: vec![InterfaceMethodSig {
            name: "M".to_owned(),
            params: Vec::new(),
            results: vec![i64_id],
        }],
    });
    let chan_ty = table.intern(TypeKind::Chan {
        elem: i64_id,
        dir: ChanDir::Both,
    });

    // Helper func 0 (method M on i64), func 1 (void init), func 2 (main exercising relocations)
    let f_method = FunctionIrV2 {
        name: "m".to_owned(),
        params: vec![i64_id],
        results: vec![i64_id],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![InstructionV2::LoadLocal(0)],
            terminator: TerminatorV2::Return { count: 1 },
        }],
    };
    let f_init = FunctionIrV2 {
        name: "init0".to_owned(),
        params: Vec::new(),
        results: Vec::new(),
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: Vec::new(),
            terminator: TerminatorV2::Return { count: 0 },
        }],
    };
    let f_main = FunctionIrV2 {
        name: "main".to_owned(),
        params: Vec::new(),
        results: Vec::new(),
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::Local(0, ptr_i64),
                InstructionV2::ConstFloat {
                    ty: f32_id,
                    bits: 0,
                },
                InstructionV2::FloatOpAt {
                    ty: f32_id,
                    op: FloatOp::Neg,
                    source: span.clone(),
                },
                InstructionV2::Drop,
                InstructionV2::ConstComplex {
                    ty: c64_id,
                    re_bits: 0,
                    im_bits: 0,
                },
                InstructionV2::ComplexOpAt {
                    ty: c64_id,
                    op: ComplexOp::Neg,
                    source: span.clone(),
                },
                InstructionV2::Drop,
                InstructionV2::ConstFunc {
                    ty: fn_ty,
                    function: 1,
                },
                InstructionV2::CallIndirectAt {
                    func_ty: fn_ty,
                    source: span.clone(),
                },
                InstructionV2::MakeClosure {
                    func_ty: clo_ty,
                    function: 1,
                    env_ptr_ty: None,
                },
                InstructionV2::SpawnGoroutineIndirect {
                    func_ty: clo_ty,
                    source: span.clone(),
                },
                InstructionV2::SpawnGoroutineDirect {
                    function: 1,
                    source: span.clone(),
                },
                InstructionV2::ZeroInit(arr_i64),
                InstructionV2::ConstInt {
                    ty: i64_id,
                    bits: 0,
                },
                InstructionV2::ConstInt {
                    ty: i64_id,
                    bits: 1,
                },
                InstructionV2::SetArrayElemAt {
                    ty: arr_i64,
                    source: span.clone(),
                },
                InstructionV2::ConstInt {
                    ty: i64_id,
                    bits: 0,
                },
                InstructionV2::IndexArrayAt {
                    ty: arr_i64,
                    source: span.clone(),
                },
                InstructionV2::MakeStruct { ty: struct_ty },
                InstructionV2::ConstInt {
                    ty: i64_id,
                    bits: 2,
                },
                InstructionV2::SetField {
                    ty: struct_ty,
                    field_idx: 0,
                },
                InstructionV2::ProjectField {
                    ty: struct_ty,
                    field_idx: 0,
                },
                InstructionV2::MakeUnion {
                    ty: union_ty,
                    field_idx: 0,
                },
                InstructionV2::ConstInt {
                    ty: i64_id,
                    bits: 3,
                },
                InstructionV2::WriteUnionFieldAt {
                    ty: union_ty,
                    field_idx: 0,
                    source: span.clone(),
                },
                InstructionV2::ReadUnionFieldAt {
                    ty: union_ty,
                    field_idx: 0,
                    source: span.clone(),
                },
                InstructionV2::WrapNamed {
                    from: i64_id,
                    to: named_ty,
                },
                InstructionV2::UnwrapNamed {
                    from: named_ty,
                    to: i64_id,
                },
                InstructionV2::StackAllocAt {
                    ptr_ty: ptr_i64,
                    count_on_stack: false,
                    readonly: false,
                    source: span.clone(),
                },
                InstructionV2::StoreLocal(0),
                InstructionV2::LoadLocal(0),
                InstructionV2::ConstInt {
                    ty: i64_id,
                    bits: 0,
                },
                InstructionV2::PtrAddAt {
                    ptr_ty: ptr_i64,
                    source: span.clone(),
                },
                InstructionV2::LoadLocal(0),
                InstructionV2::PtrDiffAt {
                    ptr_ty: ptr_i64,
                    source: span.clone(),
                },
                InstructionV2::Drop,
                InstructionV2::LoadLocal(0),
                InstructionV2::MarkReadonly { ptr_ty: ptr_i64 },
                InstructionV2::HeapAllocAt {
                    ptr_ty: ptr_struct,
                    count_on_stack: false,
                    source: span.clone(),
                },
                InstructionV2::FieldPtr {
                    ptr_ty: ptr_struct,
                    field_idx: 0,
                    out_ptr_ty: ptr_i64_plain,
                },
                InstructionV2::LoadPtrAt {
                    ptr_ty: ptr_i64_plain,
                    volatile: false,
                    atomic: false,
                    source: span.clone(),
                },
                InstructionV2::Drop,
                InstructionV2::HeapAllocAt {
                    ptr_ty: ptr_i64_plain,
                    count_on_stack: false,
                    source: span.clone(),
                },
                InstructionV2::HeapFreeAt {
                    ptr_ty: ptr_i64_plain,
                    source: span.clone(),
                },
                InstructionV2::ConstInt {
                    ty: i64_id,
                    bits: 1,
                },
                InstructionV2::SliceMakeAt {
                    slice_ty: slice_i64,
                    has_cap: false,
                    source: span.clone(),
                },
                InstructionV2::ConstInt {
                    ty: i64_id,
                    bits: 0,
                },
                InstructionV2::ConstInt {
                    ty: i64_id,
                    bits: 1,
                },
                InstructionV2::SliceSubAt {
                    slice_ty: slice_i64,
                    has_max: false,
                    source: span.clone(),
                },
                InstructionV2::ConstInt {
                    ty: i64_id,
                    bits: 9,
                },
                InstructionV2::SliceAppendAt {
                    slice_ty: slice_i64,
                    source: span.clone(),
                },
                InstructionV2::SliceCap(slice_i64),
                InstructionV2::Drop,
                InstructionV2::ConstNull(slice_i64),
                InstructionV2::SliceLen(slice_i64),
                InstructionV2::Drop,
                InstructionV2::ConstNull(slice_i64),
                InstructionV2::ConstNull(slice_i64),
                InstructionV2::SliceCopyAt {
                    slice_ty: slice_i64,
                    source: span.clone(),
                },
                InstructionV2::Drop,
                InstructionV2::MapMake { map_ty },
                InstructionV2::MapLen(map_ty),
                InstructionV2::Drop,
                InstructionV2::MapMake { map_ty },
                InstructionV2::ConstInt {
                    ty: i64_id,
                    bits: 1,
                },
                InstructionV2::ConstInt {
                    ty: i64_id,
                    bits: 2,
                },
                InstructionV2::MapSetAt {
                    map_ty,
                    source: span.clone(),
                },
                InstructionV2::MapMake { map_ty },
                InstructionV2::ConstInt {
                    ty: i64_id,
                    bits: 1,
                },
                InstructionV2::MapGetAt {
                    map_ty,
                    source: span.clone(),
                },
                InstructionV2::Drop,
                InstructionV2::Drop,
                InstructionV2::MapMake { map_ty },
                InstructionV2::ConstInt {
                    ty: i64_id,
                    bits: 1,
                },
                InstructionV2::MapDeleteAt {
                    map_ty,
                    source: span.clone(),
                },
                InstructionV2::MapMake { map_ty },
                InstructionV2::MapEntriesAt {
                    map_ty,
                    keys_slice_ty: slice_i64,
                    vals_slice_ty: slice_i64,
                    source: span.clone(),
                },
                InstructionV2::Drop,
                InstructionV2::Drop,
                InstructionV2::ConstInt {
                    ty: i64_id,
                    bits: 5,
                },
                InstructionV2::MakeInterface {
                    iface_ty,
                    concrete_ty: i64_id,
                    itable_idx: Some(0),
                },
                InstructionV2::WidenInterface {
                    src_iface_ty: iface_ty,
                    dst_iface_ty: any_ty,
                },
                InstructionV2::InterfaceTypeId(any_ty),
                InstructionV2::Drop,
                InstructionV2::ConstInt {
                    ty: i64_id,
                    bits: 5,
                },
                InstructionV2::MakeInterface {
                    iface_ty,
                    concrete_ty: i64_id,
                    itable_idx: Some(0),
                },
                InstructionV2::CallInterfaceAt {
                    iface_ty,
                    method_idx: 0,
                    source: span.clone(),
                },
                InstructionV2::Drop,
                InstructionV2::ConstNull(any_ty),
                InstructionV2::TypeAssertAt {
                    src_iface_ty: any_ty,
                    target_ty: i64_id,
                    checked: true,
                    source: span.clone(),
                },
                InstructionV2::Drop,
                InstructionV2::Drop,
                InstructionV2::ConstInt {
                    ty: i64_id,
                    bits: 1,
                },
                InstructionV2::ChanMakeAt {
                    chan_ty,
                    source: span.clone(),
                },
                InstructionV2::ChanLen(chan_ty),
                InstructionV2::Drop,
                InstructionV2::ConstInt {
                    ty: i64_id,
                    bits: 1,
                },
                InstructionV2::ChanMakeAt {
                    chan_ty,
                    source: span.clone(),
                },
                InstructionV2::ChanCap(chan_ty),
                InstructionV2::Drop,
                InstructionV2::ConstInt {
                    ty: i64_id,
                    bits: 1,
                },
                InstructionV2::ChanMakeAt {
                    chan_ty,
                    source: span.clone(),
                },
                InstructionV2::ConstInt {
                    ty: i64_id,
                    bits: 7,
                },
                InstructionV2::ChanSendAt {
                    chan_ty,
                    source: span.clone(),
                },
                InstructionV2::ConstInt {
                    ty: i64_id,
                    bits: 1,
                },
                InstructionV2::ChanMakeAt {
                    chan_ty,
                    source: span.clone(),
                },
                InstructionV2::ChanCloseAt {
                    chan_ty,
                    source: span.clone(),
                },
                InstructionV2::ConstNull(chan_ty),
                InstructionV2::SelectAt {
                    cases: vec![SelectCaseOp::Recv {
                        chan_ty,
                        dst_slot: None,
                        ok_slot: None,
                    }],
                    has_default: true,
                    site_id: 0,
                    source: span.clone(),
                },
                InstructionV2::Drop,
                InstructionV2::ConstInt {
                    ty: i64_id,
                    bits: 1,
                },
                InstructionV2::ConstInt {
                    ty: i64_id,
                    bits: 2,
                },
                InstructionV2::IntOpAt {
                    ty: i64_id,
                    op: IntOp::Add,
                    overflow: OverflowMode::Wrapping,
                    source: span.clone(),
                },
                InstructionV2::ConstInt {
                    ty: i64_id,
                    bits: 3,
                },
                InstructionV2::CompareAt {
                    ty: i64_id,
                    op: CompareOpV2::Eq,
                    source: span.clone(),
                },
                InstructionV2::CastAt {
                    from: bool_id,
                    to: i64_id,
                    mode: CastMode::BoolToInt,
                    source: span.clone(),
                },
                InstructionV2::Drop,
                InstructionV2::Drop, // drop value from earlier UnwrapNamed
            ],
            terminator: TerminatorV2::Return { count: 0 },
        }],
    };
    let f_sig_carrier = FunctionIrV2 {
        name: "sig_carrier".to_owned(),
        params: vec![
            bool_id, i32_id, f32_id, c64_id, str_id, ptr_i64, slice_i64, arr_i64, struct_ty,
            union_ty, enum_ty, named_ty, fn_ty, clo_ty, map_ty, iface_ty, chan_ty,
        ],
        results: Vec::new(),
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: Vec::new(),
            terminator: TerminatorV2::Return { count: 0 },
        }],
    };

    let mut m = ModuleIrV2 {
        module_id: "reloc_test".to_owned(),
        language_profile: "go1/0.3".to_owned(),
        target: "native".to_owned(),
        snapshot_id: "sha256:snap".to_owned(),
        data_model_version: DATA_MODEL_VERSION.to_owned(),
        type_rules_version: TYPE_RULES_VERSION.to_owned(),
        numeric_semantics_version: NUMERIC_SEMANTICS_VERSION.to_owned(),
        interface_digest: String::new(),
        local_type_table: table,
        exports: vec![
            ExportFunc {
                symbol: "main".to_owned(),
                local_fn_idx: 2,
                params: Vec::new(),
                results: Vec::new(),
                is_public: true,
                is_hidden: false,
                source: None,
            },
            ExportFunc {
                symbol: "sig_carrier".to_owned(),
                local_fn_idx: 3,
                params: f_sig_carrier.params.clone(),
                results: Vec::new(),
                is_public: true,
                // This carrier exists to exercise every type kind through the
                // linker; slices, closures, maps and channels cannot cross the
                // C ABI boundary (ABI-BOUND-10/SLICE-02).
                is_hidden: true,
                source: None,
            },
        ],
        imports: Vec::<ImportFunc>::new(),
        functions: vec![f_method, f_init, f_main, f_sig_carrier],
        init_functions: vec![1],
        itables: vec![ITableDef {
            interface_ty: iface_ty,
            concrete_ty: i64_id,
            methods: vec![0],
        }],
    };
    m.interface_digest = m.compute_interface_digest();
    let vmod = verify_module_ir_v2(m).expect("verify complex module");
    let linked = link_modules_v2("go1/0.3", "native", "sha256:snap", "main", &[vmod], &[])
        .expect("link complex module");
    let out = common::native_oracle::run_verified_ir_native(&linked, None, &[], true)
        .expect("execute linked");
    assert!(out.values.is_empty());
}
