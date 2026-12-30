//! Wave 7 Track 7C (`TEST-V2-W7-COV-PY`, `TEST-V2-W7-COV-C-GINIT`):
//! targeted semantic & error-path coverage for Python float floor-div/mod
//! (`func_emit.rs`) and C11 global address/constant initializer lowering
//! (`global_init.rs`).

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use utiny_compiler::{ProjectInput, Session};

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(1);
        let dir = std::env::temp_dir().join(format!(
            "utiny-w7c-cov-{tag}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }

    fn write(&self, rel: &str, contents: &str) -> PathBuf {
        let p = self.0.join(rel);
        if let Some(par) = p.parent() {
            fs::create_dir_all(par).expect("create parent dir");
        }
        fs::write(&p, contents).expect("write file");
        p
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn test_v2_w7_cov_py_float_floordiv_mod_and_errors() {
    let ok = TempDir::new("py-fdiv-ok");
    ok.write(
        "main.py",
        r#"def fops(a: float, b: float) -> float:
    x: float = a // b
    y: float = a % b
    z: float = a // 2.0
    w: float = a % -3.0
    return (x + y) + (z + w)

print(fops(-7.5, 2.0))
"#,
    );
    let manifest = ok.write(
        "project.json",
        r#"{"language_profile":"python","target":"native","files":["main.py"]}"#,
    );
    let input = ProjectInput::from_manifest_file(manifest).expect("load py manifest");
    let chk = Session::new().check(&input);
    assert!(
        chk.ok,
        "python float // and % should check cleanly: {:?}",
        chk.diagnostics
    );
    let ll_out = ok.0.join("fops.ll");
    let req = utiny_driver::artifact_io::NativeBuildRequest {
        emit: utiny_backend_llvm::spi::EmitKind::LlvmIr,
        ..utiny_driver::artifact_io::NativeBuildRequest::default()
    };
    Session::new()
        .build_native_artifact(&input, &ll_out, &req)
        .expect("build python float // and % llvm-ir");
    let ir = fs::read_to_string(&ll_out).expect("read fops.ll");
    assert!(
        ir.contains("frem double") && ir.contains("fdiv double"),
        "expected frem/fdiv double in emitted LLVM IR:\n{ir}"
    );

    let bad = TempDir::new("py-fdiv-bad");
    bad.write(
        "main.py",
        "def bad_op(a: float, b: float) -> float:\n    return a ^ b\nprint(bad_op(1.5, 2.5))\n",
    );
    let bad_manifest = bad.write(
        "project.json",
        r#"{"language_profile":"python","target":"native","files":["main.py"]}"#,
    );
    let bad_input = ProjectInput::from_manifest_file(bad_manifest).expect("load bad py manifest");
    let bad_ll = bad.0.join("bad.ll");
    let bad_res = Session::new().build_native_artifact(&bad_input, &bad_ll, &req);
    let bad_err = bad_res.expect_err("float bitwise xor must fail native build");
    assert!(
        bad_err
            .diagnostics
            .iter()
            .any(|d| d.code == "E-PY-AOT-UNSUPPORTED"),
        "expected E-PY-AOT-UNSUPPORTED, got {:?}",
        bad_err.diagnostics
    );
}

#[test]
fn test_v2_w7_cov_c_global_init_addr_and_errors() {
    let ok = TempDir::new("c-ginit-ok");
    ok.write(
        "main.c",
        r#"struct Inner { int a; int b; };
struct Outer { struct Inner in; int arr[4]; };

struct Outer g_out = { { 1, 2 }, { 10, 20, 30, 40 } };
int *p_elem1 = &g_out.arr[2];
int *p_elem2 = &3[g_out.arr];
int *p_field = &g_out.in.b;
struct Inner *p_comp = &(struct Inner){ 5, 6 };
int *p_comp_field = &((struct Inner){ 7, 8 }).b;
int *p_ptr_mem = &(&g_out)->arr[1];
int g_vals[2] = { 11, 22 };
int *p_deref = &*(g_vals + 1);

int main(void) {
    return *p_elem1 + *p_elem2 + *p_field + p_comp->a + *p_comp_field + *p_ptr_mem + *p_deref;
}
"#,
    );
    let manifest = ok.write(
        "project.json",
        r#"{"language_profile":"c11/0.3","target":"native","std":"gnu11","files":["main.c"],"stdlib":true}"#,
    );
    let input = ProjectInput::from_manifest_file(manifest).expect("load c manifest");
    let chk = Session::new().check(&input);
    assert!(
        chk.ok,
        "valid C global address initializers should check cleanly: {:?}",
        chk.diagnostics
    );

    // Non-constant subscript in global initializer must fail cleanly.
    let bad = TempDir::new("c-ginit-bad");
    bad.write(
        "main.c",
        "int arr[4] = {1,2,3,4};\nint idx = 1;\nint *p = &arr[idx];\nint main(void) { return *p; }\n",
    );
    let bad_manifest = bad.write(
        "project.json",
        r#"{"language_profile":"c11/0.3","target":"native","std":"gnu11","files":["main.c"],"stdlib":true}"#,
    );
    let bad_input = ProjectInput::from_manifest_file(bad_manifest).expect("load bad c manifest");
    let bad_chk = Session::new().check(&bad_input);
    assert!(
        !bad_chk.ok,
        "non-constant subscript in global initializer must fail"
    );
    assert!(
        bad_chk.diagnostics.iter().any(|d| d.code == "E-C-INIT"),
        "expected E-C-INIT, got {:?}",
        bad_chk.diagnostics
    );
}
