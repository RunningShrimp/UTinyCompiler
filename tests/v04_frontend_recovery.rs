use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::json;
use utiny_core::diagnostic::DiagnosticLimits;
use utiny_core::project::{Manifest, ProjectInput};
use utiny_core::source::{CapturedFile, digest_bytes};
use utiny_frontends::c11;
use utiny_frontends::go1;
use utiny_frontends::registry::{C0Frontend, FrontendRegistry, ensure_builtin_registered};
use utiny_frontends::spi::{
    CompilationMode, FrontendProgram, ProjectCompileContext, UnitCompileContext,
};
use utiny_ir::v2::{
    IntWidth, VmValue, execute_v2, link_modules_v2, verify_ir_v2, verify_module_ir_v2,
};
use utiny_ir::{RunLimits, RunOutcome, execute, verify_ir, verify_ir_go0};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let path = std::env::temp_dir().join(format!(
            "utiny-v04-rec-{tag}-{}-{}",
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
        fs::write(full, contents).expect("write file");
    }

    fn project(&self, profile: &str, target: &str, files: &[&str]) -> ProjectInput {
        ProjectInput::from_manifest(
            self.0.clone(),
            Manifest {
                language_profile: profile.to_owned(),
                target: target.to_owned(),
                files: files.iter().map(|s| (*s).to_owned()).collect(),
            },
        )
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn captured(path: &str, src: &str) -> CapturedFile {
    let bytes = src.as_bytes().to_vec();
    let digest = digest_bytes(&bytes);
    CapturedFile {
        logical_path: path.to_owned(),
        bytes,
        digest,
    }
}

// TEST-SPI-REG-01: FrontendRegistry builtin profiles, duplicate rejection, capabilities, deps, discovery
#[test]
fn test_spi_reg_01_registry_builtin_duplicate_capabilities_and_deps() {
    let builtin = FrontendRegistry::builtin();
    assert_eq!(
        builtin.profiles(),
        vec![
            "asm-cpp/0.1",
            "c0-safe/0.1",
            "c11-native/0.5",
            "c11/0.2",
            "c11/0.3",
            "c23/0.4",
            "cpp20/0.1",
            "go0/0.1",
            "go1.27/0.4",
            "go1/0.2",
            "go1/0.3",
            "minilang/0.1",
            "py3/0.1",
            "rust2024/0.1",
        ]
    );

    // Duplicate registration must fail with E-SPI-DUPLICATE-PROFILE
    let mut custom = FrontendRegistry::new();
    custom
        .register(Arc::new(C0Frontend))
        .expect("first register succeeds");
    let dup = custom
        .register(Arc::new(C0Frontend))
        .expect_err("duplicate register must fail");
    assert_eq!(dup.code, "E-SPI-DUPLICATE-PROFILE");

    // Explain rules are present and sorted deterministically
    let rules = builtin.all_explain_rules();
    assert!(!rules.is_empty());
    let mut sorted_ids: Vec<&str> = rules.iter().map(|r| r.explain_id.as_str()).collect();
    let original_ids = sorted_ids.clone();
    sorted_ids.sort();
    assert_eq!(original_ids, sorted_ids);

    // Descriptors & compilation modes via SPI for all registered profiles.
    // Profiles with per-file/per-module wave-parallel compilation (ModularV2).
    const PARALLEL_PROFILES: &[&str] = &[
        "c11/0.3",
        "c11-native/0.5",
        "go1/0.3",
        "c23/0.4",
        "go1.27/0.4",
        "cpp20/0.1",
        "py3/0.1",
    ];
    for profile in builtin.profiles() {
        let fe = builtin.get(profile).expect("profile registered");
        let desc = fe.descriptor();
        assert_eq!(desc.profile, profile);
        if profile != "minilang/0.1" {
            let parallel = PARALLEL_PROFILES.contains(&profile);
            assert_eq!(
                desc.supports_parallel_modules, parallel,
                "profile {profile} parallel-modules flag mismatch"
            );
        }
    }
    assert_eq!(
        builtin.get("c11/0.3").unwrap().compilation_mode(),
        CompilationMode::ModularV2
    );
    // superseded by P3.2d: go1/0.3 compiles per-package under ModularV2 (whole-project
    // resolution is still available via supports_modular_workspace fallback).
    assert_eq!(
        builtin.get("go1/0.3").unwrap().compilation_mode(),
        CompilationMode::ModularV2
    );

    // extract_dependencies + discover_root for Go1 workspace
    let p_go = TempProject::new("spi-go-deps");
    p_go.write("go.mod", "module example.com/spi\n");
    p_go.write(
        "util/util.go",
        "package util\nfunc Inc(x int) int { return x + 1 }\n",
    );
    p_go.write(
        "main.go",
        "package main\nimport (\n\t\"example.com/spi/util\"\n\t\"math\"\n)\nfunc main() { _ = util.Inc(int(math.Floor(1.5))) }\n",
    );
    let go_input = builtin
        .discover_root(&p_go.0)
        .expect("discover go.mod")
        .expect("valid go.mod workspace");
    let go_ws = go_input.capture_workspace().expect("capture go workspace");
    let go_graph = builtin
        .get("go1/0.3")
        .unwrap()
        .extract_dependencies(&go_ws)
        .expect("extract go deps");
    assert_eq!(
        go_graph.module_deps.get("example.com/spi"),
        Some(&vec!["example.com/spi/util".to_owned()])
    );
    assert!(
        go_graph
            .extra_edges
            .iter()
            .any(|e| e.kind == "imports" && e.to == "example.com/spi/util")
    );
    assert!(
        go_graph
            .extra_edges
            .iter()
            .any(|e| e.kind == "links_stdlib" && e.to == "stdlib:math")
    );

    // extract_dependencies + discover_root for C11 compile_commands workspace
    let p_c = TempProject::new("spi-c-deps");
    p_c.write("inc/defs.h", "#pragma once\nint add_one(int x);\n");
    p_c.write(
        "main.c",
        "#include <stdint.h>\n#include \"defs.h\"\nint add_one(int x) { return x + 1; }\nint main(void) { return add_one(41); }\n",
    );
    p_c.write(
        "compile_commands.json",
        &format!(
            r#"[{{"directory":"{}","file":"main.c","arguments":["cc","-I","inc","-c","main.c"]}}]"#,
            p_c.0.display()
        ),
    );
    let c_input = builtin
        .discover_root(&p_c.0)
        .expect("discover compile_commands.json")
        .expect("valid ccdb workspace");
    let c_ws = c_input.capture_workspace().expect("capture c workspace");
    let c_graph = builtin
        .get("c11/0.3")
        .unwrap()
        .extract_dependencies(&c_ws)
        .expect("extract c deps");
    assert!(
        c_graph
            .extra_edges
            .iter()
            .any(|e| e.kind == "includes" && e.to == "header:inc/defs.h")
    );
    assert!(
        c_graph
            .extra_edges
            .iter()
            .any(|e| e.kind == "links_stdlib" && e.to == "stdlib:<stdint.h>")
    );
}

// TEST-SPI-MIGRATE-01: All 6 migrated built-in frontends compile and execute via SPI
#[test]
fn test_spi_migrate_01_all_six_profiles_compile_through_spi() {
    let reg = FrontendRegistry::builtin();

    // 1. c0-safe/0.1
    {
        let p = TempProject::new("mig-c0");
        p.write("main.c0", "int main(void) { return 7; }\n");
        let ws = p
            .project("c0-safe/0.1", "utiny-vm32-v1", &["main.c0"])
            .capture_workspace()
            .unwrap();
        let fe = reg.get("c0-safe/0.1").unwrap();
        let mut ctx = ProjectCompileContext {
            workspace: &ws,
            target: "utiny-vm32-v1",
            snapshot_id: &ws.snapshot.id,
            require_entry: true,
            collect_facts: true,
            jobs: 1,
            limits: DiagnosticLimits::default(),
            lex_cache: None,
            body_cache_v1: None,
            body_cache_v2: None,
        };
        let out = fe.compile_project(&mut ctx);
        assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics.items());
        let FrontendProgram::V1(prog) = out.program else {
            panic!("expected V1 program for c0-safe/0.1");
        };
        let verified = verify_ir(prog).expect("verify c0 ir");
        assert_eq!(
            execute(&verified, RunLimits::default()).unwrap(),
            RunOutcome::I32(7)
        );
    }

    // 2. go0/0.1
    {
        let p = TempProject::new("mig-go0");
        p.write(
            "main.go0",
            "package main\nfunc main() { var x int = 1 + 2; return }\n",
        );
        let ws = p
            .project("go0/0.1", "utiny-vm32-v1", &["main.go0"])
            .capture_workspace()
            .unwrap();
        let fe = reg.get("go0/0.1").unwrap();
        let mut ctx = ProjectCompileContext {
            workspace: &ws,
            target: "utiny-vm32-v1",
            snapshot_id: &ws.snapshot.id,
            require_entry: true,
            collect_facts: true,
            jobs: 1,
            limits: DiagnosticLimits::default(),
            lex_cache: None,
            body_cache_v1: None,
            body_cache_v2: None,
        };
        let out = fe.compile_project(&mut ctx);
        assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics.items());
        let FrontendProgram::V1(prog) = out.program else {
            panic!("expected V1 program for go0/0.1");
        };
        let verified = verify_ir_go0(prog).expect("verify go0 ir");
        assert_eq!(
            execute(&verified, RunLimits::default()).unwrap(),
            RunOutcome::Unit
        );
    }

    // 3. c11/0.2
    {
        let p = TempProject::new("mig-c11v2");
        p.write(
            "main.c",
            "int main(void) { double x = 21.0; return (int)(x * 2.0); }\n",
        );
        let ws = p
            .project("c11/0.2", "utiny-vm64-v2", &["main.c"])
            .capture_workspace()
            .unwrap();
        let fe = reg.get("c11/0.2").unwrap();
        let mut ctx = ProjectCompileContext {
            workspace: &ws,
            target: "utiny-vm64-v2",
            snapshot_id: &ws.snapshot.id,
            require_entry: true,
            collect_facts: true,
            jobs: 1,
            limits: DiagnosticLimits::default(),
            lex_cache: None,
            body_cache_v1: None,
            body_cache_v2: None,
        };
        let out = fe.compile_project(&mut ctx);
        assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics.items());
        let FrontendProgram::V2(prog) = out.program else {
            panic!("expected V2 program for c11/0.2");
        };
        let verified = verify_ir_v2(prog, "c11/0.2").expect("verify c11/0.2 ir");
        assert_eq!(
            execute_v2(&verified, Default::default()).unwrap(),
            vec![VmValue::Int {
                width: IntWidth::I32,
                signed: true,
                bits: 42
            }]
        );
    }

    // 4. go1/0.2
    {
        let p = TempProject::new("mig-go1v2");
        p.write(
            "main.go",
            "package main\nfunc main() { x := int32(40) + int32(2); _ = x }\n",
        );
        let ws = p
            .project("go1/0.2", "utiny-vm64-v2", &["main.go"])
            .capture_workspace()
            .unwrap();
        let fe = reg.get("go1/0.2").unwrap();
        let mut ctx = ProjectCompileContext {
            workspace: &ws,
            target: "utiny-vm64-v2",
            snapshot_id: &ws.snapshot.id,
            require_entry: true,
            collect_facts: true,
            jobs: 1,
            limits: DiagnosticLimits::default(),
            lex_cache: None,
            body_cache_v1: None,
            body_cache_v2: None,
        };
        let out = fe.compile_project(&mut ctx);
        assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics.items());
        let FrontendProgram::V2(prog) = out.program else {
            panic!("expected V2 program for go1/0.2");
        };
        let verified = verify_ir_v2(prog, "go1/0.2").expect("verify go1/0.2 ir");
        assert_eq!(execute_v2(&verified, Default::default()).unwrap(), vec![]);
    }

    // 5. c11/0.3 (ModularV2: prepare_unit_key + compile_unit + verify_module_ir_v2 + link_modules_v2)
    {
        let p = TempProject::new("mig-c11v3");
        p.write("inc/api.h", "#pragma once\nint double_val(int x);\n");
        p.write(
            "lib.c",
            "#include \"api.h\"\nint double_val(int x) { return x * 2; }\n",
        );
        p.write(
            "main.c",
            "#include \"api.h\"\nint main(void) { return double_val(21); }\n",
        );
        p.write(
            "project.json",
            r#"{
                "language_profile": "c11/0.3",
                "target": "utiny-vm64-v2",
                "include_dirs": ["inc"],
                "modules": [
                    {"id": "lib.c", "files": ["lib.c"]},
                    {"id": "main.c", "files": ["main.c"]}
                ],
                "stdlib": true
            }"#,
        );
        let ws = ProjectInput::from_manifest_file(p.0.join("project.json"))
            .unwrap()
            .capture_workspace()
            .unwrap();
        let fe = reg.get("c11/0.3").unwrap();
        let dep_ifaces = BTreeMap::new();
        let dep_exports = BTreeMap::new();
        let mut verified_mods = Vec::new();
        for m in &ws.modules {
            let key = fe
                .prepare_unit_key(&ws, m, &dep_ifaces)
                .expect("prepare unit key");
            assert!(key.source_digest.starts_with("sha256:"));
            let unit_out = fe.compile_unit(&UnitCompileContext {
                workspace: &ws,
                module: m,
                target: "utiny-vm64-v2",
                snapshot_id: &ws.snapshot.id,
                dep_interfaces: &dep_ifaces,
                dep_exports: &dep_exports,
                collect_facts: true,
                limits: DiagnosticLimits::default(),
            });
            assert!(
                unit_out.diagnostics.is_empty(),
                "{:?}",
                unit_out.diagnostics.items()
            );
            let mod_ir = unit_out.module_ir.expect("module ir");
            let vmod = verify_module_ir_v2(mod_ir).expect("verify module");
            verified_mods.push(vmod);
        }
        let stdlib_libs = fe.stdlib_archives(&ws);
        let linked = link_modules_v2(
            "c11/0.3",
            "utiny-vm64-v2",
            &ws.snapshot.id,
            fe.entry_symbol(),
            &verified_mods,
            &stdlib_libs,
        )
        .expect("link c11/0.3");
        assert_eq!(
            execute_v2(&linked, Default::default()).unwrap(),
            vec![VmValue::Int {
                width: IntWidth::I32,
                signed: true,
                bits: 42
            }]
        );
    }

    // 6. go1/0.3 (multi-package through SPI)
    {
        let p = TempProject::new("mig-go1v3");
        p.write("go.mod", "module example.com/app\n");
        p.write(
            "mathx/mathx.go",
            "package mathx\nfunc Triple(x int) int { return x * 3 }\n",
        );
        p.write(
            "main.go",
            "package main\nimport \"example.com/app/mathx\"\nfunc main() { _ = mathx.Triple(14) }\n",
        );
        let ws = ProjectInput::from_go_mod_root(p.0.clone())
            .unwrap()
            .capture_workspace()
            .unwrap();
        let fe = reg.get("go1/0.3").unwrap();
        let mut ctx = ProjectCompileContext {
            workspace: &ws,
            target: "utiny-vm64-v2",
            snapshot_id: &ws.snapshot.id,
            require_entry: true,
            collect_facts: true,
            jobs: 1,
            limits: DiagnosticLimits::default(),
            lex_cache: None,
            body_cache_v1: None,
            body_cache_v2: None,
        };
        let out = fe.compile_project(&mut ctx);
        assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics.items());
        assert!(!out.package_interfaces.is_empty());
        let FrontendProgram::V2(prog) = out.program else {
            panic!("expected V2 program for go1/0.3");
        };
        let verified = verify_ir_v2(prog, "go1/0.3").expect("verify go1/0.3 ir");
        assert_eq!(execute_v2(&verified, Default::default()).unwrap(), vec![]);
    }
}

