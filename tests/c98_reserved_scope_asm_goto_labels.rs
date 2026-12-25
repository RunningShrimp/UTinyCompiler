//! r18-c98: scope the reserved synthetic globals-initializer name to the
//! names that can actually collide after linking (whole function name, with
//! one optional linker `__m<digits>_` prefix) and reject `asm goto` with an
//! empty label table.
//!
//! Test IDs: C98-D1-POS-01..10, C98-D1-NEG-01.., C98-D2-01..

mod common;

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use common::lir_testkit::TempProject;
use common::native_testkit::{
    C11_BACKEND, LLVM_IR_BACKEND, expect_run, is_native_object, native_for,
};

const TRIPLE: &str = "x86_64-unknown-linux-gnu";
const RESERVED_NOTE: &str = "reserved by the implementation (synthetic globals initializer)";
const INVARIANT_PHRASE: &str = "reserved synthetic globals initializer name";
const USER_NOTE: &str = "user code may not define it";
const ASM_GOTO_LABEL_MSG: &str = "asm goto requires at least one label";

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

fn project(tag: &str, fname: &str, src: &str, manifest: &str) -> TempProject {
    let p = TempProject::new(tag);
    p.write(fname, src);
    p.write("project.json", manifest);
    p
}

fn manifest(profile: &str, fname: &str, stdlib: bool) -> String {
    format!(
        "{{\"language_profile\":\"{profile}\",\"target\":\"utiny-vm64-v2\",\"files\":[\"{fname}\"],\"stdlib\":{stdlib}}}"
    )
}

/// 0.1 language profiles reject the 0.3 workspace fields (`stdlib`), so the
/// positive cases omit it.
fn manifest_plain(profile: &str, fname: &str) -> String {
    format!(
        "{{\"language_profile\":\"{profile}\",\"target\":\"utiny-vm64-v2\",\"files\":[\"{fname}\"]}}"
    )
}

fn check_output(p: &TempProject) -> Output {
    run_cli(
        p.path(),
        &[
            "check",
            "--manifest",
            "project.json",
            "--full",
            "--error-format",
            "short",
        ],
    )
}

fn parse_language_result(stdout: &[u8]) -> i32 {
    let text = String::from_utf8_lossy(stdout);
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("language_result: ") {
            if let Ok(v) = rest.trim().parse::<i64>() {
                return v as i32;
            }
        }
    }
    0
}

fn has_reserved_reason(text: &str) -> bool {
    text.contains(RESERVED_NOTE) || (text.contains(INVARIANT_PHRASE) && text.contains(USER_NOTE))
}

/// D1 positive: namespaced Python/Rust/MiniLang functions named
/// `__utiny_globals_init[_<digits>]` are accepted by `check`, VM build/run
/// and native llvm-ir, and run with the c96 exit (0 for the assertion programs).
fn assert_namespaced_accepted_and_runs(
    tag: &str,
    fname: &str,
    src: &str,
    profile: &str,
    expected_exit: i32,
) {
    let p = project(tag, fname, src, &manifest_plain(profile, fname));
    let check = check_output(&p);
    let text = combined(&check);
    assert!(
        check.status.success(),
        "{tag}: check must accept namespaced name: {text}"
    );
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
    assert!(
        vm.status.success(),
        "{tag}: VM build must accept namespaced name: {vm_text}"
    );
    assert!(
        p.path().join("vm.utir").exists(),
        "{tag}: VM build must publish vm.utir"
    );
    let run = run_cli(
        p.path(),
        &["run", "--artifact", "vm.utir", "--error-format", "short"],
    );
    let run_text = combined(&run);
    assert!(
        run.status.success(),
        "{tag}: VM run must succeed: {run_text}"
    );
    assert_eq!(
        parse_language_result(&run.stdout),
        expected_exit,
        "{tag}: VM exit (output: {run_text})"
    );
    let native = expect_run(
        native_for(&p, LLVM_IR_BACKEND, 0, false, tag),
        &format!("{tag}-llvm"),
    );
    assert_eq!(
        native.exit_code, expected_exit,
        "{tag}: llvm-ir exit (stderr: {})",
        native.stderr
    );
    assert!(
        native.stdout.is_empty(),
        "{tag}: llvm-ir stdout must be empty"
    );
}

