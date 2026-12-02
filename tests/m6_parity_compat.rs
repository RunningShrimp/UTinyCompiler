use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Value, json};
use utiny_compiler::diagnostic::SourceSpan;
use utiny_compiler::driver::CacheMode;
use utiny_compiler::ir::v2::inst::{
    BlockIrV2, FunctionIrV2, InstructionV2, ProgramIrV2, TerminatorV2,
};
use utiny_compiler::ir::v2::types::{ChanDir, InterfaceMethodSig, TypeKind, TypeTable};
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
            "utiny-m6-{}-{}",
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

    fn project(&self, profile: &str, target: &str, files: &[&str]) -> ProjectInput {
        ProjectInput::from_manifest(
            self.0.clone(),
            Manifest {
                language_profile: profile.to_owned(),
                target: target.to_owned(),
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

fn normalized_response(resp: &Response) -> Value {
    let diag_codes: Vec<_> = resp
        .diagnostics
        .iter()
        .map(|d| (&d.code, &d.stage, d.primary.as_ref()))
        .collect();
    json!({
        "status": resp.status,
        "snapshot_id": resp.snapshot_id,
        "diagnostics": diag_codes,
        "type_table_digest": resp.result.get("type_table_digest"),
        "aggregate_layout_digest": resp.result.get("aggregate_layout_digest"),
        "language_result": resp.result.get("language_result"),
    })
}

// TEST-M6-CAP: All M1-M6 capabilities supported for their respective profiles, zero pending left
#[test]
fn test_m6_cap_all_type_capabilities_supported_with_zero_pending() {
    let session = Session::new();
    for profile in ["c11/0.2", "go1/0.2"] {
        let resp = session.execute(Request::Capabilities(CapabilitiesQuery {
            operation: None,
            language_profile: Some(profile.to_owned()),
            target: Some("utiny-vm64-v2".to_owned()),
        }));
        assert_eq!(resp.status, Status::Ok);
        let caps = resp.result["type_capabilities"].as_array().unwrap();
        let compat = caps
            .iter()
            .find(|c| c["id"] == "type.compat.incremental_v2")
            .expect("missing type.compat.incremental_v2");
        assert_eq!(compat["status"], "supported", "{profile}");
        for c in caps {
            assert_ne!(
                c["status"], "recognized_unsupported",
                "{profile} capability {} is still pending",
                c["id"]
            );
        }
    }
}

// TEST-M6-PARITY-C11: 100-step incremental vs --full parity across all C11 type categories + profile switch
#[test]
fn test_m6_c11_100_step_full_type_incremental_parity() {
    let project = TempProject::new();
    let inc = Session::new();
    let full = Session::new().with_cache_mode(CacheMode::Full);

    let variants: &[(&str, &str, &str)] = &[
        // 0: 0.1 baseline c0-safe
        (
            "c0-safe/0.1",
            "utiny-vm32-v1",
            "int main(void) { int a = 3; return a + 4; }\n",
        ),
        // 1: C11 scalars & UAC & complex
        (
            "c11/0.2",
            "utiny-vm64-v2",
            "int main(void) { unsigned int u = 2u; double d = 1.5; double _Complex z = 1.0 + 2.0i; return (int)(u + d + __real__(z)); }\n",
        ),
        // 2: C11 struct + bitfield + enum + typedef
        (
            "c11/0.2",
            "utiny-vm64-v2",
            "typedef int i32_t; enum E { EA = 3, EB }; struct Bf { unsigned int a : 3; int b : 4; i32_t arr[2]; }; int main(void) { struct Bf x = {5, -2, {1, 2}}; return (int)x.a + x.b + x.arr[1] + EB; }\n",
        ),
        // 3: C11 pointers + void* + function pointer
        (
            "c11/0.2",
            "utiny-vm64-v2",
            "int add(int a, int b) { return a + b; } int main(void) { int x = 10; int *p = &x; void *vp = (void*)p; int *q = (int*)vp; int (*fp)(int, int) = add; *q = fp(*q, 5); return x; }\n",
        ),
        // 4: C11 union byte-view + VLA + qualifiers
        (
            "c11/0.2",
            "utiny-vm64-v2",
            "union U { unsigned int u; unsigned char b[4]; }; int main(void) { union U v; v.u = 0x04030201u; const int n = 3; int a[n]; a[0] = v.b[0]; a[1] = v.b[1]; a[2] = v.b[2]; return a[0] + a[1] + a[2]; }\n",
        ),
        // 5: Intentional type error (recovery check)
        (
            "c11/0.2",
            "utiny-vm64-v2",
            "int main(void) { const int x = 1; x = 2; return x; }\n",
        ),
        // 6: C11 FAM + nested struct edit
        (
            "c11/0.2",
            "utiny-vm64-v2",
            "struct Header { int len; int data[]; }; int main(void) { return (int)sizeof(struct Header); }\n",
        ),
    ];

    for step in 0..100 {
        let (profile, target, base_src) = variants[step % variants.len()];
        let src = if step % variants.len() == 5 {
            base_src.to_owned()
        } else {
            format!("/* step {step} */\n{base_src}")
        };
        project.write("main.c", &src);
        let inp = project.project(profile, target, &["main.c"]);
        let r_inc = inc.execute(Request::Build(inp.clone()));
        let r_full = full.execute(Request::Build(inp));
        assert_eq!(
            normalized_response(&r_inc),
            normalized_response(&r_full),
            "C11 parity mismatch at step {step} ({profile})"
        );
    }
}

// TEST-M6-PARITY-GO1: 100-step incremental vs --full parity across all Go1 type categories + profile switch
#[test]
fn test_m6_go1_100_step_full_type_incremental_parity() {
    let project = TempProject::new();
    let inc = Session::new();
    let full = Session::new().with_cache_mode(CacheMode::Full);

    let variants: &[(&str, &str, &str)] = &[
        // 0: 0.1 baseline go0
        ("go0/0.1", "utiny-vm32-v1", "package main\nfunc main() {}\n"),
        // 1: Go1 scalars + untyped const + complex
        (
            "go1/0.2",
            "utiny-vm64-v2",
            "package main\nconst K = 100\nfunc calc() int { z := complex(1.0, 2.0); return K + int(real(z)) }\nfunc main() {}\n",
        ),
        // 2: Go1 embedded struct + nominal + alias
        (
            "go1/0.2",
            "utiny-vm64-v2",
            "package main\ntype Alias = int\ntype Base struct { X Alias }\ntype Child struct { Base; Y int }\nfunc calc() int { c := Child{Base: Base{X: 3}, Y: 4}; return c.X + c.Y }\nfunc main() {}\n",
        ),
        // 3: Go1 pointers + string + slice
        (
            "go1/0.2",
            "utiny-vm64-v2",
            "package main\nfunc calc() int { x := 5; p := &x; *p = 9; s := []int{1, 2}; s = append(s, *p); return len(\"hi\") + s[2] }\nfunc main() {}\n",
        ),
        // 4: Go1 map + closure + interface + type switch
        (
            "go1/0.2",
            "utiny-vm64-v2",
            "package main\ntype Valuer interface { Val() int }\ntype Box struct { V int }\nfunc (b Box) Val() int { return b.V }\nfunc calc() int { m := map[string]int{\"a\": 7}; f := func(k int) int { return k + m[\"a\"] }; var v Valuer = Box{V: f(3)}; return v.Val() }\nfunc main() {}\n",
        ),
        // 5: Go1 chan + select + generics
        (
            "go1/0.2",
            "utiny-vm64-v2",
            "package main\ntype Ordered interface { ~int | ~string }\nfunc Max[T Ordered](a T, b T) T { if a > b { return a }; return b }\nfunc calc() int { ch := make(chan int, 1); go func() { ch <- Max(4, 9) }(); return <-ch }\nfunc main() {}\n",
        ),
        // 6: Intentional type error (recovery check)
        (
            "go1/0.2",
            "utiny-vm64-v2",
            "package main\nfunc main() { var a int32 = 1; var b float32 = a; _ = b }\n",
        ),
    ];

    for step in 0..100 {
        let (profile, target, base_src) = variants[step % variants.len()];
        let src = if step % variants.len() == 6 {
            base_src.to_owned()
        } else {
            format!("// step {step}\n{base_src}")
        };
        project.write("main.go", &src);
        let inp = project.project(profile, target, &["main.go"]);
        let r_inc = inc.execute(Request::Build(inp.clone()));
        let r_full = full.execute(Request::Build(inp));
        assert_eq!(
            normalized_response(&r_inc),
            normalized_response(&r_full),
            "Go1 parity mismatch at step {step} ({profile})"
        );
    }
}

// TEST-M6-SECURITY: Crafted untrusted IR v2 boundary hardening (prefix tamper, ConstFunc closure,
// illegal WidenInterface narrowing, oversized chan/map/slice memory budget traps)
#[test]
fn test_m6_security_boundary_hardening() {
    let span = SourceSpan {
        file: "main.go".to_owned(),
        start: 0,
        end: 1,
    };

    // 1. Truncated / tampered v2 TypeTable prefix -> E-IR-TYPE-ID
    let truncated_table: TypeTable =
        serde_json::from_value(json!({"entries": [{"kind": "unit"}, {"kind": "bool"}]}))
            .expect("deserialize table");
    assert_eq!(truncated_table.validate().unwrap_err().code, "E-IR-TYPE-ID");

    let mut permuted_val = serde_json::to_value(TypeTable::new_v2()).unwrap();
    permuted_val["entries"][1] = json!({"kind": "string"});
    let permuted_table: TypeTable = serde_json::from_value(permuted_val).unwrap();
    assert_eq!(permuted_table.validate().unwrap_err().code, "E-IR-TYPE-ID");

    let mut table = TypeTable::new_v2();
    let i64_id = table.i64_id();
    let closure_fn = table.intern(TypeKind::Func {
        params: Vec::new(),
        results: Vec::new(),
        is_closure: true,
    });
    let any_if = table.intern(TypeKind::Interface {
        nominal_id: None,
        methods: Vec::new(),
    });
    let shaper_if = table.intern(TypeKind::Interface {
        nominal_id: None,
        methods: vec![InterfaceMethodSig {
            name: "Area".to_owned(),
            params: Vec::new(),
            results: vec![i64_id],
        }],
    });
    let ch_i64 = table.intern(TypeKind::Chan {
        elem: i64_id,
        dir: ChanDir::Both,
    });
    let map_i64 = table.intern(TypeKind::Map {
        key: i64_id,
        value: i64_id,
    });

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

    // 2. ConstFunc on closure-capable Func TypeId -> E-IR-TYPE
    assert_eq!(
        verify_ir_v2(
            make(vec![
                InstructionV2::ConstFunc {
                    ty: closure_fn,
                    function: 0,
                },
                InstructionV2::Drop,
            ]),
            "go1/0.2"
        )
        .unwrap_err()
        .code,
        "E-IR-TYPE"
    );

    // 3. Illegal WidenInterface narrowing (any -> Shaper) -> E-IR-ITABLE
    assert_eq!(
        verify_ir_v2(
            make(vec![
                InstructionV2::ConstNull(any_if),
                InstructionV2::WidenInterface {
                    src_iface_ty: any_if,
                    dst_iface_ty: shaper_if,
                },
                InstructionV2::Drop,
            ]),
            "go1/0.2"
        )
        .unwrap_err()
        .code,
        "E-IR-ITABLE"
    );

    // 4. Oversized channel buffer -> E-VM-MEMORY-BUDGET
    let big_chan = verify_ir_v2(
        make(vec![
            InstructionV2::ConstInt {
                ty: i64_id,
                bits: 1_000_000_000,
            },
            InstructionV2::ChanMakeAt {
                chan_ty: ch_i64,
                source: span.clone(),
            },
            InstructionV2::Drop,
        ]),
        "go1/0.2",
    )
    .expect("valid IR");
    assert_eq!(
        execute_v2(&big_chan, RunLimitsV2::default())
            .unwrap_err()
            .code,
        "E-VM-MEMORY-BUDGET"
    );

    // 5. Map storage exceeding tight max_memory_bytes -> E-VM-MEMORY-BUDGET
    let map_prog = verify_ir_v2(
        make(vec![
            InstructionV2::MapMake { map_ty: map_i64 },
            InstructionV2::ConstInt {
                ty: i64_id,
                bits: 1,
            },
            InstructionV2::ConstInt {
                ty: i64_id,
                bits: 2,
            },
            InstructionV2::MapSetAt {
                map_ty: map_i64,
                source: span,
            },
        ]),
        "go1/0.2",
    )
    .expect("valid IR");
    let tiny = RunLimitsV2 {
        max_memory_bytes: 32,
        ..Default::default()
    };
    assert_eq!(
        execute_v2(&map_prog, tiny).unwrap_err().code,
        "E-VM-MEMORY-BUDGET"
    );
}
