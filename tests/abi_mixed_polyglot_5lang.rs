//! Milestone 4C.2: 5-language unified `utiny.abi.v1` workspace and Tier-2 Cross-LTO verification.

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use utiny_backend_llvm::spi::EmitKind;
use utiny_compiler::ProjectInput;
use utiny_driver::Session;
use utiny_driver::artifact_io::NativeBuildRequest;

const HOST_TRIPLE: &str = match (cfg!(target_os = "macos"), cfg!(target_arch = "aarch64")) {
    (true, true) => "aarch64-apple-darwin",
    (false, true) => "aarch64-unknown-linux-gnu",
    (true, false) => "x86_64-apple-darwin",
    (false, false) => "x86_64-unknown-linux-gnu",
};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str, manifest: &str, files: &[(&str, &str)]) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let root = std::env::temp_dir().join(format!(
            "utiny-poly5-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("create temp root");
        for (rel, body) in files {
            let full = root.join(rel);
            if let Some(parent) = full.parent() {
                fs::create_dir_all(parent).expect("create parent dir");
            }
            fs::write(&full, body).expect("write fixture file");
        }
        fs::write(root.join("project.json"), manifest).expect("write project.json");
        Self(root)
    }

    fn load(&self) -> ProjectInput {
        ProjectInput::from_manifest_file(self.0.join("project.json")).expect("load manifest")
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

#[test]
fn test_v2_w4_poly5_01_five_language_mixed_lto_and_incremental() {
    // -----------------------------------------------------------------------
    // Part A: Unified 5-language workspace (C11 + C++20 + Rust + Go + Py-AOT)
    // -----------------------------------------------------------------------
    let modules_5 = r#"[
        {"id":"c_app","language_profile":"c11/0.3","files":["src/main.c"]},
        {"id":"cpp_mod","language_profile":"cpp20/0.1","files":["src/calc.cpp"]},
        {"id":"rs_mod","language_profile":"rust2024/0.1","files":["src/lib.rs"]},
        {"id":"go_mod","language_profile":"go1/0.3","files":["src/offset.go"]},
        {"id":"py_mod","language_profile":"py3/0.1","files":["src/hot.py"]}
    ]"#;
    let manifest_5 = format!(
        r#"{{"schema_version":2,"abi":"utiny.abi.v1","language_profile":"c11/0.3","target":"native","target_triple":"{HOST_TRIPLE}","entry_module":"c_app","stdlib":true,"modules":{modules_5}}}"#
    );

    let main_c = r#"#include <stdio.h>
#include <stdint.h>

extern int cpp_compute(int x);
extern int rust_scale(int x);
extern int go_offset(int x);
extern int64_t py_hot(int64_t x);

int c_mix_add(int a, int b) {
    return a + b + 5;
}

int main(void) {
    int from_cpp = cpp_compute(10);      /* c_mix_add(10, 3) * 2 = 36 */
    int from_rs = rust_scale(from_cpp);  /* 36 * 3 = 108 */
    int from_go = go_offset(from_rs);    /* 108 + 7 = 115 */
    int64_t from_py = py_hot(from_go);   /* 115 * 2 + 1 = 231 */
    printf("POLY5:%lld\n", (long long)from_py);
    return (from_py == 231) ? 0 : 1;
}
"#;
    let calc_cpp = r#"extern "C" int c_mix_add(int a, int b);

extern "C" int cpp_compute(int x) {
    return c_mix_add(x, 3) * 2;
}
"#;
    let lib_rs = r#"#[unsafe(no_mangle)]
pub extern "C" fn rust_scale(x: i32) -> i32 {
    x * 3
}
"#;
    let offset_go = r#"package main

import "C"

//export go_offset
func go_offset(x C.int) C.int {
	return x + 7
}

func main() {}
"#;
    let hot_py = r#"def py_hot(x: int) -> int:
    return x * 2 + 1
"#;

    let p5 = TempProject::new(
        "5lang",
        &manifest_5,
        &[
            ("src/main.c", main_c),
            ("src/calc.cpp", calc_cpp),
            ("src/lib.rs", lib_rs),
            ("src/offset.go", offset_go),
            ("src/hot.py", hot_py),
        ],
    );
    let in5 = p5.load();
    let cache_dir = p5.path(".cache");
    let exe5 = p5.path("poly5.bin");

    // 1. Deterministic `utiny abi dump` and `utiny abi header` covering all 5 modules.
    let dump1 = Session::with_cache_dir(cache_dir.clone())
        .abi_manifest(&in5)
        .expect("5-lang abi dump 1");
    let dump2 = Session::with_cache_dir(cache_dir.clone())
        .abi_manifest(&in5)
        .expect("5-lang abi dump 2");
    assert_eq!(dump1, dump2, "abi dump must be deterministic");
    let dump_json: serde_json::Value = serde_json::from_str(&dump1).expect("valid JSON");
    assert_eq!(dump_json["abi"], "utiny.abi.v1");
    for sym in [
        "c_mix_add",
        "cpp_compute",
        "rust_scale",
        "go_offset",
        "py_hot",
    ] {
        assert!(
            dump_json["symbols"]
                .as_array()
                .expect("symbols array")
                .iter()
                .any(|e| e["symbol"] == sym),
            "abi dump missing symbol `{sym}`:\n{dump1}"
        );
    }

    let hdr1 = Session::with_cache_dir(cache_dir.clone())
        .abi_header(&in5)
        .expect("5-lang abi header 1");
    let hdr2 = Session::with_cache_dir(cache_dir)
        .abi_header(&in5)
        .expect("5-lang abi header 2");
    assert_eq!(hdr1, hdr2, "abi header must be deterministic");
    for sym in [
        "c_mix_add",
        "cpp_compute",
        "rust_scale",
        "go_offset",
        "py_hot",
    ] {
        assert!(hdr1.contains(sym), "abi header missing `{sym}`:\n{hdr1}");
    }

    // 2. Cold native build & run (non-LTO because rustc bundles LLVM 23 and Go emits c-archive).
    let build_cache = p5.path(".build-cache");
    let req_cold = NativeBuildRequest {
        emit: EmitKind::Executable,
        target_triple: Some(HOST_TRIPLE.to_owned()),
        cache_dir: Some(build_cache.clone()),
        ..NativeBuildRequest::default()
    };
    let cold_res = Session::with_cache_dir(build_cache.clone())
        .build_native_artifact(&in5, &exe5, &req_cold)
        .expect("5-lang native build must succeed");
    assert_eq!(
        cold_res.reuse.modules.hits, 0,
        "cold build must have 0 hits"
    );
    let run_cold = Command::new(&exe5).output().expect("run poly5 cold");
    assert_eq!(run_cold.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&run_cold.stdout), "POLY5:231\n");

    // 3. Warm incremental rebuild hits cache (`hits >= 4`, `misses == 0`) with identical output.
    let exe5_warm = p5.path("poly5_warm.bin");
    let warm_res = Session::with_cache_dir(build_cache.clone())
        .build_native_artifact(&in5, &exe5_warm, &req_cold)
        .expect("5-lang warm incremental build must succeed");
    assert!(
        warm_res.reuse.modules.hits >= 4 && warm_res.reuse.modules.misses == 0,
        "expected warm hits >= 4 and misses == 0, got: {:?}",
        warm_res.reuse.modules
    );
    let run_warm = Command::new(&exe5_warm).output().expect("run poly5 warm");
    assert_eq!(run_warm.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&run_warm.stdout), "POLY5:231\n");

    // 4. --lto on 5-language workspace fails closed due to Rust LLVM 23 skew (no partial artifact).
    let exe5_lto = p5.path("poly5_lto.bin");
    let req_lto_5 = NativeBuildRequest {
        lto: true,
        ..req_cold.clone()
    };
    let lto_5_err = Session::with_cache_dir(build_cache)
        .build_native_artifact(&in5, &exe5_lto, &req_lto_5)
        .expect_err("5-lang --lto must fail closed on Rust LLVM version skew");
    assert!(
        lto_5_err
            .diagnostics
            .iter()
            .any(|d| d.code == "E-NATIVE-TOOLCHAIN-FAILED"),
        "expected E-NATIVE-TOOLCHAIN-FAILED, got: {:?}",
        lto_5_err.diagnostics
    );
    assert!(
        !exe5_lto.exists(),
        "failed --lto build must not publish exe"
    );

    // -----------------------------------------------------------------------
    // Part B: Tier-2 Cross-LTO on all 3 LLVM-18 IR languages (C11+C++20+Py-AOT)
    // -----------------------------------------------------------------------
    let modules_3 = r#"[
        {"id":"c_app","language_profile":"c11/0.3","files":["src/main.c"]},
        {"id":"cpp_mod","language_profile":"cpp20/0.1","files":["src/calc.cpp"]},
        {"id":"py_mod","language_profile":"py3/0.1","files":["src/hot.py"]}
    ]"#;
    let manifest_3 = format!(
        r#"{{"schema_version":2,"abi":"utiny.abi.v1","language_profile":"c11/0.3","target":"native","target_triple":"{HOST_TRIPLE}","entry_module":"c_app","stdlib":true,"modules":{modules_3}}}"#
    );
    let main_c3 = r#"#include <stdio.h>
