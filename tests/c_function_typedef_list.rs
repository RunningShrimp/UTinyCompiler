//! r16 card 18: a multi-declarator list based on a function-type typedef
//! (`fs_param_type fs_param_is_bool, fs_param_is_u32, ...;` in kernel
//! include/linux/fs_parser.h) must expose every declared function name, not
//! just the first. The parser returned one FunctionDecl per top-level
//! statement, so later names were missing from the TU's signature table and
//! failed with unknown identifier fs_param_is_u32 (fs/ramfs/inode.c,
//! fs/devpts/inode.c, fs/proc/root.c).

mod common;

use utiny_compiler::{ProjectInput, Session};

use common::lir_testkit::TempProject;

#[test]
fn function_typedef_multi_declarators_register_all_names() {
    let src = "\
struct p_log;
struct fs_parameter_spec;
struct fs_parameter;
struct fs_parse_result;
typedef int fs_param_type(struct p_log *, const struct fs_parameter_spec *,
                          struct fs_parameter *, struct fs_parse_result *);
fs_param_type fs_param_is_bool, fs_param_is_u32, fs_param_is_s32;
int use(void) {
    fs_param_type *a = fs_param_is_bool;
    fs_param_type *b = fs_param_is_u32;
    fs_param_type *c = fs_param_is_s32;
    return a != 0 && b != 0 && c != 0;
}
int main(void) { return use() ? 0 : 1; }
";
    let p = TempProject::new("fn-typedef-list");
    p.write("main.c", src);
    p.write(
        "project.json",
        r#"{"language_profile":"c11-native/0.5","target":"utiny-vm64-v2","files":["main.c"],"stdlib":false}"#,
    );
    let input = ProjectInput::from_manifest_file(p.path().join("project.json")).expect("manifest");
    let out = Session::new().check(&input);
    let diags: Vec<String> = out
        .diagnostics
        .iter()
        .map(|d| format!("[{}] {}", d.code, d.message))
        .collect();
    assert!(out.ok, "all typedef declarators must resolve: {diags:?}");
}
