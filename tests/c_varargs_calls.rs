//! W12-A: the call side of C variadic functions (ABI-CC-07; the user ruled
//! on 2026-12-19 that variadic calls and definitions are supported).
//!
//! The declared fixed parameters type the leading arguments of a variadic
//! call; every argument past them is a variadic tail operand that receives
//! the C11 6.5.2.2p7 default argument promotions and travels behind the
//! fixed parameters (`CallDirectVariadic` / `CallExternVariadic` /
//! `CallIndirectVariadic`). An aggregate tail argument has no variadic ABI
//! here and is rejected before anything is lowered. Definitions that consume
//! the tail stay rejected (`tests/abi_cc07_varargs.rs`).

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use utiny_compiler::ir::v2::artifact::ArtifactV2;
use utiny_compiler::{CheckOutcome, Diagnostic, ProjectInput};
use utiny_ir::v2::types::{FloatWidth, IntWidth, TypeId, TypeKind, TypeTable};
use utiny_ir::v2::{InstructionV2, ProgramIrV2};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str, source: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let root = std::env::temp_dir().join(format!(
            "utiny-varargs-calls-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&root).expect("create temp dir");
        fs::write(root.join("main.c"), source).expect("write main.c");
        fs::write(
            root.join("project.json"),
            "{\"language_profile\":\"c11/0.3\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"]}",
        )
        .expect("write project.json");
        Self(root)
    }

    fn input(&self) -> ProjectInput {
        ProjectInput::from_manifest_file(self.0.join("project.json"))
            .expect("project manifest must load")
    }

    fn check(&self) -> CheckOutcome {
        utiny_compiler::Session::new().check(&self.input())
    }

    /// The verified IR of a project that must build.
    fn ir(&self) -> ProgramIrV2 {
        let out = self.0.join("app.utir");
        utiny_driver::Session::new()
            .build_project_artifact(&self.input(), &out)
            .unwrap_or_else(|err| panic!("the project must build: {err:?}"));
        let bytes = fs::read(&out).expect("read the artifact");
        let artifact = ArtifactV2::decode_and_verify(&bytes).expect("the artifact verifies");
        artifact.verified().program().clone()
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn codes(out: &CheckOutcome) -> Vec<&str> {
    out.diagnostics.iter().map(|d| d.code.as_str()).collect()
}

fn require<'a>(out: &'a CheckOutcome, code: &str) -> &'a Diagnostic {
    out.diagnostics
        .iter()
        .find(|d| d.code == code)
        .unwrap_or_else(|| panic!("expected {code}, got: {:#?}", out.diagnostics))
}

/// The instructions of `main`'s entry block.
fn main_insts(program: &ProgramIrV2) -> &[InstructionV2] {
    let main = program
        .functions
        .iter()
        .find(|f| f.name == "main")
        .expect("the program has a main");
    &main.blocks[main.entry].instructions
}

/// The short name of a scalar IR type (`i8`, `i16`, `f32`, ...).
fn shape(table: &TypeTable, ty: TypeId) -> Option<&'static str> {
    match table.get(ty)? {
        TypeKind::Int {
            width: IntWidth::I8,
            ..
        } => Some("i8"),
        TypeKind::Int {
            width: IntWidth::I16,
            ..
        } => Some("i16"),
        TypeKind::Int {
            width: IntWidth::I32,
            ..
        } => Some("i32"),
        TypeKind::Int {
            width: IntWidth::I64,
            ..
        } => Some("i64"),
        TypeKind::Float {
            width: FloatWidth::F32,
        } => Some("f32"),
        TypeKind::Float {
            width: FloatWidth::F64,
        } => Some("f64"),
        _ => None,
    }
}

/// The `(from, to)` scalar shapes of one conversion (`("i8", "i32")`).
type ScalarCast = (&'static str, &'static str);

