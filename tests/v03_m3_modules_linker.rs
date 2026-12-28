mod common;

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use common::{Status, TestResp, build_resp, run_v2_test_plan};
use serde_json::{Value, json};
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
}