#[test]
fn c98_d1_python_namespaced_names_accepted() {
    for name in ["__utiny_globals_init", "__utiny_globals_init_1"] {
        let fn_src = format!(
            "def {name}():\n    return 3\n\ndef main():\n    assert {name}() == 3\n\nmain()\n"
        );
        assert_namespaced_accepted_and_runs(
            &format!("c98-py-fn-{name}"),
            "main.py",
            &fn_src,
            "py3/0.1",
            0,
        );
        let cls_src = format!(
            "class C:\n    def {name}(self):\n        return 3\n\ndef main():\n    c = C()\n    assert c.{name}() == 3\n\nmain()\n"
        );
        assert_namespaced_accepted_and_runs(
            &format!("c98-py-cls-{name}"),
            "main.py",
            &cls_src,
            "py3/0.1",
            0,
        );
    }
}

#[test]
fn c98_d1_rust_namespaced_names_accepted() {
    // Rust `assert!` pulls panic/format symbols that the llvm-ir link does
    // not provide (c96 baseline E-NATIVE-LINKER-FAILED); a mismatched result
    // instead reaches a division by zero, so a correct run still exits 0.
    for name in ["__utiny_globals_init", "__utiny_globals_init_1"] {
        let fn_src = format!(
            "fn {name}() -> i32 {{ 3 }}\n\nfn main() {{\n    let x = {name}();\n    if x == 3 {{\n        return;\n    }}\n    let z = 0;\n    let _ = 1 / z;\n}}\n"
        );
        assert_namespaced_accepted_and_runs(
            &format!("c98-rs-fn-{name}"),
            "main.rs",
            &fn_src,
            "rust2024/0.1",
            0,
        );
        let impl_src = format!(
            "struct S;\n\nimpl S {{\n    fn {name}(&self) -> i32 {{ 3 }}\n}}\n\nfn main() {{\n    let s = S;\n    let x = s.{name}();\n    if x == 3 {{\n        return;\n    }}\n    let z = 0;\n    let _ = 1 / z;\n}}\n"
        );
        assert_namespaced_accepted_and_runs(
            &format!("c98-rs-impl-{name}"),
            "main.rs",
            &impl_src,
            "rust2024/0.1",
            0,
        );
    }
}

#[test]
fn c98_d1_minilang_namespaced_names_accepted() {
    for name in ["__utiny_globals_init", "__utiny_globals_init_1"] {
        let src = format!(
            "fn {name}() -> i32 {{\n    return 3;\n}}\n\nfn main() -> i32 {{\n    if {name}() == 3 {{\n        return 0;\n    }}\n    return 1;\n}}\n"
        );
        assert_namespaced_accepted_and_runs(
            &format!("c98-ml-{name}"),
            "main.ml",
            &src,
            "minilang/0.1",
            0,
        );
    }
}

/// Every rejected channel must report the reserved-name diagnostic and leave
/// no output / native artifact anywhere in the project directory.
fn expect_reserved_builds_rejected(tag: &str, p: &TempProject, check: bool) {
    if check {
        let out = check_output(p);
        let text = combined(&out);
        assert!(!out.status.success(), "{tag}: check must reject: {text}");
        assert!(
            has_reserved_reason(&text),
            "{tag}: check missing reserved reason: {text}"
        );
    }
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
    assert!(
        !vm.status.success(),
        "{tag}: VM build must reject: {vm_text}"
    );
    assert!(
        has_reserved_reason(&vm_text),
        "{tag}: VM missing reserved reason: {vm_text}"
    );
    assert!(
        !p.path().join("vm.utir").exists(),
        "{tag}: VM published vm.utir"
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
                TRIPLE,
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
            "{tag}/{backend}: native build must reject: {text}"
        );
        assert!(
            has_reserved_reason(&text),
            "{tag}/{backend}: missing reserved reason: {text}"
        );
        assert!(
            !p.path().join(&out_name).exists(),
            "{tag}/{backend}: published {out_name}"
        );
    }
    assert_no_native_artifact(p.path(), tag);
}

