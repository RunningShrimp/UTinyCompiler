//! N-10: ISO C11 §6.7.6 direct function declarator `typedef int F(int, ...)`
//! — a function *type* alias. Per §6.7.6.3p7 the type is adjusted to a
//! function pointer so declaration, parameter and call sites share one shape.
//! Regression guard: ordinary function *definitions* (`int f(int a) {...}`)
//! keep their own top-level path and must not be reinterpreted as declarators.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use utiny_compiler::ir::v2::RunLimitsV2;
use utiny_compiler::{ProjectInput, RunOutput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let path = std::env::temp_dir().join(format!(
            "utiny-c11-fntyp-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }

    fn write(&self, rel: &str, contents: &str) -> PathBuf {
        let full = self.0.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).expect("create parent");
        }
        fs::write(&full, contents).expect("write file");
        full
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.0.join(rel)
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn build_and_run_main(tag: &str, code: &str) -> i32 {
    let p = TempProject::new(tag);
    p.write("main.c", code);
    p.write(
        "project.json",
        r#"{"language_profile":"c11/0.3","target":"utiny-vm64-v2","files":["main.c"],"stdlib":true}"#,
    );
    let session = Session::new();
    let input = ProjectInput::from_manifest_file(p.path("project.json")).expect("manifest");
    let build = session.build(&input).unwrap_or_else(|e| {
        panic!(
            "build failed for {tag}:\n{}",
            e.diagnostics
                .iter()
                .map(|d| format!("[{}] {}: {}", d.code, d.stage, d.message))
                .collect::<Vec<_>>()
                .join("\n")
        )
    });
    let out = build
        .program
        .execute_entry(RunLimitsV2::default())
        .unwrap_or_else(|d| {
            panic!(
                "run failed for {tag}: [{}] {}: {}",
                d.code, d.stage, d.message
            )
        });
    let RunOutput::V2(v2) = out else {
        panic!("expected IR v2 output for {tag}");
    };
    let val: i32 = v2
        .values
        .first()
        .expect("i32 return value")
        .display_cli()
        .trim()
        .parse()
        .unwrap_or_else(|_| panic!("expected i32 return value for {tag}"));
    val
}

#[test]
fn p_n10_fn_type_typedef_declaration_param_and_call() {
    let code = r#"
typedef int HANDLER(int a, const char *b);
static int impl(int a, const char *b) { return a + (int)b[0]; }
static int caller(HANDLER cb) { return cb(2, "x"); }
int main(void) {
    /* R2-01 stopgap: mutable file-scope variables are rejected, so the
     * alias variable is a local; the N-10 adjustment semantics are
     * unchanged (declaration, assignment and call share one shape). */
    HANDLER h1;
    h1 = impl;                     /* assign through the function type alias */
    if (h1(1, "y") != 122) return 1;   /* 1 + 'y'(121) */
    if (caller(impl) != 122) return 2; /* 2 + 'x' via typedef-typed param */
    if (caller(h1) != 122) return 3;   /* same as caller(impl): alias carries impl */
    return 0;
}
"#;
    let rc = build_and_run_main("p_n10_fn_type", code);
    assert_eq!(rc, 0, "function type typedef check failed at step {rc}");
}