// TEST-FB-CASCADE-01 (Go1 Example 1): 2 independent root errors + 1 poisoned cascade suppressed + suggestion + fingerprint stability
#[test]
fn test_go1_multi_error_poison_cascade_suppression_and_fingerprint_stability() {
    let src_v1 = r#"package main
func take(n int32) {}
func main() {
    var a int32 = 1
    var x float32 = a
    y := x + 1.0
    _ = y
    take(true)
}
"#;
    let file_v1 = captured("main.go", src_v1);
    let (prog, bag) = go1::compile_with_cache_bag(
        std::slice::from_ref(&file_v1),
        "utiny-vm64-v2",
        "sha256:snap1",
        false,
        None,
        None,
        None,
        DiagnosticLimits::default(),
    );
    assert!(prog.is_none());
    assert_eq!(
        bag.suppressed_cascade_count(),
        1,
        "expected exactly 1 suppressed cascade from y := x + 1.0, diagnostics: {:?}",
        bag.items()
    );

    let mut files_map = BTreeMap::new();
    files_map.insert("main.go".to_owned(), src_v1.to_owned());
    let fin1 = bag.finalize(&files_map);
    assert_eq!(
        fin1.diagnostics.len(),
        2,
        "expected exactly 2 root diagnostics, got: {:#?}",
        fin1.diagnostics
    );
    assert_eq!(fin1.suppressed_cascade_count, 1);

    let d_assign = fin1
        .diagnostics
        .iter()
        .find(|d| d.code == "E-TYPE-ASSIGN")
        .expect("E-TYPE-ASSIGN root diagnostic");
    assert_eq!(d_assign.expected.as_deref(), Some(&json!("float32")));
    assert_eq!(d_assign.actual.as_deref(), Some(&json!("int32")));
    assert_eq!(d_assign.constraint_id.as_deref(), Some("type.assign.exact"));
    assert_eq!(d_assign.explain_id.as_deref(), Some("type.assign.exact"));
    assert!(
        d_assign
            .help
            .iter()
            .any(|h| h.contains("convert explicitly with float32(a)")),
        "expected explicit conversion help, got {:?}",
        d_assign.help
    );
    assert!(
        !d_assign.related.is_empty(),
        "expected declaration related span"
    );
    assert_eq!(d_assign.anchor.as_deref(), Some("fn:main/var:x"));
    assert_eq!(d_assign.suppressed_cascade_count, Some(1));
    assert_eq!(d_assign.location.as_ref().unwrap().line, 5);

    let d_arg = fin1
        .diagnostics
        .iter()
        .find(|d| d.code == "E-TYPE-ARGUMENT")
        .expect("E-TYPE-ARGUMENT root diagnostic");
    assert_eq!(d_arg.expected.as_deref(), Some(&json!("int32")));
    assert_eq!(d_arg.actual.as_deref(), Some(&json!("bool")));
    assert!(
        d_arg
            .related
            .iter()
            .any(|r| r.kind.as_deref() == Some("parameter")),
        "expected parameter related span, got {:?}",
        d_arg.related
    );
    assert_eq!(d_arg.anchor.as_deref(), Some("fn:main/call:take/arg:0"));
    assert_eq!(d_arg.location.as_ref().unwrap().line, 8);

    // Also test via Go1V3Frontend SPI + build_suggestions
    let p = TempProject::new("go1-v3-fb01");
    p.write("main.go", src_v1);
    p.write(
        "project.json",
        r#"{"language_profile":"go1/0.3","target":"utiny-vm64-v2","files":["main.go"]}"#,
    );
    let ws = ProjectInput::from_manifest_file(p.0.join("project.json"))
        .unwrap()
        .capture_workspace()
        .unwrap();
    let fe = FrontendRegistry::builtin().get("go1/0.3").unwrap();
    let mut ctx = ProjectCompileContext {
        workspace: &ws,
        target: "utiny-vm64-v2",
        snapshot_id: &ws.snapshot.id,
        require_entry: false,
        collect_facts: false,
        jobs: 1,
        limits: DiagnosticLimits::default(),
        lex_cache: None,
        body_cache_v1: None,
        body_cache_v2: None,
    };
    let spi_out = fe.compile_project(&mut ctx);
    assert_eq!(spi_out.diagnostics.suppressed_cascade_count(), 1);
    let spi_fin = spi_out.diagnostics.finalize(&files_map);
    assert_eq!(spi_fin.diagnostics.len(), 2);
    let spi_assign = spi_fin
        .diagnostics
        .iter()
        .find(|d| d.code == "E-TYPE-ASSIGN")
        .unwrap();
    let suggestion = fe
        .build_suggestion(spi_assign, &ws.snapshot)
        .expect("conversion suggestion");
    assert_eq!(suggestion.replacement, "float32(a)");

    // Fingerprint stability across 5 inserted lines above func main()
    let src_v2 = "package main\nfunc take(n int32) {}\n// pad 1\n// pad 2\n// pad 3\n// pad 4\n\nfunc main() {\n    var a int32 = 1\n    var x float32 = a\n    y := x + 1.0\n    _ = y\n    take(true)\n}\n";
    let file_v2 = captured("main.go", src_v2);
    let (_, bag2) = go1::compile_with_cache_bag(
        std::slice::from_ref(&file_v2),
        "utiny-vm64-v2",
        "sha256:snap2",
        false,
        None,
        None,
        None,
        DiagnosticLimits::default(),
    );
    let mut files_map2 = BTreeMap::new();
    files_map2.insert("main.go".to_owned(), src_v2.to_owned());
    let fin2 = bag2.finalize(&files_map2);
    assert_eq!(fin2.diagnostics.len(), 2);
    assert_eq!(
        fin2.diagnostics[0].location.as_ref().unwrap().line,
        fin1.diagnostics[0].location.as_ref().unwrap().line + 5
    );
    assert_eq!(
        fin2.diagnostics[0].fingerprint,
        fin1.diagnostics[0].fingerprint
    );
    assert_eq!(
        fin2.diagnostics[1].fingerprint,
        fin1.diagnostics[1].fingerprint
    );
}

