//! r18 card 41: constant-condition `if` flow must use only the reachable
//! branch's initialization/guard state, dead branches must not report
//! uninitialized reads, constant-true terminating branches make following
//! code unreachable, and a direct `(void)var` cast in a discarded expression
//! must not be treated as an uninitialized local read.
//!
//! Kernel shapes: `fs/proc/task_mmu.c` (`mapcount`/`exclusive` after
//! `if (IS_ENABLED(CONFIG_PAGE_MAPCOUNT))` without else),
//! `mm/vmalloc.c` (`counters` under `IS_ENABLED(CONFIG_NUMA)` off),
//! `mm/gup.c` (`h` under `is_file_hugepages` = false),
//! `kernel/dma/mapping.c` (`cpu_addr` in macro-discarded `if (0)`),
//! `mm/slub.c` (`IS_ENABLED(CONFIG_SLUB_TINY) || ...` early return), and
//! `kernel/sched/rt.c` `for_each_rt_rq` (`(void)iter` in `for` init).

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

fn diags_of(out: &utiny_compiler::CheckOutcome) -> Vec<String> {
    out.diagnostics
        .iter()
        .map(|d| format!("[{}] {}", d.code, d.message))
        .collect()
}

fn check_clean(tag: &str, src: &str) {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let out = Session::new().check(&manifest_in(&p));
    assert!(
        out.ok,
        "{tag}: check must accept the TU, got: {:?}",
        diags_of(&out)
    );
}

fn check_has_code(tag: &str, src: &str, code: &str) {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let out = Session::new().check(&manifest_in(&p));
    let diags = diags_of(&out);
    assert!(
        !out.ok && out.diagnostics.iter().any(|d| d.code == code),
        "{tag}: check must reject the TU with {code}, got {diags:?}"
    );
}

fn check_uninit(tag: &str, src: &str, var: &str) {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let out = Session::new().check(&manifest_in(&p));
    let diags = diags_of(&out);
    assert!(
        !out.ok
            && out
                .diagnostics
                .iter()
                .any(|d| d.code == "E-CHECK-UNINIT-READ" && d.message.contains(var)),
        "{tag}: check must reject the TU with E-CHECK-UNINIT-READ for `{var}`, got {diags:?}"
    );
}

#[test]
fn const_true_if_without_else_keeps_then_initialization() {
    let src = "\
int f(int x)
{
    int y;
    if (1)
        y = x;
    return y;
}
int g(int x)
{
    int y;
    if (!0) {
        y = x + 1;
    }
    return y;
}
int main(void) { return f(1) + g(2); }
";
    check_clean("const-true-no-else-init", src);
}

#[test]
fn const_false_if_does_not_initialize_live_read_still_reports() {
    let src = "\
int f(int x)
{
    int y;
    if (0)
        y = x;
    return y;
}
int main(void) { return f(1); }
";
    check_uninit("const-false-no-else-uninit", src, "y");
}

#[test]
fn dead_branch_uninit_reads_are_suppressed_but_live_reads_report() {
    let clean = "\
static int use(int v) { return v; }
int dead_local(int x)
{
    if (0) {
        int z;
        use(z);
    }
    return x;
}
int dead_outer_local(int x)
{
    int z;
    if (0) {
        use(z);
    }
    return x;
}
int main(void) { return dead_local(1) + dead_outer_local(2); }
";
    check_clean("dead-branch-uninit-clean", clean);
    let live = "\
static int use(int v) { return v; }
int live_read(void)
{
    int z;
    if (0) {
        int z;
        use(z);
    }
    return z;
}
int main(void) { return live_read(); }
";
    check_uninit("dead-branch-live-read", live, "z");
}

#[test]
fn macro_constant_false_condition_suppresses_dead_reads() {
    let src = "\
#define CFG 0
static int use(int v) { return v; }
int f(int x)
{
    int y;
    if (CFG) {
        y = x;
    }
    if (CFG) {
        use(y);
    }
    return x;
}
#define CFG_ON 1
int g(int x)
{
    int y;
    if (CFG_ON) {
        y = x;
    }
    return y;
}
int main(void) { return f(1) + g(2); }
";
    check_clean("macro-const-false-clean", src);
}

