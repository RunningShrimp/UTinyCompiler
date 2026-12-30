//! TEST-V2-BRIDGE-CPP-01..08 acceptance suite for `utiny-bridge-cpp`
//! (`CompilationMode::NativeBridge` backed by host `clang++` + LLVM-18 Cross-LTO).

#[path = "common/native_oracle.rs"]
mod native_oracle;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use native_oracle::utiny_bin;
use utiny_backend_llvm::spi::EmitKind;
use utiny_compiler::{ProjectInput, Session};
use utiny_driver::artifact_io::NativeBuildRequest;

const HOST_TRIPLE: &str = match (cfg!(target_os = "macos"), cfg!(target_arch = "aarch64")) {
    (true, true) => "aarch64-apple-darwin",
    (true, false) => "x86_64-apple-darwin",
    (false, true) => "aarch64-unknown-linux-gnu",
    (false, false) => "x86_64-unknown-linux-gnu",
};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let path = std::env::temp_dir().join(format!(
            "utiny-bridge-cpp-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp project dir");
        Self(path)
    }

    fn write(&self, rel: &str, contents: &str) -> PathBuf {
        let full = self.0.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).expect("create parent dir");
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

fn load_input(p: &TempProject, manifest_json: &str) -> ProjectInput {
    p.write("project.json", manifest_json);
    ProjectInput::from_manifest_file(p.path("project.json")).expect("load manifest")
}

fn build_req(emit: EmitKind, lto: bool, opt_level: u8, cache_dir: &Path) -> NativeBuildRequest {
    NativeBuildRequest {
        emit,
        lto,
        opt_level,
        target_triple: Some(HOST_TRIPLE.to_owned()),
        cache_dir: Some(cache_dir.to_path_buf()),
        ..NativeBuildRequest::default()
    }
}

fn cpp_manifest(files_json: &str, extra: &str) -> String {
    format!(
        r#"{{"language_profile":"cpp","target":"native","files":{files_json},"stdlib":true{extra}}}"#
    )
}

fn mixed_manifest(entry_module: &str, modules_json: &str) -> String {
    format!(
        r#"{{"schema_version":2,"abi":"utiny.abi.v1","language_profile":"c","target":"native","target_triple":"{HOST_TRIPLE}","entry_module":"{entry_module}","include_dirs":["include"],"stdlib":true,"modules":{modules_json}}}"#
    )
}

fn find_clangxx() -> &'static str {
    if Command::new("clang++-18")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
    {
        "clang++-18"
    } else {
        "clang++"
    }
}

