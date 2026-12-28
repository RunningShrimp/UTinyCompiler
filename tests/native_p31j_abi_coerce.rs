//! P3.1j: utiny.abi.v1 register-class coercion for small aggregates at the
//! native boundary (SPEC-ABI-001 ABI-CC-03).
//!
//! clang 21.0.0 passes an integer-class aggregate of at most 16 bytes in
//! registers: AAPCS64 uses i64 for arguments and i8/i16/i24/i32/i64 or
//! [2 x i64] for results; SysV splits the shape by eightbyte. Passing the
//! LLVM aggregate unchanged puts mixed fields in the wrong registers, which
//! this test catches by linking a clang-built provider and running it.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

use utiny_backend_llvm::spi::EmitKind;
use utiny_driver::Session;
use utiny_driver::artifact_io::NativeBuildRequest;
use utiny_driver::workspace::ProjectInput;

static COUNTER: AtomicUsize = AtomicUsize::new(0);

struct TempProject {
    root: PathBuf,
}

impl TempProject {
    fn new(tag: &str) -> Self {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let root =
            std::env::temp_dir().join(format!("utiny-p31j-{tag}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("create temp project");
        Self { root }
    }

    fn write(&self, rel: &str, contents: &str) {
        let path = self.root.join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("create parent");
        }
        std::fs::write(path, contents).expect("write fixture");
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.root.join(rel)
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

const MANIFEST: &str =
    r#"{"language_profile":"c11/0.3","target":"native","files":["main.c"],"stdlib":true}"#;

const PROVIDER: &str = r#"struct A1 { char a; };
struct A2 { short a; };
struct A3 { char a; char b; char c; };
struct A4 { int a; };
struct A5 { int a; char b; };
struct A8 { int a; int b; };
struct A9 { long a; char b; };
struct A12 { int a; int b; int c; };
struct A16 { long a; long b; };
struct M16 { long a; int b; int c; };
struct N16 { int x; int y; long z; };

struct A1 utiny_ext_a1(struct A1 v) { v.a = (char)(v.a + 1); return v; }
struct A2 utiny_ext_a2(struct A2 v) { v.a = (short)(v.a + 2); return v; }
struct A3 utiny_ext_a3(struct A3 v) { v.a = (char)(v.a + 1); v.b = (char)(v.b + 2); v.c = (char)(v.c + 3); return v; }
struct A4 utiny_ext_a4(struct A4 v) { v.a = v.a + 1; return v; }
struct A5 utiny_ext_a5(struct A5 v) { v.a = v.a + 1; v.b = (char)(v.b + 2); return v; }
struct A8 utiny_ext_a8(struct A8 v) { v.a = v.a + 1; v.b = v.b + 2; return v; }
struct A9 utiny_ext_a9(struct A9 v) { v.a = v.a + 1; v.b = (char)(v.b + 2); return v; }
struct A12 utiny_ext_a12(struct A12 v) { v.a = v.a + 1; v.b = v.b + 2; v.c = v.c + 3; return v; }
struct A16 utiny_ext_a16(struct A16 v) { v.a = v.a + 1; v.b = v.b + 2; return v; }
struct M16 utiny_ext_m16(struct M16 v) { v.a = v.a + 1; v.b = v.b + 2; v.c = v.c + 3; return v; }
struct N16 utiny_ext_n16(struct N16 v) { v.x = v.x + 1; v.y = v.y + 2; v.z = v.z + 3; return v; }
"#;

const CONSUMER: &str = r#"struct A1 { char a; };
struct A2 { short a; };
struct A3 { char a; char b; char c; };
struct A4 { int a; };
struct A5 { int a; char b; };
struct A8 { int a; int b; };
struct A9 { long a; char b; };
struct A12 { int a; int b; int c; };
struct A16 { long a; long b; };
struct M16 { long a; int b; int c; };
struct N16 { int x; int y; long z; };

extern struct A1 utiny_ext_a1(struct A1 v);
extern struct A2 utiny_ext_a2(struct A2 v);
extern struct A3 utiny_ext_a3(struct A3 v);
extern struct A4 utiny_ext_a4(struct A4 v);
extern struct A5 utiny_ext_a5(struct A5 v);
extern struct A8 utiny_ext_a8(struct A8 v);
extern struct A9 utiny_ext_a9(struct A9 v);
extern struct A12 utiny_ext_a12(struct A12 v);
extern struct A16 utiny_ext_a16(struct A16 v);
extern struct M16 utiny_ext_m16(struct M16 v);
extern struct N16 utiny_ext_n16(struct N16 v);

int main(void) {
    struct A1 a1 = {10};
    struct A1 r1 = utiny_ext_a1(a1);
    if (r1.a != 11) return 51;

    struct A2 a2 = {300};
    struct A2 r2 = utiny_ext_a2(a2);
    if (r2.a != 302) return 52;

    struct A3 a3 = {1, 2, 3};
    struct A3 r3 = utiny_ext_a3(a3);
    if (r3.a != 2) return 53;
    if (r3.b != 4) return 54;
    if (r3.c != 6) return 55;

    struct A4 a4 = {41};
    struct A4 r4 = utiny_ext_a4(a4);
    if (r4.a != 42) return 56;

    struct A5 a5 = {7, 8};
    struct A5 r5 = utiny_ext_a5(a5);
    if (r5.a != 8) return 57;
    if (r5.b != 10) return 58;

    struct A8 a8 = {1, 2};
    struct A8 r8 = utiny_ext_a8(a8);
    if (r8.a != 2) return 59;
    if (r8.b != 4) return 60;

    struct A9 a9 = {100, 5};
    struct A9 r9 = utiny_ext_a9(a9);
    if (r9.a != 101) return 61;
    if (r9.b != 7) return 62;

    struct A12 a12 = {10, 20, 30};
    struct A12 r12 = utiny_ext_a12(a12);
    if (r12.a != 11) return 63;
    if (r12.b != 22) return 64;
    if (r12.c != 33) return 65;

    struct A16 a16 = {1000, 2000};
    struct A16 r16 = utiny_ext_a16(a16);
    if (r16.a != 1001) return 66;
    if (r16.b != 2002) return 67;

    struct M16 m = {10, 20, 30};
    struct M16 rm = utiny_ext_m16(m);
    if (rm.a != 11) return 68;
    if (rm.b != 22) return 69;
    if (rm.c != 33) return 70;

    struct N16 n = {3, 4, 500};
    struct N16 rn = utiny_ext_n16(n);
    if (rn.x != 4) return 71;
    if (rn.y != 6) return 72;
    if (rn.z != 503) return 73;

    return 0;
}
"#;

fn compile_provider(project: &TempProject) -> PathBuf {
    let build = project.path("build");
    std::fs::create_dir_all(&build).expect("create build dir");
    let object = build.join("provider.o");
    let status = Command::new("clang")
        .arg("-c")
        .arg(project.path("provider.c"))
        .arg("-o")
        .arg(&object)
        .status()
        .expect("run clang");
    assert!(status.success(), "clang must compile provider.c");
    let archive = build.join("libprovider.a");
    let status = Command::new("ar")
        .arg("rcs")
        .arg(&archive)
        .arg(&object)
        .status()
        .expect("run ar");
    assert!(status.success(), "ar must archive provider.o");
    build
}

fn build_native(
    project: &TempProject,
    output: &Path,
    emit: EmitKind,
    triple: Option<&str>,
    link_dirs: Vec<PathBuf>,
    link_libs: Vec<String>,
) -> Result<(), utiny_driver::artifact_io::DiagnosticReport> {
    let session = Session::new();
    let input = ProjectInput::from_manifest_file(project.path("project.json"))
        .expect("manifest must parse");
    let request = NativeBuildRequest {
        emit,
        link_dirs,
        link_libs,
        target_triple: triple.map(str::to_owned),
        ..NativeBuildRequest::default()
    };
    session
        .build_native_artifact(&input, output, &request)
        .map(|_| ())
}

#[test]
fn test_p31j_01_host_interop_coerces_small_aggregates() {
    let project = TempProject::new("host");
    project.write("provider.c", PROVIDER);
    project.write("main.c", CONSUMER);
    project.write("project.json", MANIFEST);
    let build = compile_provider(&project);
    let exe = project.path("build/app");
    build_native(
        &project,
        &exe,
        EmitKind::Executable,
        None,
        vec![build],
        vec!["provider".to_owned()],
    )
    .expect("native build with a clang-built provider must succeed");
    let status = Command::new(&exe).status().expect("run interop app");
    assert_eq!(
        status.code(),
        Some(0),
        "the interop program returns the number of the first failing check"
    );
}

const DECLARE_CONSUMER: &str = r#"struct A1 { char a; };
struct A2 { short a; };
struct A3 { char a; char b; char c; };
struct A4 { int a; };
struct A5 { int a; char b; };
struct A8 { int a; int b; };
struct A9 { long a; char b; };
struct A12 { int a; int b; int c; };
struct A16 { long a; long b; };
struct M16 { long a; int b; int c; };

extern struct A1 utiny_ext_a1(struct A1 v);
extern struct A2 utiny_ext_a2(struct A2 v);
extern struct A3 utiny_ext_a3(struct A3 v);
extern struct A4 utiny_ext_a4(struct A4 v);
extern struct A5 utiny_ext_a5(struct A5 v);
extern struct A8 utiny_ext_a8(struct A8 v);
extern struct A9 utiny_ext_a9(struct A9 v);
extern struct A12 utiny_ext_a12(struct A12 v);
extern struct A16 utiny_ext_a16(struct A16 v);
extern struct M16 utiny_ext_m16(struct M16 v);

int main(void) {
    struct A1 a1; struct A2 a2; struct A3 a3; struct A4 a4; struct A5 a5;
    struct A8 a8; struct A9 a9; struct A12 a12; struct A16 a16; struct M16 m;
    utiny_ext_a1(a1); utiny_ext_a2(a2); utiny_ext_a3(a3); utiny_ext_a4(a4);
    utiny_ext_a5(a5); utiny_ext_a8(a8); utiny_ext_a9(a9); utiny_ext_a12(a12);
    utiny_ext_a16(a16); utiny_ext_m16(m);
    return 0;
}
"#;

#[test]
fn test_p31j_02_declarations_match_clang_register_classes() {
    let cases: [(&str, &[&str]); 2] = [
        (
            "x86_64-unknown-linux-gnu",
            &[
                "declare i8 @utiny_ext_a1(i8)",
                "declare i16 @utiny_ext_a2(i16)",
                "declare i24 @utiny_ext_a3(i24)",
                "declare i32 @utiny_ext_a4(i32)",
                "declare i64 @utiny_ext_a5(i64)",
                "declare i64 @utiny_ext_a8(i64)",
                "declare { i64, i8 } @utiny_ext_a9(i64, i8)",
                "declare { i64, i32 } @utiny_ext_a12(i64, i32)",
                "declare { i64, i64 } @utiny_ext_a16(i64, i64)",
                "declare { i64, i64 } @utiny_ext_m16(i64, i64)",
                "call { i64, i32 } @utiny_ext_a12(i64 ",
            ],
        ),
        (
            "aarch64-apple-darwin",
            &[
                "declare i8 @utiny_ext_a1(i64)",
                "declare i16 @utiny_ext_a2(i64)",
                "declare i24 @utiny_ext_a3(i64)",
                "declare i32 @utiny_ext_a4(i64)",
                "declare i64 @utiny_ext_a5(i64)",
                "declare i64 @utiny_ext_a8(i64)",
                "declare [2 x i64] @utiny_ext_a9([2 x i64])",
                "declare [2 x i64] @utiny_ext_a12([2 x i64])",
                "declare [2 x i64] @utiny_ext_a16([2 x i64])",
                "declare [2 x i64] @utiny_ext_m16([2 x i64])",
                "call [2 x i64] @utiny_ext_a12([2 x i64] ",
            ],
        ),
    ];
    for (triple, needles) in cases {
        let project = TempProject::new("declare");
        project.write("main.c", DECLARE_CONSUMER);
        project.write("project.json", MANIFEST);
        let ll = project.path("build/shapes.ll");
        std::fs::create_dir_all(project.path("build")).expect("create build dir");
        build_native(
            &project,
            &ll,
            EmitKind::LlvmIr,
            Some(triple),
            Vec::new(),
            Vec::new(),
        )
        .unwrap_or_else(|report| panic!("{triple}: llvm-ir emit failed: {report:?}"));
        let text = std::fs::read_to_string(&ll).expect("read emitted ir");
        for needle in needles {
            assert!(
                text.contains(needle),
                "{triple}: missing declaration or call: {needle}\n---\n{text}"
            );
        }
        assert!(
            !text.contains("declare %struct.A12 @utiny_ext_a12"),
            "{triple}: a register-sized aggregate must not cross the boundary as an LLVM aggregate"
        );
    }
}

const FLOAT_CONSUMER: &str = r#"struct F2 { float x; float y; };

extern struct F2 utiny_ext_f2(struct F2 v);

int main(void) {
    struct F2 v;
    v.x = 1.0f;
    v.y = 2.0f;
    utiny_ext_f2(v);
    return 0;
}
"#;

#[test]
fn test_p31j_03_float_aggregates_match_clang_register_classes() {
    for (triple, expected_decl) in [
        (
            "x86_64-unknown-linux-gnu",
            "declare <2 x float> @utiny_ext_f2(<2 x float>)",
        ),
        (
            "aarch64-apple-darwin",
            "declare [2 x float] @utiny_ext_f2([2 x float])",
        ),
    ] {
        let project = TempProject::new("float");
        project.write("main.c", FLOAT_CONSUMER);
        project.write("project.json", MANIFEST);
        let ll = project.path("build/float.ll");
        std::fs::create_dir_all(project.path("build")).expect("create build dir");
        build_native(
            &project,
            &ll,
            EmitKind::LlvmIr,
            Some(triple),
            Vec::new(),
            Vec::new(),
        )
        .unwrap_or_else(|report| panic!("{triple}: float aggregate emit failed: {report:?}"));
        let text = std::fs::read_to_string(&ll).expect("read emitted ir");
        assert!(
            text.contains(expected_decl),
            "{triple}: missing expected declaration `{expected_decl}`\n---\n{text}"
        );
    }
}