#[test]
fn c98_d1_go_top_level_names_rejected() {
    for name in ["__utiny_globals_init", "__m2___utiny_globals_init"] {
        let src = format!(
            "package main\n\nfunc {name}() int {{ return 3 }}\n\nfunc main() {{\n\t_ = {name}()\n}}\n"
        );
        let p = project(
            &format!("c98-go03-{name}"),
            "main.go",
            &src,
            &manifest("go1/0.3", "main.go", true),
        );
        expect_reserved_builds_rejected(&format!("c98-go03-{name}"), &p, true);

        let p02 = project(
            &format!("c98-go02-{name}"),
            "main.go",
            &src,
            r#"{"language_profile":"go1/0.2","target":"utiny-vm64-v2","files":["main.go"]}"#,
        );
        expect_reserved_builds_rejected(&format!("c98-go02-{name}"), &p02, false);
    }
}

#[test]
fn c98_d1_cpp_extern_c_names_rejected() {
    for name in ["__utiny_globals_init", "__m2___utiny_globals_init"] {
        let src = format!(
            "extern \"C\" int {name}() {{ return 3; }}\nint main() {{ return {name}() == 3 ? 0 : 1; }}\n"
        );
        let p = project(
            &format!("c98-cpp-{name}"),
            "main.cpp",
            &src,
            &manifest("cpp20/0.1", "main.cpp", true),
        );
        expect_reserved_builds_rejected(&format!("c98-cpp-{name}"), &p, true);
    }
}

#[test]
fn c98_d1_c_strict_and_prefixed_names_rejected() {
    for name in [
        "__utiny_globals_init",
        "__utiny_globals_init_1",
        "__m2___utiny_globals_init",
        "__m0___utiny_globals_init_1",
    ] {
        let src = format!(
            "int {name}(void) {{ return 3; }}\nint main(void) {{ return {name}() == 3 ? 0 : 1; }}\n"
        );
        let p = project(
            &format!("c98-c-{name}"),
            "main.c",
            &src,
            &manifest("c11/0.3", "main.c", false),
        );
        let check = check_output(&p);
        let text = combined(&check);
        assert!(
            !check.status.success(),
            "{name}: C check must reject: {text}"
        );
        assert!(
            text.contains("E-C11-DECLARATION") && text.contains(RESERVED_NOTE),
            "{name}: expected E-C11-DECLARATION + reserved note, got: {text}"
        );
        expect_reserved_builds_rejected(&format!("c98-c-{name}"), &p, true);
    }
}

fn asm_goto_src(tag: &str, body: &str, fname: &str) -> TempProject {
    project(tag, fname, body, &manifest("c11-native/0.5", fname, false))
}

fn assert_asm_goto_empty_reject(tag: &str, out: &Output) {
    let text = combined(out);
    assert!(!out.status.success(), "{tag}: must reject: {text}");
    assert!(
        text.contains("E-C11-ASM-GOTO-LABEL"),
        "{tag}: expected E-C11-ASM-GOTO-LABEL, got: {text}"
    );
    assert!(
        text.contains(ASM_GOTO_LABEL_MSG),
        "{tag}: expected message {ASM_GOTO_LABEL_MSG:?}, got: {text}"
    );
}

