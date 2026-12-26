//! G-B: C11 explicit pointer-to-integer cast (`(unsigned long)ptr`, C11 6.3.2.3).
//! Red state first: today `utiny build` rejects these with E-TYPE-ASSIGN.
//! Contract: explicit cast pointer→integer lowers to CastMode::PtrToInt,
//! VM encodes deterministically (null → 0, distinct objects → distinct values,
//! narrowing keeps low bits), native emits `ptrtoint`.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

#[path = "common/native_oracle.rs"]
mod native_oracle;
use utiny_compiler::{CompiledProgram, ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let path = std::env::temp_dir().join(format!(
            "utiny-c11-ptrint-{tag}-{}-{}",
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
        r#"{"language_profile":"c11/0.3","target":"native","files":["main.c"],"stdlib":true}"#,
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
    let CompiledProgram::V2(ir) = &build.program;
    let v2 = native_oracle::run_verified_ir_native(ir, None, &[], true).unwrap_or_else(|d| {
        panic!(
            "run failed for {tag}: [{}] {}: {}",
            d.code, d.stage, d.message
        )
    });
    match v2.values.first() {
        Some(native_oracle::ScalarVal::Int { bits, .. }) => *bits as i32,
        other => panic!("expected int exit value for {tag}, got {other:?}"),
    }
}

#[test]
fn p_g1_explicit_ptr_to_int_cast() {
    let code = r#"
int main(void) {
    long long x = 42;
    long long y = 43;
    unsigned long a = (unsigned long)&x;
    unsigned long n = (unsigned long)(void*)0;
    if (n != 0UL) return 1;                       /* null pointer casts to 0 */
    if (a == 0UL) return 2;                       /* non-null object casts to non-zero */
    if (a == (unsigned long)&y) return 3;         /* distinct objects stay distinct */
    unsigned short s = (unsigned short)a;         /* narrowing keeps low bits only */
    if ((unsigned long)s == a) return 4;
    if ((a / 8UL) == 0UL) return 5;               /* value is a usable integer */
    return 0;
}
"#;
    let rc = build_and_run_main("p_g1_ptr_to_int", code);
    assert_eq!(rc, 0, "ptr→int cast semantics check failed at step {rc}");
}
