//! r19-c5b: `asm goto` lowered through SSA LIR and emitted by c11-emit.
//!
//! The generated C must run byte-identical to a `clang -std=gnu11 -O0`
//! reference across `--opt-level 0..3` x `--safety-checks on|off`. Generated
//! text is asserted verbatim (no trimming) for the GNU four-colon `__asm__
//! [__volatile__] goto(...)` statement, the target block's source-label alias
//! and the explicit `goto utiny_bbF;` to the fallthrough block.
//! Test IDs: C5B-01..15.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

const TRIPLE: &str = "x86_64-unknown-linux-gnu";

fn utiny_bin() -> &'static Path {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        if let Some(p) = option_env!("CARGO_BIN_EXE_utiny") {
            return PathBuf::from(p);
        }
        let exe = std::env::current_exe().expect("current_exe");
        let profile_dir = exe.parent().and_then(Path::parent).expect("profile dir");
        let bin_name = if cfg!(windows) { "utiny.exe" } else { "utiny" };
        profile_dir.join(bin_name)
    })
}

static SEQ: AtomicU64 = AtomicU64::new(0);

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str, src: &str) -> Self {
        Self::with_stdlib(tag, src, true)
    }

    fn with_stdlib(tag: &str, src: &str, stdlib: bool) -> Self {
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "utiny-c-asm-goto-emit-{tag}-{}-{n}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp project dir");
        let p = TempProject(dir);
        p.write("tu.c", src);
        p.write(
            "project.json",
            &format!(
                r#"{{"language_profile":"c11-native/0.5","target":"utiny-vm64-v2","files":["tu.c"],"stdlib":{stdlib}}}"#
            ),
        );
        p
    }

    fn write(&self, name: &str, content: &str) {
        fs::write(self.0.join(name), content).expect("write file");
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn combined(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

fn run_prog(cwd: &Path, prog: &str, args: &[&str]) -> Output {
    Command::new(prog)
        .current_dir(cwd)
        .args(args)
        .output()
        .expect("spawn program")
}

fn run_build(p: &TempProject, cache: &str, extra: &[&str], out: &str) -> Output {
    let mut args = vec![
        "build",
        "--manifest",
        "project.json",
        "--cache-dir",
        cache,
        "--target",
        "native",
        "--target-triple",
        TRIPLE,
        "--backend",
        "c11-emit",
    ];
    args.extend_from_slice(extra);
    args.extend_from_slice(&["--out", out]);
    Command::new(utiny_bin())
        .current_dir(p.path())
        .args(&args)
        .output()
        .expect("spawn utiny build")
}

fn clang_reference(p: &TempProject, src: &str) -> (i32, Vec<u8>) {
    p.write("ref.c", src);
    let cc = run_prog(
        p.path(),
        "clang",
        &[
            "-std=gnu11",
            "-O0",
            "-fno-strict-aliasing",
            "-fwrapv",
            "ref.c",
            "-o",
            "ref.bin",
        ],
    );
    assert!(
        cc.status.success(),
        "clang reference must compile:\n{}",
        combined(&cc)
    );
    let run = run_prog(p.path(), "./ref.bin", &[]);
    (run.status.code().unwrap_or(-1), run.stdout)
}

fn build_exe(p: &TempProject, tag: &str, opt: u8, safety: &str, out_name: &str) -> Output {
    let opt_s = opt.to_string();
    let cache = format!("cache-{tag}-exe-{safety}-{opt}");
    run_build(
        p,
        &cache,
        &[
            "--emit",
            "exe",
            "--cc-arg",
            "-O0",
            "--opt-level",
            opt_s.as_str(),
            "--safety-checks",
            safety,
            "--error-format",
            "short",
        ],
        out_name,
    )
}

/// Builds and runs the native exe for every `--opt-level 0..3` x
/// `--safety-checks on|off` and compares stdout bytes and exit code with the
/// clang gnu11 reference.
fn assert_diff_all_levels(tag: &str, src: &str) {
    let p = TempProject::new(tag, src);
    let (ref_code, ref_stdout) = clang_reference(&p, src);
    assert!(
        !ref_stdout.is_empty(),
        "{tag}: the reference must print its results"
    );
    for opt in 0u8..=3 {
        for safety in ["on", "off"] {
            let out_name = format!("u-{tag}-{opt}-{safety}.bin");
            let out = build_exe(&p, tag, opt, safety, &out_name);
            assert!(
                out.status.success(),
                "{tag}: native exe (opt={opt}, safety={safety}) failed:\n{}",
                combined(&out)
            );
            let run = run_prog(p.path(), &format!("./{out_name}"), &[]);
            assert_eq!(
                run.status.code().unwrap_or(-1),
                ref_code,
                "{tag}: exit code differs (opt={opt}, safety={safety})"
            );
            assert_eq!(
                run.stdout,
                ref_stdout,
                "{tag}: stdout differs (opt={opt}, safety={safety})\nref={:?}\ngot={:?}",
                String::from_utf8_lossy(&ref_stdout),
                String::from_utf8_lossy(&run.stdout)
            );
            assert!(
                run.stderr.is_empty(),
                "{tag}: unexpected stderr (opt={opt}, safety={safety}): {}",
                String::from_utf8_lossy(&run.stderr)
            );
        }
    }
}

fn c11_text(p: &TempProject, tag: &str, safety: &str, out_name: &str) -> String {
    let cache = format!("cache-{tag}-c11-{safety}");
    let out = run_build(
        p,
        &cache,
        &[
            "--emit",
            "c11",
            "--opt-level",
            "0",
            "--safety-checks",
            safety,
            "--error-format",
            "short",
        ],
        out_name,
    );
    assert!(
        out.status.success(),
        "{tag}: --emit c11 failed:\n{}",
        combined(&out)
    );
    fs::read_to_string(p.path().join(out_name)).expect("read generated C")
}

fn assert_alias_once_after_block_label(text: &str, alias: &str) {
    let needle = format!("\n{alias}: ;\n");
    assert_eq!(
        text.matches(&needle).count(),
        1,
        "source-label alias {alias} must be emitted exactly once:\n{text}"
    );
    let at = text.find(&needle).expect("alias occurrence");
    let start = text[..at].rfind('\n').map(|i| i + 1).unwrap_or(0);
    let block_label = &text[start..at];
    assert!(
        block_label.starts_with("utiny_bb") && block_label.ends_with(": ;"),
        "alias {alias} must follow its `utiny_bbN: ;` block label, got {block_label:?}"
    );
}

/// C5B-01: the kernel `arch_static_branch` shape (`asm volatile goto("jmp
/// %l[l_yes]")`) and a nested-if variant match clang at every opt/safety
/// setting.
#[test]
fn c5b_01_static_branch_shape_matches_clang() {
    let src = r#"#include <stdio.h>
int f(void) {
    asm volatile goto("jmp %l[l_yes]" : : : : l_yes);
    return 0;
l_yes:
    return 1;
}
int f2(int c) {
    if (c) {
        asm volatile goto("jmp %l[l_yes]" : : : : l_yes);
        return 2;
    }
    return 3;
l_yes:
    return 4;
}
int main(void) { printf("%d %d %d %d\n", f(), f2(0), f2(1), f2(5)); return 0; }
"#;
    assert_diff_all_levels("c5b01", src);
}

/// C5B-02: conditional asm jump (`test; jnz`) picks both its jump target and
/// its fallthrough path.
#[test]
fn c5b_02_conditional_jump_matches_clang() {
    let src = r#"#include <stdio.h>
int f(int x) {
    asm goto("testl %0, %0\n\tjnz %l[l_yes]" : : "r"(x) : "cc" : l_yes);
    return 10;
l_yes:
    return 20;
}
int main(void) { printf("%d %d %d %d\n", f(0), f(1), f(-7), f(1000)); return 0; }
"#;
    assert_diff_all_levels("c5b02", src);
}

/// C5B-03: nested-if fallthrough with several input combinations.
#[test]
fn c5b_03_nested_if_fallthrough_matches_clang() {
    let src = r#"#include <stdio.h>
int f(int a, int b) {
    int r = 0;
    if (a) {
        if (b > 0) {
            asm goto("testl $1, %0\n\tjnz %l[l_hit]" : : "r"(b) : "cc" : l_hit);
            r = 11;
        } else {
            r = 12;
        }
    } else {
        r = 13;
    }
    return r;
l_hit:
    return 21;
}
int main(void) {
    printf("%d %d %d %d %d\n", f(0, 3), f(1, 0), f(1, 2), f(1, 3), f(1, -1));
    return 0;
}
"#;
    assert_diff_all_levels("c5b03", src);
}

/// C5B-04: two labels, backward loop label, a label shared with a plain
/// `goto`, and two asm gotos sharing one label.
#[test]
fn c5b_04_two_labels_backward_shared_goto_shared_asm_match_clang() {
    let src = r#"#include <stdio.h>
int two_labels(int x) {
    asm goto("testl %0, %0\n\tjz %l[a]\n\tjs %l[b]" : : "r"(x) : "cc" : a, b);
    return 0;
a:
    return 1;
b:
    return 2;
}
int backward(int *p) {
    *p = 0;
back:
    *p = *p + 1;
    if (*p < 4) {
        asm goto("jmp %l[back]" : : : : back);
    }
    return *p;
}
int shared_goto(int c, int x) {
    if (c) goto done;
    asm goto("testl %0, %0\n\tjnz %l[done]" : : "r"(x) : "cc" : done);
    return 0;
done:
    return 1;
}
int two_asm_shared(int a, int b) {
    if (a) {
        asm goto("testl %0, %0\n\tjnz %l[done]" : : "r"(b) : "cc" : done);
        return 10;
    }
    asm goto("testl %0, %0\n\tjnz %l[done]" : : "r"(b) : "cc" : done);
    return 20;
done:
    return 30;
}
int main(void) {
    int x = 0;
    int r = backward(&x);
    printf("%d %d %d | %d %d | %d %d %d | %d %d %d %d\n",
        two_labels(0), two_labels(-3), two_labels(4),
        r, x,
        shared_goto(1, 0), shared_goto(0, 5), shared_goto(0, 0),
        two_asm_shared(1, 0), two_asm_shared(1, 5), two_asm_shared(0, 0), two_asm_shared(0, 5));
    return 0;
}
"#;
    assert_diff_all_levels("c5b04", src);
}

/// C5B-05: output operands (`+r`), a `+m` aggregate operand and an array `m`
/// input (`asm_goto_output` shapes).
#[test]
fn c5b_05_outputs_aggregate_plus_m_and_array_input_match_clang() {
    let src = r#"#include <stdio.h>
struct S { long x; long y; };
int out_reg(int v) {
    int out = v;
    asm volatile goto("addl %1, %0\n\tcmpl $100, %0\n\tjl %l[l1]" : "+r"(out) : "r"(v) : "cc" : l1);
    return out;
l1:
    return out + 1;
}
int out_mem(struct S *p) {
    asm volatile goto("addq $1, %0\n\tcmpq $5, %0\n\tjl %l[l_out]" : "+m"(*p) : : "cc", "memory" : l_out);
    return 0;
l_out:
    return 1;
}
int arr_in(void) {
    int arr[3];
    arr[0] = 11; arr[1] = 22; arr[2] = 33;
    int out = 0;
    asm volatile goto("movl 4%1, %0\n\tjmp %l[l_arr]" : "=r"(out) : "m"(arr) : : l_arr);
    return out;
l_arr:
    return out + 100;
}
int main(void) {
    struct S s; s.x = 0; s.y = 30;
    int m0 = out_mem(&s), m1 = out_mem(&s), m2 = out_mem(&s), m3 = out_mem(&s), m4 = out_mem(&s);
    printf("%d %d | %d %d %d %d %d %ld | %d\n", out_reg(10), out_reg(100), m0, m1, m2, m3, m4, s.x, arr_in());
    return 0;
}
"#;
    assert_diff_all_levels("c5b05", src);
}

/// C5B-06: numeric `%l<N>` label references (N counts outputs and inputs
/// before the label table).
#[test]
fn c5b_06_numeric_label_ref_matches_clang() {
    let src = r#"#include <stdio.h>
int zero_inputs(void) {
    asm goto("jmp %l0" : : : : lab0);
    return 10;
lab0:
    return 11;
}
int one_input(int x) {
    asm goto("testl %0, %0\n\tjnz %l1" : : "r"(x) : "cc" : l_yes);
    return 12;
l_yes:
    return 13;
}
int main(void) { printf("%d %d %d %d\n", zero_inputs(), one_input(0), one_input(5), one_input(-1)); return 0; }
"#;
    assert_diff_all_levels("c5b06", src);
}

/// C5B-07: under `--safety-checks on` a NULL asm memory operand still traps
/// before any fallthrough path can run, and the generated text carries the
/// null check before the `__asm__ goto` statement.
#[test]
fn c5b_07_null_asm_operand_traps_on_fallthrough_path() {
    let src = r#"#include <stdio.h>
int f(int *p) {
    int out = 0;
    asm volatile goto("movl %1, %0\n\tjmp %l[l1]" : "=r"(out) : "m"(*p) : : l1);
    return out;
l1:
    return out + 1;
}
int main(void) { return f((int *)0); }
"#;
    let p = TempProject::new("c5b07", src);
    for opt in [0u8, 2] {
        let out_name = format!("trap-{opt}.bin");
        let out = build_exe(&p, "c5b07", opt, "on", &out_name);
        assert!(
            out.status.success(),
            "safety-on build must succeed at opt={opt}:\n{}",
            combined(&out)
        );
        let run = run_prog(p.path(), &format!("./{out_name}"), &[]);
        assert!(
            !run.status.success(),
            "opt={opt}: a NULL asm memory operand must trap"
        );
        let err = String::from_utf8_lossy(&run.stderr);
        assert!(
            err.contains("E-VM-NULL-DEREF"),
            "opt={opt}: expected E-VM-NULL-DEREF, got: {err}"
        );
        assert!(
            run.stdout.is_empty(),
            "opt={opt}: trap must not print stdout"
        );
    }
    let text = c11_text(&p, "c5b07-c11", "on", "gen.c");
    let asm_pos = text
        .find("__asm__ __volatile__ goto(")
        .expect("generated asm goto line");
    let check_pos = text[..asm_pos]
        .rfind("if ((v")
        .expect("null check must precede the asm goto statement");
    let guard = &text[check_pos..asm_pos];
    assert!(
        guard.contains("== NULL") && guard.contains("E-VM-NULL-DEREF"),
        "expected the emit_asm null trap before the asm goto statement, got:\n{guard}"
    );
}

/// C5B-08: a label may share its name with a local variable or contain
/// `utiny_bb5` as a variable name; only exact `utiny_bb<digits>` labels are
/// the collision shape.
#[test]
fn c5b_08_label_named_like_local_variable_matches_clang() {
    let src = r#"#include <stdio.h>
int same_name(void) {
    int l_yes = 1;
    asm goto("testl %0, %0\n\tjnz %l[l_yes]" : : "r"(l_yes) : "cc" : l_yes);
    return l_yes;
l_yes:
    return l_yes + 5;
}
int local_utiny_bb5(void) {
    int utiny_bb5 = 3;
    asm goto("testl %0, %0\n\tjnz %l[l_yes]" : : "r"(utiny_bb5) : "cc" : l_yes);
    return utiny_bb5;
l_yes:
    return utiny_bb5 + 5;
}
int main(void) { printf("%d %d\n", same_name(), local_utiny_bb5()); return 0; }
"#;
    assert_diff_all_levels("c5b08", src);
    let p = TempProject::new("c5b08-text", src);
    let text = c11_text(&p, "c5b08-text", "off", "gen.c");
    assert_eq!(
        text.matches("\nl_yes: ;\n").count(),
        2,
        "each function's `l_yes:` alias must be emitted once"
    );
    assert!(
        !text.contains("utiny_bb5: ;"),
        "a variable named utiny_bb5 must never become a label alias"
    );
}

/// C5B-09: the same label table referenced by `%l[name]` and numeric `%l<k>`;
/// shuffling the label table order changes which target a numeric reference
/// selects.
#[test]
fn c5b_09_named_and_numeric_refs_with_label_order_match_clang() {
    let src = r#"#include <stdio.h>
int named_then_numeric(int x) {
    asm goto("testl %0, %0\n\tjz %l[a]\n\tjnz %l2" : : "r"(x) : "cc" : a, b);
    return 0;
a: return 1;
b: return 2;
}
int numeric_then_named(int x) {
    asm goto("testl %0, %0\n\tjz %l1\n\tjnz %l[a]" : : "r"(x) : "cc" : b, a);
    return 0;
a: return 1;
b: return 2;
}
int main(void) {
    printf("%d %d %d %d %d %d\n",
        named_then_numeric(0), named_then_numeric(5),
        numeric_then_named(0), numeric_then_named(5),
        numeric_then_named(-1), named_then_numeric(-1));
    return 0;
}
"#;
    assert_diff_all_levels("c5b09", src);
}

/// C5B-10: asm goto as the last statement of a loop body (fallthrough goes to
/// the loop back-edge, more than two rounds), inside a `switch` case, and one
/// site in each `if`/`else` arm sharing one label.
#[test]
fn c5b_10_loop_last_switch_and_if_else_shared_label_match_clang() {
    let src = r#"#include <stdio.h>
int loop_last(int *p) {
    for (;;) {
        *p = *p + 1;
        asm volatile goto("cmpl $4, %0\n\tjge %l[l_exit]" : : "m"(*p) : "cc" : l_exit);
    }
l_exit:
    return *p;
}
int in_switch(int sel, int x) {
    int r = 0;
    switch (sel) {
    case 0:
        asm goto("testl %0, %0\n\tjnz %l[l_one]" : : "r"(x) : "cc" : l_one);
        r = 100;
        break;
    case 1:
        r = 200;
        break;
    default:
        r = 300;
    }
    return r;
l_one:
    return 1000 + sel;
}
int both_branches(int c, int x) {
    if (c) {
        asm goto("testl %0, %0\n\tjnz %l[shared]" : : "r"(x) : "cc" : shared);
        return 11;
    } else {
        asm goto("testl %0, %0\n\tjz %l[shared]" : : "r"(x) : "cc" : shared);
        return 12;
    }
shared:
    return 13;
}
int main(void) {
    int x = 0;
    int r = loop_last(&x);
    printf("%d %d | %d %d %d %d | %d %d %d %d\n",
        r, x,
        in_switch(0, 0), in_switch(0, 5), in_switch(1, 0), in_switch(2, 9),
        both_branches(1, 0), both_branches(1, 5), both_branches(0, 0), both_branches(0, 5));
    return 0;
}
"#;
    assert_diff_all_levels("c5b10", src);
}

/// C5B-11: generated text carries the four-colon GNU `__asm__ [__volatile__]
/// goto` statement, label order equal to the IR `labels`, an explicit
/// `goto utiny_bbF;` to the fallthrough block, and each target block's
/// `utiny_bbT: ;` followed by its source-label alias exactly once.
#[test]
fn c5b_11_generated_text_shape_labels_and_fallthrough_goto() {
    let src = r#"#include <stdio.h>
int f(void) {
    asm goto("jmp %l[a]" : : : : a, b);
    return 0;
a: return 1;
b: return 2;
}
int g(int c) {
    if (c) {
        asm volatile goto("jmp %l[shared]" : : : : shared);
        return 1;
    }
    asm volatile goto("jmp %l[shared]" : : : : shared);
    return 2;
shared:
    return 3;
}
int out_plus_r(int v) {
    int out = v;
    asm volatile goto("addl %1, %0\n\tcmpl $100, %0\n\tjl %l[l1]" : "+r"(out) : "r"(v) : "cc" : l1);
    return out;
l1:
    return out + 1;
}
int main(void) { printf("%d %d %d %d\n", f(), g(0), g(1), out_plus_r(10)); return 0; }
"#;
    let p = TempProject::new("c5b11", src);
    let text = c11_text(&p, "c5b11", "off", "gen.c");
    let plain_line = r#"    __asm__ goto("jmp %l[a]" :  :  :  : a, b);"#;
    let lines: Vec<&str> = text.lines().collect();
    let asm_idx = lines
        .iter()
        .position(|l| *l == plain_line)
        .unwrap_or_else(|| panic!("expected exact asm goto line {plain_line:?}:\n{text}"));
    assert_eq!(
        plain_line.matches(" : ").count(),
        4,
        "the asm goto statement must carry four colon separators"
    );
    let next = lines[asm_idx + 1..]
        .iter()
        .find(|l| !l.trim().is_empty())
        .expect("a statement must follow the asm goto");
    let fall_block: usize = next
        .strip_prefix("    goto utiny_bb")
        .and_then(|rest| rest.strip_suffix(';'))
        .unwrap_or_else(|| {
            panic!("explicit fallthrough goto must follow the asm goto, got {next:?}:\n{text}")
        })
        .parse()
        .expect("fallthrough block id");
    assert!(
        text.contains(&format!("\nutiny_bb{fall_block}: ;\n")),
        "the fallthrough block label utiny_bb{fall_block} must be emitted"
    );
    assert_alias_once_after_block_label(&text, "a");
    assert_alias_once_after_block_label(&text, "b");

    let volatile_line = r#"__asm__ __volatile__ goto("jmp %l[shared]" :  :  :  : shared);"#;
    assert_eq!(
        text.matches(volatile_line).count(),
        2,
        "both asm gotos sharing `shared` must print the volatile goto statement"
    );
    assert_alias_once_after_block_label(&text, "shared");

    let out_line = lines
        .iter()
        .find(|l| {
            l.contains("__asm__ __volatile__ goto(\"addl %1, %0\\n\\tcmpl $100, %0\\n\\tjl %l[l1]")
        })
        .unwrap_or_else(|| panic!("missing out_plus_r asm goto line:\n{text}"));
    assert_eq!(
        out_line.matches(" : ").count(),
        4,
        "an asm goto with outputs/inputs/clobbers/labels still has four colon separators: {out_line}"
    );
    assert!(
        out_line.ends_with(r#""cc" : l1);"#),
        "label list must be the last section: {out_line}"
    );
    assert_alias_once_after_block_label(&text, "l1");
    assert!(
        !text.contains("__asm__ __volatile__ goto(\"jmp %l[a]\""),
        "a non-volatile asm goto must not gain __volatile__"
    );
}

/// C5B-12: a non-volatile `asm goto(...)` prints `__asm__ goto` (no
/// `__volatile__`) and still matches clang; the kernel `uaccess.h` shape
/// `%l2` with two inputs and no outputs points at the first label.
#[test]
fn c5b_12_non_volatile_and_uaccess_numeric_shape_match_clang() {
    let nonvol = r#"#include <stdio.h>
int f(int x) {
    asm goto("testl %0, %0\n\tjnz %l[l_yes]" : : "r"(x) : "cc" : l_yes);
    return 0;
l_yes:
    return 1;
}
int main(void) { printf("%d %d\n", f(0), f(9)); return 0; }
"#;
    assert_diff_all_levels("c5b12a", nonvol);
    let p = TempProject::new("c5b12a-text", nonvol);
    let text = c11_text(&p, "c5b12a-text", "off", "gen.c");
    let line = text
        .lines()
        .find(|l| l.starts_with("    __asm__ goto(\"testl %0, %0\\n\\tjnz %l[l_yes]\""))
        .unwrap_or_else(|| panic!("missing non-volatile asm goto line:\n{text}"));
    assert_eq!(
        line.matches(" : ").count(),
        4,
        "non-volatile asm goto still uses four colon separators: {line}"
    );
    assert!(
        line.contains(r#"" :  : "r"(v"#) && line.ends_with(r#""cc" : l_yes);"#),
        "expected input/clobber/label sections without __volatile__: {line}"
    );
    assert!(
        !text.contains("__asm__ __volatile__ goto("),
        "non-volatile source must not emit __volatile__"
    );

    let uaccess = r#"#include <stdio.h>
int f(int x, int y) {
    asm goto("cmpl %1, %0\n\tjl %l2" : : "r"(x), "m"(y) : "cc" : l_bad);
    return 5;
l_bad:
    return 7;
}
int main(void) {
    int y = 3;
    printf("%d %d %d\n", f(2, y), f(3, y), f(4, y));
    return 0;
}
"#;
    assert_diff_all_levels("c5b12b", uaccess);
}

/// C5B-13: an entry-less `--emit obj` with asm goto produces an ELF object
/// exporting the function (visible through `nm`), links and runs, and
/// `--jobs 4` bytes equal `--full --jobs 1`.
#[test]
fn c5b_13_entryless_object_export_nm_and_jobs_parity() {
    let src = r#"int c5b_asm_goto_fn(int x)
{
    asm volatile goto("testl %0, %0\n\tjnz %l[l_yes]" : : "r"(x) : "cc" : l_yes);
    return 10;
l_yes:
    return 20;
}
"#;
    let p = TempProject::with_stdlib("c5b13", src, false);
    let j4 = run_build(
        &p,
        "cache-j4",
        &[
            "--emit",
            "obj",
            "--safety-checks",
            "off",
            "--cc-arg",
            "-O0",
            "--jobs",
            "4",
            "--error-format",
            "short",
        ],
        "jobs4.o",
    );
    assert!(
        j4.status.success(),
        "--jobs 4 obj build failed:\n{}",
        combined(&j4)
    );
    let full = run_build(
        &p,
        "cache-full",
        &[
            "--emit",
            "obj",
            "--safety-checks",
            "off",
            "--cc-arg",
            "-O0",
            "--full",
            "--jobs",
            "1",
            "--error-format",
            "short",
        ],
        "full1.o",
    );
    assert!(
        full.status.success(),
        "--full --jobs 1 obj build failed:\n{}",
        combined(&full)
    );
    let j4_bytes = fs::read(p.path().join("jobs4.o")).expect("read jobs4.o");
    let full_bytes = fs::read(p.path().join("full1.o")).expect("read full1.o");
    assert!(
        j4_bytes.starts_with(b"\x7fELF"),
        "must publish an ELF object"
    );
    assert_eq!(
        j4_bytes, full_bytes,
        "--jobs 4 bytes must equal --full --jobs 1"
    );
    let nm = run_prog(p.path(), "nm", &["--defined-only", "jobs4.o"]);
    assert!(nm.status.success(), "nm failed: {}", combined(&nm));
    assert!(
        String::from_utf8_lossy(&nm.stdout)
            .lines()
            .any(|l| l.split_whitespace().last() == Some("c5b_asm_goto_fn")),
        "nm must see the exported function:\n{}\n{}",
        String::from_utf8_lossy(&nm.stdout),
        combined(&nm)
    );
    p.write(
        "driver.c",
        r#"#include <stdio.h>
extern int c5b_asm_goto_fn(int x);
int main(void) { printf("%d %d\n", c5b_asm_goto_fn(0), c5b_asm_goto_fn(5)); return 0; }
"#,
    );
    let link = run_prog(
        p.path(),
        "clang",
        &[
            "-std=gnu11",
            "-O0",
            "driver.c",
            "jobs4.o",
            "-o",
            "linked.bin",
        ],
    );
    assert!(
        link.status.success(),
        "clang must link the object:\n{}",
        combined(&link)
    );
    let run = run_prog(p.path(), "./linked.bin", &[]);
    assert_eq!(run.stdout, b"10 20\n", "linked object must run correctly");
}

/// C5B-14: rejections and channel contracts.
/// - a phi in an asm goto target block is refused at -O1 with `E-C11-ASM-GOTO`
///   and no object (while -O0 runs and matches clang);
/// - a `utiny_bb5` shaped label is refused the same way;
/// - undefined / duplicate / empty label tables are refused with their
///   existing diagnostics and no object;
/// - `check` still accepts, `utiny run` still reports `E-VM-ASM`, llvm-ir
///   still reports `E-NATIVE-ASM`.
#[test]
fn c5b_14_rejections_and_channel_contracts() {
    let phi_src = r#"#include <stdio.h>
int f(int c) {
    int x = 5;
    if (c) {
        x = 1;
        goto out;
    }
    x = 2;
    asm goto("jmp %l[out]" : : : : out);
    return x;
out:
    return x;
}
int main(void) { printf("%d %d\n", f(0), f(1)); return 0; }
"#;
    let p_phi = TempProject::new("c5b14-phi", phi_src);
    let (ref_code, ref_stdout) = clang_reference(&p_phi, phi_src);
    let out0 = build_exe(&p_phi, "c5b14-phi-o0", 0, "off", "phi0.bin");
    assert!(
        out0.status.success(),
        "phi shape at -O0 must build:\n{}",
        combined(&out0)
    );
    let run0 = run_prog(p_phi.path(), "./phi0.bin", &[]);
    assert_eq!(run0.stdout, ref_stdout, "-O0 output must match clang");
    assert_eq!(run0.status.code().unwrap_or(-1), ref_code);
    for opt in [1u8, 2, 3] {
        let obj = format!("phi-{opt}.o");
        let out = run_build(
            &p_phi,
            &format!("cache-phi-{opt}"),
            &[
                "--emit",
                "obj",
                "--safety-checks",
                "off",
                "--opt-level",
                &opt.to_string(),
                "--error-format",
                "short",
            ],
            &obj,
        );
        let msg = combined(&out);
        assert!(
            !out.status.success(),
            "opt={opt}: phi target must be rejected"
        );
        assert!(
            msg.contains("E-C11-ASM-GOTO"),
            "opt={opt}: expected E-C11-ASM-GOTO for a phi target, got: {msg}"
        );
        assert!(
            !p_phi.path().join(&obj).exists(),
            "opt={opt}: no object may be published"
        );
    }

    let reject_cases: [(&str, &str, &str); 4] = [
        (
            "undef",
            "int f(void){ asm goto(\"jmp %l[ghost]\" : : : : ghost); return 0; } int main(void){ return 0; }\n",
            "E-C11-ASM-GOTO-LABEL",
        ),
        (
            "dup",
            "int f(void){ asm goto(\"jmp %l[a]\" : : : : a, a); return 0; a: return 1; } int main(void){ return f(); }\n",
            "E-IR-ASM-GOTO",
        ),
        (
            "empty",
            "int f(void){ asm goto(\"nop\" : : : : ); return 0; } int main(void){ return 0; }\n",
            "E-C11-ASM-GOTO-LABEL",
        ),
        (
            "bb-shape",
            "int f(void){ asm goto(\"jmp %l[utiny_bb5]\" : : : : utiny_bb5); return 0; utiny_bb5: return 1; } int main(void){ return f(); }\n",
            "E-C11-ASM-GOTO",
        ),
    ];
    for (tag, src, code) in reject_cases {
        let p = TempProject::new(&format!("c5b14-{tag}"), src);
        let out = run_build(
            &p,
            "cache",
            &[
                "--emit",
                "obj",
                "--safety-checks",
                "off",
                "--opt-level",
                "0",
                "--error-format",
                "short",
            ],
            "tu.o",
        );
        let msg = combined(&out);
        assert!(
            !out.status.success(),
            "{tag}: must be rejected, got success: {msg}"
        );
        assert!(msg.contains(code), "{tag}: expected {code}, got: {msg}");
        assert!(
            !p.path().join("tu.o").exists(),
            "{tag}: no object may be published"
        );
    }

    let ok_src = r#"int f(void) {
    asm volatile goto("jmp %l[l_yes]" : : : : l_yes);
    return 0;
l_yes:
    return 1;
}
int main(void) { return f(); }
"#;
    let p_ok = TempProject::new("c5b14-ok", ok_src);
    let check = Command::new(utiny_bin())
        .current_dir(p_ok.path())
        .args([
            "check",
            "--manifest",
            "project.json",
            "--cache-dir",
            "cache-check",
            "--error-format",
            "short",
        ])
        .output()
        .expect("spawn utiny check");
    assert!(
        check.status.success(),
        "check must still accept asm goto:\n{}",
        combined(&check)
    );
    assert!(
        !combined(&check).contains("error["),
        "check must report no errors:\n{}",
        combined(&check)
    );
    let utir = Command::new(utiny_bin())
        .current_dir(p_ok.path())
        .args([
            "build",
            "--manifest",
            "project.json",
            "--cache-dir",
            "cache-utir",
            "--out",
            "prog.utir",
        ])
        .output()
        .expect("spawn utiny utir build");
    assert!(
        utir.status.success(),
        "utir build must succeed:\n{}",
        combined(&utir)
    );
    let run = Command::new(utiny_bin())
        .current_dir(p_ok.path())
        .args(["run", "--artifact", "prog.utir", "--error-format", "short"])
        .output()
        .expect("spawn utiny run");
    assert!(!run.status.success(), "VM run must refuse asm");
    assert!(
        combined(&run).contains("E-VM-ASM"),
        "VM run must report E-VM-ASM, got: {}",
        combined(&run)
    );
    let llvm = Command::new(utiny_bin())
        .current_dir(p_ok.path())
        .args([
            "build",
            "--manifest",
            "project.json",
            "--cache-dir",
            "cache-llvm",
            "--target",
            "native",
            "--target-triple",
            TRIPLE,
            "--backend",
            "llvm-ir",
            "--emit",
            "obj",
            "--error-format",
            "short",
            "--out",
            "x.o",
        ])
        .output()
        .expect("spawn utiny llvm-ir build");
    assert!(!llvm.status.success(), "llvm-ir must still refuse asm goto");
    assert!(
        combined(&llvm).contains("E-NATIVE-ASM"),
        "llvm-ir must report E-NATIVE-ASM, got: {}",
        combined(&llvm)
    );
    assert!(
        !p_ok.path().join("x.o").exists(),
        "llvm-ir refusal must not publish an object"
    );
}

/// C5B-15: DCE/CFG regression — the fallthrough block only computes values
/// that feed `return`; any pass that misses the fallthrough edge drops the
/// block and changes the result.
#[test]
fn c5b_15_dce_cfg_fallthrough_regression_matches_clang() {
    let src = r#"#include <stdio.h>
int f(int x) {
    asm goto("testl $1, %0\n\tjnz %l[l_yes]" : : "r"(x) : "cc" : l_yes);
    int a = x + 1;
    int b = a * 3;
    int c = b ^ 5;
    return c;
l_yes:
    return -1;
}
int main(void) { printf("%d %d %d %d %d\n", f(0), f(1), f(2), f(6), f(-4)); return 0; }
"#;
    assert_diff_all_levels("c5b15", src);
}
