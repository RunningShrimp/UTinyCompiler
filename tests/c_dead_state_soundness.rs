//! r18-c71: soundness regressions for dead-state classification and
//! loop-exit guard retention.
//!
//! Every embedded C source is validated with `clang -fsyntax-only -std=gnu11`.
//! Negatives must fail with `E-CHECK-UNINIT-READ`; positives must stay clean.
//! The five c70 regression shapes (drivers/pci/vc.o, mm/memblock.o,
//! mm/mprotect.o, fs/namei.o and lib/rhashtable.o) are preserved verbatim.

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

fn check_uninit(tag: &str, src: &str) {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let out = Session::new().check(&manifest_in(&p));
    let diags = diags_of(&out);
    assert!(
        !out.ok
            && out
                .diagnostics
                .iter()
                .any(|d| d.code == "E-CHECK-UNINIT-READ"),
        "{tag}: check must reject the TU with E-CHECK-UNINIT-READ, got {diags:?}"
    );
}

#[test]
fn while_goto_label_cond_init_live_reports_uninit() {
    let src = r#"int f(int c, int d)
{
    int x;
    goto inside;
    while (c) {
    inside:
        if (d)
            x = 1;
    }
    return x;
}
"#;
    check_uninit("r18c71-while-label-cond-init-live", src);
}

#[test]
fn for_goto_label_cond_init_live_reports_uninit() {
    let src = r#"int f(int c, int d)
{
    int x;
    goto inside;
    for (; c; ) {
    inside:
        if (d)
            x = 1;
    }
    return x;
}
"#;
    check_uninit("r18c71-for-label-cond-init-live", src);
}

#[test]
fn while_goto_label_nested_if_else_reports_uninit() {
    let src = r#"int f(int c, int d, int e)
{
    int x;
    goto inside;
    while (c) {
    inside:
        if (d)
            x = 1;
        else if (e)
            x = 2;
    }
    return x;
}
"#;
    check_uninit("r18c71-while-label-nested-if-else", src);
}

#[test]
fn for_goto_label_with_init_reports_uninit() {
    let src = r#"int f(int c, int d)
{
    int x;
    goto inside;
    for (int i = 0; c; i++) {
    inside:
        if (d)
            x = 1;
    }
    return x;
}
"#;
    check_uninit("r18c71-for-label-with-init", src);
}

#[test]
fn while_goto_label_multiple_gotos_reports_uninit() {
    let src = r#"int f(int c, int d)
{
    int x;
    if (c)
        goto inside;
    goto inside;
    for (; d; ) {
    inside:
        if (d)
            x = 1;
    }
    return x;
}
"#;
    check_uninit("r18c71-label-multiple-gotos", src);
}

#[test]
fn while_goto_label_nested_control_flow_reports_uninit() {
    let src = r#"int f(int c, int d)
{
    int x;
    goto inside;
    while (c) {
    inside:
        if (d) {
            if (d > 1)
                x = 1;
        } else {
            while (d) {
                if (d == 1)
                    break;
                d--;
            }
        }
    }
    return x;
}
"#;
    check_uninit("r18c71-while-label-nested-flow", src);
}

#[test]
fn for_goto_label_nested_control_flow_reports_uninit() {
    let src = r#"int f(int c, int d)
{
    int x;
    goto inside;
    for (; c; ) {
    inside:
        if (d) {
            if (d > 2)
                x = 1;
        } else {
            while (c) {
                if (c == 1)
                    break;
                c--;
            }
        }
    }
    return x;
}
"#;
    check_uninit("r18c71-for-label-nested-flow", src);
}

#[test]
fn volatile_loop_guard_reports_uninit() {
    let src = r#"int f(int c)
{
    int x;
    volatile int flag = 0;
    if (flag)
        x = 1;
    while (c) {
        if (c)
            break;
    }
    if (flag)
        return x;
    return 0;
}
"#;
    check_uninit("r18c71-volatile-loop-guard", src);
}

#[test]
fn atomic_loop_guard_reports_uninit() {
    let src = r#"int f(int c)
{
    int x;
    _Atomic int flag = 0;
    if (flag)
        x = 1;
    while (c) {
        if (c)
            break;
    }
    if (flag)
        return x;
    return 0;
}
"#;
    check_uninit("r18c71-atomic-loop-guard", src);
}

