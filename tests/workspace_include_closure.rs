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
            freestanding: false,
            unsigned_char: false,
            short_wchar: false,
            undefs: Vec::new(),
            codegen_flags: Vec::new(),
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

#[test]
fn test_v2_m3d_capture_included_sibling_c_files() {
    let root = std::env::temp_dir().join(format!("utiny-closure-c-inc-{}", id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("lib")).expect("mkdir lib");
    fs::write(
        root.join("lib/xmltok.c"),
        "#include \"xmltok_impl.c\"\n#include \"xmltok_ns.c\"\nint main(void) { return TOK_IMPL + TOK_NS; }\n",
    )
    .expect("write xmltok.c");
    fs::write(root.join("lib/xmltok_impl.c"), "#define TOK_IMPL 1\n").expect("write impl.c");
    fs::write(
        root.join("lib/xmltok_ns.c"),
        "#include \"helper.inc\"\n#define TOK_NS HELPER_VAL\n",
    )
    .expect("write ns.c");
    fs::write(root.join("lib/helper.inc"), "#define HELPER_VAL 2\n").expect("write helper.inc");
    fs::write(
        root.join("lib/unused.c"),
        "int unused_fn(void) { return 0; }\n",
    )
    .expect("write unused.c");

    let input = ProjectInput {
        root: root.clone(),
        manifest: Manifest {
            language_profile: "c11/0.3".to_owned(),
            target: "native".to_owned(),
            files: vec!["lib/xmltok.c".to_owned()],
        },
        workspace: Some(WorkspaceConfig {
            discovery: DiscoveryMode::Explicit,
            module_path: None,
            modules: Vec::new(),
            include_dirs: vec!["lib".to_owned()],
            defines: BTreeSet::new().into_iter().collect(),
            forced_includes: Vec::new(),
            stdlib: true,
            entry_module: None,
            schema_version: None,
            abi: None,
            target_triple: None,
            std: None,
            freestanding: false,
            unsigned_char: false,
            short_wchar: false,
            undefs: Vec::new(),
            codegen_flags: Vec::new(),
        }),
    };

    let ws = input.capture_workspace().expect("capture_workspace");
    let headers: BTreeSet<&str> = ws.headers.iter().map(|h| h.logical_path.as_str()).collect();
    let expected: BTreeSet<&str> = ["lib/helper.inc", "lib/xmltok_impl.c", "lib/xmltok_ns.c"]
        .into_iter()
        .collect();
    assert_eq!(
        headers, expected,
        "include closure must capture included sibling .c/.inc files without unrelated .c files"
    );

    let _ = fs::remove_dir_all(&root);
}

// TEST-V2-M4-P1-03: parent-dir and absolute #include escapes must not resolve back inside root.
#[test]
fn test_v2_m4_p1_03_capture_blocks_parent_and_absolute_escape() {
    let root = std::env::temp_dir().join(format!("utiny-closure-escape-{}", id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("sub")).expect("mkdir sub");
    fs::create_dir_all(root.join("inc")).expect("mkdir inc");
    fs::write(root.join("secret.h"), "#define SECRET 99\n").expect("write secret.h");
    fs::write(root.join("inc/ok.h"), "#define OK 1\n").expect("write ok.h");
    fs::write(
        root.join("main.c"),
        "#include \"../secret.h\"\n#include \"/secret.h\"\nint main(void) { return 0; }\n",
    )
    .expect("write main.c");
    fs::write(
        root.join("sub/b.c"),
        "#include \"../../secret.h\"\n#include \"../inc/ok.h\"\nint b(void) { return OK; }\n",
    )
    .expect("write sub/b.c");

    let input = ProjectInput {
        root: root.clone(),
        manifest: Manifest {
            language_profile: "c11/0.3".to_owned(),
            target: "native".to_owned(),
            files: vec!["main.c".to_owned(), "sub/b.c".to_owned()],
        },
        workspace: Some(WorkspaceConfig {
            discovery: DiscoveryMode::Explicit,
            module_path: None,
            modules: Vec::new(),
            include_dirs: Vec::new(),
            defines: BTreeSet::new().into_iter().collect(),
            forced_includes: Vec::new(),
            stdlib: false,
            entry_module: None,
            schema_version: None,
            abi: None,
            target_triple: None,
            std: None,
            freestanding: false,
            unsigned_char: false,
            short_wchar: false,
            undefs: Vec::new(),
            codegen_flags: Vec::new(),
        }),
    };

    let ws = input.capture_workspace().expect("capture_workspace");
    let headers: BTreeSet<&str> = ws.headers.iter().map(|h| h.logical_path.as_str()).collect();
    let expected: BTreeSet<&str> = ["inc/ok.h"].into_iter().collect();
    assert_eq!(
        headers, expected,
        "capture must include valid ../inc/ok.h and reject ../secret.h, ../../secret.h, /secret.h"
    );

    let _ = fs::remove_dir_all(&root);
}

// TEST-V2-M4-P1-03 (review P2 #4): escaping include_dirs and forced_includes must never
// read outside root or alias back to <root>/secret.h.
#[test]
fn test_v2_m4_p1_03_include_dirs_and_forced_includes_reject_escapes() {
    let base = std::env::temp_dir().join(format!("utiny-closure-dir-escape-{}", id()));
    let _ = fs::remove_dir_all(&base);
    let root = base.join("ws");
    let outside = base.join("outside");
    fs::create_dir_all(root.join("inc")).expect("mkdir inc");
    fs::create_dir_all(&outside).expect("mkdir outside");
    fs::write(outside.join("ext.h"), "#define EXT 77\n").expect("write ext.h");
    fs::write(root.join("secret.h"), "#define SECRET 99\n").expect("write secret.h");
    fs::write(root.join("inc/ok.h"), "#define OK 1\n").expect("write ok.h");
    fs::write(
        root.join("main.c"),
        "#include \"ok.h\"\nint main(void) { return OK; }\n",
    )
    .expect("write main.c");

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
            include_dirs: vec!["../outside".to_owned(), "/etc".to_owned(), "inc".to_owned()],
            defines: BTreeSet::new().into_iter().collect(),
            forced_includes: vec!["../secret.h".to_owned(), "/secret.h".to_owned()],
            stdlib: false,
            entry_module: None,
            schema_version: None,
            abi: None,
            target_triple: None,
            std: None,
            freestanding: false,
            unsigned_char: false,
            short_wchar: false,
            undefs: Vec::new(),
            codegen_flags: Vec::new(),
        }),
    };

    let ws = input.capture_workspace().expect("capture_workspace");
    let headers: BTreeSet<&str> = ws.headers.iter().map(|h| h.logical_path.as_str()).collect();
    let expected: BTreeSet<&str> = ["inc/ok.h"].into_iter().collect();
    assert_eq!(
        headers, expected,
        "escaping include_dirs and forced_includes must not capture outside or secret.h"
    );

    let _ = fs::remove_dir_all(&base);
}

