mod common;

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use common::{Status, build_resp};
use utiny_compiler::utiny_frontends::registry::FrontendRegistry;
use utiny_compiler::{Manifest, ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let path = std::env::temp_dir().join(format!(
            "utiny-v03-m1-{}-{}",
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

#[test]
fn test_v03_m1_capabilities_and_profile_isolation() {
    let registry = FrontendRegistry::builtin();
    for profile in ["c11/0.3", "go1/0.3"] {
        let frontend = registry.get(profile).expect("profile registered");
        assert_eq!(frontend.descriptor().target, "utiny-vm64-v2");
        assert!(frontend.descriptor().supports_workspace_manifest);
    }

    // 0.1/0.2 profiles must reject 0.3 discovery fields strictly
    let p = TempProject::new();
    p.write("main.c", "int main(void) { return 0; }\n");
    p.write(
        "project.json",
        r#"{"language_profile":"c11/0.2","target":"utiny-vm64-v2","files":["main.c"],"include_dirs":["inc"]}"#,
    );
    let err = ProjectInput::from_manifest_file(p.0.join("project.json")).unwrap_err();
    assert_eq!(err.code, "E-PROJECT-MANIFEST");
}

// TEST-M1-DISCOVERY-GOMOD: go.mod offline multi-package discovery & deterministic SnapshotId
#[test]
fn test_v03_m1_go_mod_discovery_freezes_immutable_snapshot() {
    let p = TempProject::new();
    p.write("go.mod", "module example.com/demo\n\ngo 1.22\n");
    p.write("cmd/app/main.go", "package main\nfunc main() {}\n");
    p.write(
        "pkg/calc/add.go",
        "package calc\nfunc Add(a, b int) int { return a + b }\n",
    );
    p.write(
        "pkg/calc/add_test.go",
        "package calc\n// ignored test file\n",
    );
    p.write(".hidden/skip.go", "package skip\n");
    p.write("vendor/ext/ext.go", "package ext\n");

    let input = ProjectInput::from_go_mod_root(p.0.clone()).expect("discover go.mod");
    let w1 = input.capture_workspace().expect("capture ws 1");
    let w2 = input.capture_workspace().expect("capture ws 2");
    assert_eq!(w1.snapshot.id, w2.snapshot.id);
    assert_eq!(w1.module_path.as_deref(), Some("example.com/demo"));
    let mod_ids: Vec<&str> = w1.modules.iter().map(|m| m.module_id.as_str()).collect();
    assert_eq!(
        mod_ids,
        vec!["example.com/demo/cmd/app", "example.com/demo/pkg/calc"]
    );

    // Editing a discovered file must change SnapshotId deterministically
    p.write(
        "pkg/calc/add.go",
        "package calc\nfunc Add(a, b int) int { return a + b + 1 }\n",
    );
    let input2 = ProjectInput::from_go_mod_root(p.0.clone()).expect("rediscover");
    let w3 = input2.capture_workspace().expect("capture ws 3");
    assert_ne!(w1.snapshot.id, w3.snapshot.id);
}

// TEST-M1-DISCOVERY-CCDB: compile_commands.json offline discovery with -I/-D and header capture
#[test]
fn test_v03_m1_compile_commands_discovery_with_headers_and_defines() {
    let p = TempProject::new();
    p.write("include/cfg.h", "#define SCALE 3\nint helper(int x);\n");
    p.write("src/helper.c", "int helper(int x) { return x * 2; }\n");
    p.write("src/main.c", "int main(void) { return 0; }\n");
    let root_str = p.0.canonicalize().unwrap().to_string_lossy().into_owned();
    p.write(
        "compile_commands.json",
        &format!(
            r#"[
  {{"directory": "{root_str}", "file": "src/main.c", "arguments": ["clang", "-std=c11", "-Iinclude", "-DMODE=2", "-O2", "-c", "src/main.c"]}},
  {{"directory": "{root_str}", "file": "src/helper.c", "command": "clang -std=c11 -I include -DFLAG -c src/helper.c"}}
]"#
        ),
    );

    let input = ProjectInput::from_compile_commands(p.0.clone(), p.0.join("compile_commands.json"))
        .expect("discover ccdb");
    let ws = input.capture_workspace().expect("capture ccdb");
    assert_eq!(ws.modules.len(), 2);
    assert!(ws.headers.iter().any(|h| h.logical_path == "include/cfg.h"));
    let snap1 = ws.snapshot.id.clone();

    // Modifying a header must change SnapshotId!
    p.write("include/cfg.h", "#define SCALE 9\nint helper(int x);\n");
    let input2 =
        ProjectInput::from_compile_commands(p.0.clone(), p.0.join("compile_commands.json"))
            .expect("rediscover ccdb");
    let ws2 = input2.capture_workspace().expect("capture ccdb 2");
    assert_ne!(snap1, ws2.snapshot.id);
}

// TEST-M1-SECURITY: path escape, symlink rejection, duplicate modules & missing go.mod
#[test]
fn test_v03_m1_discovery_rejects_escapes_symlinks_and_duplicates() {
    // 1. Missing go.mod
    let empty = TempProject::new();
    let err = ProjectInput::from_go_mod_root(empty.0.clone()).unwrap_err();
    assert_eq!(err.code, "E-PROJECT-DISCOVERY");

    // 2. Escape path in compile_commands.json
    let p_esc = TempProject::new();
    let outside = TempProject::new();
    outside.write("evil.c", "int main(void) { return 0; }\n");
    let root_str = p_esc
        .0
        .canonicalize()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let evil_path = outside.0.join("evil.c").to_string_lossy().into_owned();
    p_esc.write(
        "compile_commands.json",
        &format!(r#"[{{"directory": "{root_str}", "file": "{evil_path}", "arguments": ["clang", "-c", "{evil_path}"]}}]"#),
    );
    let err =
        ProjectInput::from_compile_commands(p_esc.0.clone(), p_esc.0.join("compile_commands.json"))
            .unwrap_err();
    assert_eq!(err.code, "E-PROJECT-PATH-ESCAPE");

    // 3. Symlink rejection inside go.mod tree
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let p_sym = TempProject::new();
        p_sym.write("go.mod", "module example.com/sym\n");
        let target = TempProject::new();
        target.write("leak.go", "package main\nfunc main() {}\n");
        symlink(target.0.join("leak.go"), p_sym.0.join("leak.go")).unwrap();
        let err = ProjectInput::from_go_mod_root(p_sym.0.clone()).unwrap_err();
        assert_eq!(err.code, "E-PROJECT-NONREGULAR-FILE");
    }

    // 4. Duplicate module IDs in extended project.json
    let p_dup = TempProject::new();
    p_dup.write("a.c", "int a(void) { return 1; }\n");
    p_dup.write("b.c", "int b(void) { return 2; }\n");
    p_dup.write(
        "project.json",
        r#"{
  "language_profile": "c11/0.3",
  "target": "utiny-vm64-v2",
  "modules": [
    {"id": "dup", "files": ["a.c"]},
    {"id": "dup", "files": ["b.c"]}
  ]
}"#,
    );
    let err = ProjectInput::from_manifest_file(p_dup.0.join("project.json")).unwrap_err();
    assert_eq!(err.code, "E-PROJECT-MODULE-DUP");

    // 5. 0.1 baseline manifest still completely unaffected
    let p_v1 = TempProject::new();
    p_v1.write("main.c", "int main(void) { return 7; }\n");
    let v1 = ProjectInput::from_manifest(
        p_v1.0.clone(),
        Manifest {
            language_profile: "c0-safe/0.1".to_owned(),
            target: "utiny-vm32-v1".to_owned(),
            files: vec!["main.c".to_owned()],
        },
    );
    let r = Session::new().check(&v1);
    assert!(r.ok);
}

// TEST-M1-EXT: extended project.json, auto-root discovery, go:build filter, -U undef & valid 0.3 build
#[test]
fn test_v03_m1_extended_manifest_auto_root_and_build_tags() {
    // 1. Auto-root detects go.mod and skips //go:build windows
    let p_go = TempProject::new();
    p_go.write("go.mod", "module example.com/auto\n");
    p_go.write("main.go", "package main\nfunc main() {}\n");
    p_go.write(
        "win.go",
        "//go:build windows\npackage main\nfunc onlyWin() {}\n",
    );
    let inp = ProjectInput::from_auto_root(p_go.0.clone()).expect("auto go.mod");
    assert_eq!(inp.manifest.files, vec!["main.go"]);
    let r = build_resp(&Session::new(), &inp);
    assert_eq!(r.status, Status::Ok, "{:#?}", r);

    // 2. Extended C11 0.3 project.json with explicit modules, include_dirs, defines
    let p_c = TempProject::new();
    p_c.write("inc/a.h", "#define X 1\n");
    p_c.write("main.c", "int main(void) { return 42; }\n");
    p_c.write(
        "project.json",
        r#"{
  "language_profile": "c11/0.3",
  "target": "utiny-vm64-v2",
  "include_dirs": ["inc"],
  "defines": {"VER": "3"},
  "stdlib": true,
  "modules": [{"id": "main", "files": ["main.c"], "include_dirs": ["inc"]}]
}"#,
    );
    let c_inp = ProjectInput::from_auto_root(p_c.0.clone()).expect("auto project.json");
    let ws = c_inp.capture_workspace().expect("capture ws");
    assert_eq!(ws.defines.get("VER").map(String::as_str), Some("3"));
    let b = build_resp(&Session::new(), &c_inp);
    assert_eq!(b.status, Status::Ok, "{:#?}", b);
    assert_eq!(b.result["language_result"]["value"], 42);

    // 3. Empty root & invalid compile_commands errors
    let p_empty = TempProject::new();
    assert_eq!(
        ProjectInput::from_auto_root(p_empty.0.clone())
            .unwrap_err()
            .code,
        "E-PROJECT-DISCOVERY"
    );
    p_empty.write("compile_commands.json", "[]");
    assert_eq!(
        ProjectInput::from_auto_root(p_empty.0.clone())
            .unwrap_err()
            .code,
        "E-PROJECT-DISCOVERY"
    );

    // 4. project.json with discovery:"go_mod", discovery:"compile_commands", -U/-D quoted & errors
    let p_dg = TempProject::new();
    p_dg.write("go.mod", "module example.com/dg\n");
    p_dg.write("main.go", "package main\nfunc main() {}\n");
    p_dg.write(
        "project.json",
        r#"{"language_profile":"go1/0.3","target":"utiny-vm64-v2","discovery":"go_mod"}"#,
    );
    let dg = ProjectInput::from_manifest_file(p_dg.0.join("project.json")).expect("go_mod json");
    assert_eq!(dg.manifest.files, vec!["main.go"]);

    let p_dc = TempProject::new();
    p_dc.write("a.c", "int main(void) { return 0; }\n");
    let dc_root = p_dc
        .0
        .canonicalize()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    p_dc.write(
        "compile_commands.json",
        &format!(
            r#"[{{"directory":"{dc_root}","file":"a.c","command":"clang -D \"A=1 2\" -D DROP -U DROP -UBAR -I . -c a.c"}}]"#
        ),
    );
    p_dc.write(
        "project.json",
        r#"{"language_profile":"c11/0.3","target":"utiny-vm64-v2","discovery":"compile_commands"}"#,
    );
    let dc = ProjectInput::from_manifest_file(p_dc.0.join("project.json")).expect("ccdb json");
    let ws = dc.capture_workspace().expect("ws");
    assert_eq!(
        ws.modules[0].defines.get("A").map(String::as_str),
        Some("1 2")
    );
    assert!(!ws.modules[0].defines.contains_key("DROP"));

    // Duplicate TU in compile_commands.json
    p_dc.write(
        "compile_commands.json",
        &format!(
            r#"[{{"directory":"{dc_root}","file":"a.c"}},{{"directory":"{dc_root}","file":"a.c"}}]"#
        ),
    );
    assert_eq!(
        ProjectInput::from_compile_commands(p_dc.0.clone(), p_dc.0.join("compile_commands.json"))
            .unwrap_err()
            .code,
        "E-PROJECT-MODULE-DUP"
    );

    // Invalid go.mod & empty go.mod tree & bad project.json & missing manifest
    let p_bad = TempProject::new();
    p_bad.write("go.mod", "// no module directive\n");
    assert_eq!(
        ProjectInput::from_go_mod_root(p_bad.0.clone())
            .unwrap_err()
            .code,
        "E-PROJECT-DISCOVERY"
    );
    p_bad.write("go.mod", "module example.com/empty\n");
    assert_eq!(
        ProjectInput::from_go_mod_root(p_bad.0.clone())
            .unwrap_err()
            .code,
        "E-PROJECT-DISCOVERY"
    );
    p_bad.write("project.json", "{bad json");
    assert_eq!(
        ProjectInput::from_manifest_file(p_bad.0.join("project.json"))
            .unwrap_err()
            .code,
        "E-PROJECT-MANIFEST"
    );
    p_bad.write(
        "project.json",
        r#"{"language_profile":"c11/0.3","target":"utiny-vm64-v2","files":[]}"#,
    );
    assert_eq!(
        ProjectInput::from_manifest_file(p_bad.0.join("project.json"))
            .unwrap_err()
            .code,
        "E-PROJECT-EMPTY-MANIFEST"
    );
    assert_eq!(
        ProjectInput::from_manifest_file(p_bad.0.join("missing.json"))
            .unwrap_err()
            .code,
        "E-PROJECT-MANIFEST"
    );
}
