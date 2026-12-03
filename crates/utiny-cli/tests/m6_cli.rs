use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let path = std::env::temp_dir().join(format!(
            "utiny-m6-cli-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }

    fn write(&self, rel: &str, contents: &str) {
        fs::write(self.0.join(rel), contents).expect("write");
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

// TEST-M6-CLI-COMPAT: End-to-end CLI build+run across all 4 profiles (0.1 + 0.2) from cold cache
#[test]
fn test_m6_cli_all_four_profiles_end_to_end() {
    let bin = env!("CARGO_BIN_EXE_utiny");

    // 1. c0-safe/0.1 on utiny-vm32-v1
    let p_c0 = TempDir::new();
    p_c0.write(
        "project.json",
        r#"{"language_profile":"c0-safe/0.1","target":"utiny-vm32-v1","files":["main.c"]}"#,
    );
    p_c0.write("main.c", "int main(void) { return 21 + 21; }\n");
    let art_c0 = p_c0.0.join("c0.utir");
    let b = Command::new(bin)
        .args(["build", "--manifest"])
        .arg(p_c0.0.join("project.json"))
        .arg("--out")
        .arg(&art_c0)
        .output()
        .expect("run cli");
    assert!(
        b.status.success(),
        "c0 build failed: {}",
        String::from_utf8_lossy(&b.stderr)
    );
    fs::remove_file(p_c0.0.join("main.c")).unwrap();
    let r = Command::new(bin)
        .args(["run", "--artifact"])
        .arg(&art_c0)
        .output()
        .expect("run cli");
    assert!(r.status.success());
    let c0_out = String::from_utf8_lossy(&r.stdout);
    assert!(c0_out.contains("target: utiny-vm32-v1"), "{c0_out}");
    assert!(c0_out.contains("language_result: 42"), "{c0_out}");

    // 2. go0/0.1 on utiny-vm32-v1
    let p_go0 = TempDir::new();
    p_go0.write(
        "project.json",
        r#"{"language_profile":"go0/0.1","target":"utiny-vm32-v1","files":["main.go"]}"#,
    );
    p_go0.write("main.go", "package main\nfunc main() {}\n");
    let art_go0 = p_go0.0.join("go0.utir");
    let b = Command::new(bin)
        .args(["build", "--manifest"])
        .arg(p_go0.0.join("project.json"))
        .arg("--out")
        .arg(&art_go0)
        .output()
        .expect("run cli");
    assert!(b.status.success());
    fs::remove_file(p_go0.0.join("main.go")).unwrap();
    let r = Command::new(bin)
        .args(["run", "--artifact"])
        .arg(&art_go0)
        .output()
        .expect("run cli");
    assert!(r.status.success());

    // 3. c11/0.2 on utiny-vm64-v2 (struct + pointer + union + VLA)
    let p_c11 = TempDir::new();
    p_c11.write(
        "project.json",
        r#"{"language_profile":"c11/0.2","target":"utiny-vm64-v2","files":["main.c"]}"#,
    );
    p_c11.write(
        "main.c",
        r#"
struct P { int x; int y; };
union U { unsigned int w; unsigned char b[4]; };
int main(void) {
    struct P p = { 10, 20 };
    struct P *pp = &p;
    pp->y = 30;
    union U u;
    u.w = 0x00000002u;
    int n = 2;
    int vla[n];
    vla[0] = pp->x;
    vla[1] = pp->y + u.b[0];
    return vla[0] + vla[1];
}
"#,
    );
    let art_c11 = p_c11.0.join("c11.utir");
    let b = Command::new(bin)
        .args(["build", "--manifest"])
        .arg(p_c11.0.join("project.json"))
        .arg("--out")
        .arg(&art_c11)
        .output()
        .expect("run cli");
    assert!(
        b.status.success(),
        "c11 build failed: {}",
        String::from_utf8_lossy(&b.stderr)
    );
    fs::remove_file(p_c11.0.join("main.c")).unwrap();
    let r = Command::new(bin)
        .args(["run", "--artifact"])
        .arg(&art_c11)
        .output()
        .expect("run cli");
    assert!(r.status.success());
    let c11_out = String::from_utf8_lossy(&r.stdout);
    assert!(c11_out.contains("target: utiny-vm64-v2"), "{c11_out}");
    assert!(c11_out.contains("language_result: 42"), "{c11_out}");

    // 4. go1/0.2 on utiny-vm64-v2 (map + closure + interface + chan + generics)
    let p_go1 = TempDir::new();
    p_go1.write(
        "project.json",
        r#"{"language_profile":"go1/0.2","target":"utiny-vm64-v2","files":["main.go"]}"#,
    );
    p_go1.write(
        "main.go",
        r#"package main
type Ordered interface { ~int | ~float64 }
func Max[T Ordered](a T, b T) T { if a > b { return a }; return b }
type Shaper interface { Area() int }
type Sq struct { S int }
func (s Sq) Area() int { return s.S * s.S }
func full_check() int {
    ch := make(chan int, 1)
    go func() {
        var sh Shaper = Sq{S: Max(3, 6)}
        m := map[string]int{"area": sh.Area()}
        ch <- m["area"] + 6
    }()
    return <-ch
}
func main() { _ = full_check() }
"#,
    );
    let art_go1 = p_go1.0.join("go1.utir");
    let b = Command::new(bin)
        .args(["build", "--manifest"])
        .arg(p_go1.0.join("project.json"))
        .arg("--out")
        .arg(&art_go1)
        .output()
        .expect("run cli");
    assert!(
        b.status.success(),
        "go1 build failed: {}",
        String::from_utf8_lossy(&b.stderr)
    );
    fs::remove_file(p_go1.0.join("main.go")).unwrap();
    let r = Command::new(bin)
        .args(["run", "--artifact"])
        .arg(&art_go1)
        .output()
        .expect("run cli");
    assert!(r.status.success());

    // 5. 0.3 CLI graph --root (go.mod) and --compile-commands (c11)
    let p_v3g = TempDir::new();
    p_v3g.write("go.mod", "module example.com/cli\n");
    p_v3g.write("main.go", "package main\nfunc main() {}\n");
    let graph_g = Command::new(bin)
        .args(["graph", "--format", "json", "--root"])
        .arg(&p_v3g.0)
        .output()
        .expect("graph root");
    assert!(graph_g.status.success());
    let g_out = String::from_utf8_lossy(&graph_g.stdout);
    assert!(g_out.contains("example.com/cli"), "{g_out}");

    let p_v3c = TempDir::new();
    p_v3c.write("main.c", "int main(void) { return 0; }\n");
    let croot = p_v3c
        .0
        .canonicalize()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    p_v3c.write(
        "compile_commands.json",
        &format!(
            r#"[{{"directory":"{croot}","file":"main.c","arguments":["clang","-c","main.c"]}}]"#
        ),
    );
    let graph_c = Command::new(bin)
        .args(["graph", "--format", "json", "--compile-commands"])
        .arg(p_v3c.0.join("compile_commands.json"))
        .output()
        .expect("graph ccdb");
    assert!(graph_c.status.success());
    let c_out = String::from_utf8_lossy(&graph_c.stdout);
    assert!(c_out.contains("c11/0.3"), "{c_out}");

    // 6. 0.3-M5 CLI --jobs N, --cache-max-bytes, and deterministic byte-identical output + stdout
    let p_m5 = TempDir::new();
    p_m5.write("helper.c", "int add2(int x) { return x + 2; }\n");
    p_m5.write(
        "main.c",
        "#include <stdio.h>\nint add2(int x);\nint main(void) { puts(\"m5-ok\"); return add2(40); }\n",
    );
    p_m5.write(
        "project.json",
        r#"{"language_profile":"c11/0.3","target":"utiny-vm64-v2","files":["helper.c","main.c"],"stdlib":true}"#,
    );
    let m5_manifest = p_m5.0.join("project.json");
    let m5_cache = p_m5.0.join("cache");
    let art_j1 = p_m5.0.join("j1.utir");
    let art_j4 = p_m5.0.join("j4.utir");

    let b1 = Command::new(bin)
        .args(["--cache-dir"])
        .arg(&m5_cache)
        .args(["--jobs", "1", "build", "--manifest"])
        .arg(&m5_manifest)
        .args(["--out"])
        .arg(&art_j1)
        .args(["--full"])
        .output()
        .expect("build j1");
    assert!(
        b1.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&b1.stderr)
    );

    let b4 = Command::new(bin)
        .args(["--cache-dir"])
        .arg(&m5_cache)
        .args(["--cache-max-bytes", "1048576", "build", "--manifest"])
        .arg(&m5_manifest)
        .args(["--out"])
        .arg(&art_j4)
        .args(["--jobs", "4"])
        .output()
        .expect("build j4");
    assert!(
        b4.status.success(),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&b4.stdout),
        String::from_utf8_lossy(&b4.stderr)
    );
    assert_eq!(fs::read(&art_j1).unwrap(), fs::read(&art_j4).unwrap());

    let r_m5 = Command::new(bin)
        .args(["run", "--artifact"])
        .arg(&art_j4)
        .output()
        .expect("run m5");
    assert!(r_m5.status.success());
    let run_stdout = String::from_utf8_lossy(&r_m5.stdout);
    assert!(run_stdout.contains("m5-ok"), "{run_stdout}");
    assert!(run_stdout.contains("language_result: 42"), "{run_stdout}");

    // Invalid --jobs 99 returns usage exit code 2
    let bad_jobs = Command::new(bin)
        .args(["--jobs", "99", "check", "--manifest"])
        .arg(&m5_manifest)
        .output()
        .expect("bad jobs");
    assert_eq!(bad_jobs.status.code(), Some(2));
}
