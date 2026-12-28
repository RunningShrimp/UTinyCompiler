//! Mixed Rust + UTiny-C workspaces over `utiny.abi.v1` and `CompilationMode::NativeBridge`.

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Once;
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

const RUST_MODULES: &str = r#"[{"id":"app","language_profile":"c11/0.3","files":["src/main.c"]},{"id":"calc","language_profile":"rust2024/0.1","files":["src/lib.rs"]}]"#;

const PURE_RUST_MODULES: &str =
    r#"[{"id":"solo","language_profile":"rust2024/0.1","files":["src/main.rs"]}]"#;

const RUST_LIB_RS: &str = r#"#[unsafe(no_mangle)]
pub extern "C" fn rust_checksum(value: i32) -> i32 {
    value * 2 + 1
}
"#;

const RUST_PRIVATE_LIB_RS: &str = r#"extern "C" fn rust_checksum(value: i32) -> i32 {
    value * 2 + 1
}

pub fn unannotated_checksum(value: i32) -> i32 {
    value * 2 + 1
}

#[unsafe(no_mangle)]
extern "C" fn non_pub_no_mangle_export(value: i32) -> i32 {
    value + 1
}
"#;

const RUST_MAIN_C: &str = r#"extern int rust_checksum(int value);

int main(void) {
    if (rust_checksum(20) != 41) {
        return 1;
    }
    return 0;
}
"#;

const RUST_MISMATCH_C: &str = r#"extern double rust_checksum(int value);

int main(void) {
    return (int)rust_checksum(20);
}
"#;

const RUST_BIDIR_LIB_RS: &str = r#"unsafe extern "C" {
    fn c_helper(x: i32) -> i32;
}

#[unsafe(no_mangle)]
pub extern "C" fn rust_compute(value: i32) -> i32 {
    let doubled = value * 2;
    let from_c = unsafe { c_helper(doubled) };
    from_c + 3
}
"#;

const RUST_BIDIR_MAIN_C: &str = r#"extern int rust_compute(int value);

int c_helper(int x) {
    return x + 10;
}

int main(void) {
    if (rust_compute(15) != 43) {
        return 1;
    }
    return 0;
}
"#;

const RUST_PURE_MAIN_RS: &str = r#"fn main() {
    let x = 6;
    let y = x * 7;
    println!("{y}");
}
"#;

fn ensure_profiles() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let _ = utiny_frontends::registry::FrontendRegistry::builtin();
    });
}

fn manifest(modules: &str, target: &str, triple: Option<&str>, entry: &str) -> String {
    let triple_field = triple
        .map(|t| format!(r#""target_triple":"{t}","#))
        .unwrap_or_default();
    format!(
        r#"{{"schema_version":2,"abi":"utiny.abi.v1","language_profile":"c11/0.3","target":"{target}",{triple_field}"entry_module":"{entry}","include_dirs":["include"],"stdlib":true,"modules":{modules}}}"#
    )
}

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str, manifest: &str, files: &[(&str, &str)]) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let root = std::env::temp_dir().join(format!(
            "utiny-abi-mixed-rust-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("create temp dir");
        for (rel, text) in files {
            let path = root.join(rel);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).expect("create parent dir");
            }
            fs::write(&path, text).expect("write fixture file");
        }
        fs::write(root.join("project.json"), manifest).expect("write project.json");
        Self(root)
    }

    fn load(&self) -> ProjectInput {
        ProjectInput::from_manifest_file(self.0.join("project.json")).expect("manifest must load")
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
fn test_abi_mixed_rust_01_builds_and_runs_c_main_with_rust_module() {
    ensure_profiles();
    let p = TempProject::new(
        "01",
        &manifest(RUST_MODULES, "native", Some(HOST_TRIPLE), "app"),
        &[("src/lib.rs", RUST_LIB_RS), ("src/main.c", RUST_MAIN_C)],
    );
    let input = p.load();
    let out = Session::new().check(&input);
    assert!(
        out.ok,
        "rust bridge module must check cleanly; diagnostics: {:?}",
        out.diagnostics
            .iter()
            .map(|d| format!("{} {}", d.code, d.message))
            .collect::<Vec<_>>()
    );
    let exe = p.path("app.bin");
    let request = NativeBuildRequest {
        emit: EmitKind::Executable,
        target_triple: Some(HOST_TRIPLE.to_owned()),
        cache_dir: Some(p.path(".cache")),
        ..NativeBuildRequest::default()
    };
    Session::new()
        .build_native_artifact(&input, &exe, &request)
        .expect("mixed C + rust native build must succeed");
    let run = Command::new(&exe).output().expect("run mixed C + rust exe");
    assert_eq!(
        run.status.code(),
        Some(0),
        "C main must observe rust_checksum(20) == 41; stderr: {}",
        String::from_utf8_lossy(&run.stderr)
    );
}

#[test]
fn test_abi_mixed_rust_02_pure_rust_workspace_checks_builds_and_runs() {
    ensure_profiles();
    let p = TempProject::new(
        "02",
        &manifest(PURE_RUST_MODULES, "native", Some(HOST_TRIPLE), "solo"),
        &[("src/main.rs", RUST_PURE_MAIN_RS)],
    );
    let input = p.load();
    let out = Session::new().check(&input);
    assert!(
        out.ok,
        "pure rust workspace must check cleanly; diagnostics: {:?}",
        out.diagnostics
            .iter()
            .map(|d| format!("{} {}", d.code, d.message))
            .collect::<Vec<_>>()
    );
    let exe = p.path("solo.bin");
    let request = NativeBuildRequest {
        emit: EmitKind::Executable,
        target_triple: Some(HOST_TRIPLE.to_owned()),
        cache_dir: Some(p.path(".cache")),
        ..NativeBuildRequest::default()
    };
    Session::new()
        .build_native_artifact(&input, &exe, &request)
        .expect("pure rust native build must succeed");
    let run = Command::new(&exe).output().expect("run pure rust exe");
    assert_eq!(run.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&run.stdout), "42\n");
}