#[test]
fn volatile_pointer_loop_guard_reports_uninit() {
    let src = r#"int f(int c)
{
    int x;
    int * volatile flag = 0;
    if (flag)
        x = 1;
    while (c) {
        if (c)
            break;
    }
    if (flag)
        return x;
    return 0;
}
"#;
    check_uninit("r18c71-volatile-pointer-loop-guard", src);
}

#[test]
fn volatile_for_loop_guard_reports_uninit() {
    let src = r#"int f(int c)
{
    int x;
    volatile int flag = 0;
    if (flag)
        x = 1;
    for (; c; ) {
        if (c)
            break;
    }
    if (flag)
        return x;
    return 0;
}
"#;
    check_uninit("r18c71-volatile-for-loop-guard", src);
}

#[test]
fn volatile_continue_loop_guard_reports_uninit() {
    let src = r#"int f(int c)
{
    int x;
    volatile int flag = 0;
    if (flag)
        x = 1;
    while (c) {
        if (c > 1)
            continue;
        break;
    }
    if (flag)
        return x;
    return 0;
}
"#;
    check_uninit("r18c71-volatile-continue-loop-guard", src);
}

#[test]
fn addressed_local_loop_guard_reports_uninit() {
    let src = r#"int f(int c)
{
    int x;
    int flag = 0;
    int *p = &flag;
    if (flag)
        x = 1;
    while (c) {
        if (c)
            break;
    }
    if (flag)
        return x;
    return 0;
}
"#;
    check_uninit("r18c71-addressed-loop-guard", src);
}

#[test]
fn static_local_loop_guard_reports_uninit() {
    let src = r#"int f(int c)
{
    int x;
    static int flag = 0;
    if (flag)
        x = 1;
    while (c) {
        if (c)
            break;
    }
    if (flag)
        return x;
    return 0;
}
"#;
    check_uninit("r18c71-static-loop-guard", src);
}

#[test]
fn while_live_control_reports_uninit() {
    let src = r#"int f(int c, int d)
{
    int x;
    while (c) {
        if (d)
            x = 1;
    }
    return x;
}
"#;
    check_uninit("r18c71-while-live-control", src);
}

#[test]
fn do_while_label_cond_uninit_reports_uninit() {
    let src = r#"int f(void)
{
    int y;
    goto inside;
    do {
    inside:
        ;
    } while (y);
    return 0;
}
"#;
    check_uninit("r18c71-do-while-label-cond-uninit", src);
}

#[test]
fn do_while_label_cond_read_uninit_reports_uninit() {
    let src = r#"int f(int c)
{
    int adata;
    goto inside;
    do {
    inside:
        ;
    } while (c && adata);
    return 0;
}
"#;
    check_uninit("r18c71-do-while-label-cond-read-uninit", src);
}

#[test]
fn do_while_label_path_uninit_reports_uninit() {
    let src = r#"int f(int c)
{
    int x;
    goto inside;
    do {
    inside:
        if (c)
            x = 1;
    } while (c);
    return x;
}
"#;
    check_uninit("r18c71-do-while-label-path-uninit", src);
}

#[test]
fn loop_break_skips_init_guard_must_drop() {
    let src = r#"int f(int insert, int c)
{
    int nr_new = 0;
    int end_rgn;
    while (c) {
        nr_new++;
        if (insert) {
            if (c)
                break;
            end_rgn = 1;
        }
    }
    if (!nr_new)
        return 0;
    if (insert)
        return end_rgn;
    return 0;
}
"#;
    check_uninit("r18c71-loop-break-guard-drop", src);
}

#[test]
fn c68_switch_dead_assignment_reports_uninit() {
    let src = r#"int f(int k)
{
    int x;
    switch (k) {
    case 0:
        break;
        x = 1;
    default:
        break;
    }
    return x;
}
"#;
    check_uninit("r18c71-c68-switch-dead-assign", src);
}

#[test]
fn c68_switch_dead_if_else_both_return_reports_uninit() {
    let src = r#"int f(int k, int p)
{
    int huge;
    if (!p)
        return 0;
    switch (k) {
    case 0:
        p = 0;
        break;
        if (!p)
            return 1;
        else
            return 2;
    default:
        break;
    }
    if (p)
        huge = 1;
    return huge;
}
"#;
    check_uninit("r18c71-c68-switch-dead-ifelse", src);
}