#[test]
fn const_true_terminating_if_makes_following_code_unreachable() {
    let ret = "\
int f(int x)
{
    if (1)
        return x;
    int z;
    return z;
}
int main(void) { return f(1); }
";
    check_clean("const-true-return-unreachable", ret);
    let goto_flow = "\
int g(int x)
{
    if (1)
        goto out;
    int z;
    x = z;
out:
    return x;
}
int main(void) { return g(1); }
";
    check_clean("const-true-goto-unreachable", goto_flow);
}

#[test]
fn const_true_with_else_uses_reachable_branch_only() {
    let clean = "\
int f(void)
{
    int y;
    if (1)
        y = 1;
    else
        y = 2;
    return y;
}
int g(void)
{
    int y;
    if (0)
        y = 1;
    else
        y = 2;
    return y;
}
int main(void) { return f() + g(); }
";
    check_clean("const-else-clean", clean);
    let dead_else = "\
int bad_else_dead(int x)
{
    int y;
    if (1) {
        x = x + 1;
    } else {
        y = 2;
    }
    return y;
}
int bad_then_dead(int x)
{
    int y;
    if (0) {
        y = 1;
    } else {
        x = x + 1;
    }
    return y;
}
int main(void) { return bad_else_dead(1) + bad_then_dead(2); }
";
    check_uninit("const-dead-side-no-pollute", dead_else, "y");
}

#[test]
fn void_cast_discard_of_local_is_not_an_uninitialized_read() {
    let direct = "\
int f(int x)
{
    int iter;
    int i;
    for ((void)iter, i = 0; i < 1; i++) {
        x++;
    }
    return x;
}
int main(void) { return f(1); }
";
    check_clean("void-local-for-init", direct);
    let macro_shape = "\
struct rt_rq { int nr; };
typedef struct rt_rq *rt_rq_iter_t;
#define for_each_rt_rq(rt_rq, iter, rq) \
    for ((void)iter, rt_rq = &(rq)->rt; rt_rq; rt_rq = 0)
struct rq { struct rt_rq rt; };
int g(struct rq *rq)
{
    struct rt_rq *rt_rq;
    rt_rq_iter_t iter;
    int n = 0;
    for_each_rt_rq(rt_rq, iter, rq)
        n += rt_rq->nr;
    return n;
}
int main(void) { return g(0); }
";
    check_clean("void-local-for-macro", macro_shape);
}

#[test]
fn void_cast_discard_does_not_exempt_real_reads() {
    let expr_stmt = "\
int f(int x)
{
    int y;
    (void)(y + 1);
    return x;
}
int main(void) { return f(1); }
";
    check_uninit("void-not-exempt-expr", expr_stmt, "y");
    let call_arg = "\
static int use(int v) { return v; }
int f(int x)
{
    int y;
    (void)use(y);
    return x;
}
int main(void) { return f(1); }
";
    check_uninit("void-not-exempt-arg", call_arg, "y");
    let assign_rhs = "\
int f(int x)
{
    int y;
    int z;
    z = ((void)y, 1);
    return z + x;
}
int main(void) { return f(1); }
";
    check_uninit("void-not-exempt-assign-rhs", assign_rhs, "y");
    let condition = "\
int f(int x)
{
    int y;
    if ((void)y, x)
        return 1;
    return 0;
}
int main(void) { return f(1); }
";
    check_uninit("void-not-exempt-condition", condition, "y");
    let later_read = "\
int f(void)
{
    int x;
    (void)x;
    return x;
}
int main(void) { return f(); }
";
    check_uninit("void-later-read", later_read, "x");
    let comma_return = "\
int f(void)
{
    int x;
    return (void)x, x;
}
int main(void) { return f(); }
";
    check_uninit("void-comma-return", comma_return, "x");
}