// Cross-function multi-error & syntax recovery in Go1
#[test]
fn test_go1_cross_function_and_syntax_recovery() {
    let src = r#"package main
func f1() {
    var a int32 = 1
    var b float32 = a
    _ = b
}
func f2() {
    var c int64 = true
    _ = c
}
func main() {
    f1()
    f2()
}
"#;
    let file = captured("multi.go", src);
    let (prog, bag) = go1::compile_with_cache_bag(
        std::slice::from_ref(&file),
        "utiny-vm64-v2",
        "sha256:snap",
        false,
        None,
        None,
        None,
        DiagnosticLimits::default(),
    );
    assert!(prog.is_none());
    let mut files_map = BTreeMap::new();
    files_map.insert("multi.go".to_owned(), src.to_owned());
    let fin = bag.finalize(&files_map);
    assert_eq!(
        fin.diagnostics.len(),
        2,
        "expected errors from both f1 and f2, got: {:#?}",
        fin.diagnostics
    );
    assert_ne!(fin.diagnostics[0].anchor, fin.diagnostics[1].anchor);
}

// TEST-FB-CASCADE-01 (C11): 2 independent errors + 1 poisoned cascade suppressed + multi-fn + fingerprint stability
#[test]
fn test_c11_multi_error_poison_cascade_suppression_and_fingerprint_stability() {
    let src_v1 = r#"struct Box { int v; };
int helper(int n) { return n; }
int main(void) {
    struct Box b = { 1 };
    int *p = b;
    int y = *p + 1;
    int z = undeclared_ident;
    return 0;
}
"#;
    let file_v1 = captured("main.c", src_v1);
    let (prog, bag) = c11::compile_with_cache_bag(
        std::slice::from_ref(&file_v1),
        "utiny-vm64-v2",
        "sha256:c1",
        false,
        None,
        None,
        None,
        DiagnosticLimits::default(),
    );
    assert!(prog.is_none());
    assert_eq!(
        bag.suppressed_cascade_count(),
        1,
        "expected 1 suppressed cascade from `int y = *p + 1`, diags: {:?}",
        bag.items()
    );
    let mut files_map = BTreeMap::new();
    files_map.insert("main.c".to_owned(), src_v1.to_owned());
    let fin1 = bag.finalize(&files_map);
    assert_eq!(
        fin1.diagnostics.len(),
        2,
        "expected 2 root C11 diagnostics, got: {:#?}",
        fin1.diagnostics
    );
    assert!(fin1.diagnostics.iter().any(|d| d.code == "E-TYPE-ASSIGN"));
    assert!(
        fin1.diagnostics
            .iter()
            .any(|d| d.code == "E-C11-DECLARATION")
    );
    assert_eq!(fin1.suppressed_cascade_count, 1);

    // Verify single-TU modular path also collects all diagnostics + cascade suppression
    let (mod_opt, mod_bag) = c11::compile_single_tu_module_bag(
        "main.c",
        src_v1,
        "utiny-vm64-v2",
        "sha256:c1",
        DiagnosticLimits::default(),
    );
    assert!(mod_opt.is_none());
    assert_eq!(mod_bag.suppressed_cascade_count(), 1);
    assert_eq!(mod_bag.finalize(&files_map).diagnostics.len(), 2);

    // Fingerprint stability across inserted lines above main
    let src_v2 = "struct Box { int v; };\nint helper(int n) { return n; }\n// pad 1\n// pad 2\n// pad 3\n// pad 4\n\nint main(void) {\n    struct Box b = { 1 };\n    int *p = b;\n    int y = *p + 1;\n    int z = undeclared_ident;\n    return 0;\n}\n";
    let file_v2 = captured("main.c", src_v2);
    let (_, bag2) = c11::compile_with_cache_bag(
        std::slice::from_ref(&file_v2),
        "utiny-vm64-v2",
        "sha256:c2",
        false,
        None,
        None,
        None,
        DiagnosticLimits::default(),
    );
    let mut files_map2 = BTreeMap::new();
    files_map2.insert("main.c".to_owned(), src_v2.to_owned());
    let fin2 = bag2.finalize(&files_map2);
    assert_eq!(fin2.diagnostics.len(), 2);
    assert_eq!(
        fin2.diagnostics[0].fingerprint,
        fin1.diagnostics[0].fingerprint
    );
    assert_eq!(
        fin2.diagnostics[1].fingerprint,
        fin1.diagnostics[1].fingerprint
    );
    assert_eq!(
        fin2.diagnostics[0].location.as_ref().unwrap().line,
        fin1.diagnostics[0].location.as_ref().unwrap().line + 5
    );
}

