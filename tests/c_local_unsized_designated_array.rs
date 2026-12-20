//! r14 card 15: block-scope unsized arrays with array designators get their
//! length from the highest designated index (C11 6.7.9p22), not the item
//! count. Kernel drivers/pci/pci.h:625 `static const u8 speed_conv[] = {
//! [PCIE_SPEED_2_5GT] = ..., ... }` has six items indexed 20..25; the local
//! path counted 6 and failed E-TYPE-ARRAY-INIT "array designator index 20
//! out of bounds for length 6" (19 RP17 first-error TUs).

mod common;

use utiny_compiler::{ProjectInput, Session};

use common::lir_testkit::TempProject;

const NATIVE: &str = "c11-native/0.5";

fn manifest_in(p: &TempProject) -> ProjectInput {
    p.write(
        "project.json",
        &format!(
            "{{\"language_profile\":\"{NATIVE}\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":false}}"
        ),
    );
    ProjectInput::from_manifest_file(p.path().join("project.json")).expect("load manifest")
}

fn check_clean(tag: &str, src: &str) {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let out = Session::new().check(&manifest_in(&p));
    let msgs: Vec<String> = out
        .diagnostics
        .iter()
        .map(|d| format!("[{}] {}", d.code, d.message))
        .collect();
    assert!(out.ok, "{tag}: check must accept the TU, got: {msgs:?}");
}

#[test]
fn block_scope_unsized_designated_array_length_from_max_index() {
    let src = "\
static unsigned char pick(void) {
    static const unsigned char speed_conv[] = {
        [20] = 1, [21] = 2, [25] = 3,
    };
    return speed_conv[25];
}
static unsigned char local_pick(void) {
    const unsigned char idx[] = { [3] = 7, [1] = 2 };
    return idx[3];
}
int main(void) { return 0; }
";
    check_clean("local-unsized-designated", src);
}
