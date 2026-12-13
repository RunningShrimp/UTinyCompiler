//! C11 6.5.16.1p1 qualified conversions (r2 report R2-10 / action 9):
//! - string literals decay to `char *` (C11 6.4.5), so `char *s = "x";`
//!   must type-check without a qualifier-discard diagnostic (decision 28a),
//! - the qualifier-ADD direction (`char *` -> `const char *`) stays valid,
//! - the qualifier-DISCARD direction (`int *` = `const int *`) stays an
//!   error.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let path = std::env::temp_dir().join(format!(
            "utiny-c11-qual-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }

    fn write(&self, rel: &str, contents: &str) -> PathBuf {
        let full = self.0.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).expect("create parent");
        }
        fs::write(&full, contents).expect("write file");
        full
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn utiny_bin() -> &'static Path {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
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
        let candidate = profile_dir.join(bin_name);
        let needs_build = match (fs::metadata(&candidate), fs::metadata(&exe)) {
            (Ok(bm), Ok(em)) => match (bm.modified().ok(), em.modified().ok()) {
                (Some(b), Some(e)) => b < e,
                _ => true,
            },
            _ => true,
        };
        if needs_build {
            let status = Command::new("cargo")
                .current_dir(env!("CARGO_MANIFEST_DIR"))
                .args(["build", "--locked", "-p", "utiny-cli", "--bin", "utiny"])
                .status()
                .expect("build utiny bin");
            assert!(status.success(), "cargo build --bin utiny failed");
        }
        candidate
    })
}

fn c_project(tag: &str, main_c: &str) -> TempProject {
    let p = TempProject::new(tag);
    p.write("main.c", main_c);
    p.write(
        "project.json",
        r#"{"language_profile": "c11/0.3", "target": "utiny-vm64-v2", "files": ["main.c"]}"#,
    );
    p
}

fn check_project(dir: &Path) -> (i32, String) {
    let out = Command::new(utiny_bin())
        .args([
            "check",
            "--manifest",
            dir.join("project.json").to_str().unwrap(),
            "--error-format",
            "short",
            "--max-errors",
            "1024",
        ])
        .output()
        .expect("run utiny check");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    (out.status.code().unwrap_or(-1), text)
}

#[test]
fn c11_string_literal_initializes_char_pointer() {
    // C11 6.4.5: a string literal has type array of char; after array
    // decay `char *s = "hello";` is an exact pointer assignment, not a
    // const-qualifier discard (decision 28a / report R2-10).
    let p = c_project(
        "lit-charp",
        r#"int main(void) {
    char *s = "hello";
    return s[1] == 'e' ? 7 : 3;
}
"#,
    );
    let (code, text) = check_project(&p.0);
    assert_eq!(
        code, 0,
        "char *s = string literal must type-check; got exit {code}: {text}"
    );
}

#[test]
fn c11_string_literal_initializes_const_char_pointer() {
    // C11 6.5.16.1p1: adding a qualifier to the pointed-to type
    // (`char *` -> `const char *`) is a valid implicit conversion.
    let p = c_project(
        "lit-constcharp",
        r#"int main(void) {
    const char *p = "hello";
    return p[0] == 'h' ? 5 : 2;
}
"#,
    );
    let (code, text) = check_project(&p.0);
    assert_eq!(
        code, 0,
        "const char *p = string literal must type-check; got exit {code}: {text}"
    );
}

#[test]
fn c11_string_literal_passes_to_const_char_parameter() {
    // Same qualifier-add rule through a call argument.
    let p = c_project(
        "lit-param",
        r#"static int first(const char *s) { return s[0]; }
int main(void) {
    return first("abc") == 'a' ? 9 : 4;
}
"#,
    );
    let (code, text) = check_project(&p.0);
    assert_eq!(
        code, 0,
        "string literal to const char * param must type-check; got exit {code}: {text}"
    );
}

#[test]
fn c11_qualifier_discard_assignment_still_rejected() {
    // C11 6.5.16.1p1 negative arm: `int *` may not receive `const int *`.
    let p = c_project(
        "discard",
        r#"int main(void) {
    const int k = 9;
    int *bad = &k;
    return *bad;
}
"#,
    );
    let (code, text) = check_project(&p.0);
    assert_ne!(
        code, 0,
        "const-discard assignment must stay rejected: {text}"
    );
    assert!(
        text.contains("E-TYPE-QUALIFIER-DISCARD"),
        "expected E-TYPE-QUALIFIER-DISCARD in diagnostics: {text}"
    );
}
