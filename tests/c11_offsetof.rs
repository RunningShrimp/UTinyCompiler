//! G-A2: `offsetof(T, m)` via virtual `stddef.h` expanding to the
//! `__builtin_offsetof(T, m)` frontend builtin, constant-folded at parse time
//! from the interned IR struct layout (`StructFieldDef.byte_offset`).
//! Contract: null-base `&((T*)0)->m` tricks are NOT used (VM FieldPtr keeps
//! null null); the fold must match the VM/native layout byte-for-byte.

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
            "utiny-c11-offsetof-{tag}-{}-{}",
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
fn p_g2_offsetof_folds_to_layout_offset() {
    let code = r#"
#include <stddef.h>
struct S { char c; int i; long arr[2]; char tail; };
int main(void) {
    size_t oc = offsetof(struct S, c);
    size_t oi = offsetof(struct S, i);
    size_t oa = offsetof(struct S, arr);
    size_t ot = offsetof(struct S, tail);
    if (oc != 0UL) return 1;        /* first member sits at 0 */
    if (oi != 4UL) return 2;        /* int after char on LP64 layout */
    if (oa != 8UL) return 3;        /* long array at 8-byte alignment */
    if (ot != 24UL) return 4;       /* tail after 16 bytes of array */
    if (sizeof(size_t) != sizeof(oc)) return 5;
    return 0;
}
"#;
    let rc = build_and_run_main("p_g2_offsetof", code);
    assert_eq!(rc, 0, "offsetof layout check failed at step {rc}");
}
