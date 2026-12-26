//! Workspace header capture must be limited to the include closure of the
//! manifest sources. A Linux-scale tree carries tens of thousands of
//! unrelated headers (27k+ in linux-7.3.8); hashing and loading all of
//! them per check/build invocation dominated wall time (~50 s in debug
//! for a single TU). The C frontend resolves includes only against the
//! captured header set, so any header outside the lexical include closure
//! of the manifest files can never influence compilation.
//!
//! RED (before the closure fix): `capture_workspace` walked every header
//! under the workspace root, so `orphan/o000.h`..`o399.h` appeared in the
//! snapshot alongside the three headers `main.c` actually includes.

use std::collections::BTreeSet;
use std::fs;
use std::process::id;

use utiny_base::workspace_model::Manifest;
use utiny_base::workspace_model::{DiscoveryMode, WorkspaceConfig};
use utiny_driver::workspace::ProjectInput;

fn write_fixture(root: &std::path::Path) {
    fs::create_dir_all(root.join("inc")).expect("mkdir inc");
    fs::create_dir_all(root.join("orphan")).expect("mkdir orphan");
    fs::write(
        root.join("main.c"),
        "#include \"inc/a.h\"\nint main(void) { return A + C; }\n",
    )
    .expect("write main.c");
    fs::write(root.join("inc/a.h"), "#include \"b.h\"\n#define A 1\n").expect("write a.h");
    fs::write(root.join("inc/b.h"), "#include <c.h>\n").expect("write b.h");
    fs::write(root.join("inc/c.h"), "#define C 2\n").expect("write c.h");
    for i in 0..400 {
        fs::write(root.join(format!("orphan/o{i:03}.h")), "#define NOISE 0\n")
            .expect("write orphan header");
    }
}

#[test]
fn capture_headers_limited_to_include_closure() {
    let root = std::env::temp_dir().join(format!("utiny-closure-test-{}", id()));
    let _ = fs::remove_dir_all(&root);
    write_fixture(&root);

    let input = ProjectInput {
        root: root.clone(),
        manifest: Manifest {
            language_profile: "c11/0.3".to_owned(),
            target: "native".to_owned(),
            files: vec!["main.c".to_owned()],
        },
        workspace: Some(WorkspaceConfig {
            discovery: DiscoveryMode::Explicit,
            module_path: None,
            modules: Vec::new(),
            include_dirs: vec!["inc".to_owned()],
            defines: BTreeSet::new().into_iter().collect(),
            forced_includes: Vec::new(),
            stdlib: true,
            entry_module: None,
            schema_version: None,
            abi: None,
            target_triple: None,
            std: None,
        }),
    };

    let ws = input.capture_workspace().expect("capture_workspace");
    let headers: BTreeSet<&str> = ws.headers.iter().map(|h| h.logical_path.as_str()).collect();
    let expected: BTreeSet<&str> = ["inc/a.h", "inc/b.h", "inc/c.h"].into_iter().collect();
    assert_eq!(
        headers, expected,
        "header capture must cover exactly the include closure of main.c"
    );

    let _ = fs::remove_dir_all(&root);
}
