//! RED for FIX-01 G-A3: ternary branches must unify array (decayed) with
//! pointer per C11 6.5.15 — `arr == NULL ? arr : ext` shape used by xxhash.
use std::path::PathBuf;

use utiny_compiler::ir::v2::RunLimitsV2;
use utiny_compiler::{ProjectInput, RunOutput, Session};

struct TempProject {
    dir: PathBuf,
}

impl TempProject {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("utiny-ternary-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        Self { dir }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn p_g3_ternary_array_decay_unifies_with_pointer() {
    let p = TempProject::new("ga3");
    let src = r#"int main(void) {
    struct S {
        int tag;
        char buf[8];
        const char *ext;
    } s;
    s.tag = 7;
    s.buf[0] = 'A';
    s.ext = "Z";
    const char *picked = (s.ext == 0) ? s.buf : s.ext;
    if (picked[0] != 'Z') return 1;
    s.ext = 0;
    const char *fallback = (s.ext == 0) ? s.buf : s.ext;
    if (fallback[0] != 'A') return 2;
    char *mut_view = (char *)((s.ext == 0) ? s.buf : s.ext);
    if (mut_view[0] != 'A') return 3;
    return 42;
}
"#;
    std::fs::write(p.path("main.c"), src).expect("write main.c");
    let manifest = r#"{"language_profile":"c11/0.3","target":"utiny-vm64-v2","files":["main.c"],"stdlib":true}"#;
    std::fs::write(p.path("project.json"), manifest).expect("write manifest");

    let session = Session::new();
    let input = ProjectInput::from_manifest_file(p.path("project.json")).expect("manifest");
    let build = session.build(&input).unwrap_or_else(|e| {
        panic!(
            "build failed:\n{}",
            e.diagnostics
                .iter()
                .map(|d| format!("[{}] {}: {}", d.code, d.stage, d.message))
                .collect::<Vec<_>>()
                .join("\n")
        )
    });
    let program = build.program;
    let out = program
        .execute_entry(RunLimitsV2::default())
        .expect("run must succeed");
    let RunOutput::V2(v2) = out else {
        panic!("expected V2 output");
    };
    let code = v2
        .values
        .first()
        .map(|v| v.display_cli().parse::<i32>().unwrap())
        .unwrap_or_default();
    assert_eq!(code, 42, "ternary array-decay checks failed");
}
