//! r18-c97: fix-forward for the r18-c96 independent review blockers B1
//! (Module obj silently dropped prefix-form init-named functions), B2 (member
//! declarators were rejected by the reserved-name check) and B3 (WholeProgram
//! channels disagreed on `__m0___utiny_globals_init`).
//!
//! D1: the IR module verifier enforces the invariant "a function with a
//! reserved synthetic globals-initializer name is exactly an entry in
//! `init_functions` with an empty signature"; D2: LIR selects the module/linked
//! predicate by emission mode; D3: member namespaces skip the frontend
//! reserved-name check; D4: the C frontend rejects both unlinked and linker
//! prefix forms.
//!
//! Test IDs: C97-B1-01.., C97-B2-01.., C97-B3-01.., C97-G06B-01, C97-SMOKE-01...

mod common;

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use utiny_compiler::ir::v2::vm::{RunLimitsV2, VmValue, execute_v2_with_output};
use utiny_compiler::{CompiledProgram, ProjectInput, Session};

use common::lir_testkit::TempProject;
use common::native_testkit::{
    C11_BACKEND, LLVM_IR_BACKEND, expect_run, is_native_object, native_for,
};

const RESERVED_NOTE: &str = "reserved by the implementation (synthetic globals initializer)";
const INVARIANT_PHRASE: &str = "reserved synthetic globals initializer name";
const USER_NOTE: &str = "user code may not define it";

fn manifest(stdlib: bool) -> String {
    format!(
        "{{\"language_profile\":\"c11/0.3\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":{stdlib}}}"
    )
}

fn module_manifest(extra: &str) -> String {
    format!(
        "{{\"language_profile\":\"c11/0.3\",\"target\":\"utiny-vm64-v2\",\"modules\":[{extra}]}}"
    )
}

fn project(tag: &str, src: &str) -> TempProject {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    p.write("project.json", &manifest(false));
    p
}

fn utiny_bin() -> &'static Path {
    static BIN: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    BIN.get_or_init(|| {
        if let Some(p) = option_env!("CARGO_BIN_EXE_utiny") {
            return PathBuf::from(p);
        }
        let exe = std::env::current_exe().expect("current_exe");
        let profile_dir = exe
            .parent()
            .and_then(Path::parent)
            .expect("target profile dir");
        let bin_name = if cfg!(windows) { "utiny.exe" } else { "utiny" };
        profile_dir.join(bin_name)
    })
}

fn run_cli(cwd: &Path, args: &[&str]) -> Output {
    Command::new(utiny_bin())
        .current_dir(cwd)
        .args(args)
        .output()
        .expect("spawn utiny")
}

fn combined(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

fn assert_no_native_artifact(dir: &Path, tag: &str) {
    fn walk(dir: &Path, tag: &str) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, tag);
                continue;
            }
            let Ok(bytes) = std::fs::read(&path) else {
                continue;
            };
            assert!(
                !is_native_object(&bytes),
                "{tag}: refused build left native artifact {}",
                path.display()
            );
        }
    }
    walk(dir, tag);
}

fn assert_has_reserved_reason(tag: &str, text: &str) {
    assert!(
        text.contains(INVARIANT_PHRASE) && text.contains(USER_NOTE),
        "{tag}: expected reserved-name invariant diagnostic, got: {text}"
    );
}

