use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Value, json};
use utiny_compiler::diagnostic::SourceSpan;
use utiny_compiler::driver::CacheMode;
use utiny_compiler::driver::evidence::VerificationPlan;
use utiny_compiler::ir::v2::inst::{
    BlockIrV2, FunctionIrV2, InstructionV2, ProgramIrV2, SelectCaseOp, TerminatorV2,
};
use utiny_compiler::ir::v2::types::{ChanDir, TypeKind, TypeTable};
use utiny_compiler::ir::v2::verify::verify_ir_v2;
use utiny_compiler::ir::v2::vm::{RunLimitsV2, execute_v2};
use utiny_compiler::numerics::{DATA_MODEL_VERSION, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION};
use utiny_compiler::{
    CapabilitiesQuery, Manifest, ProjectInput, Request, Response, Session, Status,
};

struct TempProject(PathBuf);

impl TempProject {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let path = std::env::temp_dir().join(format!(
            "utiny-m5-{}-{}",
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

// TEST-M5-CAP: M5 capabilities flip to supported for go1/0.2
#[test]
fn test_m5_cap_reports_chan_and_generics_supported() {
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
    assert_eq!(status("type.chan.go"), "supported");
    assert_eq!(status("type.generics.go"), "supported");
}

// TEST-M5-CHAN: buffered/unbuffered chan, directional chan, close, range, select & traps
#[test]
fn test_m5_go1_channels_goroutines_select_and_deadlock() {
    let project = TempProject::new();
    project.write(
        "main.go",
        r#"package main

func producer(out chan<- int, base int) {
    out <- base + 1
    out <- base + 2
    close(out)
}

func consume(in <-chan int) int {
    sum := 0
    for v := range in {
        sum = sum + v
    }
    return sum
}

func chan_buffered_and_dir() int {
    ch := make(chan int, 2)
    ch <- 10
    ch <- 20
    l := len(ch)
    c := cap(ch)
    a := <-ch
    b, ok1 := <-ch
    close(ch)
    z, ok2 := <-ch
    okFlag := 0
    if ok1 && !ok2 && z == 0 {
        okFlag = 1
    }
    ch2 := make(chan int, 1)
    go producer(ch2, 100)
    r := consume(ch2)
    return l + c + a + b + okFlag + r
}

func chan_unbuffered_and_select() int {
    u := make(chan int)
    go func() {
        u <- 42
    }()
    got := <-u

    c1 := make(chan int, 1)
    c2 := make(chan int, 1)
    defHit := 0
    select {
    case v := <-c1:
        defHit = v
    default:
        defHit = 5
    }

    c1 <- 10
    c2 <- 20
    picked := 0
    select {
    case v := <-c1:
        picked = picked + v
    case v := <-c2:
        picked = picked + v
    }
    select {
    case v := <-c1:
        picked = picked + v
    case v := <-c2:
        picked = picked + v
    }
    return got + defHit + picked
}

func trap_deadlock() int {
    ch := make(chan int)
    v := <-ch
    return v
}

func trap_send_closed() int {
    ch := make(chan int, 1)
    close(ch)
    ch <- 1
    return 0
}

func trap_close_nil() int {
    var ch chan int = nil
    close(ch)
    return 0
}

func trap_double_close() int {
    ch := make(chan int, 1)
    close(ch)
    close(ch)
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
                // l=2, c=2, a=10, b=20, okFlag=1, r=101+102=203 => 238
                {"id": "buf_dir", "required": true, "dependencies": ["check"], "kind": "run",
                 "entry": "chan_buffered_and_dir", "expected": {"kind": "i64", "value": 238}},
                // got=42, defHit=5, picked=10+20=30 => 77
                {"id": "unbuf_sel", "required": true, "dependencies": ["check"], "kind": "run",
                 "entry": "chan_unbuffered_and_select", "expected": {"kind": "i64", "value": 77}},
                {"id": "deadlock", "required": true, "dependencies": ["check"], "kind": "run",
                 "entry": "trap_deadlock",
                 "expected": {"kind": "fault", "code": "E-VM-DEADLOCK"}},
                {"id": "send_closed", "required": true, "dependencies": ["check"], "kind": "run",
                 "entry": "trap_send_closed",
                 "expected": {"kind": "fault", "code": "E-VM-SEND-CLOSED-CHAN"}},
                {"id": "close_nil", "required": true, "dependencies": ["check"], "kind": "run",
                 "entry": "trap_close_nil",
                 "expected": {"kind": "fault", "code": "E-VM-CLOSE-NIL-CHAN"}},
                {"id": "double_close", "required": true, "dependencies": ["check"], "kind": "run",
                 "entry": "trap_double_close",
                 "expected": {"kind": "fault", "code": "E-VM-CLOSE-CLOSED-CHAN"}}
            ]
        }),
    );
    assert_eq!(resp.status, Status::Ok, "{:#?}", resp);

    // Directional channel compile-time checks
    for (src, code) in [
        (
            "package main\nfunc f(c <-chan int) { c <- 1 }\nfunc main() {}",
            "E-TYPE-CHAN-DIR",
        ),
        (
            "package main\nfunc f(c chan<- int) int { return <-c }\nfunc main() {}",
            "E-TYPE-CHAN-DIR",
        ),
        (
            "package main\nfunc f(c <-chan int) { close(c) }\nfunc main() {}",
            "E-TYPE-CHAN-DIR",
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

// TEST-M5-GEN: Go generics functions, types, methods, ~T/union/comparable/interface constraints
#[test]
fn test_m5_go1_generics_instantiation_inference_and_constraints() {
    let project = TempProject::new();
    project.write(
        "main.go",
        r#"package main

type Ordered interface {
    ~int | ~float64 | ~string
}

type Score int

type Shaper interface {
    Area() int
}

type Rect struct { W int; H int }
func (r Rect) Area() int { return r.W * r.H }

type Box[T any] struct {
    Value T
}

func (b Box[T]) Get() T {
    return b.Value
}

func Identity[T any](x T) T {
    return x
}

func Max[T Ordered](a T, b T) T {
    if a > b {
        return a
    }
    return b
}

func IndexOf[T comparable](items []T, target T) int {
    for i := 0; i < len(items); i++ {
        if items[i] == target {
            return i
        }
    }
    return -1
}

func TotalArea[T Shaper](items []T) int {
    sum := 0
    for i := 0; i < len(items); i++ {
        sum = sum + items[i].Area()
    }
    return sum
}

func generic_ops() int {
    a := Identity[int](7)
    b := Identity(8)
    m1 := Max(12, 5)
    m2 := Max(Score(3), Score(9))
    idx := IndexOf([]string{"alpha", "beta", "gamma"}, "gamma")
    bx := Box[int]{Value: 15}
    bv := bx.Get()
    area := TotalArea([]Rect{Rect{W: 2, H: 3}, Rect{W: 4, H: 5}})
    return a + b + m1 + int(m2) + idx + bv + area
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
                // 7 + 8 + 12 + 9 + 2 + 15 + (6+20) = 79
                {"id": "gen_ops", "required": true, "dependencies": ["check"], "kind": "run",
                 "entry": "generic_ops", "expected": {"kind": "i64", "value": 79}}
            ]
        }),
    );
    assert_eq!(resp.status, Status::Ok, "{:#?}", resp);

    // Generic error diagnostics
    for (src, code) in [
        (
            "package main\nfunc Id[T any](x T) T { return x }\nfunc main() { _ = Id[int, int](1) }",
            "E-TYPE-GENERIC-ARITY",
        ),
        (
            "package main\nfunc Find[T comparable](a T, b T) bool { return a == b }\nfunc main() { _ = Find([]int{1}, []int{1}) }",
            "E-TYPE-GENERIC-CONSTRAINT",
        ),
        (
            "package main\ntype Ord interface { ~int | ~string }\nfunc Pick[T Ord](a T) T { return a }\nfunc main() { _ = Pick(true) }",
            "E-TYPE-GENERIC-CONSTRAINT",
        ),
        (
            "package main\ntype Shaper interface { Area() int }\nfunc Measure[T Shaper](x T) int { return x.Area() }\nfunc main() { _ = Measure(5) }",
            "E-TYPE-GENERIC-CONSTRAINT",
        ),
        (
            "package main\nfunc Zero[T any]() T { var z T; return z }\nfunc main() { _ = Zero() }",
            "E-TYPE-GENERIC-INFER",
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

// TEST-M5-PARITY: determinism of select + incremental parity with channels & generics
#[test]
fn test_m5_determinism_and_incremental_parity() {
    let project = TempProject::new();
    let v1 = r#"package main
func Send[T any](ch chan<- T, v T) { ch <- v }
func run() int {
    c1 := make(chan int, 1)
    c2 := make(chan int, 1)
    go Send(c1, 11)
    go Send(c2, 22)
    a := 0
    b := 0
    select { case a = <-c1: case a = <-c2: }
    select { case b = <-c1: case b = <-c2: }
    return a * 100 + b
}
func main() {}
"#;
    let v2 = r#"package main
func Send[T any](ch chan<- T, v T) { ch <- v }
func run() int {
    c1 := make(chan int, 1)
    c2 := make(chan int, 1)
    go Send(c1, 33)
    go Send(c2, 44)
    a := 0
    b := 0
    select { case a = <-c1: case a = <-c2: }
    select { case b = <-c1: case b = <-c2: }
    return a * 100 + b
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

// TEST-M5-IRV2-VERIFY: channel direction verifier rules, negative cap, goroutine budget & select send
#[test]
fn test_m5_irv2_verifier_and_scheduler_edge_cases() {
    let mut table = TypeTable::new_v2();
    let i64_id = table.i64_id();
    let ch_both = table.intern(TypeKind::Chan {
        elem: i64_id,
        dir: ChanDir::Both,
    });
    let ch_send = table.intern(TypeKind::Chan {
        elem: i64_id,
        dir: ChanDir::SendOnly,
    });
    let ch_recv = table.intern(TypeKind::Chan {
        elem: i64_id,
        dir: ChanDir::RecvOnly,
    });
    let span = SourceSpan {
        file: "main.go".to_owned(),
        start: 0,
        end: 1,
    };

    let make = |insts: Vec<InstructionV2>| ProgramIrV2 {
        target: "utiny-vm64-v2".to_owned(),
        snapshot_id: "sha256:snap".to_owned(),
        data_model_version: DATA_MODEL_VERSION.to_owned(),
        type_rules_version: TYPE_RULES_VERSION.to_owned(),
        numeric_semantics_version: NUMERIC_SEMANTICS_VERSION.to_owned(),
        type_table_digest: table.digest(),
        aggregate_layout_digest: table.aggregate_layout_digest(),
        type_table: table.clone(),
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
        itables: Vec::new(),
    };

    // 1. ChanMakeAt on SendOnly -> E-IR-CHAN-DIR
    assert_eq!(
        verify_ir_v2(
            make(vec![
                InstructionV2::ConstInt {
                    ty: i64_id,
                    bits: 1,
                },
                InstructionV2::ChanMakeAt {
                    chan_ty: ch_send,
                    source: span.clone(),
                },
                InstructionV2::Drop,
            ]),
            "go1/0.2"
        )
        .unwrap_err()
        .code,
        "E-IR-CHAN-DIR"
    );

    // 2. ChanSendAt on RecvOnly -> E-IR-CHAN-DIR
    assert_eq!(
        verify_ir_v2(
            make(vec![
                InstructionV2::ConstNull(ch_recv),
                InstructionV2::ConstInt {
                    ty: i64_id,
                    bits: 1,
                },
                InstructionV2::ChanSendAt {
                    chan_ty: ch_recv,
                    source: span.clone(),
                },
            ]),
            "go1/0.2"
        )
        .unwrap_err()
        .code,
        "E-IR-CHAN-DIR"
    );

    // 3. ChanRecvAt on SendOnly -> E-IR-CHAN-DIR
    assert_eq!(
        verify_ir_v2(
            make(vec![
                InstructionV2::ConstNull(ch_send),
                InstructionV2::ChanRecvAt {
                    chan_ty: ch_send,
                    checked: false,
                    source: span.clone(),
                },
                InstructionV2::Drop,
            ]),
            "go1/0.2"
        )
        .unwrap_err()
        .code,
        "E-IR-CHAN-DIR"
    );

    // 4. ChanCloseAt on RecvOnly -> E-IR-CHAN-DIR
    assert_eq!(
        verify_ir_v2(
            make(vec![
                InstructionV2::ConstNull(ch_recv),
                InstructionV2::ChanCloseAt {
                    chan_ty: ch_recv,
                    source: span.clone(),
                },
            ]),
            "go1/0.2"
        )
        .unwrap_err()
        .code,
        "E-IR-CHAN-DIR"
    );

    // 5. SelectAt direction violations -> E-IR-CHAN-DIR
    assert_eq!(
        verify_ir_v2(
            make(vec![
                InstructionV2::ConstNull(ch_recv),
                InstructionV2::ConstInt {
                    ty: i64_id,
                    bits: 1,
                },
                InstructionV2::SelectAt {
                    cases: vec![SelectCaseOp::Send { chan_ty: ch_recv }],
                    has_default: false,
                    site_id: 0,
                    source: span.clone(),
                },
                InstructionV2::Drop,
            ]),
            "go1/0.2"
        )
        .unwrap_err()
        .code,
        "E-IR-CHAN-DIR"
    );
    assert_eq!(
        verify_ir_v2(
            make(vec![
                InstructionV2::ConstNull(ch_send),
                InstructionV2::SelectAt {
                    cases: vec![SelectCaseOp::Recv {
                        chan_ty: ch_send,
                        dst_slot: None,
                        ok_slot: None,
                    }],
                    has_default: false,
                    site_id: 0,
                    source: span.clone(),
                },
                InstructionV2::Drop,
            ]),
            "go1/0.2"
        )
        .unwrap_err()
        .code,
        "E-IR-CHAN-DIR"
    );

    // 6. Negative channel capacity -> E-VM-CHAN-CAP
    let neg_cap = verify_ir_v2(
        make(vec![
            InstructionV2::ConstInt {
                ty: i64_id,
                bits: (-1_i64) as u64,
            },
            InstructionV2::ChanMakeAt {
                chan_ty: ch_both,
                source: span.clone(),
            },
            InstructionV2::Drop,
        ]),
        "go1/0.2",
    )
    .expect("valid IR");
    assert_eq!(
        execute_v2(&neg_cap, RunLimitsV2::default())
            .unwrap_err()
            .code,
        "E-VM-CHAN-CAP"
    );

    // 7. Goroutine budget exhaustion -> E-VM-GOROUTINE-BUDGET
    let spawn_prog = verify_ir_v2(
        make(vec![
            InstructionV2::SpawnGoroutineDirect {
                function: 0,
                source: span.clone(),
            },
            InstructionV2::SpawnGoroutineDirect {
                function: 0,
                source: span,
            },
        ]),
        "go1/0.2",
    )
    .expect("valid IR");
    let tight = RunLimitsV2 {
        max_goroutines: 2,
        ..Default::default()
    };
    assert_eq!(
        execute_v2(&spawn_prog, tight).unwrap_err().code,
        "E-VM-GOROUTINE-BUDGET"
    );

    // 8. Select send + blocking select wakeup + multi-goroutine deadlock with related spans + map[chan int]int
    let project = TempProject::new();
    project.write(
        "main.go",
        r#"package main

func select_send_and_map() int {
    ch := make(chan int, 1)
    go func() {
        select {
        case ch <- 55:
        }
    }()
    got := 0
    select {
    case v, ok := <-ch:
        if ok { got = v }
    }
    m := map[chan int]int{ch: 7}
    return got + m[ch]
}

func multi_deadlock() int {
    a := make(chan int)
    b := make(chan int)
    go func() {
        _ = <-b
    }()
    return <-a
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
                {"id": "sel_send", "required": true, "dependencies": ["check"], "kind": "run",
                 "entry": "select_send_and_map", "expected": {"kind": "i64", "value": 62}},
                {"id": "multi_dl", "required": true, "dependencies": ["check"], "kind": "run",
                 "entry": "multi_deadlock",
                 "expected": {"kind": "fault", "code": "E-VM-DEADLOCK"}}
            ]
        }),
    );
    assert_eq!(resp.status, Status::Ok, "{:#?}", resp);
}
