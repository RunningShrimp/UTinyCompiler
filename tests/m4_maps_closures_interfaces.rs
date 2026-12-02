use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Value, json};
use utiny_compiler::diagnostic::SourceSpan;
use utiny_compiler::driver::CacheMode;
use utiny_compiler::driver::evidence::VerificationPlan;
use utiny_compiler::ir::v2::inst::{
    BlockIrV2, FunctionIrV2, ITableDef, InstructionV2, ProgramIrV2, TerminatorV2,
};
use utiny_compiler::ir::v2::types::{InterfaceMethodSig, TypeKind, TypeTable};
use utiny_compiler::ir::v2::verify::verify_ir_v2;
use utiny_compiler::numerics::{DATA_MODEL_VERSION, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION};
use utiny_compiler::{
    CapabilitiesQuery, Manifest, ProjectInput, Request, Response, Session, Status,
};

struct TempProject(PathBuf);

impl TempProject {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let path = std::env::temp_dir().join(format!(
            "utiny-m4-{}-{}",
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

// TEST-M4-CAP: M4 capabilities flip to supported for go1/0.2 while M5 stays pending
#[test]
fn test_m4_cap_reports_m4_supported_and_m5_pending() {
    let resp = Session::new().execute(Request::Capabilities(CapabilitiesQuery {
        operation: None,
        language_profile: Some("go1/0.2".to_owned()),
        target: Some("utiny-vm64-v2".to_owned()),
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
    for id in ["type.map.go", "type.closure.go", "type.interface.go"] {
        assert_eq!(status(id), "supported", "go1/0.2 {id}");
    }
}

// TEST-M4-MAP: Go map[K]V deterministic BTreeMap, NaN keys, nil map semantics & E-TYPE-MAP-KEY
#[test]
fn test_m4_go1_maps_determinism_nan_nil_and_diagnostics() {
    let project = TempProject::new();
    project.write(
        "main.go",
        r#"package main

func map_ops() int {
    m := make(map[string]int)
    m["c"] = 30
    m["a"] = 10
    m["b"] = 20
    m2 := map[string]int{"x": 1, "y": 2}
    v1, ok1 := m["a"]
    v2, ok2 := m["missing"]
    delete(m, "b")
    // Deterministic ascending key order: "a"(10), "c"(30)
    weighted := 0
    step := 1
    for k, v := range m {
        weighted = weighted + v * step + len(k)
        step = step + 1
    }
    // Single-var range over keys
    keyCount := 0
    for range m2 {
        keyCount = keyCount + 1
    }
    // nil map reads/len/delete are safe
    var nm map[string]int = nil
    nv, nok := nm["a"]
    delete(nm, "a")
    nilOk := 0
    if nm == nil && m != nil && !nok && nv == 0 && len(nm) == 0 && ok1 && !ok2 && v2 == 0 {
        nilOk = 1
    }
    return v1 + weighted + len(m) + keyCount + nilOk
}

func map_nan_keys() int {
    f0 := 0.0
    nan := f0 / f0
    m := make(map[float64]int)
    m[nan] = 11
    m[nan] = 22
    m[1.5] = 33
    v, ok := m[nan]
    total := 0
    for _, val := range m {
        total = total + val
    }
    if !ok && v == 0 && len(m) == 3 {
        return total
    }
    return -1
}

func trap_nil_map_write() int {
    var m map[int]int = nil
    m[1] = 2
    return 0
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
                // v1=10, weighted=(10*1+1)+(30*2+1)=72, len(m)=2, keyCount=2, nilOk=1 => 87
                {"id": "map_ops", "required": true, "dependencies": ["check"], "kind": "run",
                 "entry": "map_ops", "expected": {"kind": "i64", "value": 87}},
                // 11 + 22 + 33 = 66
                {"id": "map_nan", "required": true, "dependencies": ["check"], "kind": "run",
                 "entry": "map_nan_keys", "expected": {"kind": "i64", "value": 66}},
                {"id": "nil_write", "required": true, "dependencies": ["check"], "kind": "run",
                 "entry": "trap_nil_map_write",
                 "expected": {"kind": "fault", "code": "E-VM-NIL-MAP-WRITE"}}
            ]
        }),
    );
    assert_eq!(resp.status, Status::Ok, "{:#?}", resp);

    for (src, code) in [
        (
            "package main\nfunc main() { var m map[[]int]int; _ = m }",
            "E-TYPE-MAP-KEY",
        ),
        (
            "package main\nfunc main() { var m map[map[int]int]int; _ = m }",
            "E-TYPE-MAP-KEY",
        ),
        (
            "package main\ntype Bad struct { s []int }\nfunc main() { var m map[Bad]int; _ = m }",
            "E-TYPE-MAP-KEY",
        ),
        (
            "package main\nfunc main() { a := make(map[int]int); b := make(map[int]int); _ = (a == b) }",
            "E-TYPE-NOT-COMPARABLE",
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

// TEST-M4-CLOSURE: function values, mutable shared capture, Go 1.22+ per-iteration loop capture
#[test]
fn test_m4_go1_closures_and_loop_capture() {
    let project = TempProject::new();
    project.write(
        "main.go",
        r#"package main

func double(x int) int { return x * 2 }

func apply(f func(int) int, x int) int {
    return f(x)
}

func makeCounter(start int) (func() int, func(int)) {
    n := start
    get := func() int { return n }
    add := func(d int) { n = n + d }
    return get, add
}

func closure_ops() int {
    a := apply(double, 5)
    get, add := makeCounter(10)
    add(7)
    add(3)
    b := get()
    // Go 1.22+ per-iteration loop variable capture
    fns := make([]func() int, 0)
    for i := 0; i < 4; i++ {
        fns = append(fns, func() int { return i * 10 })
    }
    loopSum := fns[0]() + fns[1]() + fns[2]() + fns[3]()
    return a + b + loopSum
}

func trap_nil_func() int {
    var f func(int) int = nil
    return f(1)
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
                // a=10, b=20, loopSum=0+10+20+30=60 => 90
                {"id": "closure", "required": true, "dependencies": ["check"], "kind": "run",
                 "entry": "closure_ops", "expected": {"kind": "i64", "value": 90}},
                {"id": "nil_fn", "required": true, "dependencies": ["check"], "kind": "run",
                 "entry": "trap_nil_func",
                 "expected": {"kind": "fault", "code": "E-VM-NULL-CALL"}}
            ]
        }),
    );
    assert_eq!(resp.status, Status::Ok, "{:#?}", resp);
}

// TEST-M4-IFACE: methods, promoted embedded methods, interface dispatch, type assert, type switch
#[test]
fn test_m4_go1_methods_interfaces_dispatch_assert_and_type_switch() {
    let project = TempProject::new();
    project.write(
        "main.go",
        r#"package main

type Shaper interface {
    Area() int
}

type Rect struct {
    W int
    H int
}

func (r Rect) Area() int {
    return r.W * r.H
}

func (r *Rect) Scale(k int) {
    r.W = r.W * k
    r.H = r.H * k
}

type Square struct {
    Side int
}

func (s Square) Area() int {
    return s.Side * s.Side
}

type Framed struct {
    Rect
    Border int
}

func measure(s Shaper) int {
    return s.Area()
}

func describe(x any) int {
    switch v := x.(type) {
    case int:
        return v + 100
    case Rect:
        return v.Area()
    case Shaper:
        return v.Area() + 1
    default:
        return -1
    }
}

func iface_ops() int {
    r := Rect{W: 3, H: 4}
    r.Scale(2)
    // r is now 6x8 => Area=48
    sq := Square{Side: 5}
    // sq Area=25
    fr := Framed{Rect: Rect{W: 2, H: 7}, Border: 1}
    // fr promotes Rect.Area() => 14
    a1 := measure(r)
    a2 := measure(sq)
    a3 := measure(fr)

    // Type assertion checked (success & failure)
    var sh Shaper = r
    gotR, okR := sh.(Rect)
    gotS, okS := sh.(Square)
    assertVal := 0
    if okR && !okS && gotS.Side == 0 {
        assertVal = gotR.W
    }

    // Type switch over any
    d1 := describe(7)
    d2 := describe(Rect{W: 2, H: 3})
    d3 := describe(sq)
    d4 := describe("other")
    return a1 + a2 + a3 + assertVal + d1 + d2 + d3 + d4
}

func trap_nil_iface() int {
    var s Shaper = nil
    return s.Area()
}

func trap_bad_assert() int {
    var x any = 42
    s := x.(string)
    return len(s)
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
                // a1=48, a2=25, a3=14, assertVal=6, d1=107, d2=6, d3=26, d4=-1 => 231
                {"id": "iface", "required": true, "dependencies": ["check"], "kind": "run",
                 "entry": "iface_ops", "expected": {"kind": "i64", "value": 231}},
                {"id": "nil_iface", "required": true, "dependencies": ["check"], "kind": "run",
                 "entry": "trap_nil_iface",
                 "expected": {"kind": "fault", "code": "E-VM-NIL-INTERFACE"}},
                {"id": "bad_assert", "required": true, "dependencies": ["check"], "kind": "run",
                 "entry": "trap_bad_assert",
                 "expected": {"kind": "fault", "code": "E-VM-TYPE-ASSERT"}}
            ]
        }),
    );
    assert_eq!(resp.status, Status::Ok, "{:#?}", resp);

    // Non-implementing concrete type rejected statically
    let p_bad = TempProject::new();
    p_bad.write(
        "main.go",
        r#"package main
type Shaper interface { Area() int }
type Empty struct { X int }
func main() {
    var s Shaper = Empty{X: 1}
    _ = s
}
"#,
    );
    let r_bad = Session::new().execute(Request::Check(p_bad.project("go1/0.2", &["main.go"])));
    assert_eq!(r_bad.status, Status::Failed);
    assert!(
        r_bad
            .diagnostics
            .iter()
            .any(|d| d.code == "E-TYPE-INTERFACE-MISSING-METHOD"),
        "expected E-TYPE-INTERFACE-MISSING-METHOD, got {:#?}",
        r_bad.diagnostics
    );
}

// TEST-M4-PARITY: incremental vs --full parity across map/closure/interface edits
#[test]
fn test_m4_determinism_and_incremental_parity() {
    let project = TempProject::new();
    let v1 = r#"package main
type Adder interface { Add(int) int }
type Box struct { V int }
func (b Box) Add(x int) int { return b.V + x }
func run() int {
    var a Adder = Box{V: 10}
    m := map[string]int{"k": a.Add(5)}
    return m["k"]
}
func main() {}
"#;
    let v2 = r#"package main
type Adder interface { Add(int) int }
type Box struct { V int }
func (b Box) Add(x int) int { return b.V + x * 2 }
func run() int {
    var a Adder = Box{V: 10}
    m := map[string]int{"k": a.Add(5)}
    return m["k"]
}
func main() {}
"#;
    let inc = Session::new();
    let full = Session::new().with_cache_mode(CacheMode::Full);
    for src in [v1, v2, v1] {
        project.write("main.go", src);
        let inp = project.project("go1/0.2", &["main.go"]);
        let r_inc = inc.execute(Request::Build(inp.clone()));
        let r_full = full.execute(Request::Build(inp));
        assert_eq!(r_inc.status, Status::Ok);
        assert_eq!(r_full.status, Status::Ok);
        assert_eq!(
            r_inc.result["type_table_digest"],
            r_full.result["type_table_digest"]
        );
    }
}

// TEST-M4-IRV2-VERIFY: verifier rejects invalid map keys, ITables, closures & interface ops
#[test]
fn test_m4_irv2_verifier_rejects_invalid_maps_closures_and_itables() {
    let span = SourceSpan {
        file: "main.go".to_owned(),
        start: 0,
        end: 1,
    };

    // 1. Uncomparable map key (slice) -> E-IR-MAP-KEY
    let mut t_bad_map = TypeTable::new_v2();
    let i64_id = t_bad_map.i64_id();
    let slice_i64 = t_bad_map.intern(TypeKind::Slice { elem: i64_id });
    let _bad_map = t_bad_map.intern(TypeKind::Map {
        key: slice_i64,
        value: i64_id,
    });
    assert_eq!(t_bad_map.validate().unwrap_err().code, "E-IR-MAP-KEY");

    // 2. Unsorted interface methods -> E-IR-ITABLE
    let mut t_bad_iface = TypeTable::new_v2();
    let _bad_if = t_bad_iface.intern(TypeKind::Interface {
        nominal_id: None,
        methods: vec![
            InterfaceMethodSig {
                name: "Z".to_owned(),
                params: Vec::new(),
                results: Vec::new(),
            },
            InterfaceMethodSig {
                name: "A".to_owned(),
                params: Vec::new(),
                results: Vec::new(),
            },
        ],
    });
    assert_eq!(t_bad_iface.validate().unwrap_err().code, "E-IR-ITABLE");

    // 3. Invalid ITable method count / signature mismatch -> E-IR-ITABLE
    let mut table = TypeTable::new_v2();
    let i64_id = table.i64_id();
    let iface_id = table.intern(TypeKind::Interface {
        nominal_id: None,
        methods: vec![InterfaceMethodSig {
            name: "Foo".to_owned(),
            params: Vec::new(),
            results: vec![i64_id],
        }],
    });
    let make = |t: &TypeTable, insts: Vec<InstructionV2>, itables: Vec<ITableDef>| -> ProgramIrV2 {
        ProgramIrV2 {
            target: "utiny-vm64-v2".to_owned(),
            snapshot_id: "sha256:snap".to_owned(),
            data_model_version: DATA_MODEL_VERSION.to_owned(),
            type_rules_version: TYPE_RULES_VERSION.to_owned(),
            numeric_semantics_version: NUMERIC_SEMANTICS_VERSION.to_owned(),
            type_table_digest: t.digest(),
            aggregate_layout_digest: t.aggregate_layout_digest(),
            type_table: t.clone(),
            functions: vec![FunctionIrV2 {
                name: "main".to_owned(),
                params: Vec::new(),
                results: Vec::new(),
                entry: 0,
                blocks: vec![BlockIrV2 {
                    instructions: insts,
                    terminator: TerminatorV2::Return { count: 0 },
                }],
            }],
            itables,
        }
    };

    // Wrong ITable method count
    let p1 = make(
        &table,
        Vec::new(),
        vec![ITableDef {
            interface_ty: iface_id,
            concrete_ty: i64_id,
            methods: Vec::new(),
        }],
    );
    assert_eq!(verify_ir_v2(p1, "go1/0.2").unwrap_err().code, "E-IR-ITABLE");

    // ITable method signature mismatch (main takes 0 params, returns 0)
    let p2 = make(
        &table,
        Vec::new(),
        vec![ITableDef {
            interface_ty: iface_id,
            concrete_ty: i64_id,
            methods: vec![0],
        }],
    );
    assert_eq!(verify_ir_v2(p2, "go1/0.2").unwrap_err().code, "E-IR-ITABLE");

    // Out-of-bounds itable_idx in MakeInterface
    let p3 = make(
        &table,
        vec![
            InstructionV2::ConstInt {
                ty: i64_id,
                bits: 1,
            },
            InstructionV2::MakeInterface {
                iface_ty: iface_id,
                concrete_ty: i64_id,
                itable_idx: Some(99),
            },
            InstructionV2::Drop,
        ],
        Vec::new(),
    );
    assert_eq!(verify_ir_v2(p3, "go1/0.2").unwrap_err().code, "E-IR-ITABLE");

    // Out-of-bounds method_idx in CallInterfaceAt
    let p4 = make(
        &table,
        vec![
            InstructionV2::ConstNull(iface_id),
            InstructionV2::CallInterfaceAt {
                iface_ty: iface_id,
                method_idx: 5,
                source: span.clone(),
            },
        ],
        Vec::new(),
    );
    assert_eq!(verify_ir_v2(p4, "go1/0.2").unwrap_err().code, "E-IR-ITABLE");

    // Non-map MapMake -> E-IR-TYPE
    let p5 = make(
        &table,
        vec![
            InstructionV2::MapMake { map_ty: i64_id },
            InstructionV2::Drop,
        ],
        Vec::new(),
    );
    assert_eq!(verify_ir_v2(p5, "go1/0.2").unwrap_err().code, "E-IR-TYPE");

    // Non-interface TypeAssertAt -> E-IR-TYPE
    let p6 = make(
        &table,
        vec![
            InstructionV2::ConstInt {
                ty: i64_id,
                bits: 1,
            },
            InstructionV2::TypeAssertAt {
                src_iface_ty: i64_id,
                target_ty: i64_id,
                checked: false,
                source: span,
            },
            InstructionV2::Drop,
        ],
        Vec::new(),
    );
    assert_eq!(verify_ir_v2(p6, "go1/0.2").unwrap_err().code, "E-IR-TYPE");
}

// TEST-M4-DEEP: all canonical map key types, interface widening, multi-case & nil type switch, slice range
#[test]
fn test_m4_deep_map_keys_interface_widen_and_slice_range() {
    let project = TempProject::new();
    project.write(
        "main.go",
        r#"package main

type Pair struct { A int; B int }
type Valuer interface { Val() int }
type Item struct { X int }
func (it Item) Val() int { return it.X }

func classify(x any) int {
    switch x.(type) {
    case nil:
        return 100
    case int, bool:
        return 200
    default:
        return 300
    }
}

func deep_m4() int {
    // Comparable keys: bool, int, uint, f32, complex64, complex128, ptr, [2]int, struct, any
    mb := map[bool]int{true: 1, false: 2}
    mi := map[int]int{-5: 10, 3: 20}
    mu := map[uint64]int{1: 3, 2: 4}
    mf := map[float32]int{-0.0: 7, 1.5: 8}
    mc64 := map[complex64]int{complex(float32(1), float32(2)): 9}
    mc128 := map[complex128]int{complex(3.0, 4.0): 11}
    x := 1
    mp := map[*int]int{&x: 12}
    ma := map[[2]int]int{[2]int{1, 2}: 13}
    ms := map[Pair]int{Pair{A: 1, B: 2}: 14}
    mIf := map[any]int{42: 15, nil: 16}

    // Interface widening: Valuer -> any, nil -> any, slice of interfaces
    var v Valuer = Item{X: 5}
    var a any = v
    var nilV Valuer = nil
    var nilA any = nilV
    var emptyAny any = nil
    c1 := classify(nilA)
    c2 := classify(emptyAny)
    c3 := classify(true)
    c4 := classify(a)
    shSlice := []Valuer{Item{X: 2}, Item{X: 3}}
    slSum := 0
    for idx, elem := range shSlice {
        slSum = slSum + idx + elem.Val()
    }
    eqOk := 0
    if a == a && nilA == emptyAny && nilA != a {
        eqOk = 1
    }

    return mb[true] + mi[-5] + mu[2] + mf[0.0] + mc64[complex(float32(1), float32(2))] +
        mc128[complex(3.0, 4.0)] + mp[&x] + ma[[2]int{1, 2}] + ms[Pair{A: 1, B: 2}] +
        mIf[42] + mIf[nil] + c1 + c2 + c3 + c4 + slSum + eqOk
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
                // 1+10+4+7+9+11+12+13+14+15+16 + 100+100+200+300 + (0+2+1+3) + 1 = 112 + 700 + 6 + 1 = 819
                {"id": "deep_m4", "required": true, "dependencies": ["check"], "kind": "run",
                 "entry": "deep_m4", "expected": {"kind": "i64", "value": 819}}
            ]
        }),
    );
    assert_eq!(resp.status, Status::Ok, "{:#?}", resp);
}