// TEST-V2-3A3-01: preserve -I / include_dirs left-to-right search order during capture and compile.
#[test]
fn test_v2_3a3_01_include_dirs_preserve_search_order() {
    let base = std::env::temp_dir().join(format!("utiny-3a3-01-inc-order-{}", id()));
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(base.join("z_override")).expect("mkdir z_override");
    fs::create_dir_all(base.join("a_base")).expect("mkdir a_base");
    fs::write(base.join("z_override/hdr.h"), "#define VAL 42\n").expect("write z_override/hdr.h");
    fs::write(base.join("a_base/hdr.h"), "#define VAL 1\n").expect("write a_base/hdr.h");
    fs::write(
        base.join("main.c"),
        "#include <hdr.h>\n_Static_assert(VAL == 42, \"z_override must win\");\nint main(void) { return VAL; }\n",
    )
    .expect("write main.c");

    let input = ProjectInput {
        root: base.clone(),
        manifest: Manifest {
            language_profile: "c11/0.3".to_owned(),
            target: "native".to_owned(),
            files: vec!["main.c".to_owned()],
        },
        workspace: Some(WorkspaceConfig {
            discovery: DiscoveryMode::Explicit,
            module_path: None,
            modules: Vec::new(),
            include_dirs: vec![
                "z_override".to_owned(),
                "a_base".to_owned(),
                "z_override".to_owned(),
            ],
            defines: BTreeSet::new().into_iter().collect(),
            forced_includes: Vec::new(),
            stdlib: false,
            entry_module: None,
            schema_version: None,
            abi: None,
            target_triple: None,
            std: None,
            freestanding: false,
            unsigned_char: false,
            short_wchar: false,
            undefs: Vec::new(),
            codegen_flags: Vec::new(),
        }),
    };

    let ws = input.capture_workspace().expect("capture_workspace");
    assert_eq!(
        ws.include_dirs,
        vec!["z_override".to_owned(), "a_base".to_owned()],
        "workspace include_dirs must preserve left-to-right order while deduplicating"
    );
    let outcome = utiny_driver::Session::new().check(&input);
    assert!(
        outcome.ok,
        "main.c must see VAL == 42 from z_override/hdr.h, got: {:?}",
        outcome.diagnostics
    );

    // Also verify compile_commands.json preserves -I order for both workspace and module include_dirs.
    let cc_dir = base.join("cc");
    fs::create_dir_all(cc_dir.join("z_override")).expect("mkdir cc/z_override");
    fs::create_dir_all(cc_dir.join("a_base")).expect("mkdir cc/a_base");
    fs::write(cc_dir.join("z_override/hdr.h"), "#define VAL 42\n").expect("write cc override");
    fs::write(cc_dir.join("a_base/hdr.h"), "#define VAL 1\n").expect("write cc base");
    fs::write(
        cc_dir.join("main.c"),
        "#include <hdr.h>\n_Static_assert(VAL == 42, \"z_override must win\");\nint main(void) { return VAL; }\n",
    )
    .expect("write cc main.c");
    fs::write(
        cc_dir.join("compile_commands.json"),
        serde_json::json!([{
            "directory": cc_dir.to_string_lossy(),
            "arguments": ["cc", "-Iz_override", "-Ia_base", "-Iz_override", "-c", "main.c"],
            "file": "main.c"
        }])
        .to_string(),
    )
    .expect("write compile_commands.json");
    let cc_input =
        ProjectInput::from_compile_commands(cc_dir.clone(), cc_dir.join("compile_commands.json"))
            .expect("load compile_commands project");
    let cc_ws = cc_input.capture_workspace().expect("capture cc workspace");
    assert_eq!(
        cc_ws.include_dirs,
        vec!["z_override".to_owned(), "a_base".to_owned()],
        "compile_commands workspace include_dirs must preserve -I order"
    );
    assert_eq!(
        cc_ws.modules[0].include_dirs,
        vec!["z_override".to_owned(), "a_base".to_owned()],
        "compile_commands module include_dirs must preserve -I order"
    );

    let _ = fs::remove_dir_all(&base);
}