fn clang_two_file_exit(tag: &str, tu: &str, driver: &str) -> i32 {
    let p = TempProject::new(tag);
    p.write("tu.c", tu);
    p.write("driver.c", driver);
    let out = Command::new("clang")
        .current_dir(p.path())
        .args([
            "-std=c11",
            "-O0",
            "-w",
            "-o",
            "clang-ref",
            "tu.c",
            "driver.c",
            "-lm",
        ])
        .output()
        .expect("spawn clang");
    assert!(
        out.status.success(),
        "{tag}: clang two-file build failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let run = Command::new(p.path().join("clang-ref"))
        .current_dir(p.path())
        .output()
        .expect("run clang binary");
    run.status.code().unwrap_or(-1)
}

fn expect_check_rejected(tag: &str, p: &TempProject) {
    let out = run_cli(
        p.path(),
        &[
            "check",
            "--manifest",
            "project.json",
            "--full",
            "--error-format",
            "short",
        ],
    );
    let text = combined(&out);
    assert!(!out.status.success(), "{tag}: check succeeded: {text}");
    assert_has_reserved_reason(&format!("{tag}-check"), &text);
}

/// Entry-less unlinked module path: the `--emit obj` object form and the
/// pure-text `--emit c11` / `--emit llvm-ir` forms all run module verification
/// and must refuse the reserved name without publishing any output.
fn expect_module_obj_rejected(tag: &str, tu: &str, backend: &str) {
    let p = TempProject::new(&format!("{tag}-obj-{}", backend.replace('-', "_")));
    p.write("tu.c", tu);
    p.write(
        "project.json",
        &module_manifest("{\"id\":\"tu.c\",\"files\":[\"tu.c\"]}"),
    );
    let emits: [(&str, &str); 2] = if backend == C11_BACKEND {
        [("obj", "o"), ("c11", "c")]
    } else {
        [("obj", "o"), ("llvm-ir", "ll")]
    };
    for (emit, ext) in emits {
        let out_name = format!(
            "tu-{}-{}.{}",
            backend.replace('-', "_"),
            emit.replace('-', "_"),
            ext
        );
        let cache_dir = format!(
            "cache-{}-{}",
            backend.replace('-', "_"),
            emit.replace('-', "_")
        );
        let mut args: Vec<&str> = vec![
            "build",
            "--manifest",
            "project.json",
            "--cache-dir",
            &cache_dir,
            "--target",
            "native",
            "--target-triple",
            "x86_64-unknown-linux-gnu",
            "--backend",
            backend,
            "--emit",
            emit,
            "--safety-checks",
            "off",
        ];
        if emit == "obj" {
            args.extend(["--cc-arg", "-O0"]);
        }
        args.extend(["--out", &out_name, "--error-format", "short"]);
        let out = run_cli(p.path(), &args);
        let text = combined(&out);
        assert!(
            !out.status.success(),
            "{tag}/{backend}/{emit}: unlinked module build succeeded: {text}"
        );
        assert!(
            text.contains("E-C11-DECLARATION") || text.contains("E-MOD-FORMAT"),
            "{tag}/{backend}/{emit}: expected reserved-name rejection, got: {text}"
        );
        assert!(
            text.contains(RESERVED_NOTE)
                || (text.contains(INVARIANT_PHRASE) && text.contains(USER_NOTE)),
            "{tag}/{backend}/{emit}: diagnostic missing reserved reason: {text}"
        );
        assert!(
            !p.path().join(&out_name).exists(),
            "{tag}/{backend}/{emit}: refused unlinked module build published {out_name}"
        );
    }
    assert_no_native_artifact(p.path(), &format!("{tag}-{backend}"));
}

fn expect_modules_vm_rejected(tag: &str, tu: &str, driver: &str) {
    let p = TempProject::new(&format!("{tag}-modules-vm"));
    p.write("tu.c", tu);
    p.write("driver.c", driver);
    p.write(
        "project.json",
        &module_manifest(
            "{\"id\":\"tu.c\",\"files\":[\"tu.c\"]},{\"id\":\"driver.c\",\"files\":[\"driver.c\"]}",
        ),
    );
    let out = run_cli(
        p.path(),
        &[
            "build",
            "--manifest",
            "project.json",
            "--out",
            "vm.utir",
            "--cache-dir",
            "cache",
            "--error-format",
            "short",
        ],
    );
    let text = combined(&out);
    assert!(
        !out.status.success(),
        "{tag}: modules VM build succeeded: {text}"
    );
    assert!(
        text.contains("E-C11-DECLARATION") || text.contains("E-MOD-FORMAT"),
        "{tag}: VM expected reserved rejection, got: {text}"
    );
    assert!(
        text.contains(RESERVED_NOTE)
            || (text.contains(INVARIANT_PHRASE) && text.contains(USER_NOTE)),
        "{tag}: VM missing reserved reason: {text}"
    );
    assert!(
        !p.path().join("vm.utir").exists(),
        "{tag}: VM published utir"
    );
    assert_no_native_artifact(p.path(), &format!("{tag}-vm"));
}

fn expect_modules_native_rejected(tag: &str, tu: &str, driver: &str) {
    let p = TempProject::new(&format!("{tag}-modules-native"));
    p.write("tu.c", tu);
    p.write("driver.c", driver);
    p.write(
        "project.json",
        &module_manifest(
            "{\"id\":\"tu.c\",\"files\":[\"tu.c\"]},{\"id\":\"driver.c\",\"files\":[\"driver.c\"]}",
        ),
    );
    for backend in [C11_BACKEND, LLVM_IR_BACKEND] {
        let out_name = format!("app-{}.bin", backend.replace('-', "_"));
        let out = run_cli(
            p.path(),
            &[
                "build",
                "--manifest",
                "project.json",
                "--target",
                "native",
                "--target-triple",
                "x86_64-unknown-linux-gnu",
                "--backend",
                backend,
                "--emit",
                "exe",
                "--safety-checks",
                "on",
                "--out",
                &out_name,
                "--cache-dir",
                &format!("cache-{}", backend.replace('-', "_")),
                "--error-format",
                "short",
            ],
        );
        let text = combined(&out);
        assert!(
            !out.status.success(),
            "{tag}/{backend}: modules native build succeeded: {text}"
        );
        assert!(
            text.contains("E-C11-DECLARATION") || text.contains("E-MOD-FORMAT"),
            "{tag}/{backend}: expected reserved rejection, got: {text}"
        );
        assert!(
            text.contains(RESERVED_NOTE)
                || (text.contains(INVARIANT_PHRASE) && text.contains(USER_NOTE)),
            "{tag}/{backend}: missing reserved reason: {text}"
        );
        assert!(
            !p.path().join(&out_name).exists(),
            "{tag}/{backend}: published exe"
        );
    }
    assert_no_native_artifact(p.path(), &format!("{tag}-native"));
}

const B1_NAMES: [(&str, &str); 7] = [
    ("m2-exact", "__m2___utiny_globals_init"),
    ("m0-exact", "__m0___utiny_globals_init"),
    ("m2-1", "__m2___utiny_globals_init_1"),
    ("m0-1", "__m0___utiny_globals_init_1"),
    ("m02-exact", "__m02___utiny_globals_init"),
    ("m123-1", "__m123___utiny_globals_init_1"),
    ("m2-long", "__m2___utiny_globals_init_9"),
];

/// C97-B1-01..07: both Module obj reproductions and all prefix variants are
/// rejected by VM, c11-emit and llvm-ir, with no object/executable/utir
/// artifact anywhere; clang keeps the ordinary semantics (120 / 9).
#[test]
fn c97_b1_prefix_init_names_rejected_module_and_whole_program() {
    for (tag, name) in B1_NAMES {
        let tu_body = format!(
            "static const char *p = \"abc\";\nvoid {name}(void) {{ p = \"xyz\"; }}\nint get(void) {{ {name}(); return (unsigned char)p[0]; }}\n"
        );
        let driver = "extern int get(void);\nint main(void) { return get(); }\n";
        assert_eq!(
            clang_two_file_exit(&format!("b1-body-{tag}-clang"), &tu_body, driver),
            120,
            "{tag}: clang baseline body"
        );
        expect_module_obj_rejected(&format!("b1-body-{tag}"), &tu_body, C11_BACKEND);
        expect_module_obj_rejected(&format!("b1-body-{tag}"), &tu_body, LLVM_IR_BACKEND);
        expect_modules_vm_rejected(&format!("b1-body-{tag}"), &tu_body, driver);
        expect_modules_native_rejected(&format!("b1-body-{tag}"), &tu_body, driver);
    }
    for (tag, name) in [
        ("m2-exact", "__m2___utiny_globals_init"),
        ("m0-exact", "__m0___utiny_globals_init"),
        ("m2-1", "__m2___utiny_globals_init_1"),
        ("m0-1", "__m0___utiny_globals_init_1"),
        ("m02-exact", "__m02___utiny_globals_init"),
        ("m123-1", "__m123___utiny_globals_init_1"),
        ("m2-long", "__m2___utiny_globals_init_9"),
    ] {
        let tu_call = format!(
            "static int counter;\nvoid {name}(void) {{ counter = 9; }}\nint run(void) {{ {name}(); return counter; }}\n"
        );
        let driver = "extern int run(void);\nint main(void) { return run(); }\n";
        assert_eq!(
            clang_two_file_exit(&format!("b1-call-{tag}-clang"), &tu_call, driver),
            9,
            "{tag}: clang baseline call"
        );
        expect_module_obj_rejected(&format!("b1-call-{tag}"), &tu_call, C11_BACKEND);
        expect_module_obj_rejected(&format!("b1-call-{tag}"), &tu_call, LLVM_IR_BACKEND);
        expect_modules_vm_rejected(&format!("b1-call-{tag}"), &tu_call, driver);
        expect_modules_native_rejected(&format!("b1-call-{tag}"), &tu_call, driver);
    }
}

/// C97-B3-01..03: the WholeProgram `__m0___utiny_globals_init` program is
/// rejected identically by VM, c11-emit and llvm-ir (same code and reason), and
/// none of the channels publishes an artifact; clang keeps exit 120.
#[test]
fn c97_b3_whole_program_channels_reject_consistently() {
    let src = "static const char *p = \"abc\";\nvoid __m0___utiny_globals_init(void) { p = \"xyz\"; }\nint main(void) { __m0___utiny_globals_init(); return (unsigned char)p[0]; }\n";
    let p = project("b3-whole", src);
    let vm = run_cli(
        p.path(),
        &[
            "build",
            "--manifest",
            "project.json",
            "--out",
            "vm.utir",
            "--cache-dir",
            "cache-vm",
            "--error-format",
            "short",
        ],
    );
    let vm_text = combined(&vm);
    assert!(!vm.status.success(), "B3 VM succeeded: {vm_text}");
    assert!(!p.path().join("vm.utir").exists(), "B3 VM published utir");
    let check = run_cli(
        p.path(),
        &[
            "check",
            "--manifest",
            "project.json",
            "--full",
            "--error-format",
            "short",
        ],
    );
    let check_text = combined(&check);
    assert!(!check.status.success(), "B3 check succeeded: {check_text}");
    assert!(
        check_text.contains("E-C11-DECLARATION") && check_text.contains(RESERVED_NOTE),
        "B3 check diagnostic unexpected: {check_text}"
    );
    let mut texts = vec![vm_text];
    for backend in [C11_BACKEND, LLVM_IR_BACKEND] {
        let out_name = format!("app-{}.bin", backend.replace('-', "_"));
        let out = run_cli(
            p.path(),
            &[
                "build",
                "--manifest",
                "project.json",
                "--target",
                "native",
                "--target-triple",
                "x86_64-unknown-linux-gnu",
                "--backend",
                backend,
                "--emit",
                "exe",
                "--safety-checks",
                "on",
                "--out",
                &out_name,
                "--cache-dir",
                &format!("cache-{}", backend.replace('-', "_")),
                "--error-format",
                "short",
            ],
        );
        let text = combined(&out);
        assert!(!out.status.success(), "B3 {backend} succeeded: {text}");
        assert!(
            !p.path().join(&out_name).exists(),
            "B3 {backend} published exe"
        );
        texts.push(text);
    }
    for text in &texts {
        assert!(
            text.contains("E-C11-DECLARATION"),
            "B3: expected E-C11-DECLARATION in all channels, got: {text}"
        );
        assert!(
            text.contains(RESERVED_NOTE),
            "B3: expected reserved note in all channels, got: {text}"
        );
    }
    let codes: Vec<&str> = texts
        .iter()
        .map(|t| {
            if t.contains("E-C11-DECLARATION") {
                "decl"
            } else {
                "other"
            }
        })
        .collect();
    assert_eq!(
        codes,
        vec!["decl", "decl", "decl"],
        "B3 channel codes differ"
    );
    assert_no_native_artifact(p.path(), "b3-whole");
    let clang_exit = clang_run("b3-clang", src).0;
    assert_eq!(clang_exit, 120, "B3 clang baseline");
}

fn clang_run(tag: &str, src: &str) -> (i32, String) {
    let p = project(tag, src);
    let main = p.path().join("main.c");
    let exe = p.path().join("clang-ref.bin");
    let build = Command::new("clang")
        .args(["-std=c11", "-O0", "-o"])
        .arg(&exe)
        .arg(&main)
        .arg("-lm")
        .output()
        .expect("spawn clang");
    assert!(
        build.status.success(),
        "{tag}: clang build failed: {}",
        String::from_utf8_lossy(&build.stderr)
    );
    let run = Command::new(&exe).output().expect("run clang binary");
    (
        run.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&run.stdout).into_owned(),
    )
}