#[test]
fn c68_switch_dead_flag_direct_reports_uninit() {
    let src = r#"int f(int k, int c)
{
    int x;
    int flag = 0;
    if (c)
        flag = 1;
    switch (k) {
    case 0:
        break;
        x = 1;
        flag = 1;
    default:
        break;
    }
    if (flag)
        return x;
    return 0;
}
"#;
    check_uninit("r18c71-c68-switch-dead-flag", src);
}

#[test]
fn c68_dead_after_return_if_reports_uninit() {
    let src = r#"int f(int c)
{
    int x;
    if (c) {
        return 1;
        x = 2;
    }
    return x;
}
"#;
    check_uninit("r18c71-c68-dead-after-return", src);
}

#[test]
fn c68_switch_dead_const_if_flow_reports_uninit() {
    let src = r#"int f(int k, int p)
{
    int huge;
    if (!p)
        return 0;
    switch (k) {
    case 0:
        p = 0;
        break;
        if (1) {
            if (!p)
                return 1;
            else
                return 2;
        }
    default:
        break;
    }
    if (p)
        huge = 1;
    return huge;
}
"#;
    check_uninit("r18c71-c68-switch-dead-const-if", src);
}

#[test]
fn c68_label_restore_live_uninit_reports_uninit() {
    let src = r#"int f(void)
{
    int x;
    goto inside;
    if (0) {
inside:
        (void)0;
    }
    return x;
}
"#;
    check_uninit("r18c71-c68-label-restore-live", src);
}

#[test]
fn vc_forward_goto_link_guard_with_field_address_log_macro_stays_clean() {
    let src = r#"struct device { int x; };
struct pci_bus;
struct pci_dev {
    struct pci_bus *bus;
    struct device dev;
};
struct pci_bus { struct pci_dev *self; };
typedef unsigned int u32;
#define PCI_VC_RES_CTRL 8
#define PCI_VC_RES_STATUS 10
#define PCI_VC_RES_CTRL_ID 0xff
#define PCI_VC_RES_CTRL_ENABLE 0x100
unsigned int cfg_read(struct pci_dev *dev, int pos, u32 *val);
void cfg_write(struct pci_dev *dev, int pos, u32 val);
int root_bus(struct pci_bus *bus);
int wait_pending(struct pci_dev *dev, int pos);
void dev_err(struct device *dev, const char *fmt, ...);
#define pci_err(pdev, fmt, ...) dev_err(&(pdev)->dev, fmt, ##__VA_ARGS__)

static void pci_vc_enable(struct pci_dev *dev, int pos, int res)
{
    int ctrl_pos, status_pos, id, pos2, evcc, i, status_pos2;
    u32 ctrl, cap1, ctrl2;
    struct pci_dev *link = 0;

    ctrl_pos = pos + PCI_VC_RES_CTRL + res;
    status_pos = pos + PCI_VC_RES_STATUS + res;
    cfg_read(dev, ctrl_pos, &ctrl);
    id = ctrl & PCI_VC_RES_CTRL_ID;
    if (root_bus(dev->bus))
        goto enable;
    pos2 = 4;
    if (!pos2)
        goto enable;
    cfg_read(dev->bus->self, pos2, &cap1);
    evcc = cap1 & 7;
    for (i = 1; i < evcc + 1; i++) {
        status_pos2 = pos2 + PCI_VC_RES_STATUS + i;
        cfg_read(dev->bus->self, i, &ctrl2);
        if ((ctrl2 & PCI_VC_RES_CTRL_ID) == (u32)id) {
            link = dev->bus->self;
            break;
        }
    }
    if (!link)
        goto enable;
    if (ctrl2 & PCI_VC_RES_CTRL_ENABLE) {
        ctrl2 &= ~PCI_VC_RES_CTRL_ENABLE;
        cfg_write(link, i, ctrl2);
    }
    ctrl2 |= PCI_VC_RES_CTRL_ENABLE;
    cfg_write(link, i, ctrl2);
enable:
    ctrl |= PCI_VC_RES_CTRL_ENABLE;
    cfg_write(dev, ctrl_pos, ctrl);
    if (!wait_pending(dev, status_pos))
        pci_err(dev, "VC%d negotiation stuck pending\n", id);
    if (link && !wait_pending(link, status_pos2))
        pci_err(link, "VC%d negotiation stuck pending\n", id);
}
"#;
    check_clean("r18c71-vc-field-address-log-macro", src);
}

