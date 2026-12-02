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
}