fn vm_result(tag: &str, src: &str) -> Result<(i32, String), (String, String)> {
    let p = project(tag, src);
    let input =
        ProjectInput::from_manifest_file(p.path().join("project.json")).expect("load manifest");
    let outcome = match Session::new().build(&input) {
        Ok(outcome) => outcome,
        Err(report) => {
            let (code, message) = report
                .diagnostics
                .first()
                .map(|d| (d.code.clone(), d.message.clone()))
                .unwrap_or_default();
            return Err((code, message));
        }
    };
    let CompiledProgram::V2(verified) = &outcome.program else {
        panic!("{tag}: expected a V2 program");
    };
    match execute_v2_with_output(verified, RunLimitsV2::default()) {
        Ok(exec) => {
            let exit = match exec.values.first() {
                Some(VmValue::Int { bits, .. }) => *bits as i64 as i32,
                _ => 0,
            };
            Ok((exit, String::from_utf8_lossy(&exec.stdout).into_owned()))
        }
        Err(d) => Err((d.code.clone(), d.message.clone())),
    }
}

fn assert_four_channel_parity(tag: &str, src: &str, exit: i32) {
    let (vm_exit, vm_stdout) = vm_result(&format!("{tag}-vm"), src).unwrap_or_else(|e| {
        panic!("{tag}: VM build/run failed: {e:?}");
    });
    assert_eq!(vm_exit, exit, "{tag}: VM exit");
    assert_eq!(vm_stdout, "", "{tag}: VM stdout");
    let c11 = expect_run(
        native_for(
            &project(&format!("{tag}-c11"), src),
            C11_BACKEND,
            0,
            true,
            &format!("{tag}-c11"),
        ),
        tag,
    );
    assert_eq!(c11.exit_code, exit, "{tag}: c11-emit exit");
    assert_eq!(
        String::from_utf8_lossy(&c11.stdout),
        "",
        "{tag}: c11 stdout"
    );
    let llvm = expect_run(
        native_for(
            &project(&format!("{tag}-llvm"), src),
            LLVM_IR_BACKEND,
            0,
            true,
            &format!("{tag}-llvm"),
        ),
        tag,
    );
    assert_eq!(llvm.exit_code, exit, "{tag}: llvm-ir exit");
    assert_eq!(
        String::from_utf8_lossy(&llvm.stdout),
        "",
        "{tag}: llvm stdout"
    );
    let (clang_exit, clang_stdout) = clang_run(&format!("{tag}-clang"), src);
    assert_eq!(clang_exit, exit, "{tag}: clang exit");
    assert_eq!(clang_stdout, "", "{tag}: clang stdout");
}