#[test]
fn memblock_repeat_retry_guard_shape_stays_clean() {
    let src = r#"struct memblock_type {
    int cnt;
    int max;
};
int double_array(struct memblock_type *type);
void merge_regions(struct memblock_type *type, int start_rgn, int end_rgn);

int memblock_add_range(struct memblock_type *type, int base, int end)
{
    int insert = 0;
    int idx, nr_new, start_rgn = -1, end_rgn;

    if (type->cnt * 2 + 1 <= type->max)
        insert = 1;
repeat:
    nr_new = 0;
    for (idx = 0; idx < type->cnt; idx++) {
        if (idx >= end)
            break;
        if (idx + 1 <= base)
            continue;
        if (idx + 1 > base) {
            nr_new++;
            if (insert) {
                if (start_rgn == -1)
                    start_rgn = idx;
                end_rgn = idx + 1;
            }
        }
        base = idx;
    }
    if (base < end) {
        nr_new++;
        if (insert) {
            if (start_rgn == -1)
                start_rgn = idx;
            end_rgn = idx + 1;
        }
    }
    if (!nr_new)
        return 0;
    if (!insert) {
        while (type->cnt + nr_new > type->max)
            if (double_array(type) < 0)
                return -1;
        insert = 1;
        goto repeat;
    } else {
        merge_regions(type, start_rgn, end_rgn);
        return 0;
    }
}
"#;
    check_clean("r18c71-memblock-repeat-guard", src);
}

#[test]
fn namei_goto_inside_do_while_address_of_init_stays_clean() {
    let src = r#"int hz(unsigned long a, unsigned long *adata);
unsigned long prep(unsigned long a, unsigned long *adata);
unsigned long create(unsigned long adata);
unsigned long load(const char *p);

unsigned long hashlen(const char *name)
{
    unsigned long a = 0, adata, mask, len;

    len = 0;
    goto inside;
    do {
        len += 4;
inside:
        a = load(name + len);
    } while (!hz(a, &adata));
    adata = prep(a, &adata);
    mask = create(adata);
    return mask;
}
"#;
    check_clean("r18c71-namei-goto-inside-addr-of", src);
}

#[test]
fn rhashtable_rcu_post_statement_expr_after_return_stays_clean() {
    let src = r#"struct node {
    struct node *next;
    int val;
};
struct node *load(struct node *p);
void barrier_hack(void);

struct node *find_node(struct node **tbl, int size)
{
    int b = 0;
    struct node *pos;

    for (; b < size; b++)
        for (({ barrier_hack(); }),
             pos = tbl[b];
             pos;
             pos = ({ typeof(pos) local = load(pos->next); local; }))
            return pos;
    return 0;
}
"#;
    check_clean("r18c71-rhashtable-rcu-post", src);
}

#[test]
fn mprotect_build_bug_statement_expr_condition_stays_clean() {
    let src = r#"int cond;
int h(void);
int addr_end(int a, int e);
int pmd_none(int *p);
int pmd_is_huge(int v);
int split_needed(void);
void split_pmd(void);
int huge_pmd(void);
int pte_range(void);
void resched(void);
void compiletime_fail(void) __attribute__((noreturn));
#define BUILD_BUG() do { compiletime_fail(); } while (0)
#define HPAGE_PMD_SHIFT ({ BUILD_BUG(); 0; })
#define HPAGE_PMD_SIZE ((1UL) << HPAGE_PMD_SHIFT)
#define unlikely(x) (x)
#define change_prepare() ({ \
    long err = 0; \
    if (unlikely(cond)) { \
        if (h()) \
            err = -1; \
    } \
    err; \
})

long change_pmd_range(int *pmd, int addr, int end)
{
    int next;
    long pages = 0;

    do {
        long ret;
        int _pmd;
again:
        next = addr_end(addr, end);
        ret = change_prepare();
        if (ret) {
            pages = ret;
            break;
        }
        if (pmd_none(pmd))
            goto next;
        _pmd = *pmd;
        if (pmd_is_huge(_pmd)) {
            if ((next - addr != HPAGE_PMD_SIZE) || split_needed()) {
                split_pmd();
                ret = change_prepare();
                if (ret) {
                    pages = ret;
                    break;
                }
            } else {
                ret = huge_pmd();
                if (ret) {
                    if (ret == 5)
                        pages += 5;
                    goto next;
                }
            }
        }
        ret = pte_range();
        if (ret < 0)
            goto again;
        pages += ret;
next:
        resched();
    } while ((addr++, addr != end));
    return pages;
}
"#;
    check_clean("r18c71-mprotect-build-bug-expr", src);
}

