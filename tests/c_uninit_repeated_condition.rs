//! r17 card 1: the same member condition repeated across statements guards a
//! local initialized under the first condition (Linux dmaengine.h:1125
//! `spinlock_flags` under `if (!chan->device->device_prep_config_sg)`).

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

fn check_has_uninit(tag: &str, src: &str) {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let out = Session::new().check(&manifest_in(&p));
    assert!(
        !out.ok
            && out
                .diagnostics
                .iter()
                .any(|d| d.code == "E-CHECK-UNINIT-READ"),
        "{tag}: check must reject the TU with E-CHECK-UNINIT-READ, got {:?}",
        out.diagnostics
            .iter()
            .map(|d| format!("[{}] {}", d.code, d.message))
            .collect::<Vec<_>>()
    );
}

const BASE_DECLS: &str = "\
struct dma_dev { int (*prep)(void); };
struct dma_chan { struct dma_dev *device; unsigned long lock; };
static void sync_point(struct dma_chan *c) { (void)c; }
";

#[test]
fn repeated_negated_member_condition_guards_initialized_local() {
    let src = format!(
        "{BASE_DECLS}
int f(struct dma_chan *chan)
{{
    unsigned long flags;
    if (!chan || !chan->device)
        return 0;
    if (!chan->device->prep)
        flags = 1;
    sync_point(chan);
    if (!chan->device->prep)
        return (int)flags;
    return 0;
}}
int main(void) {{ return 0; }}
"
    );
    check_clean("repeated-cond-same", &src);
}

#[test]
fn repeated_positive_member_condition_guards_else_initialized_local() {
    let src = format!(
        "{BASE_DECLS}
int f(struct dma_chan *chan)
{{
    unsigned long flags;
    if (!chan || !chan->device)
        return 0;
    if (chan->device->prep)
        ; else
        flags = 1;
    sync_point(chan);
    if (!chan->device->prep)
        return (int)flags;
    return 0;
}}
int main(void) {{ return 0; }}
"
    );
    check_clean("repeated-cond-else", &src);
}

#[test]
fn a_different_condition_does_not_guard_the_local() {
    let src = format!(
        "{BASE_DECLS}
int f(struct dma_chan *chan)
{{
    unsigned long flags;
    if (!chan || !chan->device)
        return 0;
    if (!chan->device->prep)
        flags = 1;
    sync_point(chan);
    if (chan->lock)
        return (int)flags;
    return 0;
}}
int main(void) {{ return 0; }}
"
    );
    check_has_uninit("different-cond", &src);
}