/// C97-B2-01..06: struct/union member namespaces (normal members, bit-fields,
/// function-pointer members, prefix-form names) are accepted and match clang.
#[test]
fn c97_b2_members_namespace_accepted_matches_clang() {
    let cases = [
        (
            "union-member",
            "union U { int __utiny_globals_init_1; };\nint main(void) { union U u; u.__utiny_globals_init_1 = 4; return u.__utiny_globals_init_1; }\n",
            4,
        ),
        (
            "union-member-base",
            "union U { int __utiny_globals_init; };\nint main(void) { union U u; u.__utiny_globals_init = 4; return u.__utiny_globals_init; }\n",
            4,
        ),
        (
            "union-bitfield",
            "union U { unsigned __utiny_globals_init_1 : 3; };\nint main(void) { union U u; u.__utiny_globals_init_1 = 2; return u.__utiny_globals_init_1; }\n",
            2,
        ),
        (
            "struct-fnptr-member",
            "struct S { int (*__utiny_globals_init_1)(void); };\nint main(void) { struct S s; s.__utiny_globals_init_1 = 0; return s.__utiny_globals_init_1 != 0; }\n",
            0,
        ),
        (
            "struct-fnptr-member-base",
            "struct S { int (*__utiny_globals_init)(void); };\nint main(void) { struct S s; s.__utiny_globals_init = 0; return s.__utiny_globals_init != 0; }\n",
            0,
        ),
        (
            "struct-member",
            "struct S { int __utiny_globals_init_1; };\nint main(void) { struct S s; s.__utiny_globals_init_1 = 4; return s.__utiny_globals_init_1; }\n",
            4,
        ),
        (
            "struct-bitfield",
            "struct S { unsigned __utiny_globals_init_1 : 3; };\nint main(void) { struct S s; s.__utiny_globals_init_1 = 2; return s.__utiny_globals_init_1; }\n",
            2,
        ),
        (
            "union-member-prefix",
            "union U { int __m2___utiny_globals_init; };\nint main(void) { union U u; u.__m2___utiny_globals_init = 5; return u.__m2___utiny_globals_init; }\n",
            5,
        ),
    ];
    for (tag, src, exit) in cases {
        assert_four_channel_parity(&format!("b2-{tag}"), src, exit);
    }
}