#[test]
fn do_while_goto_label_cond_addr_min_stays_clean() {
    let src = r#"int hz(int a, int *adata);
int prep(int a, int *adata);
int create(int adata);
int load(int a);
int f(int a)
{
    int adata, mask;
    goto inside;
    do {
    inside:
        a = load(a);
    } while (!hz(a, &adata));
    adata = prep(a, &adata);
    mask = create(adata);
    return mask;
}
"#;
    check_clean("r18c71-do-while-label-cond-addr-min", src);
}

#[test]
fn do_while_goto_label_cond_assign_stays_clean() {
    let src = r#"int f(int c)
{
    int y;
    goto inside;
    do {
    inside:
        ;
    } while ((y = c));
    return y;
}
"#;
    check_clean("r18c71-do-while-label-cond-assign", src);
}

#[test]
fn do_while_label_continue_valid_stays_clean() {
    let src = r#"int f(int c)
{
    int x;
    goto inside;
    do {
    inside:
        x = 1;
        if (c)
            continue;
        x = 2;
    } while (c);
    return x;
}
"#;
    check_clean("r18c71-do-while-label-continue-valid", src);
}

#[test]
fn pci_err_field_addr_simple_guard_stays_clean() {
    let src = r#"struct device { int x; };
struct pci_dev { struct device dev; };
void dev_err(struct device *dev, const char *fmt, ...);
#define pci_err(pdev, fmt, ...) dev_err(&(pdev)->dev, fmt, ##__VA_ARGS__)
int f(struct pci_dev *p, int c)
{
    int v;
    if (p)
        v = 1;
    if (p) {
        pci_err(p, "x %d\n", c);
        return v;
    }
    return 0;
}
"#;
    check_clean("r18c71-pci-err-field-addr", src);
}

#[test]
fn paren_root_field_addr_guard_stays_clean() {
    let src = r#"struct S { int x; };
int f(struct S *p)
{
    int v;
    int *q;
    if (p)
        v = 1;
    if (p) {
        q = &(p)->x;
        *q = 0;
        return v;
    }
    return 0;
}
"#;
    check_clean("r18c71-paren-root-field-addr", src);
}

#[test]
fn c68_live_switch_init_stays_clean() {
    let src = r#"int f(int k)
{
    int x;
    switch (k) {
    case 0:
        x = 1;
        break;
    default:
        x = 2;
        break;
    }
    return x;
}
"#;
    check_clean("r18c71-c68-live-switch-init", src);
}

#[test]
fn c68_switch_dead_member_root_stays_clean() {
    let src = r#"struct S { int x; };
int f(int k, struct S *p)
{
    int huge;
    if (!p)
        return 0;
    switch (k) {
    case 0:
        break;
        p->x = 1;
    default:
        break;
    }
    if (p)
        huge = 1;
    return huge;
}
"#;
    check_clean("r18c71-c68-switch-dead-member-root", src);
}

#[test]
fn c69_shadow_inner_clean_stays_clean() {
    let src = r#"void panic(const char *fmt, ...) __attribute__((noreturn));
int f(int c, int p)
{
    int x;
    int flag = 0;
    if (c) {
        if (p)
            x = 1;
        flag = 1;
    }
    {
        int flag = 2;
        flag++;
    }
    if (!flag)
        panic("flag");
    if (p)
        return x;
    return 0;
}
"#;
    check_clean("r18c71-c69-shadow-inner-clean", src);
}

#[test]
fn c69_shadow_block_goto_clean_stays_clean() {
    let src = r#"void panic(const char *fmt, ...) __attribute__((noreturn));
int f(int c, int p)
{
    int x;
    int flag = 0;
    if (c) {
        if (p)
            x = 1;
        flag = 1;
    }
    {
        int flag = 2;
        if (flag)
            goto out;
        flag = 3;
    }
out:
    if (flag) {
        if (p)
            return x;
    }
    return 0;
}
"#;
    check_clean("r18c71-c69-shadow-block-goto-clean", src);
}
