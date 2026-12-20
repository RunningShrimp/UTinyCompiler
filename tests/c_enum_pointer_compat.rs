//! r18 card 16: C11 6.7.2.2p4 makes an enum compatible with its underlying
//! integer type, so `enum E *` may pass to `unsigned int *` (kernel
//! lookup_address(&level) with `unsigned int *level`).

use std::fs;

use utiny_compiler::{ProjectInput, Session};

#[test]
fn enum_pointer_converts_to_underlying_integer_pointer() {
    let dir = std::env::temp_dir().join(format!("utiny-enum-ptr-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    fs::write(
        dir.join("main.c"),
        r#"
enum pg_level { PG_4K = 0, PG_2M, PG_1G };
static int lookup(unsigned long address, unsigned int *level)
{
    *level = (unsigned int)(address + 1);
    return 1;
}
int main(void)
{
    unsigned long addr = 0;
    enum pg_level level = PG_4K;
    int r = lookup(addr, &level);
    return (r == 1 && level == PG_2M) ? 0 : 1;
}
"#,
    )
    .expect("write source");
    fs::write(
        dir.join("project.json"),
        "{\"language_profile\":\"c11-native/0.5\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":false}",
    )
    .expect("write manifest");
    let input = ProjectInput::from_manifest_file(dir.join("project.json")).expect("load manifest");
    let out = Session::new().check(&input);
    let msgs: Vec<String> = out
        .diagnostics
        .iter()
        .map(|d| format!("[{}] {}", d.code, d.message))
        .collect();
    let _ = fs::remove_dir_all(&dir);
    assert!(out.ok, "enum pointer must check clean: {msgs:?}");
}