/// C97-G06B-01: the multi-chunk synthetic initializer (1103 globals split over
/// 18 `__utiny_globals_init*` functions) stays accepted and runs with exit 0
/// in all four channels: the new invariant must not reject real init chunks.
#[test]
fn c97_g06b_multi_chunk_synthetic_init_four_channel() {
    let mut src = String::new();
    for i in 0..63 {
        src.push_str(&format!("static const int a{i:02} = {i};\n"));
    }
    src.push_str("struct node { const struct node *peer; int v; };\n");
    src.push_str("extern const struct node nb;\n");
    src.push_str("static const struct node na = { &nb, 1 };\n");
    src.push_str("const struct node nb = { &na, 2 };\n");
    for i in 0..1040 {
        src.push_str(&format!("static const int z{i:04} = {i};\n"));
    }
    src.push_str(
        r#"
static const int derived = a05 + z1039 + 3;
static int helper(int x, int y) {
    int loc = x + y;
    return loc + a62 + z0000 + z1039 + nb.v;
}
int main(void) {
    int r = helper(1, 2);
    if (r != 3 + 62 + 0 + 1039 + 2) return 1;
    if (derived != 5 + 1039 + 3) return 2;
    if (na.peer != &nb || na.v != 1 || nb.peer != &na || nb.v != 2) return 3;
    if (a00 != 0 || a62 != 62 || z1039 != 1039) return 4;
    return 0;
}
"#,
    );
    assert_four_channel_parity("g06b-multichunk", &src, 0);
}

