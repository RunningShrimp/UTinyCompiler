//! r18-c70: regressions in initialization/guard tracking across gotos,
//! loop exits, and type-check-only dead expression lowering.
//!
//! The five positive shapes mirror the kernel TUs that regressed in RP22:
//! drivers/pci/vc.o, mm/memblock.o, mm/mprotect.o, fs/namei.o and
//! lib/rhashtable.o. Every C source below was checked with
//! `clang -fsyntax-only -std=gnu11` before wiring it in.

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
    check_clean("r18c70-vc-field-address-log-macro", src);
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
    check_clean("r18c70-memblock-repeat-guard", src);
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
    check_clean("r18c70-namei-goto-inside-addr-of", src);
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
    check_clean("r18c70-rhashtable-rcu-post", src);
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
    check_clean("r18c70-mprotect-build-bug-expr", src);
}

#[test]
fn c68_switch_dead_assignment_still_reports_uninit() {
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
    check_uninit("r18c70-c68-switch-dead-assign", src);
}

#[test]
fn c69_shadow_alias_field_guard_modified_still_reports_uninit() {
    let src = r#"struct S { int x; };
int f(int c)
{
    struct S s = {0};
    struct S *q = &s;
    int x;
    int flag = 0;
    if (c) {
        if (q->x)
            x = 1;
        flag = 1;
    }
    {
        int flag = 2;
        s.x = 1;
    }
    if (flag && q->x)
        return x;
    return 0;
}
"#;
    check_uninit("r18c70-c69-alias-field-guard", src);
}
