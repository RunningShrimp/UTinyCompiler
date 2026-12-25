//! r18 card 7: remaining host-tool typing and uninit shapes.

use std::fs;
use std::path::PathBuf;

use utiny_compiler::{ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("utiny-host-more-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn check_clean(tag: &str, src: &str) {
    check_clean_stdlib(tag, false, src);
}

fn check_clean_stdlib(tag: &str, stdlib: bool, src: &str) {
    let p = TempProject::new(tag);
    fs::write(p.0.join("main.c"), src).expect("write main.c");
    fs::write(
        p.0.join("project.json"),
        format!(
            "{{\"language_profile\":\"c11-native/0.5\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":{stdlib}}}"
        ),
    )
    .expect("write manifest");
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    let out = Session::new().check(&input);
    let msgs: Vec<String> = out
        .diagnostics
        .iter()
        .map(|d| format!("[{}] {}", d.code, d.message))
        .collect();
    assert!(out.ok, "{tag}: must check clean, got: {msgs:?}");
}

#[test]
fn typeof_member_local_supports_sizeof() {
    check_clean(
        "typeof-member-sizeof",
        r#"struct pcmcia_device_id { unsigned short match_flags; unsigned char device_no; };
int f(void *m) {
    typeof(((struct pcmcia_device_id *)0)->device_no) device_no =
        *((const unsigned char *)m);
    return (int)sizeof(device_no) + (int)device_no;
}
int main(void) { return f(0); }
"#,
    );
}

#[test]
fn sizeof_nested_unaligned_statement_expression_has_type() {
    check_clean(
        "unaligned-sizeof",
        r#"unsigned short bswap_16(unsigned short x);
unsigned int bswap_32(unsigned int x);
unsigned long bswap_64(unsigned long x);
extern int target_is_big_endian, host_is_big_endian;
#define bswap(x) ({ _Static_assert(sizeof(x) == 1 || sizeof(x) == 2 || sizeof(x) == 4 || sizeof(x) == 8, "bug"); (typeof(x))(sizeof(x) == 2 ? bswap_16(x) : sizeof(x) == 4 ? bswap_32(x) : sizeof(x) == 8 ? bswap_64(x) : x); })
#define TO_NATIVE(x) (target_is_big_endian == host_is_big_endian ? x : bswap(x))
struct pcmcia_device_id { unsigned int prod_id_hash[4]; };
#define __get_unaligned_t(type, ptr) ({ const struct { type x; } __attribute__((__packed__)) *__pptr = (typeof(__pptr))(ptr); __pptr->x; })
#define get_unaligned(ptr) __get_unaligned_t(typeof(*(ptr)), (ptr))
#define get_unaligned_native(ptr) ({ typeof(*(ptr)) _val = get_unaligned(ptr); TO_NATIVE(_val); })
int f(const char *m) {
    typeof(((struct pcmcia_device_id *)0)->prod_id_hash) *prod_id_hash =
        (typeof(*prod_id_hash) *)(m);
    return (int)sizeof(get_unaligned_native(*prod_id_hash + 0));
}
int main(void) { return f(0); }
"#,
    );
}

#[test]
fn bool_function_condition_has_matching_ir_type() {
    check_clean(
        "bool-condition",
        r#"_Bool is_visible(int x);
int check(int x) {
    if (!is_visible(x))
        return 1;
    if (is_visible(x))
        return 2;
    return 0;
}
int main(void) { return check(1); }
"#,
    );
}

#[test]
fn bool_false_is_a_null_pointer_constant() {
    check_clean(
        "bool-false-null",
        r#"#define false ((_Bool)0)
struct opts { const char *disas; };
int f(struct opts *o) { o->disas = false; return o->disas == 0; }
int main(void) { struct opts o; return f(&o) - 1; }
"#,
    );
}

#[test]
fn omitted_ternary_with_string_literal_checks_clean() {
    check_clean(
        "cond-omitted-literal",
        r#"char *getenv(const char *name);
const char *prefix(void) { return getenv("CONFIG_") ?: "CONFIG_"; }
int main(void) { return prefix() == 0; }
"#,
    );
}

#[test]
fn kconfig_check_conf_first_if_checks_clean() {
    check_clean_stdlib(
        "kconfig-check-conf",
        true,
        r#"#include <stdbool.h>
struct symbol { const char *name; };
struct menu { struct symbol *sym; struct menu *list; struct menu *next; };
bool menu_is_visible(struct menu *menu);
bool sym_has_value(struct symbol *sym);
bool sym_is_changeable(struct symbol *sym);
static void check_conf(struct menu *menu) {
    struct symbol *sym;
    struct menu *child;
    if (!menu_is_visible(menu))
        return;
    sym = menu->sym;
    if (sym && !sym_has_value(sym) && sym_is_changeable(sym)) {
        sym->name = menu->sym->name;
    }
    for (child = menu->list; child; child = child->next)
        check_conf(child);
}
int main(void) { return 0; }
"#,
    );
}

#[test]
fn while_true_terminates_function() {
    check_clean(
        "while-true",
        r#"#define true ((_Bool)1)
int f(int x) {
    while (true) {
        if (x)
            return 1;
    }
}
int main(void) { return f(1) - 1; }
"#,
    );
}

#[test]
fn seed_flag_correlates_initialization_through_if() {
    check_clean(
        "seed-flag",
        r#"int set_seed(const char *env) {
    unsigned int seed;
    int seed_set = 0;
    if (env && *env) {
        seed = (unsigned int)env[0];
        if (env[1] == 0)
            seed_set = 1;
    }
    if (!seed_set) {
        seed = 42;
    }
    return (int)seed;
}
int main(void) { return set_seed("x"); }
"#,
    );
}