// Multi-function & syntax recovery in C11
#[test]
fn test_c11_multi_function_and_syntax_recovery() {
    let src = r#"int first(void) {
    int x = ;
    int y = missing_a;
    return y;
}
int second(void) {
    return missing_b;
}
int main(void) { return first() + second(); }
"#;
    let file = captured("rec.c", src);
    let (prog, bag) = c11::compile_with_cache_bag(
        std::slice::from_ref(&file),
        "utiny-vm64-v2",
        "sha256:rec",
        false,
        None,
        None,
        None,
        DiagnosticLimits::default(),
    );
    assert!(prog.is_none());
    let mut files_map = BTreeMap::new();
    files_map.insert("rec.c".to_owned(), src.to_owned());
    let fin = bag.finalize(&files_map);
    assert!(
        fin.diagnostics.len() >= 3,
        "expected syntax + missing_a + missing_b diagnostics, got: {:#?}",
        fin.diagnostics
    );
    assert!(fin.diagnostics.iter().any(|d| d.code == "E-C11-SYNTAX"));
    assert!(
        fin.diagnostics
            .iter()
            .filter(|d| d.code == "E-C11-DECLARATION")
            .count()
            >= 2
    );
}

// TEST-FB-ADVERSARIAL-01: Pathological / truncated / deeply nested / garbage inputs never panic or loop
#[test]
fn test_adversarial_malformed_inputs_terminate_safely_in_c11_and_go1() {
    let deep_parens = format!(
        "int main(void) {{ return {}1{}; }}",
        "(".repeat(260),
        ")".repeat(260)
    );
    let c11_cases = [
        "int main(void) { {{{{{{",
        "@@@###$$$;;;{{{(((",
        "int main(void) { int a = ; int b = ; int c = ; ",
        "struct Broken { int x; ",
        "int main(void) { return \"unterminated",
        &deep_parens,
    ];
    for (idx, src) in c11_cases.iter().enumerate() {
        let f = captured(&format!("bad_{idx}.c"), src);
        let (prog, bag) = c11::compile_with_cache_bag(
            std::slice::from_ref(&f),
            "utiny-vm64-v2",
            "sha256:adv",
            false,
            None,
            None,
            None,
            DiagnosticLimits::clamped(64, 32),
        );
        assert!(prog.is_none());
        assert!(
            !bag.is_empty(),
            "c11 adversarial case {idx} should emit at least 1 diagnostic"
        );
    }

    let deep_go_parens = format!(
        "package main\nfunc main() {{ _ = {}1{} }}\n",
        "(".repeat(260),
        ")".repeat(260)
    );
    let go1_cases = [
        "package main\nfunc main() { {{{{{{",
        "@@@###$$$;;;{{{(((",
        "package main\nfunc main() {\n\tvar x =\n\tvar y =\n\tvar z =\n",
        "package main\ntype Broken struct { X ",
        "package main\nfunc main() { _ = \"unterminated",
        &deep_go_parens,
    ];
    for (idx, src) in go1_cases.iter().enumerate() {
        let f = captured(&format!("bad_{idx}.go"), src);
        let (prog, bag) = go1::compile_with_cache_bag(
            std::slice::from_ref(&f),
            "utiny-vm64-v2",
            "sha256:adv",
            false,
            None,
            None,
            None,
            DiagnosticLimits::clamped(64, 32),
        );
        assert!(prog.is_none());
        assert!(
            !bag.is_empty(),
            "go1 adversarial case {idx} should emit at least 1 diagnostic"
        );
    }
}

