//! r15 card 22: two false positives introduced by the forward-goto label merge
//! when an early goto skips an initialization that is only used under a
//! guard (drivers/pci/vc.c status_pos2 under `link && ...`) or whose address
//! escapes to a callee (mm/page_vma_mapped.c ptl passed as `&ptl`).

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
fn label_merged_uninit_read_is_allowed_when_local_guard_is_truthy() {
    let src = "\
typedef struct { int x; } pci_dev;
int vc(pci_dev *dev, int c)
{
    int status_pos2;
    pci_dev *link = 0;
    if (!dev)
        goto enable;
    for (int i = 0; i < c; i++) {
        status_pos2 = i;
        if (i == 2) {
            link = dev;
            break;
        }
    }
    if (!link)
        goto enable;
    status_pos2 += 1;
enable:
    if (link && status_pos2 > 0)
        return 1;
    return 0;
}
int main(void) { return vc(0, 0); }
";
    check_clean("label-guard-local-pointer", src);
}

#[test]
fn label_merged_uninit_read_is_allowed_for_address_taken_local() {
    let src = "\
struct lock { int x; };
struct walk { struct lock *ptl; };
void map_into(struct lock **out)
{
    static struct lock cell;
    *out = &cell;
}
int walk(struct walk *w, int c)
{
    struct lock *ptl;
    if (c)
        goto next_pte;
    map_into(&ptl);
next_pte:
    if (!w->ptl)
        return ptl->x;
    return 0;
}
int main(void) { return walk(0, 1); }
";
    check_clean("label-guard-address-taken", src);
}