/// C97-SMOKE-01..: non-C frontends with a raw or linker-prefixed reserved
/// function name are rejected by the IR invariant without the C frontend
/// check: Go1/0.3 (ModularV2) and C++ `extern "C"` hit the module verifier;
/// Go1/0.2 (WholeProjectV2) hits the whole-program verifier. Namespaced
/// Python (`module:fn`) and Rust (`module::fn`) names cannot collide with the
/// synthetic initializer and are accepted and run (narrowed in r18-c98 D1).
/// C++ mangled names keep ordinary semantics.
#[test]
fn c97_non_c_frontend_reserved_init_smoke() {
    // Go1/0.3 modular: raw `__utiny_globals_init` in module IR.
    let p = TempProject::new("smoke-go03");
    p.write(
        "main.go",
        "package main\n\nfunc __utiny_globals_init() int { return 3 }\n\nfunc main() { _ = __utiny_globals_init() }\n",
    );
    p.write(
        "project.json",
        r#"{"language_profile":"go1/0.3","target":"utiny-vm64-v2","files":["main.go"],"stdlib":true}"#,
    );
    let out = run_cli(
        p.path(),
        &[
            "build",
            "--manifest",
            "project.json",
            "--out",
            "vm.utir",
            "--cache-dir",
            "cache",
            "--error-format",
            "short",
        ],
    );
    let text = combined(&out);
    assert!(
        !out.status.success(),
        "go1/0.3 raw reserved name must be rejected: {text}"
    );
    assert_has_reserved_reason("go1/0.3", &text);
    assert!(!p.path().join("vm.utir").exists(), "go1/0.3 published utir");
    expect_check_rejected("go1/0.3", &p);

    // Go1/0.2 whole-project: raw `__utiny_globals_init` in ProgramIrV2.
    let p = TempProject::new("smoke-go02");
    p.write(
        "main.go",
        "package main\n\nfunc __utiny_globals_init() int { return 3 }\n\nfunc main() { _ = __utiny_globals_init() }\n",
    );
    p.write(
        "project.json",
        r#"{"language_profile":"go1/0.2","target":"utiny-vm64-v2","files":["main.go"]}"#,
    );
    let out = run_cli(
        p.path(),
        &[
            "build",
            "--manifest",
            "project.json",
            "--out",
            "vm.utir",
            "--cache-dir",
            "cache",
            "--error-format",
            "short",
        ],
    );
    let text = combined(&out);
    assert!(
        !out.status.success(),
        "go1/0.2 raw reserved name must be rejected: {text}"
    );
    assert_has_reserved_reason("go1/0.2", &text);
    assert!(!p.path().join("vm.utir").exists(), "go1/0.2 published utir");

    // C++ extern "C": raw IR name; module verifier must reject it.
    let p = TempProject::new("smoke-cpp-c");
    p.write(
        "main.cpp",
        "extern \"C\" int __utiny_globals_init() { return 3; }\nint main() { return __utiny_globals_init() == 3 ? 0 : 1; }\n",
    );
    p.write(
        "project.json",
        r#"{"language_profile":"cpp20/0.1","target":"utiny-vm64-v2","files":["main.cpp"],"stdlib":true}"#,
    );
    let out = run_cli(
        p.path(),
        &[
            "build",
            "--manifest",
            "project.json",
            "--out",
            "vm.utir",
            "--cache-dir",
            "cache",
            "--error-format",
            "short",
        ],
    );
    let text = combined(&out);
    assert!(
        !out.status.success(),
        "C++ extern C raw reserved name must be rejected: {text}"
    );
    assert_has_reserved_reason("cpp extern C", &text);
    assert!(
        !p.path().join("vm.utir").exists(),
        "cpp extern C published utir"
    );
    expect_check_rejected("cpp extern C", &p);

    // Python namespaced IR name (`main:__utiny_globals_init`): only the whole
    // function name is reserved, so this is ordinary user code (c98 D1
    // reversed the c97 leaf-name rejection).
    let p = TempProject::new("smoke-py");
    p.write(
        "main.py",
        "def __utiny_globals_init():\n    return 3\n\ndef main():\n    assert __utiny_globals_init() == 3\n\nmain()\n",
    );
    p.write(
        "project.json",
        r#"{"language_profile":"py3/0.1","target":"utiny-vm64-v2","files":["main.py"],"stdlib":true}"#,
    );
    let out = run_cli(
        p.path(),
        &[
            "build",
            "--manifest",
            "project.json",
            "--out",
            "vm.utir",
            "--cache-dir",
            "cache",
            "--error-format",
            "short",
        ],
    );
    let text = combined(&out);
    assert!(
        out.status.success(),
        "Python namespaced function must be accepted: {text}"
    );
    assert!(
        p.path().join("vm.utir").exists(),
        "Python VM build published no utir"
    );
    let run = run_cli(
        p.path(),
        &["run", "--artifact", "vm.utir", "--error-format", "short"],
    );
    assert!(
        run.status.success(),
        "Python namespaced function run failed: {}",
        combined(&run)
    );
    let check = run_cli(
        p.path(),
        &[
            "check",
            "--manifest",
            "project.json",
            "--full",
            "--error-format",
            "short",
        ],
    );
    assert!(
        check.status.success(),
        "Python namespaced function check failed: {}",
        combined(&check)
    );

    // Rust namespaced IR name (`main::__utiny_globals_init`): the whole name
    // is not reserved, so the module/frontend accept it and it runs (c98 D1).
    let p = TempProject::new("smoke-rust");
    std::fs::create_dir_all(p.path().join("src")).expect("rust src dir");
    p.write(
        "src/main.rs",
        "fn __utiny_globals_init() -> i32 { return 3; }\n\nfn main() {\n    let _x = __utiny_globals_init();\n}\n",
    );
    p.write(
        "project.json",
        r#"{"language_profile":"rust2024/0.1","target":"utiny-vm64-v2","files":["src/main.rs"]}"#,
    );
    let out = run_cli(
        p.path(),
        &[
            "build",
            "--manifest",
            "project.json",
            "--out",
            "vm.utir",
            "--cache-dir",
            "cache",
            "--error-format",
            "short",
        ],
    );
    let text = combined(&out);
    assert!(
        out.status.success(),
        "Rust namespaced function must be accepted: {text}"
    );
    assert!(
        p.path().join("vm.utir").exists(),
        "Rust VM build published no utir"
    );
    let run = run_cli(
        p.path(),
        &["run", "--artifact", "vm.utir", "--error-format", "short"],
    );
    assert!(
        run.status.success(),
        "Rust namespaced function run failed: {}",
        combined(&run)
    );
    let check = run_cli(
        p.path(),
        &[
            "check",
            "--manifest",
            "project.json",
            "--full",
            "--error-format",
            "short",
        ],
    );
    assert!(
        check.status.success(),
        "Rust namespaced function check failed: {}",
        combined(&check)
    );

    // C++ mangled ordinary function under the same source spelling must stay
    // accepted (no false positive): linked name is `__m0__Z...` and cannot
    // collide with the reserved predicate.
    let p = TempProject::new("smoke-cpp-mangled");
    p.write(
        "main.cpp",
        "int __utiny_globals_init() { return 3; }\nint main() { return __utiny_globals_init() == 3 ? 0 : 1; }\n",
    );
    p.write(
        "project.json",
        r#"{"language_profile":"cpp20/0.1","target":"utiny-vm64-v2","files":["main.cpp"],"stdlib":true}"#,
    );
    let out = run_cli(
        p.path(),
        &[
            "build",
            "--manifest",
            "project.json",
            "--out",
            "vm.utir",
            "--cache-dir",
            "cache",
            "--error-format",
            "short",
        ],
    );
    assert!(
        out.status.success(),
        "C++ mangled ordinary name must remain accepted: {}",
        combined(&out)
    );
}