#[test]
fn test_spi_suggestions_preproc_provenance_and_multi_import_errors() {
    ensure_builtin_registered();
    let reg = FrontendRegistry::builtin();

    // 1. C0Frontend::build_suggestions attaches machine_applicable `;` for syntax.return_semicolon
    {
        let p = TempProject::new("c0-sug");
        p.write("main.c0", "int main(void) { return 6 }\n");
        let ws = p
            .project("c0-safe/0.1", "utiny-vm32-v1", &["main.c0"])
            .capture_workspace()
            .unwrap();
        let fe = reg.get("c0-safe/0.1").unwrap();
        let mut ctx = ProjectCompileContext {
            workspace: &ws,
            target: "utiny-vm32-v1",
            snapshot_id: &ws.snapshot.id,
            require_entry: false,
            collect_facts: false,
            jobs: 1,
            limits: DiagnosticLimits::default(),
            lex_cache: None,
            body_cache_v1: None,
            body_cache_v2: None,
        };
        let out = fe.compile_project(&mut ctx);
        assert_eq!(out.diagnostics.len(), 1);
        let sug = fe
            .build_suggestion(&out.diagnostics.items()[0], &ws.snapshot)
            .expect("semicolon suggestion");
        assert_eq!(sug.replacement, ";");
    }

    // 2. C11V3Frontend::compile_unit attaches macro_definition related span on expanded error
    {
        let p = TempProject::new("c11-mac-unit");
        p.write(
            "main.c",
            "#define BAD (1 + nope_sym)\nint main(void) { return BAD; }\n",
        );
        p.write(
            "project.json",
            r#"{"language_profile":"c11/0.3","target":"utiny-vm64-v2","files":["main.c"]}"#,
        );
        let ws = ProjectInput::from_manifest_file(p.0.join("project.json"))
            .unwrap()
            .capture_workspace()
            .unwrap();
        let fe = reg.get("c11/0.3").unwrap();
        let dep_ifaces = BTreeMap::new();
        let dep_exports = BTreeMap::new();
        let unit_out = fe.compile_unit(&UnitCompileContext {
            workspace: &ws,
            module: &ws.modules[0],
            target: "utiny-vm64-v2",
            snapshot_id: &ws.snapshot.id,
            dep_interfaces: &dep_ifaces,
            dep_exports: &dep_exports,
            collect_facts: false,
            limits: DiagnosticLimits::default(),
        });
        assert!(unit_out.module_ir.is_none());
        assert!(!unit_out.diagnostics.is_empty());
        assert!(
            unit_out.diagnostics.items()[0]
                .related
                .iter()
                .any(|r| r.kind.as_deref() == Some("macro_definition")),
            "expected macro_definition provenance: {:?}",
            unit_out.diagnostics.items()[0]
        );
    }

    // 3. Go1V3Frontend::compile_project collects multiple missing workspace imports in one pass
    {
        let p = TempProject::new("go1-multi-imp");
        p.write("go.mod", "module example.com/missing\n");
        p.write(
            "main.go",
            "package main\nimport (\n\t\"example.com/missing/a\"\n\t\"example.com/missing/b\"\n)\nfunc main() {}\n",
        );
        let ws = ProjectInput::from_go_mod_root(p.0.clone())
            .unwrap()
            .capture_workspace()
            .unwrap();
        let fe = reg.get("go1/0.3").unwrap();
        let mut ctx = ProjectCompileContext {
            workspace: &ws,
            target: "utiny-vm64-v2",
            snapshot_id: &ws.snapshot.id,
            require_entry: false,
            collect_facts: false,
            jobs: 1,
            limits: DiagnosticLimits::default(),
            lex_cache: None,
            body_cache_v1: None,
            body_cache_v2: None,
        };
        let out = fe.compile_project(&mut ctx);
        assert!(matches!(out.program, FrontendProgram::None));
        assert_eq!(
            out.diagnostics.len(),
            2,
            "expected both missing imports reported: {:?}",
            out.diagnostics.items()
        );
    }
}