#[test]
fn c98_d2_empty_asm_goto_labels_rejected_all_channels() {
    let src = "int red_goto_empty(int x)\n{\n    __asm__ __volatile__ goto(\"test %0,%0\" : : \"r\"(x) : \"cc\");\n    return x;\n}\nint main(void) { return red_goto_empty(0); }\n";
    let p = asm_goto_src("c98-asm-empty", src, "main.c");
    let check = check_output(&p);
    assert_asm_goto_empty_reject("c98-asm-empty/check", &check);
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
    assert_asm_goto_empty_reject("c98-asm-empty/vm", &vm);
    assert!(
        !p.path().join("vm.utir").exists(),
        "c98-asm-empty: VM published vm.utir"
    );
    let emits = [
        (C11_BACKEND, "obj", "o", true),
        (C11_BACKEND, "c11", "c", false),
        (LLVM_IR_BACKEND, "obj", "o", true),
        (LLVM_IR_BACKEND, "llvm-ir", "ll", false),
    ];
    for (backend, emit, ext, cc_arg) in emits {
        let tag = format!("c98-asm-empty/{}-{emit}", backend.replace('-', "_"));
        let out_name = format!("out-{}.{}", emit.replace('-', "_"), ext);
        let cache = format!("cache-{}-{}", backend.replace('-', "_"), emit);
        let mut args = vec![
            "build",
            "--manifest",
            "project.json",
            "--cache-dir",
            cache.as_str(),
            "--target",
            "native",
            "--target-triple",
            TRIPLE,
            "--backend",
            backend,
            "--emit",
            emit,
            "--safety-checks",
            "off",
            "--out",
            out_name.as_str(),
            "--error-format",
            "short",
        ];
        if cc_arg {
            args.extend(["--cc-arg", "-O0"]);
        }
        let out = run_cli(p.path(), &args);
        assert_asm_goto_empty_reject(&tag, &out);
        assert!(
            !p.path().join(&out_name).exists(),
            "{tag}: refused build published {out_name}"
        );
    }
    assert_no_native_artifact(p.path(), "c98-asm-empty");

    // The trailing-empty fourth section (`: : : : )`) is also an empty label table.
    let empty_fourth = "int f(int x) { __asm__ goto(\"nop\" : : : : ); return x; }\nint main(void) { return f(0); }\n";
    let p2 = asm_goto_src("c98-asm-empty4", empty_fourth, "main.c");
    let check2 = check_output(&p2);
    assert_asm_goto_empty_reject("c98-asm-empty4/check", &check2);
}

#[test]
fn c98_d2_nonempty_asm_goto_and_plain_asm_still_accepted() {
    let src = concat!(
        "int one(int x) {\n",
        "\tasm goto(\"jmp %l[l_done];\" : : : : l_done);\n",
        "\treturn x;\n",
        "l_done:\n",
        "\treturn 0;\n",
        "}\n",
        "int two(int x) {\n",
        "\tasm goto(\"jmp %l[a];\\n\\tjmp %l[b];\" : : \"r\"(x) : : a, b);\n",
        "\treturn 0;\n",
        "a:\n",
        "\treturn 1;\n",
        "b:\n",
        "\treturn 2;\n",
        "}\n",
        "int main(void) { return one(0) + two(0); }\n",
    );
    let p = asm_goto_src("c98-asm-labels", src, "main.c");
    let check = check_output(&p);
    let text = combined(&check);
    assert!(
        check.status.success(),
        "one/two-label asm goto must stay accepted by check: {text}"
    );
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
    assert!(
        vm.status.success(),
        "one/two-label asm goto must stay buildable: {}",
        combined(&vm)
    );

    let plain = "int main(void) { asm(\"nop\"); return 0; }\n";
    let p2 = asm_goto_src("c98-asm-plain", plain, "main.c");
    let check2 = check_output(&p2);
    assert!(
        check2.status.success(),
        "plain asm must stay accepted: {}",
        combined(&check2)
    );
    let vm2 = run_cli(
        p2.path(),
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
    assert!(
        vm2.status.success(),
        "plain asm must stay buildable: {}",
        combined(&vm2)
    );
}
