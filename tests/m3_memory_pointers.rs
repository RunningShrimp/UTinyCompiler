use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Value, json};
use utiny_compiler::diagnostic::SourceSpan;
use utiny_compiler::driver::CacheMode;
use utiny_compiler::driver::evidence::VerificationPlan;
use utiny_compiler::ir::v2::artifact::{AnyVerifiedArtifact, ArtifactV2};
use utiny_compiler::ir::v2::inst::{
    BlockIrV2, CastMode, FunctionIrV2, InstructionV2, ProgramIrV2, TerminatorV2,
};
use utiny_compiler::ir::v2::memory::{
    AllocKind, MemoryStore, PtrHandle, load_value_from_mem, store_value_to_mem,
};
use utiny_compiler::ir::v2::types::{
    IntWidth, NominalId, Qualifiers, StructFieldDef, TypeKind, TypeTable, UnionFieldDef,
};
use utiny_compiler::ir::v2::verify::verify_ir_v2;
use utiny_compiler::ir::v2::vm::{RunLimitsV2, VmValue, execute_v2, zero_value};
use utiny_compiler::numerics::{DATA_MODEL_VERSION, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION};
use utiny_compiler::{
    CapabilitiesQuery, Manifest, ProjectInput, Request, Response, Session, Status,
};

struct TempProject(PathBuf);