#include <stdint.h>

extern int cpp_compute(int x);
extern int64_t py_hot(int64_t x);

int c_mix_add(int a, int b) {
    return a + b + 5;
}

int main(void) {
    int64_t v = py_hot(cpp_compute(10)); /* py_hot(36) = 73 */
    printf("LTO3:%lld\n", (long long)v);
    return (v == 73) ? 0 : 1;
}
"#;
    let p3 = TempProject::new(
        "lto3",
        &manifest_3,
        &[
            ("src/main.c", main_c3),
            ("src/calc.cpp", calc_cpp),
            ("src/hot.py", hot_py),
        ],
    );
    let in3 = p3.load();
    let lto3_cache = p3.path(".cache");
    let exe3 = p3.path("lto3.bin");
    let req_lto_3 = NativeBuildRequest {
        emit: EmitKind::Executable,
        target_triple: Some(HOST_TRIPLE.to_owned()),
        opt_level: 2,
        lto: true,
        cache_dir: Some(lto3_cache.clone()),
        ..NativeBuildRequest::default()
    };
    Session::with_cache_dir(lto3_cache)
        .build_native_artifact(&in3, &exe3, &req_lto_3)
        .expect("C11 + C++20 + Python-AOT Cross-LTO build must succeed");
    let run3 = Command::new(&exe3).output().expect("run lto3");
    assert_eq!(run3.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&run3.stdout), "LTO3:73\n");
}