fn py_ext_suffix() -> String {
    let out = Command::new("python3")
        .args([
            "-c",
            "import sysconfig; print(sysconfig.get_config_var('EXT_SUFFIX'))",
        ])
        .output()
        .expect("query python3 EXT_SUFFIX");
    assert!(out.status.success());
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

fn run_py(script: &str, cwd: &Path) -> (i32, String, String) {
    let out = Command::new("python3")
        .current_dir(cwd)
        .args(["-c", script])
        .output()
        .expect("run python3");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

// TEST-V2-BRIDGE-CPP-01: Full C++20 differential parity vs stock clang++ -std=c++20
#[test]
fn test_v2_bridge_cpp_01_differential_parity_vs_clangxx() {
    let p = TempProject::new("01-diff");
    let hdr = r#"#pragma once
#include <string>
#include <vector>

int helper_sum(const std::vector<int>& xs);
std::string helper_tag(const std::string& label, int value);
"#;
    let helper_cpp = r#"#include "math_util.hpp"
#include <numeric>

int helper_sum(const std::vector<int>& xs) {
    return std::accumulate(xs.begin(), xs.end(), 0);
}

std::string helper_tag(const std::string& label, int value) {
    return label + "=" + std::to_string(value);
}
"#;
    let main_cpp = r#"#include "math_util.hpp"
#include <algorithm>
#include <concepts>
#include <iostream>
#include <map>
#include <stdexcept>
#include <string>
#include <vector>

template <typename T>
concept Addable = requires(T a, T b) {
    { a + b } -> std::convertible_to<T>;
};

template <Addable T>
constexpr T combine(T a, T b) {
    return a + b;
}

constexpr int fact(int n) {
    return n <= 1 ? 1 : n * fact(n - 1);
}

struct Base {
    virtual ~Base() = default;
    virtual int score() const = 0;
};

struct Derived : Base {
    int v;
    explicit Derived(int v_) : v(v_) {}
    int score() const override { return v * 3; }
};

struct Guard {
    std::string* log;
    std::string name;
    Guard(std::string* l, std::string n) : log(l), name(std::move(n)) {
        *log += "+" + name + ";";
    }
    ~Guard() {
        *log += "-" + name + ";";
    }
};

int main() {
    static_assert(fact(5) == 120);
    static_assert(combine(19, 23) == 42);

    std::vector<int> xs{5, 1, 4, 2, 3};
    std::sort(xs.begin(), xs.end());
    int scale = 2;
    auto mul = [scale](int x) { return x * scale; };
    std::transform(xs.begin(), xs.end(), xs.begin(), mul);

    std::map<std::string, int> m;
    m["sum"] = helper_sum(xs);
    m["fact"] = fact(5);

    Derived d(14);
    Base* bp = &d;
    auto* dp = dynamic_cast<Derived*>(bp);
    int rtti = dp ? dp->score() : -1;

    std::string log;
    try {
        Guard g1(&log, "outer");
        {
            Guard g2(&log, "inner");
            throw std::runtime_error("boom");
        }
    } catch (const std::runtime_error& e) {
        log += e.what();
    }

    std::cout << helper_tag("sum", m["sum"]) << "\n"
              << helper_tag("fact", m["fact"]) << "\n"
              << helper_tag("rtti", rtti) << "\n"
              << "log=" << log << "\n";
    return 0;
}
"#;
    p.write("include/math_util.hpp", hdr);
    let helper_path = p.write("src/helper.cpp", helper_cpp);
    let main_path = p.write("src/main.cpp", main_cpp);
    let input = load_input(
        &p,
        &cpp_manifest(
            r#"["src/main.cpp","src/helper.cpp"]"#,
            r#","include_dirs":["include"],"std":"c++20""#,
        ),
    );

    let ref_exe = p.path("ref_clang.bin");
    let ref_build = Command::new(find_clangxx())
        .args(["-std=c++20", "-O2", "-I"])
        .arg(p.path("include"))
        .arg(&main_path)
        .arg(&helper_path)
        .arg("-o")
        .arg(&ref_exe)
        .output()
        .expect("run reference clang++");
    assert!(
        ref_build.status.success(),
        "ref clang++ failed: {}",
        String::from_utf8_lossy(&ref_build.stderr)
    );
    let ref_run = Command::new(&ref_exe).output().expect("run ref binary");

    for opt in [0u8, 2u8] {
        let exe = p.path(&format!("utiny_O{opt}.bin"));
        Session::new()
            .build_native_artifact(
                &input,
                &exe,
                &build_req(
                    EmitKind::Executable,
                    false,
                    opt,
                    &p.path(&format!("c{opt}")),
                ),
            )
            .unwrap_or_else(|e| panic!("utiny -O{opt} build failed: {e:#?}"));
        let run = Command::new(&exe).output().expect("run utiny binary");
        assert_eq!(run.status.code(), ref_run.status.code(), "opt={opt} exit");
        assert_eq!(run.stdout, ref_run.stdout, "opt={opt} stdout");
        assert_eq!(run.stderr, ref_run.stderr, "opt={opt} stderr");
    }
    let out_str = String::from_utf8(ref_run.stdout).unwrap();
    assert!(out_str.contains("sum=30"));
    assert!(out_str.contains("fact=120"));
    assert!(out_str.contains("rtti=42"));
    assert!(out_str.contains("log=+outer;+inner;-inner;-outer;boom"));
}

// TEST-V2-BRIDGE-CPP-02: Diagnostics, related note spans, --deny-warnings, and --explain catalog
#[test]
fn test_v2_bridge_cpp_02_diagnostics_and_explain_parity() {
    let cases = [
        (
            "bind",
            "int main() { return missing_fn(); }",
            "E-CPP-BIND",
            false,
        ),
        (
            "const-write",
            "int main() { const int x = 1; x = 2; return x; }",
            "E-CPP-CONST-WRITE",
            true,
        ),
        (
            "escape-ref",
            "int& bad() { int y = 3; return y; } int main() { return bad(); }",
            "E-CPP-ESCAPING-REF",
            false,
        ),
        (
            "bounds",
            "int main() { int a[2] = {1, 2}; return a[5]; }",
            "E-CPP-ARRAY-BOUNDS",
            true,
        ),
        (
            "div-zero",
            "int main() { return 10 / 0; }",
            "E-CPP-DIV-ZERO",
            false,
        ),
        (
            "missing-ret",
            "int f(int x) { if (x > 0) return 1; } int main() { return f(0); }",
            "E-CPP-MISSING-RETURN",
            false,
        ),
    ];

    for (tag, src, expected_code, expect_related) in cases {
        let p = TempProject::new(&format!("02-{tag}"));
        p.write("main.cpp", src);
        let input = load_input(&p, &cpp_manifest(r#"["main.cpp"]"#, ""));
        let out = Session::new().check(&input);
        assert!(!out.ok, "{tag}: expected check failure");
        let diag = out
            .diagnostics
            .iter()
            .find(|d| d.code == expected_code)
            .unwrap_or_else(|| {
                panic!("{tag}: expected {expected_code}, got {:?}", out.diagnostics)
            });
        assert!(
            diag.primary
                .as_ref()
                .is_some_and(|sp| sp.file == "main.cpp"),
            "{tag}: expected span on main.cpp, got {:?}",
            diag.primary
        );
        if expect_related {
            assert!(
                !diag.related.is_empty(),
                "{tag}: expected related note span on {diag:?}"
            );
        }
    }

    // Use-after-move warning promoted to error under --deny-warnings.
    let p_uam = TempProject::new("02-uam");
    p_uam.write(
        "main.cpp",
        "#include <string>\n#include <utility>\nint main() { std::string a = \"hi\"; std::string b = std::move(a); return (int)(a.size() + b.size()); }\n",
    );
    let in_uam = load_input(&p_uam, &cpp_manifest(r#"["main.cpp"]"#, ""));
    let ok_warn = Session::new().check(&in_uam);
    assert!(
        ok_warn.ok,
        "use-after-move should warn (not error) by default: {:?}",
        ok_warn.diagnostics
    );
    assert!(
        ok_warn
            .diagnostics
            .iter()
            .any(|d| d.code == "W-CPP-USE-AFTER-MOVE" && d.severity == "warning"),
        "expected W-CPP-USE-AFTER-MOVE warning: {:?}",
        ok_warn.diagnostics
    );
    let denied = Session::new().with_deny_warnings(true).check(&in_uam);
    assert!(
        !denied.ok,
        "--deny-warnings must fail on W-CPP-USE-AFTER-MOVE"
    );

    // --explain catalog covers canonical E-CPP-* / W-CPP-* codes cleanly.
    for code in [
        "E-CPP-BIND",
        "E-CPP-ESCAPING-REF",
        "E-CPP-ARRAY-BOUNDS",
        "E-CPP-DIV-ZERO",
        "E-CPP-MISSING-RETURN",
        "E-CPP-TOOLCHAIN",
        "W-CPP-USE-AFTER-MOVE",
    ] {
        let out = Command::new(utiny_bin())
            .args(["--explain", code])
            .output()
            .expect("run utiny --explain");
        assert!(
            out.status.success(),
            "utiny --explain {code} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

// TEST-V2-BRIDGE-CPP-03: Bidirectional C <-> C++20 LLVM-18 Cross-LTO + ABI contract
#[test]
fn test_v2_bridge_cpp_03_bidirectional_c_cpp_cross_lto() {
    // Direction 1: C calls extern "C" int cpp_quad(int) -> -O0 and -O2 Cross-LTO fold to ret i32 42.
    let p1 = TempProject::new("03-c-calls-cpp");
    p1.write(
        "main.c",
        "extern int cpp_quad(int x);\nint main(void) { return cpp_quad(10); }\n",
    );
    p1.write(
        "quad.cpp",
        "extern \"C\" int cpp_quad(int x) { return x * 4 + 2; }\n",
    );
    let m1 = mixed_manifest(
        "c_app",
        r#"[{"id":"c_app","language_profile":"c","files":["main.c"]},{"id":"cpp_mod","language_profile":"cpp","files":["quad.cpp"]}]"#,
    );
    let in1 = load_input(&p1, &m1);
    for opt in [0u8, 2u8] {
        let ll = p1.path(&format!("lto_O{opt}.ll"));
        Session::new()
            .build_native_artifact(
                &in1,
                &ll,
                &build_req(EmitKind::LlvmIr, true, opt, &p1.path(&format!("c{opt}"))),
            )
            .unwrap_or_else(|e| panic!("C->C++ LTO -O{opt} llvm-ir failed: {e:#?}"));
        let ir = fs::read_to_string(&ll).expect("read merged IR");
        assert!(
            !ir.contains("call i32 @cpp_quad"),
            "-O{opt}: expected Cross-LTO to eliminate call i32 @cpp_quad:\n{ir}"
        );
        assert!(
            ir.contains("ret i32 42"),
            "-O{opt}: expected Cross-LTO constant fold to ret i32 42:\n{ir}"
        );
    }
    let exe1 = p1.path("app1.bin");
    Session::new()
        .build_native_artifact(
            &in1,
            &exe1,
            &build_req(EmitKind::Executable, true, 0, &p1.path("c_exe")),
        )
        .expect("C->C++ LTO exe");
    let run1 = Command::new(&exe1).output().expect("run exe1");
    assert_eq!(run1.status.code(), Some(42));

    // Direction 2: C++ calls C int c_step(int) -> Cross-LTO eliminates call i32 @c_step.
    let p2 = TempProject::new("03-cpp-calls-c");
    p2.write("step.c", "int c_step(int x) { return x * 6 + 6; }\n");
    p2.write(
        "main.cpp",
        "extern \"C\" int c_step(int x);\nint main() { return c_step(6); }\n",
    );
    let m2 = mixed_manifest(
        "cpp_app",
        r#"[{"id":"c_mod","language_profile":"c","files":["step.c"]},{"id":"cpp_app","language_profile":"cpp","files":["main.cpp"]}]"#,
    );
    let in2 = load_input(&p2, &m2);
    let ll2 = p2.path("lto2.ll");
    Session::new()
        .build_native_artifact(
            &in2,
            &ll2,
            &build_req(EmitKind::LlvmIr, true, 0, &p2.path("c2")),
        )
        .expect("C++->C LTO llvm-ir");
    let ir2 = fs::read_to_string(&ll2).expect("read lto2.ll");
    assert!(
        !ir2.contains("call i32 @c_step"),
        "expected Cross-LTO to eliminate call i32 @c_step:\n{ir2}"
    );
    let exe2 = p2.path("app2.bin");
    Session::new()
        .build_native_artifact(
            &in2,
            &exe2,
            &build_req(EmitKind::Executable, true, 2, &p2.path("c2_exe")),
        )
        .expect("C++->C LTO exe");
    let run2 = Command::new(&exe2).output().expect("run exe2");
    assert_eq!(run2.status.code(), Some(42));

    // Deterministic `utiny abi header` and `utiny abi dump`.
    let h1 = Command::new(utiny_bin())
        .args([
            "abi",
            "header",
            "--manifest",
            p1.path("project.json").to_str().unwrap(),
        ])
        .output()
        .expect("abi header 1");
    let h2 = Command::new(utiny_bin())
        .args([
            "abi",
            "header",
            "--manifest",
            p1.path("project.json").to_str().unwrap(),
        ])
        .output()
        .expect("abi header 2");
    assert!(h1.status.success());
    assert_eq!(h1.stdout, h2.stdout);
    assert!(String::from_utf8_lossy(&h1.stdout).contains("cpp_quad"));

    let d1 = Command::new(utiny_bin())
        .args([
            "abi",
            "dump",
            "--manifest",
            p1.path("project.json").to_str().unwrap(),
        ])
        .output()
        .expect("abi dump 1");
    let d2 = Command::new(utiny_bin())
        .args([
            "abi",
            "dump",
            "--manifest",
            p1.path("project.json").to_str().unwrap(),
        ])
        .output()
        .expect("abi dump 2");
    assert!(d1.status.success());
    assert_eq!(d1.stdout, d2.stdout);
    let dump_str = String::from_utf8_lossy(&d1.stdout);
    assert!(dump_str.contains("utiny.abi.v1"));
    assert!(dump_str.contains("cpp_quad"));

    // Signature mismatch fires E-ABI-SIGNATURE-MISMATCH with C++ span.
    let p_bad = TempProject::new("03-mismatch");
    p_bad.write(
        "main.c",
        "extern double cpp_quad(int x);\nint main(void) { return (int)cpp_quad(10); }\n",
    );
    p_bad.write(
        "quad.cpp",
        "extern \"C\" int cpp_quad(int x) { return x * 4 + 2; }\n",
    );
    let in_bad = load_input(&p_bad, &m1);
    let chk = Session::new().check(&in_bad);
    assert!(!chk.ok);
    let mm = chk
        .diagnostics
        .iter()
        .find(|d| d.code == "E-ABI-SIGNATURE-MISMATCH")
        .unwrap_or_else(|| {
            panic!(
                "expected E-ABI-SIGNATURE-MISMATCH, got {:?}",
                chk.diagnostics
            )
        });
    assert!(
        format!("{:?}", mm.related).contains("quad.cpp"),
        "expected C++ span in related: {:?}",
        mm.related
    );
}

// TEST-V2-BRIDGE-CPP-04: 3-Language Cross-LTO (C11 + C++20 + Python-AOT -> CPython .so)
#[test]
fn test_v2_bridge_cpp_04_three_language_cross_lto_cdylib() {
    let p = TempProject::new("04-trilang");
    p.write(
        "c_math.c",
        "#include <stdint.h>\nint64_t c_mul(int64_t a, int64_t b) { return a * b; }\n",
    );
    p.write(
        "cpp_math.cpp",
        "#include <cstdint>\nextern \"C\" int64_t cpp_add(int64_t a, int64_t b) { return a + b; }\n",
    );
    p.write(
        "tri_kernel.py",
        "def c_mul(a: int, b: int) -> int: ...\ndef cpp_add(a: int, b: int) -> int: ...\n\ndef py_tri_kernel(x: int) -> int:\n    return cpp_add(c_mul(x, 6), 6)\n",
    );
    let manifest = mixed_manifest(
        "py_mod",
        r#"[{"id":"c_mod","language_profile":"c","files":["c_math.c"]},{"id":"cpp_mod","language_profile":"cpp","files":["cpp_math.cpp"]},{"id":"py_mod","language_profile":"python","files":["tri_kernel.py"]}]"#,
    );
    let input = load_input(&p, &manifest);

    let ll = p.path("trilang.ll");
    Session::new()
        .build_native_artifact(
            &input,
            &ll,
            &build_req(EmitKind::LlvmIr, true, 0, &p.path("cache_ll")),
        )
        .expect("3-lang Cross-LTO llvm-ir");
    let ir = fs::read_to_string(&ll).expect("read trilang.ll");
    assert!(
        !ir.contains("call i64 @c_mul"),
        "expected 3-lang Cross-LTO to eliminate call i64 @c_mul:\n{ir}"
    );
    assert!(
        !ir.contains("call i64 @cpp_add"),
        "expected 3-lang Cross-LTO to eliminate call i64 @cpp_add:\n{ir}"
    );

    let so = p.path(&format!("tri_kernel{}", py_ext_suffix()));
    Session::new()
        .build_native_artifact(
            &input,
            &so,
            &build_req(EmitKind::SharedLib, true, 2, &p.path("cache_so")),
        )
        .expect("3-lang Cross-LTO cdylib");
    let (rc, stdout, stderr) = run_py(
        &format!(
            "import importlib.util; s=importlib.util.spec_from_file_location('tri_kernel', r'{}'); m=importlib.util.module_from_spec(s); s.loader.exec_module(m); assert m.py_tri_kernel(6)==42; print('TRI_OK')",
            so.display()
        ),
        &p.0,
    );
    assert_eq!(rc, 0, "stdout={stdout}\nstderr={stderr}");
    assert!(stdout.contains("TRI_OK"));
}

// TEST-V2-BRIDGE-CPP-05: CMakeLists.txt & compile_commands.json discovery + offline graph + --jobs determinism
#[test]
fn test_v2_bridge_cpp_05_cmake_compile_commands_graph_and_determinism() {
    let p_cmake = TempProject::new("05-cmake");
    p_cmake.write(
        "CMakeLists.txt",
        "cmake_minimum_required(VERSION 3.16)\nproject(demo LANGUAGES CXX)\ninclude_directories(include)\nadd_executable(demo src/main.cpp src/util.cpp)\n",
    );
    p_cmake.write("include/util.hpp", "#pragma once\nint util_val();\n");
    p_cmake.write(
        "src/util.cpp",
        "#include \"util.hpp\"\nint util_val() { return 42; }\n",
    );
    p_cmake.write(
        "src/main.cpp",
        "#include \"util.hpp\"\n#include <iostream>\nint main() { std::cout << util_val() << \"\\n\"; return 0; }\n",
    );
    let cmake_in = ProjectInput::from_cmake_root(p_cmake.0.clone()).expect("discover cmake");
    let cmake_exe = p_cmake.path("cmake_app.bin");
    Session::new()
        .build_native_artifact(
            &cmake_in,
            &cmake_exe,
            &build_req(EmitKind::Executable, false, 0, &p_cmake.path("c")),
        )
        .expect("build cmake project");
    let cmake_run = Command::new(&cmake_exe).output().expect("run cmake app");
    assert_eq!(cmake_run.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&cmake_run.stdout), "42\n");

    let g1 = Command::new(utiny_bin())
        .args([
            "graph",
            "--root",
            p_cmake.0.to_str().unwrap(),
            "--format",
            "json",
        ])
        .output()
        .expect("utiny graph 1");
    let g2 = Command::new(utiny_bin())
        .args([
            "graph",
            "--root",
            p_cmake.0.to_str().unwrap(),
            "--format",
            "json",
        ])
        .output()
        .expect("utiny graph 2");
    assert!(
        g1.status.success(),
        "graph stderr: {}",
        String::from_utf8_lossy(&g1.stderr)
    );
    assert_eq!(g1.stdout, g2.stdout, "graph output must be deterministic");
    let g_text = String::from_utf8_lossy(&g1.stdout);
    assert!(
        g_text.contains("util.hpp"),
        "graph must include util.hpp edge:\n{g_text}"
    );
    assert!(
        g_text.contains("iostream"),
        "graph must include iostream node:\n{g_text}"
    );

    // compile_commands.json + --jobs 1 vs --jobs 4 LLVM IR determinism
    let p_cc = TempProject::new("05-cc");
    p_cc.write("include/util.hpp", "#pragma once\nint util_val();\n");
    let util_p = p_cc.write(
        "src/util.cpp",
        "#include \"util.hpp\"\nint util_val() { return 42; }\n",
    );
    let main_p = p_cc.write(
        "src/main.cpp",
        "#include \"util.hpp\"\nint main() { return util_val(); }\n",
    );
    let cc_json = serde_json::json!([
        {
            "directory": p_cc.0,
            "file": util_p,
            "command": format!("clang++ -std=c++20 -Iinclude -c {}", util_p.display())
        },
        {
            "directory": p_cc.0,
            "file": main_p,
            "command": format!("clang++ -std=c++20 -Iinclude -c {}", main_p.display())
        }
    ]);
    let cc_path = p_cc.write(
        "compile_commands.json",
        &serde_json::to_string_pretty(&cc_json).unwrap(),
    );
    let cc_in = ProjectInput::from_compile_commands(p_cc.0.clone(), cc_path)
        .expect("load compile_commands");
    let ll_j1 = p_cc.path("j1.ll");
    let ll_j4 = p_cc.path("j4.ll");
    Session::new()
        .with_jobs(1)
        .build_native_artifact(
            &cc_in,
            &ll_j1,
            &build_req(EmitKind::LlvmIr, false, 0, &p_cc.path("cj1")),
        )
        .expect("cc j1 llvm-ir");
    Session::new()
        .with_jobs(4)
        .build_native_artifact(
            &cc_in,
            &ll_j4,
            &build_req(EmitKind::LlvmIr, false, 0, &p_cc.path("cj4")),
        )
        .expect("cc j4 llvm-ir");
    assert_eq!(
        fs::read_to_string(&ll_j1).unwrap(),
        fs::read_to_string(&ll_j4).unwrap(),
        "--jobs 1 and --jobs 4 must yield byte-identical LLVM IR"
    );
}

// TEST-V2-BRIDGE-CPP-06: --emit cdylib / staticlib / obj C++ library emission + C caller linking
#[test]
fn test_v2_bridge_cpp_06_emit_cdylib_staticlib_obj_link_with_c() {
    let p = TempProject::new("06-emits");
    p.write(
        "libcalc.cpp",
        "extern \"C\" int cpp_mul7(int x) { return x * 7; }\n",
    );
    let caller_c = p.write(
        "caller.c",
        "extern int cpp_mul7(int x);\nint main(void) { return cpp_mul7(6); }\n",
    );
    let input = load_input(&p, &cpp_manifest(r#"["libcalc.cpp"]"#, ""));

    let obj = p.path("libcalc.o");
    let a = p.path("libcalc.a");
    let so = p.path("libcalc.so");
    Session::new()
        .build_native_artifact(
            &input,
            &obj,
            &build_req(EmitKind::Object, false, 2, &p.path("c1")),
        )
        .expect("emit obj");
    Session::new()
        .build_native_artifact(
            &input,
            &a,
            &build_req(EmitKind::StaticLib, false, 2, &p.path("c2")),
        )
        .expect("emit staticlib");
    Session::new()
        .build_native_artifact(
            &input,
            &so,
            &build_req(EmitKind::SharedLib, false, 2, &p.path("c3")),
        )
        .expect("emit cdylib");

    for (tag, extra) in [
        ("obj", vec![obj.to_str().unwrap(), "-lstdc++"]),
        ("a", vec![a.to_str().unwrap(), "-lstdc++"]),
        (
            "so",
            vec![so.to_str().unwrap(), "-Wl,-rpath", p.0.to_str().unwrap()],
        ),
    ] {
        let exe = p.path(&format!("linked_{tag}.bin"));
        let st = Command::new("clang")
            .arg(&caller_c)
            .args(&extra)
            .arg("-o")
            .arg(&exe)
            .output()
            .expect("link C caller");
        assert!(
            st.status.success(),
            "link {tag} failed: {}",
            String::from_utf8_lossy(&st.stderr)
        );
        let run = Command::new(&exe).output().expect("run linked caller");
        assert_eq!(run.status.code(), Some(42), "tag={tag}");
    }
}

// TEST-V2-BRIDGE-CPP-07: Fail-closed guarantees
#[test]
fn test_v2_bridge_cpp_07_fail_closed_guarantees() {
    // Syntax error publishes zero artifact.
    let p_syn = TempProject::new("07-syntax");
    p_syn.write("main.cpp", "int main() { return 1 }\n");
    let out_syn = p_syn.path("should_not_exist.bin");
    let in_syn = load_input(&p_syn, &cpp_manifest(r#"["main.cpp"]"#, ""));
    assert!(
        Session::new()
            .build_native_artifact(
                &in_syn,
                &out_syn,
                &build_req(EmitKind::Executable, false, 0, &p_syn.path("c")),
            )
            .is_err()
    );
    assert!(!out_syn.exists(), "syntax error must publish zero artifact");

    // --deny-warnings publishes zero artifact.
    let p_warn = TempProject::new("07-warn");
    p_warn.write("main.cpp", "int main() { int unused = 5; return 0; }\n");
    let out_warn = p_warn.path("warn_out.bin");
    let in_warn = load_input(&p_warn, &cpp_manifest(r#"["main.cpp"]"#, ""));
    assert!(
        Session::new()
            .with_deny_warnings(true)
            .build_native_artifact(
                &in_warn,
                &out_warn,
                &build_req(EmitKind::Executable, false, 0, &p_warn.path("c")),
            )
            .is_err()
    );
    assert!(
        !out_warn.exists(),
        "--deny-warnings must publish zero artifact"
    );

    // Unwind across C ABI boundary publishes zero artifact.
    let p_unw = TempProject::new("07-unwind");
    p_unw.write(
        "main.c",
        "extern int boom(void);\nint main(void) { return boom(); }\n",
    );
    p_unw.write("boom.cpp", "extern \"C\" int boom(void) { throw 1; }\n");
    let m_unw = mixed_manifest(
        "c_app",
        r#"[{"id":"c_app","language_profile":"c","files":["main.c"]},{"id":"cpp_mod","language_profile":"cpp","files":["boom.cpp"]}]"#,
    );
    let in_unw = load_input(&p_unw, &m_unw);
    let out_unw = p_unw.path("unw_out.bin");
    assert!(
        Session::new()
            .build_native_artifact(
                &in_unw,
                &out_unw,
                &build_req(EmitKind::Executable, false, 0, &p_unw.path("c")),
            )
            .is_err()
    );
    assert!(!out_unw.exists(), "unwind error must publish zero artifact");

    // Invalid C++ standard rejected.
    let p_std = TempProject::new("07-std");
    p_std.write("main.cpp", "int main() { return 0; }\n");
    p_std.write(
        "project.json",
        &cpp_manifest(r#"["main.cpp"]"#, r#","std":"c++99""#),
    );
    assert!(
        ProjectInput::from_manifest_file(p_std.path("project.json")).is_err(),
        "invalid C++ standard c++99 must be rejected"
    );

    // Path traversal rejected.
    let p_trav = TempProject::new("07-trav");
    p_trav.write("project.json", &cpp_manifest(r#"["../escape.cpp"]"#, ""));
    assert!(
        ProjectInput::from_manifest_file(p_trav.path("project.json")).is_err(),
        "path traversal must be rejected"
    );
}

// TEST-V2-BRIDGE-CPP-08: Pure compiler CLI contract
#[test]
fn test_v2_bridge_cpp_08_pure_compiler_cli_contract() {
    let p = TempProject::new("08-cli");
    p.write("util.hpp", "#pragma once\nint val() { return 42; }\n");
    p.write(
        "main.cpp",
        "#include \"util.hpp\"\nint main() { return val(); }\n",
    );
    p.write("project.json", &cpp_manifest(r#"["main.cpp"]"#, ""));
    let manifest = p.path("project.json").to_str().unwrap().to_owned();
    let exe = p.path("cli_app.bin");

    let chk = Command::new(utiny_bin())
        .args(["check", "--manifest", &manifest, "--error-format", "json"])
        .output()
        .expect("utiny check");
    assert!(
        chk.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&chk.stderr)
    );

    // Also verify JSON diagnostic rendering on a real error (silent on clean check matches rustc).
    let p_err = TempProject::new("08-cli-err");
    p_err.write("bad.cpp", "int main() { return nope_sym(); }\n");
    p_err.write("project.json", &cpp_manifest(r#"["bad.cpp"]"#, ""));
    let err_manifest = p_err.path("project.json").to_str().unwrap().to_owned();
    let chk_err = Command::new(utiny_bin())
        .args([
            "check",
            "--manifest",
            &err_manifest,
            "--error-format",
            "json",
        ])
        .output()
        .expect("utiny check json error");
    assert!(!chk_err.status.success());
    let json_text = if chk_err.stdout.is_empty() {
        String::from_utf8_lossy(&chk_err.stderr).into_owned()
    } else {
        String::from_utf8_lossy(&chk_err.stdout).into_owned()
    };
    let first_line = json_text
        .lines()
        .find(|l| !l.trim().is_empty())
        .expect("json line");
    let parsed: serde_json::Value =
        serde_json::from_str(first_line).expect("valid json diagnostic");
    assert!(parsed.get("agent_envelope").is_none());
    assert!(
        json_text.contains("E-CPP-BIND"),
        "expected E-CPP-BIND in:\n{json_text}"
    );

    let bld = Command::new(utiny_bin())
        .args([
            "build",
            "--manifest",
            &manifest,
            "--out",
            exe.to_str().unwrap(),
        ])
        .output()
        .expect("utiny build");
    assert!(
        bld.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&bld.stderr)
    );
    let run = Command::new(&exe).output().expect("run cli binary");
    assert_eq!(run.status.code(), Some(42));

    let gr = Command::new(utiny_bin())
        .args(["graph", "--manifest", &manifest, "--format", "json"])
        .output()
        .expect("utiny graph");
    assert!(gr.status.success());
    assert!(String::from_utf8_lossy(&gr.stdout).contains("util.hpp"));

    let exp = Command::new(utiny_bin())
        .args(["--explain", "E-CPP-BIND"])
        .output()
        .expect("utiny --explain");
    assert!(exp.status.success());
}

// Milestone 3B.3-fix P1-1: unit_stem collisions must not overwrite .o / .ll outputs
#[test]
fn test_v2_bridge_cpp_fix_p1_1_unit_stem_no_collision() {
    let p = TempProject::new("fix-p1-1");
    p.write("a_b/util.cpp", "extern \"C\" int fn_a() { return 19; }\n");
    p.write("a/b_util.cpp", "extern \"C\" int fn_b() { return 23; }\n");
    p.write(
        "main.cpp",
        "extern \"C\" int fn_a();\nextern \"C\" int fn_b();\nint main() { return fn_a() + fn_b(); }\n",
    );
    let input = load_input(
        &p,
        &cpp_manifest(r#"["a_b/util.cpp","a/b_util.cpp","main.cpp"]"#, ""),
    );
    let exe = p.path("nocollide.bin");
    Session::new()
        .build_native_artifact(
            &input,
            &exe,
            &build_req(EmitKind::Executable, false, 0, &p.path("c")),
        )
        .expect("build and link colliding sanitized stems");
    let run = Command::new(&exe).output().expect("run nocollide.bin");
    assert_eq!(run.status.code(), Some(42));
}

// Milestone 3B.3-fix P1-2: namespace + extern "C" ABI extraction and ABI-CC-10 unwind checks
#[test]
fn test_v2_bridge_cpp_fix_p1_2_namespace_extern_c_abi_and_unwind() {
    for (tag, body, sym) in [
        (
            "ns-outer",
            "namespace x { extern \"C\" int foo() { throw 1; } }\n",
            "foo",
        ),
        (
            "ns-inner",
            "extern \"C\" { namespace x { int bar() { throw 1; } } }\n",
            "bar",
        ),
        (
            "nested-extern-c",
            "extern \"C\" { extern \"C\" { int baz() { throw 1; } } }\n",
            "baz",
        ),
    ] {
        let p = TempProject::new(&format!("fix-p1-2-{tag}"));
        p.write(
            "main.c",
            &format!("extern int {sym}(void);\nint main(void) {{ return {sym}(); }}\n"),
        );
        p.write("mod.cpp", body);
        let m = mixed_manifest(
            "c_app",
            r#"[{"id":"c_app","language_profile":"c","files":["main.c"]},{"id":"cpp_mod","language_profile":"cpp","files":["mod.cpp"]}]"#,
        );
        let input = load_input(&p, &m);
        let chk = Session::new().check(&input);
        assert!(!chk.ok, "{tag}: expected check failure");
        assert!(
            chk.diagnostics
                .iter()
                .any(|d| d.code == "E-ABI-UNWIND-UNSUPPORTED" && d.message.contains(sym)),
            "{tag}: expected E-ABI-UNWIND-UNSUPPORTED for {sym}, got {:?}",
            chk.diagnostics
        );
    }

    let p_ok = TempProject::new("fix-p1-2-clean");
    p_ok.write(
        "main.c",
        "extern int foo(void);\nextern int bar(void);\nextern int baz(void);\nint main(void) { return foo() + bar() + baz(); }\n",
    );
    p_ok.write(
        "mod.cpp",
        "namespace x { extern \"C\" int foo() { return 10; } }\nextern \"C\" { namespace y { int bar() { return 12; } } }\nextern \"C\" { extern \"C\" { int baz() { return 20; } } }\n",
    );
    let m_ok = mixed_manifest(
        "c_app",
        r#"[{"id":"c_app","language_profile":"c","files":["main.c"]},{"id":"cpp_mod","language_profile":"cpp","files":["mod.cpp"]}]"#,
    );
    load_input(&p_ok, &m_ok);
    let dump = Command::new(utiny_bin())
        .args([
            "abi",
            "dump",
            "--manifest",
            p_ok.path("project.json").to_str().unwrap(),
        ])
        .output()
        .expect("utiny abi dump");
    assert!(
        dump.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&dump.stderr)
    );
    let dump_str = String::from_utf8_lossy(&dump.stdout);
    for sym in ["foo", "bar", "baz"] {
        assert!(
            dump_str.contains(sym),
            "expected `{sym}` in abi dump:\n{dump_str}"
        );
    }
}

// Milestone 3B.3-fix P1-3: function-try-block catch throw must emit E-ABI-UNWIND-UNSUPPORTED
#[test]
fn test_v2_bridge_cpp_fix_p1_3_function_try_block_catch_throw() {
    let p = TempProject::new("fix-p1-3");
    p.write(
        "main.c",
        "extern int f(void);\nint main(void) { return f(); }\n",
    );
    p.write(
        "mod.cpp",
        "extern \"C\" int f() try { return 1; } catch (...) { throw 2; }\n",
    );
    let m = mixed_manifest(
        "c_app",
        r#"[{"id":"c_app","language_profile":"c","files":["main.c"]},{"id":"cpp_mod","language_profile":"cpp","files":["mod.cpp"]}]"#,
    );
    let input = load_input(&p, &m);
    let chk = Session::new().check(&input);
    assert!(!chk.ok, "expected function-try-block catch throw to fail");
    assert!(
        chk.diagnostics
            .iter()
            .any(|d| d.code == "E-ABI-UNWIND-UNSUPPORTED"),
        "expected E-ABI-UNWIND-UNSUPPORTED, got {:?}",
        chk.diagnostics
    );
}

// Milestone 3B.3-fix P2: UTINY_CXX=g++, trailing slash include/, .inl staging, trimmed --std
#[test]
fn test_v2_bridge_cpp_fix_p2_toolchain_include_inl_and_std() {
    let p = TempProject::new("fix-p2");
    p.write("include/val.inl", "return 42;\n");
    p.write("main.cpp", "int main() {\n#include \"val.inl\"\n}\n");
    p.write(
        "project.json",
        &cpp_manifest(
            r#"["main.cpp"]"#,
            r#","include_dirs":["include"],"std":" c++20 ""#,
        ),
    );
    let manifest = p.path("project.json").to_str().unwrap().to_owned();

    // Non-clang UTINY_CXX=g++ must fail with E-CPP-TOOLCHAIN.
    let bad_cxx = Command::new(utiny_bin())
        .env("UTINY_CXX", "g++")
        .args(["check", "--manifest", &manifest, "--error-format", "json"])
        .output()
        .expect("utiny check with UTINY_CXX=g++");
    assert!(!bad_cxx.status.success());
    let err_out = format!(
        "{}{}",
        String::from_utf8_lossy(&bad_cxx.stdout),
        String::from_utf8_lossy(&bad_cxx.stderr)
    );
    assert!(
        err_out.contains("E-CPP-TOOLCHAIN"),
        "expected E-CPP-TOOLCHAIN, got:\n{err_out}"
    );

    // Valid build with trailing slash include/, .inl file, and padded std string.
    let input = ProjectInput::from_manifest_file(p.path("project.json"))
        .expect("manifest with padded std and trailing slash include_dirs");
    let exe = p.path("p2.bin");
    Session::new()
        .build_native_artifact(
            &input,
            &exe,
            &build_req(EmitKind::Executable, false, 0, &p.path("c")),
        )
        .expect("build with include/ and .inl");
    let run = Command::new(&exe).output().expect("run p2.bin");
    assert_eq!(run.status.code(), Some(42));
}

#[test]
fn test_v2_w7c_fix_alignas_struct_abi_mismatch() {
    let cases = [
        (
            "mid-aligned-attr",
            "struct __attribute__((aligned(16))) Foo { int x; };\nextern \"C\" int take_foo(struct Foo f) { return f.x; }\n",
        ),
        (
            "tail-aligned-attr",
            "struct Foo { int x; } __attribute__((aligned(16)));\nextern \"C\" int take_foo(struct Foo f) { return f.x; }\n",
        ),
        (
            "pragma-pack",
            "#pragma pack(push, 1)\nstruct Foo { int x; };\n#pragma pack(pop)\nextern \"C\" int take_foo(struct Foo f) { return f.x; }\n",
        ),
        (
            "gnu-attr-packed",
            "struct [[gnu::packed]] Foo { int x; };\nextern \"C\" int take_foo(struct Foo f) { return f.x; }\n",
        ),
        (
            "alignas-mid",
            "struct alignas(16) Foo { int x; };\nextern \"C\" int take_foo(struct Foo f) { return f.x; }\n",
        ),
    ];
    for (tag, cpp_src) in cases {
        let p = TempProject::new(&format!("w7c-fix-{tag}"));
        p.write(
            "main.c",
            "struct Foo { int x; };\nextern int take_foo(struct Foo f);\nint main(void) { struct Foo f = { 1 }; return take_foo(f); }\n",
        );
        p.write("mod.cpp", cpp_src);
        let m = mixed_manifest(
            "c_app",
            r#"[{"id":"c_app","language_profile":"c","files":["main.c"]},{"id":"cpp_mod","language_profile":"cpp","files":["mod.cpp"]}]"#,
        );
        let input = load_input(&p, &m);
        let chk = Session::new().check(&input);
        assert!(
            !chk.ok,
            "[{tag}] modified C++ struct must not silently match unaligned C11 struct"
        );
        assert!(
            chk.diagnostics
                .iter()
                .any(|d| d.code == "E-ABI-SIGNATURE-MISMATCH"),
            "[{tag}] expected E-ABI-SIGNATURE-MISMATCH, got {:?}",
            chk.diagnostics
        );
    }
}