/// The kind and tail length of the variadic call (`("direct", 2)`).
type VariadicCall = Option<(&'static str, u32)>;

/// The `(from, to)` scalar shapes of every conversion in `main`, and the
/// kind and tail length of its variadic call (`direct`, `extern`,
/// `indirect`).
fn conversions_and_tail(program: &ProgramIrV2) -> (Vec<ScalarCast>, VariadicCall) {
    let table = &program.type_table;
    let mut casts = Vec::new();
    let mut call = None;
    for inst in main_insts(program) {
        match inst {
            InstructionV2::CastAt { from, to, .. } => {
                if let (Some(f), Some(t)) = (shape(table, *from), shape(table, *to)) {
                    casts.push((f, t));
                }
            }
            InstructionV2::CallExternVariadic { tail: n, .. } => call = Some(("extern", *n)),
            InstructionV2::CallDirectVariadic { tail: n, .. } => call = Some(("direct", *n)),
            InstructionV2::CallIndirectVariadic { tail: n, .. } => call = Some(("indirect", *n)),
            _ => {}
        }
    }
    (casts, call)
}

const CONSUME: &str = "extern int consume(const char *fmt, ...);\n";
const PAIR: &str = "struct Pair { int a; int b; };\n";

/// The variadic import followed by a `main` body.
fn src(body: &str) -> String {
    format!("{CONSUME}{body}")
}

/// A struct, the variadic import and a `main` body.
fn pair_src(body: &str) -> String {
    format!("{PAIR}{CONSUME}{body}")
}

/// va_01: a variadic import called with a tail checks cleanly.
#[test]
fn variadic_import_call_with_a_tail_checks() {
    let out = TempProject::new(
        "01",
        &src("int main(void) { consume(\"a\", 1, 2L); return 0; }\n"),
    )
    .check();
    assert!(out.ok, "a variadic call must check: {:#?}", out.diagnostics);
    assert!(!codes(&out).contains(&"E-ABI-VARARGS-UNSUPPORTED"));
}

/// A definition that never touches its tail stays legal (kernel fallback
/// stubs) and is called directly with one.
#[test]
fn variadic_call_of_a_tu_definition_binds_directly() {
    let p = TempProject::new(
        "direct",
        "int consume(int n, ...) { return n; }\nint main(void) { return consume(1, 2, 3.0); }\n",
    );
    let out = p.check();
    assert!(out.ok, "{:#?}", out.diagnostics);
    let (_, call) = conversions_and_tail(&p.ir());
    assert_eq!(
        call,
        Some(("direct", 2)),
        "2 and 3.0 follow the fixed parameter of a direct call"
    );
}

/// va_05: C11 6.5.2.2p7 — `char` and `short` promote to `int`, `float`
/// becomes `double`, and the promoted types are what reaches the call.
/// (The callee is defined in the TU: a whole-program artifact links every
/// import, so an undefined extern could not be built here; the extern tail
/// call is `variadic_import_call_with_a_tail_checks` above.)
#[test]
fn default_argument_promotions_reach_the_tail_operands() {
    let p = TempProject::new(
        "05",
        &format!(
            "{CONSUME}int consume(const char *fmt, ...) {{ return 0; }}\n\
             int main(void) {{\n\
             \x20   char c = 'a';\n\
             \x20   short sh = 2;\n\
             \x20   float fl = 3.5f;\n\
             \x20   consume(\"csf\", c, sh, fl);\n\
             \x20   return 0;\n\
             }}\n"
        ),
    );
    let out = p.check();
    assert!(out.ok, "{:#?}", out.diagnostics);
    let (casts, call) = conversions_and_tail(&p.ir());
    assert_eq!(
        call,
        Some(("direct", 3)),
        "char, short and float make three tail operands of the call"
    );
    assert!(
        casts.contains(&("i8", "i32")),
        "char promotes to int: {casts:?}"
    );
    assert!(
        casts.contains(&("i16", "i32")),
        "short promotes to int: {casts:?}"
    );
    assert!(
        casts.contains(&("f32", "f64")),
        "float becomes double: {casts:?}"
    );
}

/// va_06: a struct has no variadic ABI here. It is rejected with a
/// diagnostic that names the function, the argument and the type, before
/// anything is lowered (no verifier diagnostic), while its address passes.
#[test]
fn aggregate_tail_argument_is_rejected_before_lowering() {
    let p = TempProject::new(
        "06",
        &pair_src(
            "int main(void) {\n\
             \x20   struct Pair p = {1, 2};\n\
             \x20   consume(\"p\", p);\n\
             \x20   return 0;\n\
             }\n",
        ),
    );
    let out = p.check();
    assert!(!out.ok);
    let d = require(&out, "E-ABI-VARARGS-UNSUPPORTED");
    assert!(
        d.message.contains("'consume'") && d.message.contains("argument 2"),
        "the diagnostic names the call and the argument: {}",
        d.message
    );
    assert!(
        d.message.contains("struct Pair"),
        "the diagnostic names the type: {}",
        d.message
    );
    assert!(
        !codes(&out).contains(&"E-IR-TYPE") && !codes(&out).contains(&"E-IR-SHAPE"),
        "no verifier diagnostic may appear: {:?}",
        codes(&out)
    );

    let ok = TempProject::new(
        "06p",
        &pair_src(
            "int main(void) {\n\
             \x20   struct Pair p = {1, 2};\n\
             \x20   consume(\"p\", &p);\n\
             \x20   return 0;\n\
             }\n",
        ),
    )
    .check();
    assert!(
        ok.ok,
        "the address of the struct is a scalar tail operand: {:#?}",
        ok.diagnostics
    );
}

/// A variadic call still needs every fixed parameter.
#[test]
fn too_few_arguments_for_a_variadic_call_is_an_arity_error() {
    let out = TempProject::new("few", &src("int main(void) { consume(); return 0; }\n")).check();
    assert!(!out.ok);
    require(&out, "E-C11-CALL-TYPE");
    assert!(!codes(&out).contains(&"E-ABI-VARARGS-UNSUPPORTED"));
}

/// va_02c: a call through a variadic function pointer checks. (Taking the
/// address of an undefined extern in a static initializer is a link-time
/// question of its own, so this case stops at `check`; the IR shape is
/// covered below with a TU definition.)
#[test]
fn variadic_function_pointer_call_checks() {
    let p = TempProject::new(
        "02c",
        "extern int _printk(const char *fmt, ...);\n\
         int (*gp)(const char *, ...) = _printk;\n\
         int main(void) { gp(\"x\", 1); return 0; }\n",
    );
    let out = p.check();
    assert!(out.ok, "{:#?}", out.diagnostics);
    assert!(!codes(&out).contains(&"E-ABI-VARARGS-UNSUPPORTED"));
}

/// The same shape with the pointed-to function defined in the TU, and a
/// `float` in the tail.
#[test]
fn variadic_function_pointer_to_a_tu_definition_checks() {
    let p = TempProject::new(
        "02d",
        "int local_printk(const char *fmt, ...) { return 0; }\n\
         int main(void) {\n\
         \x20   int (*gp)(const char *, ...) = local_printk;\n\
         \x20   float fl = 2.5f;\n\
         \x20   return gp(\"x\", 1, fl);\n\
         }\n",
    );
    let out = p.check();
    assert!(out.ok, "{:#?}", out.diagnostics);
    let (casts, call) = conversions_and_tail(&p.ir());
    assert_eq!(
        call,
        Some(("indirect", 2)),
        "1 and fl follow the fixed parameter"
    );
    assert!(
        casts.contains(&("f32", "f64")),
        "float becomes double: {casts:?}"
    );
}

/// A function pointer without `...` keeps rejecting extra arguments.
#[test]
fn fixed_arity_function_pointer_still_rejects_extra_arguments() {
    let out = TempProject::new(
        "fixed",
        "int f(int a) { return a; }\n\
         int main(void) {\n\
         \x20   int (*gp)(int) = f;\n\
         \x20   return gp(1, 2);\n\
         }\n",
    )
    .check();
    assert!(!out.ok);
    require(&out, "E-C11-CALL-TYPE");
}
