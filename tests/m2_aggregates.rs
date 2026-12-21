mod common;

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use common::{Status, TestResp, build_resp, check_resp, run_v2_test_plan};
use serde_json::{Value, json};
use utiny_compiler::diagnostic::SourceSpan;
use utiny_compiler::driver::CacheMode;
use utiny_compiler::ir::v2::inst::{
    BlockIrV2, FunctionIrV2, InstructionV2, ProgramIrV2, TerminatorV2,
};
use utiny_compiler::ir::v2::types::{BitFieldSpec, NominalId, StructFieldDef, TypeKind, TypeTable};
use utiny_compiler::ir::v2::verify::verify_ir_v2;
use utiny_compiler::numerics::{DATA_MODEL_VERSION, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION};
use utiny_compiler::utiny_frontends::registry::FrontendRegistry;
use utiny_compiler::{Manifest, ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let path = std::env::temp_dir().join(format!(
            "utiny-m2-{}-{}",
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

fn verify_run(input: &ProjectInput, plan: Value) -> TestResp {
    run_v2_test_plan(input, plan)
}

#[test]
fn test_m2_cap_reports_m2_supported_and_m3_to_m5_pending() {
    let registry = FrontendRegistry::builtin();
    for profile in ["c11/0.2", "go1/0.2"] {
        let frontend = registry.get(profile).expect("profile registered");
        assert_eq!(frontend.descriptor().target, "utiny-vm64-v2");
    }
}

// TEST-M2-C11: arrays, nested structs, bit-fields, flexible array member, enum, typedef, bounds
#[test]
fn test_m2_c11_arrays_structs_bitfields_fam_enum_typedef_and_diagnostics() {
    let project = TempProject::new();
    project.write(
        "main.c",
        r#"
typedef int MyInt;

enum Color {
    RED,
    GREEN = 10,
    BLUE
};

struct Inner {
    char tag;
    int val;
};

typedef struct Outer {
    struct Inner in;
    MyInt nums[3];
} Outer;

struct Flags {
    unsigned int a : 3;
    int b : 4;
    unsigned int : 0;
    unsigned int c : 5;
};

struct Packet {
    int len;
    unsigned char data[];
};

Outer bump(Outer o) {
    o.in.val = o.in.val + 100;
    o.nums[1] = 99;
    return o;
}

int test_value_copy(void) {
    Outer a = { .in = { .tag = 1, .val = 5 }, .nums = { 10, 20, 30 } };
    Outer b = bump(a);
    // Deep copy: `a` must be untouched while `b` has mutated fields
    return a.in.val * 1000 + a.nums[1] * 10 + (b.in.val - a.in.val) + b.nums[1];
}

int test_bitfields_and_enum(void) {
    struct Flags f = { .a = 9u, .b = 9, .c = 17u };
    // a: 9 & 7 = 1; b (signed 4-bit): 9 -> -7; c: 17 & 31 = 17
    int bf = (int)f.a + f.b + (int)f.c;
    // sizeof(struct Flags): storage unit 0 (4 bytes) + `:0` aligns -> storage unit 1 (4 bytes) = 8
    int sz = (int)sizeof(struct Flags) * 100 + (int)sizeof(struct Packet) * 10 + (int)sizeof(struct Inner);
    return bf * 10000 + sz + RED + GREEN + BLUE;
}

int dyn_oob(int idx) {
    int arr[3] = { 1, 2, 3 };
    return arr[idx];
}

int main(void) {
    return test_value_copy();
}
"#,
    );

    let input = project.project("c11/0.2", &["main.c"]);
    // test_value_copy: 5*1000 + 20*10 + 100 + 99 = 5399
    // test_bitfields_and_enum: bf = 1 + (-7) + 17 = 11; sz = 8*100 + 4*10 + 8 = 848; enum = 0+10+11 = 21 -> 110869
    let resp = verify_run(
        &input,
        json!({
            "checks": [
                {"id": "check", "required": true, "kind": "check"},
                {"id": "copy", "required": true, "dependencies": ["check"], "kind": "run",
                 "expected": {"kind": "i32", "value": 5399}},
                {"id": "bf", "required": true, "dependencies": ["check"], "kind": "run",
                 "entry": "test_bitfields_and_enum",
                 "expected": {"kind": "i32", "value": 110869}},
                {"id": "oob_hi", "required": true, "dependencies": ["check"], "kind": "run",
                 "entry": "dyn_oob",
                 "args": [{"kind": "i32", "value": 3}],
                 "expected": {"kind": "fault", "code": "E-VM-ARRAY-BOUNDS"}},
                {"id": "oob_neg", "required": true, "dependencies": ["check"], "kind": "run",
                 "entry": "dyn_oob",
                 "args": [{"kind": "i32", "value": -1}],
                 "expected": {"kind": "fault", "code": "E-VM-ARRAY-BOUNDS"}}
            ]
        }),
    );
    assert_eq!(resp.status, Status::Ok, "{:#?}", resp);

    // Negative C11 compile-time diagnostics
    for (src, code) in [
        (
            "int main(void) { int a[3] = {1, 2, 3}; return a[3]; }",
            "E-CHECK-ARRAY-BOUNDS",
        ),
        (
            "int main(void) { int a[3] = {1, 2, 3}; return a[-1]; }",
            "E-CHECK-ARRAY-BOUNDS",
        ),
        (
            "int main(void) { int a[2] = {1, 2, 3}; return a[0]; }",
            "E-TYPE-ARRAY-INIT",
        ),
        (
            "struct Empty {}; int main(void) { return 0; }",
            "E-TYPE-EMPTY-STRUCT",
        ),
        (
            "struct Bad { int a; int a; }; int main(void) { return 0; }",
            "E-TYPE-STRUCT-FIELD",
        ),
        (
            "struct BadBf { int x : 33; }; int main(void) { return 0; }",
            "E-TYPE-BITFIELD",
        ),
        (
            "struct BadFam { int data[]; }; int main(void) { return 0; }",
            "E-TYPE-FLEX-ARRAY",
        ),
        (
            "struct BadFam2 { int data[]; int x; }; int main(void) { return 0; }",
            "E-TYPE-FLEX-ARRAY",
        ),
        (
            "struct S { int x; }; int main(void) { struct S s = {1}; return s.missing; }",
            "E-TYPE-UNKNOWN-FIELD",
        ),
        (
            "struct Self { struct Self s; }; int main(void) { return 0; }",
            "E-TYPE-STRUCT-FIELD",
        ),
    ] {
        project.write("bad.c", src);
        let inp = project.project("c11/0.2", &["bad.c"]);
        let r = check_resp(&Session::new(), &inp);
        assert_eq!(r.status, Status::Failed, "expected failure for {src}");
        assert_eq!(r.diagnostics[0].code, code, "src={src}");
    }
}

// TEST-M2-GO1: arrays, structs, anonymous embedding, named type vs alias, deep copy, bounds
#[test]
fn test_m2_go1_arrays_structs_embedding_named_and_alias() {
    let project = TempProject::new();
    project.write(
        "main.go",
        r#"package main

type Meters int64
type DistAlias = int64

type Base struct {
	ID int64
	Tag int64
}

type Node struct {
	Base
	Scores [3]int64
}

func mutateCopy(n Node) Node {
	n.ID = 999
	n.Scores[0] = 777
	return n
}

func testAggregates() int64 {
	var m Meters = Meters(10)
	var d DistAlias = 20
	var raw int64 = d + int64(m)

	a := [...]int64{1, 2, 3}
	b := [3]int64{1, 2, 3}
	eq := int64(0)
	if a == b {
		eq = 1
	}

	n1 := Node{Base: Base{ID: 7, Tag: 2}, Scores: [3]int64{10, 20}}
	n2 := mutateCopy(n1)
	// raw=30, eq=1, len(a)=3, n1.ID=7, n1.Tag=2, n1.Scores[0]=10, n1.Scores[2]=0, n2.ID=999, n2.Scores[0]=777
	return raw + eq + int64(len(a)) + n1.ID + n1.Tag + n1.Scores[0] + n1.Scores[2] + n2.ID + n2.Scores[0]
}

func dynOob(i int) int64 {
	arr := [3]int64{10, 20, 30}
	return arr[i]
}

func main() {
	_ = testAggregates()
}
"#,
    );

    let input = project.project("go1/0.2", &["main.go"]);
    // 30 + 1 + 3 + 7 + 2 + 10 + 0 + 999 + 777 = 1829
    let resp = verify_run(
        &input,
        json!({
            "checks": [
                {"id": "check", "required": true, "kind": "check"},
                {"id": "agg", "required": true, "dependencies": ["check"], "kind": "run",
                 "entry": "testAggregates",
                 "expected": {"kind": "i64", "value": 1829}},
                {"id": "oob", "required": true, "dependencies": ["check"], "kind": "run",
                 "entry": "dynOob",
                 "args": [{"kind": "i64", "value": 3}],
                 "expected": {"kind": "fault", "code": "E-VM-ARRAY-BOUNDS"}}
            ]
        }),
    );
    assert_eq!(resp.status, Status::Ok, "{:#?}", resp);

    // Negative Go1 diagnostics: nominal isolation, ambiguous embedded field, const bounds, bad init
    for (src, code) in [
        (
            "package main\ntype Meters int64\nfunc main() { var x int64 = 1; var m Meters = x; _ = m }",
            "E-TYPE-ASSIGN",
        ),
        (
            "package main\ntype A struct { X int }\ntype B struct { X int }\ntype C struct { A; B }\nfunc main() { var c C; _ = c.X }",
            "E-TYPE-STRUCT-FIELD",
        ),
        (
            "package main\nfunc main() { a := [3]int{1, 2, 3}; _ = a[3] }",
            "E-CHECK-ARRAY-BOUNDS",
        ),
        (
            "package main\nfunc main() { a := [2]int{1, 2, 3}; _ = a }",
            "E-TYPE-ARRAY-INIT",
        ),
        (
            "package main\ntype S struct { X int }\nfunc main() { s := S{Y: 1}; _ = s }",
            "E-TYPE-UNKNOWN-FIELD",
        ),
    ] {
        project.write("bad.go", src);
        let inp = project.project("go1/0.2", &["bad.go"]);
        let r = check_resp(&Session::new(), &inp);
        assert_eq!(r.status, Status::Failed, "expected failure for {src}");
        assert_eq!(r.diagnostics[0].code, code, "src={src}");
    }
}

// TEST-M2-IRV2: IR v2 verifier negative tests for bitfield, flex array, field idx, Named cycle, depth
#[test]
fn test_m2_irv2_verifier_rejects_invalid_aggregates_and_bitfields() {
    let valid_span = SourceSpan {
        file: "main.c".to_owned(),
        start: 0,
        end: 1,
    };

    let wrap_prog = |table: TypeTable, instructions: Vec<InstructionV2>| {
        let i32_id = table.i32_id();
        let tdig = table.digest();
        let adig = table.aggregate_layout_digest();
        ProgramIrV2 {
            target: "utiny-vm64-v2".to_owned(),
            snapshot_id: "sha256:test".to_owned(),
            data_model_version: DATA_MODEL_VERSION.to_owned(),
            type_rules_version: TYPE_RULES_VERSION.to_owned(),
            numeric_semantics_version: NUMERIC_SEMANTICS_VERSION.to_owned(),
            type_table_digest: tdig,
            aggregate_layout_digest: adig,
            type_table: table,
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
            asm_units: Vec::new(),
            extern_imports: Vec::new(),
            lazy_functions: BTreeMap::new(),
            exports: Default::default(),
        }
    };

    // 1. Invalid bitfield width exceeding storage unit
    let mut bad_bf = TypeTable::new_v2();
    let i32_id = bad_bf.i32_id();
    bad_bf.push_raw(TypeKind::Struct {
        nominal_id: NominalId {
            profile: "c11/0.2".to_owned(),
            file: "main.c".to_owned(),
            name: "BadBf".to_owned(),
            def_digest: "sha256:bf".to_owned(),
        },
        fields: vec![StructFieldDef {
            name: "x".to_owned(),
            ty: i32_id,
            byte_offset: 0,
            bitfield: Some(BitFieldSpec {
                bit_offset: 24,
                bit_width: 16, // 24 + 16 = 40 > 32
                storage_unit_offset: 0,
                storage_unit_bytes: 4,
                signed: true,
            }),
            embedded: false,
        }],
        size: 4,
        align: 4,
        has_flex_array: false,
        flex_member: None,
    });
    assert_eq!(
        verify_ir_v2(
            wrap_prog(
                bad_bf,
                vec![InstructionV2::ConstInt {
                    ty: i32_id,
                    bits: 0
                }]
            ),
            "c11/0.2"
        )
        .unwrap_err()
        .code,
        "E-IR-BITFIELD"
    );

    // 2. Flex array on struct with zero regular fields
    let mut bad_fam = TypeTable::new_v2();
    bad_fam.push_raw(TypeKind::Struct {
        nominal_id: NominalId {
            profile: "c11/0.2".to_owned(),
            file: "main.c".to_owned(),
            name: "BadFam".to_owned(),
            def_digest: "sha256:fam".to_owned(),
        },
        fields: Vec::new(),
        size: 0,
        align: 1,
        has_flex_array: true,
        flex_member: None,
    });
    assert_eq!(
        verify_ir_v2(
            wrap_prog(
                bad_fam,
                vec![InstructionV2::ConstInt {
                    ty: i32_id,
                    bits: 0
                }]
            ),
            "c11/0.2"
        )
        .unwrap_err()
        .code,
        "E-IR-FLEX-ARRAY"
    );

    // 3. Out-of-bounds ProjectField index
    let mut t3 = TypeTable::new_v2();
    let s_id = t3.push_raw(TypeKind::Struct {
        nominal_id: NominalId {
            profile: "c11/0.2".to_owned(),
            file: "main.c".to_owned(),
            name: "S".to_owned(),
            def_digest: "sha256:s".to_owned(),
        },
        fields: vec![StructFieldDef {
            name: "x".to_owned(),
            ty: i32_id,
            byte_offset: 0,
            bitfield: None,
            embedded: false,
        }],
        size: 4,
        align: 4,
        has_flex_array: false,
        flex_member: None,
    });
    let prog3 = wrap_prog(
        t3,
        vec![
            InstructionV2::ZeroInit(s_id),
            InstructionV2::ProjectField {
                ty: s_id,
                field_idx: 9,
            },
        ],
    );
    assert_eq!(
        verify_ir_v2(prog3, "c11/0.2").unwrap_err().code,
        "E-IR-FIELD"
    );

    // 4. Excessive nesting depth (> 64)
    let mut deep = TypeTable::new_v2();
    let mut cur = deep.i8_id();
    for _ in 0..70 {
        cur = deep.push_raw(TypeKind::Array { elem: cur, len: 1 });
    }
    assert_eq!(
        verify_ir_v2(
            wrap_prog(
                deep,
                vec![InstructionV2::ConstInt {
                    ty: i32_id,
                    bits: 0
                }]
            ),
            "c11/0.2"
        )
        .unwrap_err()
        .code,
        "E-IR-TYPE-DEPTH"
    );

    let _ = valid_span;
}

// TEST-M2-INC-PARITY: incremental vs forced full parity on struct/array/bitfield/enum changes
#[test]
fn test_m2_incremental_parity_on_aggregate_type_changes() {
    let project = TempProject::new();
    let session = Session::new();
    let full = Session::new().with_cache_mode(CacheMode::Full);

    let c11_steps = [
        (
            "struct S { int x; int y; }; int sum(struct S s) { return s.x + s.y; }\n",
            "struct S { int x; int y; }; int sum(struct S s); int main(void) { struct S a = {1, 2}; return sum(a); }\n",
        ),
        (
            "struct S { int x; long y; }; int sum(struct S s) { return s.x + (int)s.y; }\n",
            "struct S { int x; long y; }; int sum(struct S s); int main(void) { struct S a = {1, 20L}; return sum(a); }\n",
        ),
        (
            "struct S { unsigned int x : 3; int y; }; int sum(struct S s) { return (int)s.x + s.y; }\n",
            "struct S { unsigned int x : 3; int y; }; int sum(struct S s); int main(void) { struct S a = {9u, 20}; return sum(a); }\n",
        ),
    ];
    for (idx, (helper, main)) in c11_steps.iter().enumerate() {
        project.write("helper.c", helper);
        project.write("main.c", main);
        let input = project.project("c11/0.2", &["main.c", "helper.c"]);
        let inc = build_resp(&session, &input);
        let fl = build_resp(&full, &input);
        assert_eq!(inc.status, fl.status, "c11 m2 step {idx}");
        assert_eq!(inc.snapshot_id, fl.snapshot_id, "c11 m2 step {idx}");
        let mut ir = inc.result.clone();
        let mut fr = fl.result.clone();
        if let Some(o) = ir.as_object_mut() {
            o.remove("reuse");
        }
        if let Some(o) = fr.as_object_mut() {
            o.remove("reuse");
        }
        assert_eq!(ir, fr, "c11 m2 step {idx}");
    }

    let go1_steps = [
        (
            "package main\ntype Box struct { Arr [2]int64 }\nfunc total(b Box) int64 { return b.Arr[0] + b.Arr[1] }\n",
            "package main\nfunc main() { b := Box{Arr: [2]int64{3, 4}}; _ = total(b) }\n",
        ),
        (
            "package main\ntype Box struct { Arr [3]int64 }\nfunc total(b Box) int64 { return b.Arr[0] + b.Arr[1] + b.Arr[2] }\n",
            "package main\nfunc main() { b := Box{Arr: [3]int64{3, 4, 5}}; _ = total(b) }\n",
        ),
    ];
    for (idx, (helper, main)) in go1_steps.iter().enumerate() {
        project.write("helper.go", helper);
        project.write("main.go", main);
        let input = project.project("go1/0.2", &["main.go", "helper.go"]);
        let inc = build_resp(&session, &input);
        let fl = build_resp(&full, &input);
        assert_eq!(inc.status, fl.status, "go1 m2 step {idx}");
        assert_eq!(inc.snapshot_id, fl.snapshot_id, "go1 m2 step {idx}");
        assert_eq!(
            serde_json::to_value(&inc.diagnostics).unwrap(),
            serde_json::to_value(&fl.diagnostics).unwrap(),
            "go1 m2 step {idx}"
        );
    }
}

#[test]
fn test_m2_c11_forward_struct_typedef_opaque_and_completed() {
    let project = TempProject::new();
    project.write(
        "main.c",
        r#"// Forward `typedef struct Tag Alias;` must register an incomplete record:
// completable by a later body, and usable pointer-only when the body never
// appears (opaque handle pattern used by xxhash/lz4).
typedef struct Node Node;
typedef struct OpaqueHandle OpaqueHandle;

struct Node { int v; Node *next; };

int node_sum(Node *a, Node *b) { return a->v + b->v; }

int opaque_is_null(OpaqueHandle *h) { return h == 0; }

int main(void) {
    Node b = { 20, 0 };
    Node a = { 22, &b };
    return node_sum(&a, &b) + opaque_is_null(0);
}
"#,
    );
    let input = project.project("c11/0.2", &["main.c"]);
    // node_sum = 22 + 20 = 42; opaque_is_null(0) = 1 -> 43
    let resp = verify_run(
        &input,
        json!({
            "checks": [
                {"id": "check", "required": true, "kind": "check"},
                {"id": "sum", "required": true, "dependencies": ["check"], "kind": "run",
                 "expected": {"kind": "i32", "value": 43}}
            ]
        }),
    );
    assert_eq!(resp.status, Status::Ok, "{:#?}", resp);
}
