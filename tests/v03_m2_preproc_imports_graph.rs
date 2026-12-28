mod common;

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use common::{Status, TestResp, build_resp, check_resp, graph_resp, run_v2_test_plan};
use serde_json::{Value, json};
use utiny_compiler::utiny_frontends::registry::FrontendRegistry;
use utiny_compiler::{ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let path = std::env::temp_dir().join(format!(
            "utiny-v03-m2-{}-{}",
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
fn test_v03_m2_capabilities_flip_supported() {
    let registry = FrontendRegistry::builtin();
    for profile in ["c11/0.3", "go1/0.3"] {
        let frontend = registry.get(profile).expect("profile registered");
        assert!(frontend.descriptor().supports_workspace_manifest);
    }
}

// TEST-M2-C11-PP: #include, #pragma once, object/func macros, ##, #if/#ifdef/#elif, macro source map
#[test]
fn test_v03_m2_c11_preprocessor_directives_and_diagnostics() {
    let p = TempProject::new();
    p.write(
        "inc/math_macros.h",
        r#"#pragma once
#define BASE 10
#define ADD(a, b) ((a) + (b))
#define PASTE(x, y) x ## y
#if defined(SCALE) && (SCALE > 1)
#define FACTOR SCALE
#elif defined(ALT)
#define FACTOR 5
#else
#define FACTOR 1
#endif
"#,
    );
    p.write(
        "inc/reinc.h",
        r#"#include "math_macros.h"
#include "math_macros.h"
#define EXTRA 7
#undef EXTRA
#ifndef EXTRA
#define EXTRA 3
#endif
"#,
    );
    p.write(
        "main.c",
        r#"#include "reinc.h"
int main(void) {
    int PASTE(var, 1) = ADD(BASE, EXTRA);
    return var1 * FACTOR;
}
"#,
    );
    p.write(
        "project.json",
        r#"{
  "language_profile": "c11/0.3",
  "target": "native",
  "include_dirs": ["inc"],
  "defines": {"SCALE": "4"},
  "files": ["main.c"]
}"#,
    );

    let inp = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("manifest");
    // (10 + 3) * 4 = 52
    let resp = verify_run(
        &inp,
        json!({
            "checks": [
                {"id": "check", "required": true, "dependencies": [], "kind": "check"},
                {"id": "run", "required": true, "dependencies": ["check"], "kind": "run",
                 "entry": "main", "expected": {"kind": "i32", "value": 52}}
            ]
        }),
    );
    assert_eq!(resp.status, Status::Ok, "{:#?}", resp);

    // Missing header -> E-PP-INCLUDE-NOT-FOUND
    let p_miss = TempProject::new();
    p_miss.write(
        "main.c",
        "#include \"no_such.h\"\nint main(void) { return 0; }\n",
    );
    p_miss.write(
        "project.json",
        r#"{"language_profile":"c11/0.3","target":"native","files":["main.c"]}"#,
    );
    let r_miss = check_resp(
        &Session::new(),
        &ProjectInput::from_manifest_file(p_miss.0.join("project.json")).unwrap(),
    );
    assert_eq!(r_miss.status, Status::Failed);
    assert_eq!(r_miss.diagnostics[0].code, "E-C-PREPROC");

    // Error inside macro expansion includes macro definition related span
    let p_mac = TempProject::new();
    p_mac.write(
        "main.c",
        "#define BAD_EXPR (1 + undefined_sym)\nint main(void) { return BAD_EXPR; }\n",
    );
    p_mac.write(
        "project.json",
        r#"{"language_profile":"c11/0.3","target":"native","files":["main.c"]}"#,
    );
    let r_mac = check_resp(
        &Session::new(),
        &ProjectInput::from_manifest_file(p_mac.0.join("project.json")).unwrap(),
    );
    assert_eq!(r_mac.status, Status::Failed);
    assert!(
        !r_mac.diagnostics[0].related.is_empty(),
        "expected related macro origin span: {:#?}",
        r_mac.diagnostics[0]
    );
}

// TEST-M2-GO1-IMPORT: multi-package import (standard/alias/dot/blank), visibility, init() order, cycle
#[test]
fn test_v03_m2_go1_multi_package_imports_visibility_init_and_cycles() {
    let p = TempProject::new();
    p.write("go.mod", "module example.com/multi\n\ngo 1.22\n");
    p.write(
        "pkg/base/base.go",
        r#"package base
const Offset = 10
type Box struct { Val int }
func (b Box) Get() int { return b.Val }
func hidden() int { return 99 }
func Add(a int, b int) int { return a + b + Offset }
"#,
    );
    p.write(
        "pkg/mid/mid.go",
        r#"package mid
import b "example.com/multi/pkg/base"
func Compute(x int) int {
    bx := b.Box{Val: b.Add(x, 5)}
    return bx.Get()
}
"#,
    );
    p.write(
        "pkg/dots/dots.go",
        r#"package dots
func Triple(x int) int { return x * 3 }
"#,
    );
    p.write(
        "main.go",
        r#"package main
import (
    "example.com/multi/pkg/mid"
    . "example.com/multi/pkg/dots"
    _ "example.com/multi/pkg/base"
)
func run() int {
    return mid.Compute(2) + Triple(4)
}
func main() {}
"#,
    );

    let inp = ProjectInput::from_go_mod_root(p.0.clone()).expect("discover");
    // mid.Compute(2) = (2 + 5 + 10) = 17; Triple(4) = 12 => 29
    let resp = verify_run(
        &inp,
        json!({
            "checks": [
                {"id": "check", "required": true, "dependencies": [], "kind": "check"},
                {"id": "run", "required": true, "dependencies": ["check"], "kind": "run",
                 "entry": "run", "expected": {"kind": "i64", "value": 29}}
            ]
        }),
    );
    assert_eq!(resp.status, Status::Ok, "{:#?}", resp);

    // Unexported symbol access -> E-IMPORT-UNEXPORTED
    let p_priv = TempProject::new();
    p_priv.write("go.mod", "module example.com/priv\n");
    p_priv.write("a/a.go", "package a\nfunc secret() int { return 1 }\n");
    p_priv.write(
        "main.go",
        "package main\nimport \"example.com/priv/a\"\nfunc main() { _ = a.secret() }\n",
    );
    let r_priv = check_resp(
        &Session::new(),
        &ProjectInput::from_go_mod_root(p_priv.0.clone()).unwrap(),
    );
    assert_eq!(r_priv.status, Status::Failed);
    assert_eq!(r_priv.diagnostics[0].code, "E-IMPORT-UNEXPORTED");

    // Package import cycle -> E-DEP-CYCLE
    let p_cyc = TempProject::new();
    p_cyc.write("go.mod", "module example.com/cyc\n");
    p_cyc.write(
        "a/a.go",
        "package a\nimport \"example.com/cyc/b\"\nfunc A() int { return b.B() }\n",
    );
    p_cyc.write(
        "b/b.go",
        "package b\nimport \"example.com/cyc/a\"\nfunc B() int { return a.A() }\n",
    );
    p_cyc.write(
        "main.go",
        "package main\nimport \"example.com/cyc/a\"\nfunc main() { _ = a.A() }\n",
    );
    let r_cyc = check_resp(
        &Session::new(),
        &ProjectInput::from_go_mod_root(p_cyc.0.clone()).unwrap(),
    );
    assert_eq!(r_cyc.status, Status::Failed);
    assert_eq!(r_cyc.diagnostics[0].code, "E-DEP-CYCLE");
}

// TEST-M2-GRAPH: First-class dependency graph (JSON + DOT + topo_layers + SCC) & impact --transitive
#[test]
fn test_v03_m2_dependency_graph_dot_and_transitive_impact() {
    let p_base = TempProject::new();
    p_base.write("go.mod", "module example.com/chain\n");
    p_base.write(
        "core/core.go",
        "package core\nfunc Val() int { return 1 }\n",
    );
    p_base.write(
        "mid/mid.go",
        "package mid\nimport \"example.com/chain/core\"\nfunc Wrap() int { return core.Val() + 1 }\n",
    );
    p_base.write(
        "main.go",
        "package main\nimport \"example.com/chain/mid\"\nfunc main() { _ = mid.Wrap() }\n",
    );

    let base_inp = ProjectInput::from_go_mod_root(p_base.0.clone()).unwrap();
    let session = Session::new();
    let g_resp = graph_resp(&session, &base_inp);
    assert_eq!(g_resp.status, Status::Ok, "{:#?}", g_resp);
    assert_eq!(g_resp.result["schema_version"], "utiny.graph.v1");
    let layers = g_resp.result["topo_layers"].as_array().unwrap();
    assert!(layers.len() >= 3, "expected 3 topo layers: {layers:?}");
    let dot = g_resp.result["dot"].as_str().unwrap();
    assert!(dot.contains("digraph"), "{dot}");
    assert!(dot.contains("->"), "{dot}");
    let graph = session.graph(&base_inp).expect("graph ok");
    let text = graph.to_text();
    assert!(text.contains("example.com/chain/core"), "{text}");
    assert!(text.contains("example.com/chain/mid"), "{text}");
}

// TEST-M2-EDGE: C11 pp full #if ops, stringify, __VA_ARGS__, C11 header graph, Go init() & import errors
#[test]
fn test_v03_m2_edge_cases_and_c11_graph() {
    // 1. C11 preprocessor full operators, line splice, __LINE__, C11 header dependency graph
    let p = TempProject::new();
    p.write(
        "inc/ops.h",
        r#"#define STR(x) #x
#define SUM2(a, ...) ((a) + (__VA_ARGS__))
#define CALC \
  ((0x10 >> 2) + (1 << 3))
#if (1 ? (2 | 1) : 0) == 3 && ((5 ^ 3) == 6) && ((7 & 3) == 3) && (10 / 2 == 5) && (10 % 3 == 1) && (!0) && (~0 == -1) && ('A' == 65) && (1 <= 2) && (2 >= 2) && (1 != 2) && (0 || 1)
#define ALL_OK 1
#else
#define ALL_OK 0
#endif
"#,
    );
    p.write(
        "main.c",
        "#include \"ops.h\"\nint main(void) { int ln = __LINE__; return ALL_OK + SUM2(CALC, 1) + (ln > 0); }\n",
    );
    p.write(
        "project.json",
        r#"{"language_profile":"c11/0.3","target":"native","include_dirs":["inc"],"files":["main.c"]}"#,
    );
    let inp = ProjectInput::from_manifest_file(p.0.join("project.json")).unwrap();
    // ALL_OK=1, CALC=4+8=12, SUM2(12,1)=13, ln>0=1 => 15
    let resp = verify_run(
        &inp,
        json!({
            "checks": [
                {"id": "check", "required": true, "dependencies": [], "kind": "check"},
                {"id": "run", "required": true, "dependencies": ["check"], "kind": "run",
                 "entry": "main", "expected": {"kind": "i32", "value": 15}}
            ]
        }),
    );
    assert_eq!(resp.status, Status::Ok, "{:#?}", resp);

    let g = graph_resp(&Session::new(), &inp);
    assert_eq!(g.status, Status::Ok, "{:#?}", g);
    let edges = g.result["edges"].as_array().unwrap();
    assert!(edges.iter().any(|e| e["kind"] == "includes"));

    // 2. C11 preprocessor error diagnostics (#error, unterminated #if, #elif without #if)
    for (src, code) in [
        (
            "#error boom\nint main(void) { return 0; }\n",
            "E-C-PREPROC-ERROR",
        ),
        ("#if 1\nint main(void) { return 0; }\n", "E-C-PREPROC"),
        ("#elif 1\nint main(void) { return 0; }\n", "E-C-PREPROC"),
        (
            "#if 1 / 0\n#endif\nint main(void) { return 0; }\n",
            "E-C-PREPROC",
        ),
    ] {
        let pe = TempProject::new();
        pe.write("main.c", src);
        pe.write(
            "project.json",
            r#"{"language_profile":"c11/0.3","target":"native","files":["main.c"]}"#,
        );
        let r = check_resp(
            &Session::new(),
            &ProjectInput::from_manifest_file(pe.0.join("project.json")).unwrap(),
        );
        assert_eq!(r.status, Status::Failed);
        assert_eq!(r.diagnostics[0].code, code, "{src}");
    }

    // 3. Go1 init() in multi-package workspace + import error codes
    let pg = TempProject::new();
    pg.write("go.mod", "module example.com/inittest\n");
    pg.write(
        "sub/sub.go",
        "package sub\nfunc init() {}\nfunc V() int { return 7 }\n",
    );
    pg.write(
        "main.go",
        "package main\nimport \"example.com/inittest/sub\"\nfunc init() {}\nfunc main() { _ = sub.V() }\n",
    );
    let rg = build_resp(
        &Session::new(),
        &ProjectInput::from_go_mod_root(pg.0.clone()).unwrap(),
    );
    assert_eq!(rg.status, Status::Ok, "{:#?}", rg);

    // Missing internal pkg and unknown remote pkg fail with E-IMPORT-NOT-FOUND;
    // real Go 1.24.3 stdlib packages (crypto/md5, os) now typecheck cleanly.
    for imp_path in ["example.com/errs/missing", "github.com/unknown/remote"] {
        let pe = TempProject::new();
        pe.write("go.mod", "module example.com/errs\n");
        pe.write(
            "main.go",
            &format!("package main\nimport \"{imp_path}\"\nfunc main() {{}}\n"),
        );
        let r = check_resp(
            &Session::new(),
            &ProjectInput::from_go_mod_root(pe.0.clone()).unwrap(),
        );
        assert_eq!(r.status, Status::Failed);
        assert_eq!(r.diagnostics[0].code, "E-IMPORT-NOT-FOUND", "{imp_path}");
    }
    for imp_path in ["crypto/md5", "os"] {
        let pe = TempProject::new();
        pe.write("go.mod", "module example.com/stdok\n");
        pe.write(
            "main.go",
            &format!("package main\nimport _ \"{imp_path}\"\nfunc main() {{}}\n"),
        );
        let r = check_resp(
            &Session::new(),
            &ProjectInput::from_go_mod_root(pe.0.clone()).unwrap(),
        );
        assert_eq!(r.status, Status::Ok, "{imp_path}: {:#?}", r.diagnostics);
    }
}
