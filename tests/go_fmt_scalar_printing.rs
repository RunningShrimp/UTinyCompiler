mod common;

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use common::{Status, build_resp};
use serde_json::json;
use utiny_compiler::{ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let path = std::env::temp_dir().join(format!(
            "utiny-r2-04-fmt-{}-{}",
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

    fn manifest(&self, profile: &str, files: &[&str]) -> ProjectInput {
        let manifest = json!({
            "language_profile": profile,
            "target": "utiny-vm64-v2",
            "stdlib": true,
            "modules": [{ "id": "main", "files": files }]
        });
        self.write("project.json", &manifest.to_string());
        ProjectInput::from_manifest_file(self.0.join("project.json")).expect("load manifest")
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn run_go_stdout(profile: &str, code: &str) -> String {
    let p = TempProject::new();
    p.write("main.go", code);
    let input = p.manifest(profile, &["main.go"]);
    let session = Session::new();
    let resp = build_resp(&session, &input);
    assert_eq!(
        resp.status,
        Status::Ok,
        "profile={profile} failed: {:?}",
        resp.diagnostics
    );
    resp.result["stdout"].as_str().unwrap_or("").to_owned()
}

// R2-04 (review r2 decision 25): fmt must print Go-faithful narrow scalars, not "<value>".
// Reference: `go run` prints "-5 300 1.5" for int8(-5) int16(300) float32(1.5).
#[test]
fn r2_04_println_narrow_scalars_print_values() {
    let code = r#"package main

import "fmt"

func main() {
    var i8 int8 = -5
    var i16 int16 = 300
    var f32 float32 = 1.5
    fmt.Println(i8, i16, f32)
}
"#;
    for profile in ["go1/0.3", "go1.27/0.4"] {
        let out = run_go_stdout(profile, code);
        assert_eq!(out, "-5 300 1.5\n", "profile={profile} got {out:?}");
    }
}

// R2-04: Sprintf("%v") shares the same formatter path as Println.
#[test]
fn r2_04_sprintf_v_narrow_scalars() {
    let code = r#"package main

import "fmt"

func main() {
    var i8 int8 = 0
    var f32 float32 = -0.75
    fmt.Print(fmt.Sprintf("%v %v", i8, f32))
}
"#;
    for profile in ["go1/0.3", "go1.27/0.4"] {
        let out = run_go_stdout(profile, code);
        assert_eq!(out, "0 -0.75", "profile={profile} got {out:?}");
    }
}