#[test]
fn test_abi_mixed_rust_03_private_fn_is_not_exported() {
    ensure_profiles();
    let p = TempProject::new(
        "03",
        &manifest(RUST_MODULES, "native", Some(HOST_TRIPLE), "app"),
        &[
            ("src/lib.rs", RUST_PRIVATE_LIB_RS),
            ("src/main.c", RUST_MAIN_C),
        ],
    );
    let input = p.load();
    let header = Session::new()
        .abi_header(&input)
        .expect("abi_header must succeed");
    assert!(
        !header.contains("rust_checksum"),
        "private fn must not appear in ABI header:\n{header}"
    );
    assert!(
        !header.contains("unannotated_checksum"),
        "unannotated pub fn must not appear in ABI header:\n{header}"
    );
    assert!(
        header.contains("int32_t non_pub_no_mangle_export(int32_t"),
        "non-pub #[unsafe(no_mangle)] extern \"C\" fn IS exported by rustc:\n{header}"
    );

    // Also verify missing pub/extern C export causes link failure.
    let p2 = TempProject::new(
        "03b",
        &manifest(RUST_MODULES, "native", Some(HOST_TRIPLE), "app"),
        &[
            (
                "src/lib.rs",
                "fn rust_checksum(value: i32) -> i32 { value * 2 + 1 }\n",
            ),
            ("src/main.c", RUST_MAIN_C),
        ],
    );
    let exe = p2.path("app.bin");
    let request = NativeBuildRequest {
        emit: EmitKind::Executable,
        target_triple: Some(HOST_TRIPLE.to_owned()),
        cache_dir: Some(p2.path(".cache")),
        ..NativeBuildRequest::default()
    };
    let err = Session::new()
        .build_native_artifact(&p2.load(), &exe, &request)
        .expect_err("private rust fn must not satisfy C extern");
    let text = format!("{err:?}");
    assert!(
        text.contains("E-LINK-UNRESOLVED-SYMBOL")
            || text.contains("E-ABI-SYMBOL-NOT-EXPORTED")
            || (text.contains("E-NATIVE-LINKER-FAILED") && text.contains("rust_checksum")),
        "linker must report missing export rust_checksum, got: {text}"
    );
    assert!(!exe.exists(), "failed link must not publish output binary");
}

