//! M1 Strict TDD Suite for ADR-017: Polyglot `utiny.ir.v2` & `native` Extensions
//! and `utiny-core` Offline Workspace Discovery (`pyproject.toml`, `CMakeLists.txt`, `Cargo.toml`).

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use utiny_base::workspace_model::DiscoveryMode;
use utiny_driver::workspace::ProjectInput;

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let dir = std::env::temp_dir().join(format!(
            "utiny-m1-polyglot-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }

    fn write(&self, rel: &str, content: &str) -> PathBuf {
        let p = self.0.join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).expect("create parent");
        }
        fs::write(&p, content).expect("write file");
        p
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

// ============================================================================
// 6. Offline Workspace Discovery (pyproject.toml / CMakeLists.txt / Cargo.toml / C++ compile_commands)
// ============================================================================

#[test]
fn test_core_offline_discovery_polyglot_manifests() {
    // 1. Python pyproject.toml offline discovery
    let py_dir = TempDir::new("py");
    py_dir.write(
        "pyproject.toml",
        "[project]\nname = \"demo_py\"\nversion = \"0.1.0\"\n",
    );
    py_dir.write("src/demo_py/__init__.py", "");
    py_dir.write(
        "src/demo_py/mathx.py",
        "def add(a: int, b: int) -> int:\n    return a + b\n",
    );
    py_dir.write(
        "src/demo_py/main.py",
        "from demo_py.mathx import add\nprint(add(2, 3))\n",
    );
    let py_proj = ProjectInput::from_auto_root(py_dir.0.clone()).expect("discover pyproject.toml");
    assert_eq!(py_proj.manifest.language_profile, "python");
    assert_eq!(
        py_proj.workspace.as_ref().unwrap().discovery,
        DiscoveryMode::PyProject
    );
    assert_eq!(py_proj.manifest.files.len(), 3);

    // 2. C++ CMakeLists.txt offline discovery
    let cpp_dir = TempDir::new("cpp");
    cpp_dir.write(
        "CMakeLists.txt",
        "cmake_minimum_required(VERSION 3.16)\nproject(demo_cpp CXX)\ninclude_directories(include)\nadd_executable(app src/main.cpp src/util.cpp)\n",
    );
    cpp_dir.write("include/util.hpp", "int add(int a, int b);\n");
    cpp_dir.write(
        "src/util.cpp",
        "#include \"util.hpp\"\nint add(int a, int b) { return a + b; }\n",
    );
    cpp_dir.write(
        "src/main.cpp",
        "#include \"util.hpp\"\nint main() { return add(1, 2); }\n",
    );
    let cpp_proj =
        ProjectInput::from_auto_root(cpp_dir.0.clone()).expect("discover CMakeLists.txt");
    assert_eq!(cpp_proj.manifest.language_profile, "cpp");
    assert_eq!(
        cpp_proj.workspace.as_ref().unwrap().discovery,
        DiscoveryMode::CMake
    );
    assert_eq!(
        cpp_proj.manifest.files,
        vec!["src/main.cpp".to_owned(), "src/util.cpp".to_owned()]
    );
    assert_eq!(
        cpp_proj.workspace.as_ref().unwrap().include_dirs,
        vec!["include".to_owned()]
    );

    // 3. C++ compile_commands.json auto-selects cpp when .cpp TUs are listed
    let cc_dir = TempDir::new("cpp-ccdb");
    cc_dir.write("main.cpp", "int main() { return 0; }\n");
    let cc_json = serde_json::json!([{
        "directory": cc_dir.0.to_str().unwrap(),
        "file": "main.cpp",
        "arguments": ["clang++", "-std=c++20", "-c", "main.cpp"]
    }]);
    cc_dir.write("compile_commands.json", &cc_json.to_string());
    let cc_proj = ProjectInput::from_auto_root(cc_dir.0.clone()).expect("discover cpp ccdb");
    assert_eq!(cc_proj.manifest.language_profile, "cpp");

    // 4. Rust Cargo.toml offline discovery (single crate)
    let rs_dir = TempDir::new("rust");
    rs_dir.write(
        "Cargo.toml",
        "[package]\nname = \"demo_rs\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    );
    rs_dir.write("src/lib.rs", "pub fn answer() -> i32 { 42 }\n");
    rs_dir.write("src/main.rs", "fn main() { println!(\"{}\", 42); }\n");
    let rs_proj = ProjectInput::from_auto_root(rs_dir.0.clone()).expect("discover Cargo.toml");
    assert_eq!(rs_proj.manifest.language_profile, "rust");
    assert_eq!(
        rs_proj.workspace.as_ref().unwrap().discovery,
        DiscoveryMode::CargoToml
    );
    assert_eq!(
        rs_proj.manifest.files,
        vec!["src/lib.rs".to_owned(), "src/main.rs".to_owned()]
    );
    let _ = BTreeMap::<String, String>::new();
}
