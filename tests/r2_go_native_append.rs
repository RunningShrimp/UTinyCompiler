//! R2-05 red test (decision 27 stopgap follow-up): Go `append` on the native
//! backend must follow Go copy-on-grow. The VM allocates a fresh backing array
//! when len >= cap (step_slice.rs), but the native emitter reallocs the shared
//! backing in place, so a second append through a stale header either traps
//! ("pointer being freed was not allocated") or silently clobbers the first
//! appended value. Strict TDD: the aliasing case must FAIL on native before the
//! emitter matches the VM and PASS after.

mod common;

use std::fs;
use std::process::Command;

use common::native_testkit::TempProject;
use utiny_compiler::{ProjectInput, Session};

const GO_MANIFEST: &str = "{\"language_profile\":\"go1/0.3\",\"target\":\"native\",\"files\":[\"main.go\"],\"stdlib\":true}";

fn go_ref_stdout(tag: &str, src: &str) -> String {
    let p = TempProject::new(tag);
    p.write("go.mod", "module example.com/r205\n\ngo 1.24\n");
    p.write("main.go", src);
    let out = Command::new("go")
        .args(["run", "."])
        .current_dir(&p.0)
        .output()
        .expect("go run must succeed");
    assert!(
        out.status.success(),
        "go run failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).expect("go run stdout must be utf-8")
}

fn native_stdout(tag: &str, src: &str) -> String {
    let p = TempProject::new(tag);
    p.write("main.go", src);
    p.write("project.json", GO_MANIFEST);
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    let exe = p.0.join("app.bin");
    let req = utiny_driver::artifact_io::NativeBuildRequest {
        emit: utiny_backend_llvm::spi::EmitKind::Executable,
        cache_dir: Some(p.0.join("cache")),
        ..utiny_driver::artifact_io::NativeBuildRequest::default()
    };
    Session::new()
        .build_native_artifact(&input, &exe, &req)
        .expect("go bridge native build must succeed");
    let _ = fs::metadata(&exe).expect("exe must exist");
    let run = Command::new(&exe).output().expect("run native exe");
    assert_eq!(
        run.status.code(),
        Some(0),
        "native run must not trap: {}",
        String::from_utf8_lossy(&run.stderr)
    );
    String::from_utf8(run.stdout).expect("native stdout must be utf-8")
}

const GROW_SRC: &str = r#"package main

import "fmt"

func main() {
	xs := []int{}
	for i := 0; i < 6; i++ {
		xs = append(xs, i*i)
	}
	fmt.Println(xs[0], xs[5], len(xs))
	fmt.Println(xs[1], xs[4])
}
"#;

/// Single live header: every append reassigns xs, so growth parity matches `go run`.
#[test]
fn go_append_growth_matches_vm_on_native_backend() {
    let ref_out = go_ref_stdout("r205-ref-grow", GROW_SRC);
    assert_eq!(ref_out, "0 25 6\n1 16\n");
    assert_eq!(native_stdout("r205-grow", GROW_SRC), ref_out);
}

const ALIAS_SRC: &str = r#"package main

import "fmt"

func main() {
	a := []int{1, 2}
	// len(a) == cap(a): both appends must allocate a fresh backing array;
	// a must keep [1 2] and b/c must stay independent ([1 2 3] / [1 2 4]).
	b := append(a, 3)
	c := append(a, 4)
	fmt.Println(a[0], a[1], b[2], c[2])
	fmt.Println(len(b), len(c))
}
"#;

/// Two live headers over one exhausted backing: copy-on-grow matches `go run`.
#[test]
fn go_append_copy_on_grow_matches_vm_on_native_backend() {
    let ref_out = go_ref_stdout("r205-ref-alias", ALIAS_SRC);
    assert_eq!(ref_out, "1 2 3 4\n3 3\n", "go run oracle must copy on grow");
    assert_eq!(native_stdout("r205-alias", ALIAS_SRC), ref_out);
}