#[test]
fn test_abi_mixed_rust_04_bidirectional_c_calls_rust_calls_c() {
    ensure_profiles();
    let p = TempProject::new(
        "04",
        &manifest(RUST_MODULES, "native", Some(HOST_TRIPLE), "app"),
        &[
            ("src/lib.rs", RUST_BIDIR_LIB_RS),
            ("src/main.c", RUST_BIDIR_MAIN_C),
        ],
    );
    let input = p.load();
    let out = Session::new().check(&input);
    assert!(
        out.ok,
        "bidirectional C <-> Rust check failed: {:?}",
        out.diagnostics
            .iter()
            .map(|d| format!("{} {}", d.code, d.message))
            .collect::<Vec<_>>()
    );
    let exe = p.path("bidir.bin");
    let request = NativeBuildRequest {
        emit: EmitKind::Executable,
        target_triple: Some(HOST_TRIPLE.to_owned()),
        cache_dir: Some(p.path(".cache")),
        ..NativeBuildRequest::default()
    };
    Session::new()
        .build_native_artifact(&input, &exe, &request)
        .expect("bidirectional C <-> Rust build must succeed");
    let run = Command::new(&exe).output().expect("run bidir exe");
    assert_eq!(
        run.status.code(),
        Some(0),
        "expected rust_compute(15) == c_helper(30)+3 == 43; stderr: {}",
        String::from_utf8_lossy(&run.stderr)
    );
}

#[test]
fn test_abi_mixed_rust_05_signature_mismatch_and_abi_header_dump() {
    ensure_profiles();
    let p_ok = TempProject::new(
        "05-ok",
        &manifest(RUST_MODULES, "native", Some(HOST_TRIPLE), "app"),
        &[("src/lib.rs", RUST_LIB_RS), ("src/main.c", RUST_MAIN_C)],
    );
    let ok_input = p_ok.load();
    let hdr = Session::new()
        .abi_header(&ok_input)
        .expect("abi header must succeed");
    assert!(
        hdr.contains("int32_t rust_checksum(int32_t"),
        "expected rust_checksum prototype in utiny_abi.h:\n{hdr}"
    );
    let dump = Session::new()
        .abi_manifest(&ok_input)
        .expect("abi dump must succeed");
    let val: serde_json::Value = serde_json::from_str(&dump).expect("valid ABI manifest JSON");
    assert_eq!(val["abi"], "utiny.abi.v1");
    let sym = val["symbols"]
        .as_array()
        .expect("symbols array")
        .iter()
        .find(|s| s["symbol"] == "rust_checksum")
        .expect("rust_checksum in abi dump");
    assert_eq!(sym["params"], serde_json::json!(["i32"]));
    assert_eq!(sym["results"], serde_json::json!(["i32"]));

    let p_bad = TempProject::new(
        "05-bad",
        &manifest(RUST_MODULES, "native", Some(HOST_TRIPLE), "app"),
        &[("src/lib.rs", RUST_LIB_RS), ("src/main.c", RUST_MISMATCH_C)],
    );
    let bad_input = p_bad.load();
    let exe = p_bad.path("mismatch.bin");
    let request = NativeBuildRequest {
        emit: EmitKind::Executable,
        target_triple: Some(HOST_TRIPLE.to_owned()),
        cache_dir: Some(p_bad.path(".cache")),
        ..NativeBuildRequest::default()
    };
    let err = Session::new()
        .build_native_artifact(&bad_input, &exe, &request)
        .expect_err("signature mismatch must be rejected statically");
    assert!(
        err.diagnostics
            .iter()
            .any(|d| d.code == "E-ABI-SIGNATURE-MISMATCH"),
        "expected E-ABI-SIGNATURE-MISMATCH, got: {:#?}",
        err.diagnostics
    );
    assert!(
        !exe.exists(),
        "signature mismatch must not publish any output file"
    );
}

#[test]
fn test_abi_mixed_rust_06_mixed_lto_rejects_llvm_version_skew() {
    ensure_profiles();
    let p = TempProject::new(
        "06-lto",
        &manifest(RUST_MODULES, "native", Some(HOST_TRIPLE), "app"),
        &[("src/lib.rs", RUST_LIB_RS), ("src/main.c", RUST_MAIN_C)],
    );
    let input = p.load();
    let exe = p.path("lto.bin");
    let request = NativeBuildRequest {
        emit: EmitKind::Executable,
        target_triple: Some(HOST_TRIPLE.to_owned()),
        cache_dir: Some(p.path(".cache")),
        lto: true,
        ..NativeBuildRequest::default()
    };
    let err = Session::new()
        .build_native_artifact(&input, &exe, &request)
        .expect_err("mixed C + Rust --lto must fail cleanly on LLVM skew");
    assert!(
        err.diagnostics
            .iter()
            .any(|d| d.code == "E-NATIVE-TOOLCHAIN-FAILED"),
        "expected E-NATIVE-TOOLCHAIN-FAILED, got: {:#?}",
        err.diagnostics
    );
    assert!(
        !exe.exists(),
        "rejected mixed LTO must not publish any output file"
    );
}