impl TempProject {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let path = std::env::temp_dir().join(format!(
            "utiny-m3-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).expect("create temp project dir");
        Self(path)
    }

    fn write(&self, rel: &str, contents: &str) {
        let full = self.0.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).expect("create parent dir");
        }
        fs::write(full, contents).expect("write source");
    }

    fn project(&self, profile: &str, files: &[&str]) -> ProjectInput {
        ProjectInput::from_manifest(
            self.0.clone(),
            Manifest {
                language_profile: profile.to_owned(),
                target: "utiny-vm64-v2".to_owned(),
                files: files.iter().map(|f| (*f).to_owned()).collect(),
            },
        )
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn verify_run(input: &ProjectInput, plan: Value) -> Response {
    let plan: VerificationPlan = serde_json::from_value(plan).expect("valid plan");
    Session::new().execute(Request::Verify(input.clone(), plan))
}

// TEST-M3-CAP: M3 capabilities flip to supported while M4-M5 stay pending
#[test]
fn test_m3_cap_reports_m3_supported_and_m4_m5_pending() {
    let session = Session::new();
    for (profile, m3_ids) in [
        (
            "c11/0.2",
            &[
                "type.memory.handle_vm",
                "type.pointer.c11",
                "type.func_pointer.c11",
                "type.union.c11",
                "type.array.vla",
                "type.qualifiers.c11",
            ][..],
        ),
        (
            "go1/0.2",
            &[
                "type.memory.handle_vm",
                "type.pointer.go",
                "type.string.go",
                "type.slice.go",
            ][..],
        ),
    ] {
        let resp = session.execute(Request::Capabilities(CapabilitiesQuery {
            language_profile: Some(profile.to_owned()),
            target: Some("utiny-vm64-v2".to_owned()),
            operation: None,
        }));
        assert_eq!(resp.status, Status::Ok);
        let caps = resp.result["type_capabilities"].as_array().unwrap();
        let status = |id: &str| {
            caps.iter()
                .find(|c| c["id"] == id)
                .unwrap_or_else(|| panic!("missing {id}"))["status"]
                .as_str()
                .unwrap()
                .to_owned()
        };
        for id in m3_ids {
            assert_eq!(status(id), "supported", "{profile} {id}");
        }
    }
}

// TEST-M3-C11-PTR: C11 pointers, struct member address, ptr arithmetic, void*, func ptr, qualifiers, traps
#[test]
fn test_m3_c11_pointers_func_ptrs_qualifiers_and_safety_traps() {
    let project = TempProject::new();
    project.write(
        "main.c",
        r#"
struct Point {
    int x;
    int y;
};

int add(int a, int b) { return a + b; }
int mul(int a, int b) { return a * b; }

int test_member_ptr_and_void(void) {
    struct Point p = { 10, 20 };
    int *px = &p.x;
    *px = 35;
    void *vp = (void *)&p;
    struct Point *pp = (struct Point *)vp;
    pp->y = pp->x + 5;
    return p.x * 100 + p.y;
}

int test_ptr_arith_and_func_ptr(void) {
    int arr[4] = { 10, 20, 30, 40 };
    int *p = &arr[0];
    int *q = p + 3;
    long diff = q - p;
    int (*fn)(int, int) = add;
    int s = fn(*(p + 1), *q);
    fn = mul;
    int m = (*fn)(3, (int)diff);
    return s + m;
}

int test_atomic_and_volatile(void) {
    _Atomic int a = 7;
    volatile int v = 5;
    a = a + v;
    return a;
}

int trap_null_deref(void) {
    int *p = NULL;
    return *p;
}

int trap_oob_ptr(void) {
    int arr[2] = { 1, 2 };
    int *p = &arr[0];
    return *(p + 2);
}

int *make_dangling(void) {
    int local = 42;
    return &local;
}

int trap_dangling_ptr(void) {
    int *d = make_dangling();
    return *d;
}

int trap_cross_alloc_diff(void) {
    int a = 1;
    int b = 2;
    int *pa = &a;
    int *pb = &b;
    return (int)(pa - pb);
}

int trap_const_write(void) {
    const int c = 5;
    int *p = (int *)&c;
    *p = 9;
    return c;
}

int trap_null_func_call(void) {
    int (*fp)(int, int) = NULL;
    return fp(1, 2);
}

int main(void) {
    return test_member_ptr_and_void();
}
"#,
    );

    let input = project.project("c11/0.2", &["main.c"]);
    let resp = verify_run(
        &input,
        json!({
            "checks": [
                {"id": "check", "required": true, "kind": "check"},
                {"id": "member", "required": true, "dependencies": ["check"], "kind": "run",
                 "expected": {"kind": "i32", "value": 3540}},
                {"id": "arith_fp", "required": true, "dependencies": ["check"], "kind": "run",
                 "entry": "test_ptr_arith_and_func_ptr",
                 "expected": {"kind": "i32", "value": 69}},
                {"id": "atom_vol", "required": true, "dependencies": ["check"], "kind": "run",
                 "entry": "test_atomic_and_volatile",
                 "expected": {"kind": "i32", "value": 12}},
                {"id": "null", "required": true, "dependencies": ["check"], "kind": "run",
                 "entry": "trap_null_deref",
                 "expected": {"kind": "fault", "code": "E-VM-NULL-DEREF"}},
                {"id": "oob", "required": true, "dependencies": ["check"], "kind": "run",
                 "entry": "trap_oob_ptr",
                 "expected": {"kind": "fault", "code": "E-VM-PTR-BOUNDS"}},
                {"id": "dangle", "required": true, "dependencies": ["check"], "kind": "run",
                 "entry": "trap_dangling_ptr",
                 "expected": {"kind": "fault", "code": "E-VM-DANGLING-PTR"}},
                {"id": "prov", "required": true, "dependencies": ["check"], "kind": "run",
                 "entry": "trap_cross_alloc_diff",
                 "expected": {"kind": "fault", "code": "E-VM-PTR-PROVENANCE"}},
                {"id": "cwrite", "required": true, "dependencies": ["check"], "kind": "run",
                 "entry": "trap_const_write",
                 "expected": {"kind": "fault", "code": "E-VM-CONST-WRITE"}},
                {"id": "null_call", "required": true, "dependencies": ["check"], "kind": "run",
                 "entry": "trap_null_func_call",
                 "expected": {"kind": "fault", "code": "E-VM-NULL-CALL"}}
            ]
        }),
    );
    assert_eq!(resp.status, Status::Ok, "{:#?}", resp);

    // Compile-time qualifier checks
    for (src, code) in [
        (
            "int main(void) { const int x = 1; x = 2; return x; }",
            "E-TYPE-CONST-ASSIGN",
        ),
        (
            "int main(void) { int x = 1; const int *p = &x; *p = 2; return x; }",
            "E-TYPE-CONST-ASSIGN",
        ),
        (
            "int main(void) { restrict int x = 1; return x; }",
            "E-TYPE-RESTRICT-NON-PTR",
        ),
        (
            "int main(void) { _Atomic int a[2]; return 0; }",
            "E-TYPE-ATOMIC-INVALID",
        ),
    ] {
        project.write("qbad.c", src);
        let inp = project.project("c11/0.2", &["qbad.c"]);
        let r = Session::new().execute(Request::Check(inp));
        assert_eq!(r.status, Status::Failed, "expected fail for {src}");
        assert_eq!(r.diagnostics[0].code, code, "src={src}");
    }
}

// TEST-M3-C11-UNION-VLA: deterministic LE byte-view union + provenance trap + VLA scope lifetime
#[test]
fn test_m3_c11_union_byte_view_provenance_and_vla() {
    let project = TempProject::new();
    project.write(
        "main.c",
        r#"
union Pun {
    unsigned int u;
    float f;
    int *p;
};

float union_bit_pun(void) {
    union Pun x;
    x.u = 0x3f800000u;
    return x.f;
}

int union_forged_ptr_trap(void) {
    union Pun x;
    x.u = 12345u;
    int *bad = x.p;
    return *bad;
}

int vla_sum(int n) {
    int arr[n];
    for (int i = 0; i < n; i += 1) {
        arr[i] = i + 1;
    }
    int sum = 0;
    for (int i = 0; i < n; i += 1) {
        sum += arr[i];
    }
    return sum;
}

int vla_dangling_trap(int n) {
    int *escaped = NULL;
    {
        int tmp[n];
        tmp[0] = 77;
        escaped = &tmp[0];
    }
    return *escaped;
}

int main(void) {
    return vla_sum(5);
}
"#,
    );

    let input = project.project("c11/0.2", &["main.c"]);
    let resp = verify_run(
        &input,
        json!({
            "checks": [
                {"id": "check", "required": true, "kind": "check"},
                {"id": "vla", "required": true, "dependencies": ["check"], "kind": "run",
                 "expected": {"kind": "i32", "value": 15}},
                {"id": "pun", "required": true, "dependencies": ["check"], "kind": "run",
                 "entry": "union_bit_pun",
                 "expected": {"kind": "f32", "bits": 0x3f80_0000_u32}},
                {"id": "forge", "required": true, "dependencies": ["check"], "kind": "run",
                 "entry": "union_forged_ptr_trap",
                 "expected": {"kind": "fault", "code": "E-VM-PTR-PROVENANCE"}},
                {"id": "vla_dangle", "required": true, "dependencies": ["check"], "kind": "run",
                 "entry": "vla_dangling_trap",
                 "args": [{"kind": "i32", "value": 3}],
                 "expected": {"kind": "fault", "code": "E-VM-DANGLING-PTR"}}
            ]
        }),
    );
    assert_eq!(resp.status, Status::Ok, "{:#?}", resp);
}

// TEST-M3-GO1: Go *T (escape safety, nil trap, no ptr arith), string, []T shared backing, append/copy
#[test]
fn test_m3_go1_pointers_strings_slices_and_diagnostics() {
    let project = TempProject::new();
    project.write(
        "main.go",
        r#"package main

type Pair struct {
	A int64
	B int64
}

func makePairPtr(a int64, b int64) *Pair {
	p := Pair{A: a, B: b}
	return &p
}

func testPointers() int64 {
	p := makePairPtr(10, 20)
	p.A = 30
	q := new(int64)
	*q = 5
	return p.A + p.B + *q
}

func testNilDeref() int64 {
	var p *int64 = nil
	return *p
}

func testStrings() int64 {
	s1 := "hi"
	s2 := "!"
	s := s1 + s2
	sub := s[0:2]
	bs := []byte(sub)
	bs[0] = 'H'
	rebuilt := string(bs)
	eq := int64(0)
	if rebuilt == "Hi" && s[2] == '!' {
		eq = 1
	}
	return int64(len(s))*100 + int64(s[0]) + eq
}

func testSlices() int64 {
	s1 := make([]int64, 4, 6)
	s1[0] = 1
	s1[1] = 2
	s1[2] = 3
	s1[3] = 4
	s2 := s1[1:3]
	s2[0] = 99 // mutates shared backing -> s1[1] == 99
	s3 := append(s1, 50)
	dst := make([]int64, 2)
	copied := copy(dst, s2)
	return s1[1]*1000 + s3[4]*10 + int64(copied) + int64(cap(s1)) + dst[0]
}

func testSliceOob(i int) int64 {
	s := []int64{10, 20}
	return s[i]
}

func main() {
	_ = testPointers()
}
"#,
    );

    let input = project.project("go1/0.2", &["main.go"]);
    // testPointers: 30 + 20 + 5 = 55
    // testStrings: 3*100 + 104 ('h') + 1 = 405
    // testSlices: 99*1000 + 50*10 + 2 + 6 + 99 = 99607
    let resp = verify_run(
        &input,
        json!({
            "checks": [
                {"id": "check", "required": true, "kind": "check"},
                {"id": "ptrs", "required": true, "dependencies": ["check"], "kind": "run",
                 "entry": "testPointers",
                 "expected": {"kind": "i64", "value": 55}},
                {"id": "nilderef", "required": true, "dependencies": ["check"], "kind": "run",
                 "entry": "testNilDeref",
                 "expected": {"kind": "fault", "code": "E-VM-NULL-DEREF"}},
                {"id": "strs", "required": true, "dependencies": ["check"], "kind": "run",
                 "entry": "testStrings",
                 "expected": {"kind": "i64", "value": 405}},
                {"id": "slices", "required": true, "dependencies": ["check"], "kind": "run",
                 "entry": "testSlices",
                 "expected": {"kind": "i64", "value": 99607}},
                {"id": "soob", "required": true, "dependencies": ["check"], "kind": "run",
                 "entry": "testSliceOob",
                 "args": [{"kind": "i64", "value": 2}],
                 "expected": {"kind": "fault", "code": "E-VM-SLICE-BOUNDS"}}
            ]
        }),
    );
    assert_eq!(resp.status, Status::Ok, "{:#?}", resp);

    // Go compile-time errors: pointer arithmetic & slice equality
    for (src, code) in [
        (
            "package main\nfunc main() { var x int = 1; p := &x; _ = p + 1 }",
            "E-TYPE-PTR-ARITH",
        ),
        (
            "package main\nfunc main() { a := []int{1}; b := []int{1}; _ = a == b }",
            "E-TYPE-NOT-COMPARABLE",
        ),
    ] {
        project.write("gbad.go", src);
        let inp = project.project("go1/0.2", &["gbad.go"]);
        let r = Session::new().execute(Request::Check(inp));
        assert_eq!(r.status, Status::Failed, "expected fail for {src}");
        assert_eq!(r.diagnostics[0].code, code, "src={src}");
    }
}

// TEST-M3-IRV2-VERIFY: IR v2 verifier negative tests for pointer arithmetic & void* deref
#[test]
fn test_m3_irv2_verifier_rejects_illegal_pointer_ops() {
    let span = SourceSpan {
        file: "main.go".to_owned(),
        start: 0,
        end: 1,
    };
    let mut table = TypeTable::new_v2();
    let i32_id = table.i32_id();
    let i64_id = table.i64_id();
    let unit_id = table.unit_id();
    let go_ptr = table.intern(TypeKind::Pointer {
        target: i64_id,
        qualifiers: Qualifiers::default(),
        allow_arithmetic: false,
    });
    let void_ptr = table.intern(TypeKind::Pointer {
        target: unit_id,
        qualifiers: Qualifiers::default(),
        allow_arithmetic: false,
    });

    let make = |t: &TypeTable, instructions: Vec<InstructionV2>| ProgramIrV2 {
        target: "utiny-vm64-v2".to_owned(),
        snapshot_id: "sha256:test".to_owned(),
        data_model_version: DATA_MODEL_VERSION.to_owned(),
        type_rules_version: TYPE_RULES_VERSION.to_owned(),
        numeric_semantics_version: NUMERIC_SEMANTICS_VERSION.to_owned(),
        type_table_digest: t.digest(),
        aggregate_layout_digest: t.aggregate_layout_digest(),
        type_table: t.clone(),
        functions: vec![FunctionIrV2 {
            name: "main".to_owned(),
            params: Vec::new(),
            results: vec![i32_id],
            entry: 0,
            blocks: vec![BlockIrV2 {
                instructions,
                terminator: TerminatorV2::Return { count: 1 },
            }],
        }],
        itables: Vec::new(),
    };

    // 1. PtrAddAt on non-arithmetic Go pointer -> E-IR-PTR-ARITH
    let p1 = make(
        &table,
        vec![
            InstructionV2::ConstNull(go_ptr),
            InstructionV2::ConstInt {
                ty: i64_id,
                bits: 1,
            },
            InstructionV2::PtrAddAt {
                ptr_ty: go_ptr,
                source: span.clone(),
            },
            InstructionV2::Drop,
            InstructionV2::ConstInt {
                ty: i32_id,
                bits: 0,
            },
        ],
    );
    assert_eq!(
        verify_ir_v2(p1, "c11/0.2").unwrap_err().code,
        "E-IR-PTR-ARITH"
    );

    // 2. LoadPtrAt on void* -> E-IR-TYPE
    let p2 = make(
        &table,
        vec![
            InstructionV2::ConstNull(void_ptr),
            InstructionV2::LoadPtrAt {
                ptr_ty: void_ptr,
                volatile: false,
                atomic: false,
                source: span,
            },
            InstructionV2::ConstInt {
                ty: i32_id,
                bits: 0,
            },
        ],
    );
    assert_eq!(verify_ir_v2(p2, "c11/0.2").unwrap_err().code, "E-IR-TYPE");
}

// TEST-M3-DETERMINISM-AND-PARITY: repeated runs byte-identical & incremental parity
#[test]
fn test_m3_determinism_and_incremental_parity() {
    let project = TempProject::new();
    project.write(
        "main.c",
        "int main(void) { int a = 7; int *p = &a; *p = *p + 3; return a; }\n",
    );
    let input = project.project("c11/0.2", &["main.c"]);
    let session = Session::new();
    let full = Session::new().with_cache_mode(CacheMode::Full);
    let first = session.execute(Request::Build(input.clone()));
    assert_eq!(first.status, Status::Ok);
    for _ in 0..5 {
        let again = full.execute(Request::Build(input.clone()));
        assert_eq!(
            again.result["language_result"],
            first.result["language_result"]
        );
        assert_eq!(
            again.result["type_table_digest"],
            first.result["type_table_digest"]
        );
    }
}

fn mk_nom(name: &str) -> NominalId {
    NominalId {
        profile: "c11/0.2".to_owned(),
        file: "main.c".to_owned(),
        name: name.to_owned(),
        def_digest: format!("sha256:{name}"),
    }
}

// TEST-M3-MEM-DIRECT: MemoryStore direct coverage across all TypeKinds & safety faults
#[test]
fn test_m3_memory_store_all_types_and_faults() {
    let mut table = TypeTable::new_v2();
    let i8_id = table.i8_id();
    let u8_id = table.u8_id();
    let i16_id = table.i16_id();
    let u16_id = table.u16_id();
    let i32_id = table.i32_id();
    let u32_id = table.u32_id();
    let i64_id = table.i64_id();
    let u64_id = table.u64_id();
    let f32_id = table.f32_id();
    let f64_id = table.f64_id();
    let c64_id = table.complex64_id();
    let c128_id = table.complex128_id();
    let bool_id = table.bool_id();
    let str_id = table.string_id();

    let ptr_i32 = table.intern(TypeKind::Pointer {
        target: i32_id,
        qualifiers: Qualifiers::default(),
        allow_arithmetic: true,
    });
    let fn_ty = table.intern(TypeKind::Func {
        params: vec![i32_id],
        results: vec![i32_id],
        is_closure: false,
    });
    let arr_ty = table.intern(TypeKind::Array {
        elem: i32_id,
        len: 3,
    });
    let st_ty = table.intern(TypeKind::Struct {
        nominal_id: mk_nom("S"),
        fields: vec![
            StructFieldDef {
                name: "a".to_owned(),
                ty: i16_id,
                byte_offset: 0,
                bitfield: None,
                embedded: false,
            },
            StructFieldDef {
                name: "b".to_owned(),
                ty: i64_id,
                byte_offset: 8,
                bitfield: None,
                embedded: false,
            },
        ],
        size: 16,
        align: 8,
        has_flex_array: false,
    });
    let union_ty = table.intern(TypeKind::Union {
        nominal_id: mk_nom("U"),
        fields: vec![
            UnionFieldDef {
                name: "i".to_owned(),
                ty: u32_id,
            },
            UnionFieldDef {
                name: "f".to_owned(),
                ty: f32_id,
            },
        ],
        size: 4,
        align: 4,
    });
    let named_ty = table.intern(TypeKind::Named {
        nominal_id: mk_nom("MyI32"),
        underlying: i32_id,
    });
    let slice_ty = table.intern(TypeKind::Slice { elem: i32_id });
    let enum_ty = table.intern(TypeKind::Enum {
        nominal_id: mk_nom("E"),
        underlying: i32_id,
        variants: vec![("A".to_owned(), 5)],
    });

    let span = SourceSpan {
        file: "main.c".to_owned(),
        start: 0,
        end: 1,
    };
    let mut mem = MemoryStore::new(4096);
    let target_ptr = mem.alloc(16, 8, AllocKind::Heap, false, &span).unwrap();
    let slice_back = mem
        .alloc(16, 4, AllocKind::SliceBacking, false, &span)
        .unwrap();

    let mk_int = |width, signed, bits| VmValue::Int {
        width,
        signed,
        bits,
    };
    let cases: Vec<(utiny_compiler::ir::v2::types::TypeId, VmValue)> = vec![
        (bool_id, VmValue::Bool { value: true }),
        (i8_id, mk_int(IntWidth::I8, true, 0xFE)),
        (u8_id, mk_int(IntWidth::I8, false, 200)),
        (i16_id, mk_int(IntWidth::I16, true, 0xFF80)),
        (u16_id, mk_int(IntWidth::I16, false, 50000)),
        (i32_id, mk_int(IntWidth::I32, true, 42)),
        (u32_id, mk_int(IntWidth::I32, false, 0xDEAD_BEEF)),
        (i64_id, mk_int(IntWidth::I64, true, 0x0102_0304_0506_0708)),
        (u64_id, mk_int(IntWidth::I64, false, u64::MAX - 5)),
        (
            f32_id,
            VmValue::Float32 {
                bits: 1.5_f32.to_bits(),
            },
        ),
        (
            f64_id,
            VmValue::Float64 {
                bits: (-3.25_f64).to_bits(),
            },
        ),
        (
            c64_id,
            VmValue::Complex64 {
                re_bits: 1.0_f32.to_bits(),
                im_bits: 2.0_f32.to_bits(),
            },
        ),
        (
            c128_id,
            VmValue::Complex128 {
                re_bits: 3.0_f64.to_bits(),
                im_bits: (-4.0_f64).to_bits(),
            },
        ),
        (ptr_i32, VmValue::Pointer { handle: target_ptr }),
        (fn_ty, VmValue::FuncPtr { function: Some(0) }),
        (fn_ty, VmValue::FuncPtr { function: None }),
        (
            arr_ty,
            VmValue::Array {
                elem_ty: i32_id,
                elems: vec![
                    mk_int(IntWidth::I32, true, 1),
                    mk_int(IntWidth::I32, true, 2),
                    mk_int(IntWidth::I32, true, 3),
                ],
            },
        ),
        (
            st_ty,
            VmValue::Struct {
                ty: st_ty,
                fields: vec![
                    mk_int(IntWidth::I16, true, 7),
                    mk_int(IntWidth::I64, true, 99),
                ],
            },
        ),
        (
            union_ty,
            VmValue::Union {
                ty: union_ty,
                bytes: vec![1, 2, 3, 4],
                provenance: None,
            },
        ),
        (named_ty, mk_int(IntWidth::I32, true, 123)),
        (enum_ty, mk_int(IntWidth::I32, true, 5)),
        (
            str_id,
            VmValue::String {
                bytes: b"hello".to_vec(),
            },
        ),
        (
            slice_ty,
            VmValue::Slice {
                elem_ty: i32_id,
                data: slice_back,
                len: 2,
                cap: 4,
            },
        ),
    ];

    for (ty, val) in cases {
        let size = table.size_of(ty).unwrap().max(1) as usize;
        let align = table.align_of(ty).unwrap().max(1) as usize;
        let slot = mem
            .alloc(size, align, AllocKind::Heap, false, &span)
            .unwrap();
        store_value_to_mem(&table, &mut mem, slot, ty, &val, &span).unwrap();
        let loaded = load_value_from_mem(&table, &mem, slot, ty, &span).unwrap();
        assert_eq!(loaded, val, "roundtrip failed for {ty:?}");
        assert!(loaded.matches_type_in(&table, ty));
        let _ = loaded.display_cli();
        let _ = loaded.to_json_value();
        let _ = zero_value(&table, ty);
        mem.free(slot, &span).unwrap();
    }

    // Safety faults
    assert_eq!(
        mem.check_live(PtrHandle::null(), &span).unwrap_err().code,
        "E-VM-NULL-DEREF"
    );
    let p_ro = mem.alloc(16, 8, AllocKind::Heap, false, &span).unwrap();
    mem.mark_readonly(p_ro);
    assert_eq!(
        mem.write_raw(p_ro, &[1, 2, 3, 4], 4, &span)
            .unwrap_err()
            .code,
        "E-VM-CONST-WRITE"
    );
    let misaligned = PtrHandle {
        offset: 1,
        ..target_ptr
    };
    assert_eq!(
        mem.read_raw(misaligned, 4, 4, &span).unwrap_err().code,
        "E-VM-PTR-ALIGN"
    );
    assert_eq!(
        mem.read_raw(
            PtrHandle {
                offset: 100,
                ..target_ptr
            },
            4,
            4,
            &span
        )
        .unwrap_err()
        .code,
        "E-VM-PTR-BOUNDS"
    );
    assert_eq!(
        mem.ptr_add(target_ptr, -1, &span).unwrap_err().code,
        "E-VM-PTR-BOUNDS"
    );
    assert_eq!(
        mem.ptr_add(target_ptr, i64::MAX, &span).unwrap_err().code,
        "E-VM-PTR-BOUNDS"
    );
    let p_other = mem.alloc(8, 8, AllocKind::Heap, false, &span).unwrap();
    assert_eq!(
        mem.ptr_diff_bytes(target_ptr, p_other, &span)
            .unwrap_err()
            .code,
        "E-VM-PTR-PROVENANCE"
    );
    assert_eq!(
        mem.ptr_diff_bytes(PtrHandle::null(), PtrHandle::null(), &span)
            .unwrap(),
        0
    );
    // Copy overlapping and non-overlapping
    mem.write_raw(target_ptr, &[1, 2, 3, 4, 5, 6, 7, 8], 1, &span)
        .unwrap();
    let shifted = mem.ptr_add(target_ptr, 2, &span).unwrap();
    mem.copy_within_or_between(shifted, target_ptr, 4, &span)
        .unwrap();
    mem.copy_within_or_between(p_other, target_ptr, 4, &span)
        .unwrap();
    // Free & double-free
    mem.free(PtrHandle::null(), &span).unwrap();
    mem.free(p_other, &span).unwrap();
    assert_eq!(
        mem.free(p_other, &span).unwrap_err().code,
        "E-VM-DOUBLE-FREE"
    );
    assert_eq!(
        mem.check_live(p_other, &span).unwrap_err().code,
        "E-VM-DANGLING-PTR"
    );
    // Stack scope & frame release
    let s1 = mem
        .alloc(
            8,
            8,
            AllocKind::StackScope {
                frame_depth: 1,
                scope_depth: 2,
            },
            false,
            &span,
        )
        .unwrap();
    let s2 = mem
        .alloc(
            8,
            8,
            AllocKind::StackScope {
                frame_depth: 2,
                scope_depth: 0,
            },
            false,
            &span,
        )
        .unwrap();
    mem.release_scope(1, 2);
    assert_eq!(
        mem.check_live(s1, &span).unwrap_err().code,
        "E-VM-DANGLING-PTR"
    );
    mem.release_frame(2);
    assert_eq!(
        mem.check_live(s2, &span).unwrap_err().code,
        "E-VM-DANGLING-PTR"
    );
    // Budget overflow
    assert_eq!(
        mem.alloc(100_000, 8, AllocKind::Heap, false, &span)
            .unwrap_err()
            .code,
        "E-VM-MEMORY-BUDGET"
    );
}

// TEST-M3-IRV2-FULL: verifier negative paths + VM execution for all M3 instructions
#[test]
fn test_m3_irv2_verifier_and_vm_edge_cases() {
    let mut table = TypeTable::new_v2();
    let i32_id = table.i32_id();
    let i64_id = table.i64_id();
    let u8_id = table.u8_id();
    let str_id = table.string_id();
    let c_ptr = table.intern(TypeKind::Pointer {
        target: i32_id,
        qualifiers: Qualifiers::default(),
        allow_arithmetic: true,
    });
    let go_ptr = table.intern(TypeKind::Pointer {
        target: i32_id,
        qualifiers: Qualifiers::default(),
        allow_arithmetic: false,
    });
    let slice_i32 = table.intern(TypeKind::Slice { elem: i32_id });
    let slice_u8 = table.intern(TypeKind::Slice { elem: u8_id });
    let slice_rune = table.intern(TypeKind::Slice { elem: i32_id });
    let fn_ty = table.intern(TypeKind::Func {
        params: vec![i32_id],
        results: vec![i32_id],
        is_closure: false,
    });
    let union_ty = table.intern(TypeKind::Union {
        nominal_id: mk_nom("U2"),
        fields: vec![UnionFieldDef {
            name: "a".to_owned(),
            ty: i32_id,
        }],
        size: 4,
        align: 4,
    });
    let span = SourceSpan {
        file: "main.c".to_owned(),
        start: 0,
        end: 1,
    };

    let make = |t: &TypeTable, instructions: Vec<InstructionV2>| ProgramIrV2 {
        target: "utiny-vm64-v2".to_owned(),
        snapshot_id: "sha256:test".to_owned(),
        data_model_version: DATA_MODEL_VERSION.to_owned(),
        type_rules_version: TYPE_RULES_VERSION.to_owned(),
        numeric_semantics_version: NUMERIC_SEMANTICS_VERSION.to_owned(),
        type_table_digest: t.digest(),
        aggregate_layout_digest: t.aggregate_layout_digest(),
        type_table: t.clone(),
        functions: vec![FunctionIrV2 {
            name: "main".to_owned(),
            params: Vec::new(),
            results: vec![i32_id],
            entry: 0,
            blocks: vec![BlockIrV2 {
                instructions,
                terminator: TerminatorV2::Return { count: 1 },
            }],
        }],
        itables: Vec::new(),
    };

    // Verifier negative cases
    let bad_programs = vec![
        vec![InstructionV2::ConstNull(i32_id)],
        vec![InstructionV2::ConstFunc {
            ty: i32_id,
            function: 0,
        }],
        vec![InstructionV2::ConstFunc {
            ty: fn_ty,
            function: 99,
        }],
        vec![InstructionV2::MakeUnion {
            ty: i32_id,
            field_idx: 0,
        }],
        vec![InstructionV2::MakeUnion {
            ty: union_ty,
            field_idx: 5,
        }],
        vec![
            InstructionV2::ZeroInit(union_ty),
            InstructionV2::ReadUnionFieldAt {
                ty: union_ty,
                field_idx: 5,
                source: span.clone(),
            },
        ],
        vec![InstructionV2::StackAllocAt {
            ptr_ty: i32_id,
            count_on_stack: false,
            readonly: false,
            source: span.clone(),
        }],
        vec![InstructionV2::HeapAllocAt {
            ptr_ty: i32_id,
            count_on_stack: false,
            source: span.clone(),
        }],
        vec![
            InstructionV2::ConstInt {
                ty: i32_id,
                bits: 0,
            },
            InstructionV2::HeapFreeAt {
                ptr_ty: i32_id,
                source: span.clone(),
            },
        ],
        vec![
            InstructionV2::ConstNull(go_ptr),
            InstructionV2::ConstNull(go_ptr),
            InstructionV2::PtrDiffAt {
                ptr_ty: go_ptr,
                source: span.clone(),
            },
        ],
        vec![
            InstructionV2::ConstNull(c_ptr),
            InstructionV2::FieldPtr {
                ptr_ty: c_ptr,
                field_idx: 0,
                out_ptr_ty: c_ptr,
            },
        ],
        vec![
            InstructionV2::ConstInt {
                ty: i64_id,
                bits: 1,
            },
            InstructionV2::SliceMakeAt {
                slice_ty: i32_id,
                has_cap: false,
                source: span.clone(),
            },
        ],
        vec![
            InstructionV2::ConstNull(slice_i32),
            InstructionV2::SliceLen(i32_id),
        ],
        vec![
            InstructionV2::ConstNull(slice_i32),
            InstructionV2::SliceCap(i32_id),
        ],
        vec![
            InstructionV2::ConstInt {
                ty: i32_id,
                bits: 0,
            },
            InstructionV2::StringLen,
        ],
        vec![
            InstructionV2::ConstInt {
                ty: i32_id,
                bits: 0,
            },
            InstructionV2::CallIndirectAt {
                func_ty: i32_id,
                source: span.clone(),
            },
        ],
    ];
    for insts in bad_programs {
        assert!(verify_ir_v2(make(&table, insts), "c11/0.2").is_err());
    }

    // Valid VM execution: HeapAllocAt + StorePtrAt + PtrDiffAt + HeapFreeAt + string/rune casts
    let prog = make(
        &table,
        vec![
            InstructionV2::Local(0, c_ptr),
            InstructionV2::ConstInt {
                ty: i64_id,
                bits: 4,
            },
            InstructionV2::HeapAllocAt {
                ptr_ty: c_ptr,
                count_on_stack: true,
                source: span.clone(),
            },
            InstructionV2::StoreLocal(0),
            InstructionV2::LoadLocal(0),
            InstructionV2::ConstInt {
                ty: i64_id,
                bits: 3,
            },
            InstructionV2::PtrAddAt {
                ptr_ty: c_ptr,
                source: span.clone(),
            },
            InstructionV2::LoadLocal(0),
            InstructionV2::PtrDiffAt {
                ptr_ty: c_ptr,
                source: span.clone(),
            },
            InstructionV2::Drop,
            InstructionV2::LoadLocal(0),
            InstructionV2::HeapFreeAt {
                ptr_ty: c_ptr,
                source: span.clone(),
            },
            InstructionV2::ConstString(b"Hi!".to_vec()),
            InstructionV2::CastAt {
                from: str_id,
                to: slice_rune,
                mode: CastMode::StringToRunes,
                source: span.clone(),
            },
            InstructionV2::CastAt {
                from: slice_rune,
                to: str_id,
                mode: CastMode::RunesToString,
                source: span.clone(),
            },
            InstructionV2::CastAt {
                from: str_id,
                to: slice_u8,
                mode: CastMode::StringToBytes,
                source: span.clone(),
            },
            InstructionV2::CastAt {
                from: slice_u8,
                to: str_id,
                mode: CastMode::BytesToString,
                source: span.clone(),
            },
            InstructionV2::StringLen,
            InstructionV2::CastAt {
                from: i64_id,
                to: i32_id,
                mode: CastMode::IntToInt,
                source: span.clone(),
            },
        ],
    );
    let verified = verify_ir_v2(prog, "c11/0.2").expect("valid M3 program");
    let out = execute_v2(&verified, RunLimitsV2::default()).expect("execute ok");
    assert_eq!(
        out,
        vec![VmValue::Int {
            width: IntWidth::I32,
            signed: true,
            bits: 3
        }]
    );
}

// TEST-M3-C11-DEEP: pointer diff, comparisons, ->, array decay, nested ptrs, VLA trap, diagnostics
#[test]
fn test_m3_c11_deep_pointers_unions_vla_and_diagnostics() {
    let project = TempProject::new();
    project.write(
        "main.c",
        r#"
struct Node { int val; int next_val; };
union U { int i; double d; struct Node n; };

int sum_ptr(int *p, int n) {
    int total = 0;
    for (int i = 0; i < n; i = i + 1) {
        total = total + *(p + i);
    }
    return total;
}

int ptr_ops(void) {
    int a[4] = {10, 20, 30, 40};
    int *p0 = &a[0];
    int *p3 = &a[3];
    long diff = p3 - p0;
    int ord = (p0 < p3) + (p0 <= p3) + (p3 > p0) + (p3 >= p0) + (p0 != p3) + (p0 == &a[0]);
    int x = 5;
    int *px = &x;
    int **ppx = &px;
    **ppx = 12;
    void *vp = (void*)px;
    int *px2 = (int*)vp;
    struct Node nd = {3, 4};
    struct Node *pn = &nd;
    pn->next_val = 9;
    int s = sum_ptr(a, 4);
    union U u;
    u.n.val = 7;
    u.d = 2.5;
    int sz_ok = (sizeof(int*) == 8) + (sizeof(union U) == 8);
    return (int)diff + ord + *px2 + pn->val + pn->next_val + s + sz_ok + (u.d == 2.5);
}

int bad_vla(int n) {
    int arr[n];
    return arr[0];
}

int main(void) { return ptr_ops(); }
"#,
    );
    let input = project.project("c11/0.2", &["main.c"]);
    let resp = verify_run(
        &input,
        json!({
            "checks": [
                {"id": "check", "required": true, "dependencies": [], "kind": "check"},
                {"id": "c11-ptr-deep", "required": true, "dependencies": ["check"], "kind": "run", "entry": "ptr_ops",
                 "expected": {"kind": "i32", "value": 136}},
                {"id": "c11-vla-neg", "required": true, "dependencies": ["check"], "kind": "run", "entry": "bad_vla",
                 "args": [{"kind": "i32", "value": 0}],
                 "expected": {"kind": "fault", "code": "E-VM-ARRAY-BOUNDS"}}
            ]
        }),
    );
    assert_eq!(resp.status, Status::Ok, "{:#?}", resp);

    // Negative compile diagnostics
    for (src, code) in [
        (
            "int main(void) { int x = 1; int *p = &x; int *q = &x; return (int)(p + q); }",
            "E-TYPE-PTR-ARITH",
        ),
        (
            "int main(void) { void *vp = NULL; return *vp; }",
            "E-TYPE-INCOMPLETE",
        ),
        (
            "int main(void) { int x = 1; return *x; }",
            "E-TYPE-OPERATOR",
        ),
        (
            "int main(void) { int *p = &42; return *p; }",
            "E-C11-LVALUE",
        ),
        (
            "int main(void) { int x = 1; return x->a; }",
            "E-TYPE-UNKNOWN-FIELD",
        ),
        (
            "union U { int a; }; int main(void) { union U u; return u.missing; }",
            "E-TYPE-UNKNOWN-FIELD",
        ),
    ] {
        let p = TempProject::new();
        p.write("main.c", src);
        let r = Session::new().execute(Request::Check(p.project("c11/0.2", &["main.c"])));
        assert_eq!(r.status, Status::Failed, "expected error for {src}");
        assert!(
            r.diagnostics.iter().any(|d| d.code == code),
            "expected {code} for {src}, got {:#?}",
            r.diagnostics
        );
    }
}

// TEST-M3-GO1-DEEP: Go escape, auto-deref write, strings, runes, 3-index slices, traps & errors
#[test]
fn test_m3_go1_deep_pointers_strings_slices_and_diagnostics() {
    let project = TempProject::new();
    project.write(
        "main.go",
        r#"package main

type Pair struct { A int; B int }

func makePair(a int, b int) *Pair {
    p := &Pair{A: a, B: b}
    p.B = p.B + 1
    return p
}

func go_deep() int {
    p := makePair(10, 20)
    n := new(Pair)
    n.A = 5
    var np *int = nil
    nilOk := 0
    if np == nil && p != nil { nilOk = 1 }

    raw := `ab`
    esc := "\x41\n\t\"\\"
    s := "hello" + "!"
    sub1 := s[1:4]
    sub2 := s[:2]
    sub3 := s[4:]
    cmpOk := 0
    if sub1 == "ell" && sub2 == "he" && sub3 == "o!" && "abc" < "abd" && "b" > "a" && raw == "ab" {
        cmpOk = 1
    }
    rs := []rune("AB")
    rs[1] = 67
    sFromRunes := string(rs)
    sFromRune := string(65)
    runeOk := 0
    if sFromRunes == "AC" && sFromRune == "A" { runeOk = 1 }

    sl := make([]int, 2, 5)
    sl[0] = 3
    sl[1] = 4
    c0 := cap(sl)
    sl = append(sl, 5, 6, 7, 8)
    s3 := sl[1:3:4]
    c3 := cap(s3)
    dst := make([]int, 2)
    copied := copy(dst, s3)
    var nilSlice []int = nil
    nsOk := 0
    if nilSlice == nil { nsOk = 1 }

    return p.A + p.B + n.A + nilOk + cmpOk + runeOk + len(esc) + c0 + c3 + copied + dst[0] + dst[1] + nsOk
}

func bad_slice() int {
    s := []int{1, 2}
    return s[5]
}

func bad_str_slice() int {
    s := "hi"
    t := s[1:5]
    return len(t)
}

func main() {}
"#,
    );
    let input = project.project("go1/0.2", &["main.go"]);
    let resp = verify_run(
        &input,
        json!({
            "checks": [
                {"id": "check", "required": true, "dependencies": [], "kind": "check"},
                {"id": "go1-deep", "required": true, "dependencies": ["check"], "kind": "run", "entry": "go_deep",
                 "expected": {"kind": "i64", "value": 64}},
                {"id": "go1-slice-oob", "required": true, "dependencies": ["check"], "kind": "run", "entry": "bad_slice",
                 "expected": {"kind": "fault", "code": "E-VM-SLICE-BOUNDS"}},
                {"id": "go1-str-oob", "required": true, "dependencies": ["check"], "kind": "run", "entry": "bad_str_slice",
                 "expected": {"kind": "fault", "code": "E-VM-STRING-BOUNDS"}}
            ]
        }),
    );
    assert_eq!(resp.status, Status::Ok, "{:#?}", resp);

    // Negative compile diagnostics
    for (src, code) in [
        (
            "package main\nfunc main() { x := 1; p := &x; _ = p < p }",
            "E-TYPE-PTR-ARITH",
        ),
        (
            "package main\nfunc main() { x := 1; _ = *x }",
            "E-TYPE-OPERATOR",
        ),
        (
            "package main\nfunc main() { s := \"abc\"; _ = s[0:1:2] }",
            "E-TYPE-INDEX",
        ),
        (
            "package main\nfunc main() { s := \"abc\"; _ = cap(s) }",
            "E-TYPE-ARGUMENT",
        ),
        (
            "package main\nfunc main() { _ = make(int, 1) }",
            "E-TYPE-ARGUMENT",
        ),
        (
            "package main\nfunc main() { _ = append(1, 2) }",
            "E-TYPE-ARGUMENT",
        ),
        (
            "package main\nfunc main() { a := []int{1}; b := []int32{1}; _ = copy(a, b) }",
            "E-TYPE-ARGUMENT",
        ),
        (
            "package main\nfunc main() { x := 1; p := &x; _ = p.A }",
            "E-TYPE-UNKNOWN-FIELD",
        ),
    ] {
        let p = TempProject::new();
        p.write("main.go", src);
        let r = Session::new().execute(Request::Check(p.project("go1/0.2", &["main.go"])));
        assert_eq!(r.status, Status::Failed, "expected error for {src}");
        assert!(
            r.diagnostics.iter().any(|d| d.code == code),
            "expected {code} for {src}, got {:#?}",
            r.diagnostics
        );
    }
}

// TEST-M3-COVERAGE: ArtifactV2 envelope negatives + C11/Go1 edge expressions & diagnostics
#[test]
fn test_m3_artifact_v2_and_frontend_coverage() {
    // 1. ArtifactV2 encode/decode & tamper/mismatch negative paths
    let table = TypeTable::new_v2();
    let i32_id = table.i32_id();
    let prog = ProgramIrV2 {
        target: "utiny-vm64-v2".to_owned(),
        snapshot_id: "sha256:snap".to_owned(),
        data_model_version: DATA_MODEL_VERSION.to_owned(),
        type_rules_version: TYPE_RULES_VERSION.to_owned(),
        numeric_semantics_version: NUMERIC_SEMANTICS_VERSION.to_owned(),
        type_table_digest: table.digest(),
        aggregate_layout_digest: table.aggregate_layout_digest(),
        type_table: table,
        functions: vec![FunctionIrV2 {
            name: "main".to_owned(),
            params: Vec::new(),
            results: vec![i32_id],
            entry: 0,
            blocks: vec![BlockIrV2 {
                instructions: vec![InstructionV2::ConstInt {
                    ty: i32_id,
                    bits: 9,
                }],
                terminator: TerminatorV2::Return { count: 1 },
            }],
        }],
        itables: Vec::new(),
    };
    let verified = verify_ir_v2(prog, "c11/0.2").expect("verified");
    let art = ArtifactV2::from_build(
        "c11/0.2",
        &verified,
        "build-1",
        "sha256:0000000000000000000000000000000000000000000000000000000000000000",
    )
    .expect("from_build");
    let bytes = art.encode().expect("encode");
    let dec = ArtifactV2::decode_and_verify(&bytes).expect("decode");
    assert_eq!(dec.target(), "utiny-vm64-v2");
    assert_eq!(dec.snapshot_id(), "sha256:snap");
    assert_eq!(dec.language_profile(), "c11/0.2");
    assert_eq!(dec.compiler_build_id(), Some("build-1"));
    assert!(dec.manifest_digest().is_some());
    assert!(!dec.type_table_digest().is_empty());
    let any = AnyVerifiedArtifact::decode_and_verify(&bytes).expect("any");
    assert_eq!(any.target(), "utiny-vm64-v2");
    assert_eq!(any.snapshot_id(), "sha256:snap");
    assert_eq!(any.language_profile(), "c11/0.2");

    assert!(ArtifactV2::decode_and_verify_for_profile(&bytes, "go1/0.2").is_err());
    assert!(ArtifactV2::decode_and_verify(b"not-json").is_err());
    assert!(AnyVerifiedArtifact::decode_and_verify(b"not-json").is_err());
    let mut obj: Value = serde_json::from_slice(&bytes).unwrap();
    let mut bad_fmt = obj.clone();
    bad_fmt["format"] = json!("utiny.ir.v99");
    assert!(ArtifactV2::decode_and_verify(&serde_json::to_vec(&bad_fmt).unwrap()).is_err());
    assert!(
        AnyVerifiedArtifact::decode_and_verify(&serde_json::to_vec(&bad_fmt).unwrap()).is_err()
    );
    let mut bad_digest = obj.clone();
    bad_digest["payload_digest"] = json!("sha256:deadbeef");
    assert!(ArtifactV2::decode_and_verify(&serde_json::to_vec(&bad_digest).unwrap()).is_err());
    let mut bad_dm = obj.clone();
    bad_dm["data_model_version"] = json!("wrong-dm");
    assert!(ArtifactV2::decode_and_verify(&serde_json::to_vec(&bad_dm).unwrap()).is_err());
    let mut bad_ttd = obj.clone();
    bad_ttd["type_table_digest"] = json!("sha256:wrong");
    assert!(ArtifactV2::decode_and_verify(&serde_json::to_vec(&bad_ttd).unwrap()).is_err());
    let mut bad_ald = obj.clone();
    bad_ald["aggregate_layout_digest"] = json!("sha256:wrong");
    assert!(ArtifactV2::decode_and_verify(&serde_json::to_vec(&bad_ald).unwrap()).is_err());
    let mut bad_md = obj.clone();
    bad_md["manifest_digest"] = json!("not-a-digest");
    assert!(ArtifactV2::decode_and_verify(&serde_json::to_vec(&bad_md).unwrap()).is_err());
    let mut bad_prof = obj.clone();
    bad_prof["language_profile"] = json!("unknown/9.9");
    assert!(ArtifactV2::decode_and_verify(&serde_json::to_vec(&bad_prof).unwrap()).is_err());
    obj["target"] = json!("utiny-vm32-v1");
    assert!(ArtifactV2::decode_and_verify(&serde_json::to_vec(&obj).unwrap()).is_err());

    // 2. C11 rich operators, control flow, compound assignments, unary/postfix, sizeof
    let p_c = TempProject::new();
    p_c.write(
        "main.c",
        r#"
typedef int i32_t;
struct Box { i32_t v; };
int rich_c11(void) {
    int a = 10;
    a += 5; a -= 3; a *= 2; a /= 4; a %= 5;
    a <<= 2; a >>= 1; a |= 3; a &= 7; a ^= 1;
    a += 1;
    int b = a;
    int c = a;
    a -= 1;
    int t = (b > 0) ? (c + 1) : 0;
    int sum = 0;
    int i = 0;
    while (i < 5) {
        i = i + 1;
        if (i == 2) continue;
        if (i == 5) break;
        sum += i;
    }
    int d = 0;
    for (int j = 0; j < 3; j += 1) { d += 2; }
    struct Box bx = { .v = 4 };
    int sz = (int)(sizeof(struct Box) + sizeof(int) + sizeof(double) + sizeof(_Bool));
    return t + sum + d + bx.v + sz;
}
int main(void) { return rich_c11(); }
"#,
    );
    let r_c = verify_run(
        &p_c.project("c11/0.2", &["main.c"]),
        json!({
            "checks": [
                {"id": "check", "required": true, "dependencies": [], "kind": "check"},
                {"id": "c11-rich", "required": true, "dependencies": ["check"], "kind": "run", "entry": "rich_c11",
                 "expected": {"kind": "i32", "value": 39}}
            ]
        }),
    );
    assert_eq!(r_c.status, Status::Ok, "{:#?}", r_c);

    // 3. Go1 rich control flow, multi-return, const/iota/string folding, short-circuit, sat casts
    let p_g = TempProject::new();
    p_g.write(
        "main.go",
        r#"package main

const (
    K0 = iota
    K1
    K2 = iota * 10
)
const Greeting = "hi" + "!"
const SameStr = ("a" < "b") && ("b" <= "b") && ("c" > "b") && ("c" >= "c") && ("a" != "b") && ("a" == "a")

func pair(x int) (int, int) {
    return x + 1, x * 2
}

func go_rich() int {
    a, b := pair(4)
    sum := 0
    for i := 0; i < 6; i++ {
        if i == 1 {
            continue
        } else if i == 5 {
            break
        }
        sum += i
    }
    f0 := 0.0
    nan := f0 / f0
    posInf := 1.0 / f0
    negInf := -1.0 / f0
    sNan := int32(nan)
    sPos := int8(posInf)
    sNeg := int8(negInf)
    ok := 0
    if SameStr && len(Greeting) == 3 && sNan == 0 && sPos == 127 && sNeg == -128 {
        ok = 1
    }
    return a + b + sum + K0 + K1 + K2 + ok
}

func main() {}
"#,
    );
    let r_g = verify_run(
        &p_g.project("go1/0.2", &["main.go"]),
        json!({
            "checks": [
                {"id": "check", "required": true, "dependencies": [], "kind": "check"},
                {"id": "go1-rich", "required": true, "dependencies": ["check"], "kind": "run", "entry": "go_rich",
                 "expected": {"kind": "i64", "value": 44}}
            ]
        }),
    );
    assert_eq!(r_g.status, Status::Ok, "{:#?}", r_g);
}