/// C97-REAL-01: an ordinary non-strict marker-like function remains accepted
/// in Module obj (B4-R2 regression guard) and is not mistaken for an init.
#[test]
fn c97_non_strict_marker_module_obj_still_ordinary() {
    let p = TempProject::new("c97-evil-module");
    p.write(
        "tu.c",
        "int __utiny_globals_init_evil(int x) { return x + 1; }\n",
    );
    p.write(
        "driver.c",
        "extern int __utiny_globals_init_evil(int);\nint main(void) { return __utiny_globals_init_evil(2); }\n",
    );
    p.write(
        "project.json",
        &module_manifest("{\"id\":\"tu.c\",\"files\":[\"tu.c\"]}"),
    );
    let out = run_cli(
        p.path(),
        &[
            "build",
            "--manifest",
            "project.json",
            "--cache-dir",
            "cache",
            "--target",
            "native",
            "--target-triple",
            "x86_64-unknown-linux-gnu",
            "--backend",
            "c11-emit",
            "--emit",
            "obj",
            "--safety-checks",
            "on",
            "--cc-arg",
            "-O0",
            "--out",
            "tu.o",
        ],
    );
    assert!(
        out.status.success(),
        "non-strict marker module obj build failed: {}",
        combined(&out)
    );
    let link = Command::new("clang")
        .current_dir(p.path())
        .args(["-o", "prog", "tu.o", "driver.c", "-lm"])
        .output()
        .expect("spawn clang link");
    assert!(
        link.status.success(),
        "non-strict marker link failed: {}",
        String::from_utf8_lossy(&link.stderr)
    );
    let run = Command::new(p.path().join("prog"))
        .current_dir(p.path())
        .output()
        .expect("run binary");
    assert_eq!(run.status.code(), Some(3), "non-strict marker exit");
}
