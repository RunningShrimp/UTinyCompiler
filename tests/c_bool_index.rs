//! r15 card 10: `_Bool` promotes to `int` in array subscripts, pointer
//! subscripts and pointer arithmetic. The kernel indexes with bool results
//! (`in_flight[rw]` in block/blk.h, `rtc_ydays[is_leap_year(year)]`), which
//! the IR verifier rejected with "operand must have an integer TypeId"
//! because `TypeKind::Bool` is not `TypeKind::Int`.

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
fn bool_promotes_in_array_and_pointer_subscripts() {
    let src = "\
typedef _Bool bool;
struct stats { long count[2]; };
static bool is_leap(unsigned int year) { return year % 4 == 0; }
static int rtc_days(unsigned int day, unsigned int month, unsigned int year)
{
    static int days[2][12] = { { 0 }, { 1 } };
    return days[is_leap(year)][month] + (int)day - 1;
}
int dec(struct stats *st, int write)
{
    bool rw = write != 0;
    st->count[rw]--;
    return (int)st->count[rw];
}
int read_ptr(const long *p, bool idx)
{
    return (int)p[idx];
}
int main(void) { struct stats s = { { 0 } }; return dec(&s, 1) + rtc_days(1, 1, 2024) + read_ptr(&s.count[0], 0) == 0; }
";
    check_clean("bool-index", src);
}