#[test]
fn test_abi_mixed_rust_07_export_name_and_rust_main_in_mixed() {
    ensure_profiles();
    // P1 #1: #[unsafe(export_name = "custom_c_sym")] participates in ABI header, dump, check & link.
    let rs_export_name = r#"#[unsafe(export_name = "custom_c_sym")]
pub extern "C" fn internal_name(x: i32) -> i32 {
    x * 3 + 1
}
"#;
    let c_export_name = r#"extern int custom_c_sym(int x);
int main(void) {
    return custom_c_sym(10) == 31 ? 0 : 1;
}
"#;
    let p_exp = TempProject::new(
        "07-export-name",
        &manifest(RUST_MODULES, "native", Some(HOST_TRIPLE), "app"),
        &[
            ("src/lib.rs", rs_export_name),
            ("src/main.c", c_export_name),
        ],
    );
    let inp_exp = p_exp.load();
    let hdr = Session::new().abi_header(&inp_exp).expect("abi header");
    assert!(
        hdr.contains("int32_t custom_c_sym(int32_t"),
        "expected custom_c_sym in abi header:\n{hdr}"
    );
    let dump = Session::new().abi_manifest(&inp_exp).expect("abi manifest");
    assert!(
        dump.contains("\"custom_c_sym\""),
        "expected custom_c_sym in abi manifest:\n{dump}"
    );
    let exe_exp = p_exp.path("exp.bin");
    let req = NativeBuildRequest {
        emit: EmitKind::Executable,
        target_triple: Some(HOST_TRIPLE.to_owned()),
        cache_dir: Some(p_exp.path(".cache")),
        ..NativeBuildRequest::default()
    };
    Session::new()
        .build_native_artifact(&inp_exp, &exe_exp, &req)
        .expect("mixed build with unsafe(export_name) must succeed");
    let run = Command::new(&exe_exp).output().expect("run exp.bin");
    assert_eq!(run.status.code(), Some(0));
}

#[test]
fn test_abi_mixed_rust_08_rust_main_in_mixed() {
    ensure_profiles();
    let req = NativeBuildRequest {
        emit: EmitKind::Executable,
        target_triple: Some(HOST_TRIPLE.to_owned()),
        ..NativeBuildRequest::default()
    };
    // P1 #5: mixed workspace with Rust fn main() calling C extern "C".
    let rs_main = r#"unsafe extern "C" {
    fn c_helper(x: i32) -> i32;
}
fn main() {
    let _ = unsafe { c_helper(7) };
}
"#;
    let c_lib = r#"int c_helper(int x) { return x + 1; }"#;
    let mixed_rs_entry = r#"[{"id":"rs_app","language_profile":"rust2024/0.1","files":["src/main.rs"]},{"id":"c_lib","language_profile":"c11/0.3","files":["src/lib.c"]}]"#;
    let p_main = TempProject::new(
        "07-rs-main",
        &manifest(mixed_rs_entry, "native", Some(HOST_TRIPLE), "rs_app"),
        &[("src/main.rs", rs_main), ("src/lib.c", c_lib)],
    );
    let inp_main = p_main.load();
    let chk = Session::new().check(&inp_main);
    assert!(
        chk.ok,
        "mixed workspace with Rust fn main() must check cleanly: {:#?}",
        chk.diagnostics
    );
    let exe_main = p_main.path("rs_main.bin");
    let err = Session::new()
        .build_native_artifact(&inp_main, &exe_main, &req)
        .expect_err("mixed build with Rust fn main() must reject exe emission");
    assert!(
        err.diagnostics
            .iter()
            .any(|d| d.code == "E-ABI-MIXED-UNSUPPORTED"),
        "expected E-ABI-MIXED-UNSUPPORTED, got: {:#?}",
        err.diagnostics
    );
    assert!(
        !exe_main.exists(),
        "rejected build must not create output file"
    );
}
