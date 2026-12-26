//! G-A4 契约：常量表达式中的 sizeof(表达式)（标识符形式），C11 6.5.3.4。
//! 红态：前端 const 解析器的 sizeof 仅支持类型形式 sizeof(TYPE)，
//! 对 `sizeof(arr)`（局部数组表达式）报 "expected C11 type specifier"。
//! 绿态：sizeof(IDENT) 解析到局部声明的类型并折叠为字节数，
//! `_Static_assert(sizeof(arr) == 16)` 与 `sizeof(arr) / 8` 均按布局值求值。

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
            "utiny-c11-sizeof-expr-{tag}-{}-{}",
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
fn p_g4_sizeof_expr_in_static_assert_folds_to_layout_size() {
    let value = build_and_run_main(
        "sizeof-expr-static-assert",
        r#"int main(void) {
    long arr[2];
    _Static_assert(sizeof(arr) == 16, "array size");
    return sizeof(arr) == 16 ? 7 : 1;
}
"#,
    );
    assert_eq!(value, 7, "sizeof(arr) must fold to 16 (LP64)");
}

#[test]
fn p_g4_sizeof_expr_in_const_array_bound_folds() {
    let value = build_and_run_main(
        "sizeof-expr-array-bound",
        r#"int main(void) {
    long acc[8];
    long shadow[sizeof(acc) / 8];
    shadow[7] = 42;
    return (int)shadow[7];
}
"#,
    );
    assert_eq!(value, 42, "array bound sizeof(acc)/8 must fold to 8");
}