#[test]
fn macro_discarded_argument_shape_does_not_report_cpu_addr() {
    let src = "\
#define ALLOC(dev, size, handle, ret) (0)
static int use(void *p) { return p != 0; }
int f(void *dev)
{
    void *cpu_addr;
    if (ALLOC(dev, 16, 0, &cpu_addr)) {
        return use(cpu_addr);
    }
    return 0;
}
int main(void) { return f(0); }
";
    check_clean("macro-discarded-arg", src);
}

#[test]
fn config_macros_match_kernel_enabled_shapes() {
    let src = "\
#define __ARG_PLACEHOLDER_1 0,
#define __take_second_arg(__ignored, val, ...) val
#define __and(x, y) ___and(x, y)
#define ___and(x, y) ____and(__ARG_PLACEHOLDER_##x, y)
#define ____and(arg1_or_junk, y) __take_second_arg(arg1_or_junk y, 0)
#define __or(x, y) ___or(x, y)
#define ___or(x, y) ____or(__ARG_PLACEHOLDER_##x, y)
#define ____or(arg1_or_junk, y) __take_second_arg(arg1_or_junk 1, y)
#define __is_defined(x) ___is_defined(x)
#define ___is_defined(val) ____is_defined(__ARG_PLACEHOLDER_##val)
#define ____is_defined(arg1_or_junk) __take_second_arg(arg1_or_junk 1, 0)
#define IS_BUILTIN(option) __is_defined(option)
#define IS_MODULE(option) __is_defined(option##_MODULE)
#define IS_ENABLED(option) __or(IS_BUILTIN(option), IS_MODULE(option))
#define CONFIG_SLUB_TINY 1
static int kmem_cache_debug(int s) { return s; }
static int use(int v) { return v; }
int f(int s)
{
    int flags;
    if (IS_ENABLED(CONFIG_SLUB_TINY) || kmem_cache_debug(s)) {
        return 0;
    }
    return flags;
}
int g(int x)
{
    int counters;
    if (IS_ENABLED(CONFIG_NUMA)) {
        counters = x;
    }
    if (IS_ENABLED(CONFIG_NUMA)) {
        use(counters);
    }
    return x;
}
int main(void) { return f(0) + g(1); }
";
    check_clean("kernel-kconfig-shapes", src);
}

#[test]
fn const_true_return_with_unreachable_goto_keeps_label_unreachable() {
    let src = "\
int f(int s, int x)
{
    int flags;
    if (1) {
        return 0;
    }
    if (s)
        goto empty;
    if (s)
        flags = 1;
    return flags;
empty:
    x = flags;
    return x;
}
int main(void) { return f(0, 1); }
";
    check_clean("unreachable-goto-label", src);
}

#[test]
fn dead_branch_still_type_checks_unknown_identifier() {
    let src = "\
int f(int x)
{
    int y;
    if (0) {
        y = missing_identifier;
    }
    return x;
}
int main(void) { return f(1); }
";
    check_has_code("dead-branch-typecheck", src, "E-C11-DECLARATION");
}

#[test]
fn variable_condition_partial_initialization_regression_still_reports() {
    let partial = "\
int bad(int c)
{
    int y;
    if (c)
        y = 1;
    return y;
}
int bad_not(int c)
{
    int y;
    if (!c)
        y = 1;
    return y;
}
int main(void) { return bad(1) + bad_not(0); }
";
    check_uninit("var-cond-partial", partial, "y");
    let nested_in_const_true = "\
int bad_nested(int c)
{
    int y;
    if (1) {
        if (c)
            y = 1;
    }
    return y;
}
int main(void) { return bad_nested(1); }
";
    check_uninit("nested-var-cond-in-const-true", nested_in_const_true, "y");
    let clean = "\
int ok_both(int c)
{
    int y;
    if (c)
        y = 1;
    else
        y = 2;
    return y;
}
int ok_early_return(int c)
{
    int y;
    if (c)
        return 0;
    y = 3;
    return y;
}
int ok_else_return(int c)
{
    int y;
    if (c)
        y = 1;
    else
        return 0;
    return y;
}
int main(void) { return ok_both(1) + ok_early_return(0) + ok_else_return(1); }
";
    check_clean("var-cond-clean", clean);
}
