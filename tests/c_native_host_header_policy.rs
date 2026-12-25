//! r18 card 1: the native C profile (`c11-native/0.5`) compiles hosted
//! user-space programs (Linux build host tools, TinyCore userland), so a
//! header named like a host-dependent libc header must resolve from configured
//! include directories instead of being rejected before lookup. The
//! deterministic VM profiles keep rejecting those headers.

use std::fs;
use std::path::PathBuf;

use utiny_compiler::{ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("utiny-host-hdr-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(path.join("inc")).expect("create include dir");
        Self(path)
    }

    fn write(&self, rel: &str, contents: &str) {
        fs::write(self.0.join(rel), contents).expect("write file");
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn load(p: &TempProject, manifest: &str, src: &str) -> ProjectInput {
    p.write("main.c", src);
    p.write("project.json", manifest);
    ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest")
}

#[test]
fn native_profile_resolves_configured_host_named_header() {
    let p = TempProject::new("native-pthread");
    let input = load(
        &p,
        r#"{"language_profile":"c11-native/0.5","target":"utiny-vm64-v2","include_dirs":["inc"],"files":["main.c"],"stdlib":false}"#,
        "#include <pthread.h>\npthread_t make(void) { return (pthread_t)7; }\nint main(void) { return (int)make() - 7; }\n",
    );
    p.write("inc/pthread.h", "typedef unsigned long pthread_t;\n");
    let out = Session::new().check(&input);
    let msgs: Vec<String> = out
        .diagnostics
        .iter()
        .map(|d| format!("[{}] {}", d.code, d.message))
        .collect();
    assert!(
        out.ok,
        "native profile must resolve configured <pthread.h>, got: {msgs:?}"
    );
}

#[test]
fn vm_profile_still_rejects_host_named_header() {
    let p = TempProject::new("vm-pthread");
    let input = load(
        &p,
        r#"{"language_profile":"c11/0.3","target":"utiny-vm64-v2","files":["main.c"],"stdlib":true}"#,
        "#include <pthread.h>\nint main(void) { return 0; }\n",
    );
    let out = Session::new().check(&input);
    let codes: Vec<&str> = out.diagnostics.iter().map(|d| d.code.as_str()).collect();
    assert!(
        !out.ok && codes.contains(&"E-UNSUPPORTED-FEATURE"),
        "VM profile must keep rejecting <pthread.h>, got: {codes:?}"
    );
}
