mod common_bin;

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

struct CliProject(PathBuf);

impl CliProject {
    fn new(profile: &str, filename: &str, source: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "utiny-m1-cli-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        let project = Self(path);
        fs::write(project.0.join(filename), source).unwrap();
        let manifest = serde_json::json!({
            "language_profile": profile,
            "target": "native",
            "files": [filename],
        });
        fs::write(project.0.join("project.json"), manifest.to_string()).unwrap();
        project
    }

    fn run(&self, args: &[&str], expected_exit: i32) -> Output {
        let output = Command::new(common_bin::utiny_bin())
            .current_dir(&self.0)
            .args(args)
            .output()
            .unwrap();
        assert_eq!(
            output.status.code(),
            Some(expected_exit),
            "{args:?}\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        output
    }
}

impl Drop for CliProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

// TEST-M1-CLI: Cold-cache CLI native build & execute for c11/0.2 and go1/0.2
#[test]
fn test_m1_cli_cold_build_and_run_for_c11_and_go1() {
    let c11 = CliProject::new(
        "c11/0.2",
        "main.c",
        "int main(void) { unsigned int u = 1u; int s = -2; double r = u + s; return r > 4294967294.0 ? 42 : 0; }\n",
    );
    let _built = c11.run(
        &["build", "--manifest", "project.json", "--out", "main.bin"],
        0,
    );
    let ran = Command::new(c11.0.join("main.bin")).output().unwrap();
    assert_eq!(ran.status.code(), Some(42));

    let go1 = CliProject::new(
        "go1/0.2",
        "main.go",
        "package main\nfunc main() { var a int32 = 1; var b float32 = float32(a); _ = b }\n",
    );
    let _built_go = go1.run(
        &["build", "--manifest", "project.json", "--out", "go.bin"],
        0,
    );
    let ran_go = Command::new(go1.0.join("go.bin")).output().unwrap();
    assert_eq!(ran_go.status.code(), Some(0));
}
