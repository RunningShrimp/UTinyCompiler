//! r18 card 6: semantic shapes used by Linux build host tools.

use std::fs;
use std::path::PathBuf;

use utiny_compiler::{ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("utiny-host-sem-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }

    fn write(&self, stdlib: bool, src: &str) {
        fs::write(self.0.join("main.c"), src).expect("write main.c");
        let manifest = format!(
            "{{\"language_profile\":\"c11-native/0.5\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":{stdlib}}}"
        );
        fs::write(self.0.join("project.json"), manifest).expect("write manifest");
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn check_clean(tag: &str, stdlib: bool, src: &str) {
    let p = TempProject::new(tag);
    p.write(stdlib, src);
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
fn main_with_argc_argv_checks_clean() {
    check_clean(
        "main-args",
        false,
        "int main(int argc, char **argv) { return argc + (argv != 0); }\n",
    );
}

#[test]
fn statement_expression_return_terminates_function() {
    check_clean(
        "stmt-expr-return",
        false,
        r#"int f(void) {
    ({ return 7; });
}
int main(void) { return f() - 7; }
"#,
    );
}

#[test]
fn leading_noreturn_attribute_marks_function() {
    check_clean(
        "leading-noreturn",
        false,
        r#"static __attribute__((__noreturn__)) inline void die(const char *m) { (void)m; while (1) {} }
int f(int x) { if (x) return 1; die("bad"); }
int main(void) { return f(1) - 1; }
"#,
    );
}

#[test]
fn sprintf_with_pointer_varargs_falls_back() {
    check_clean(
        "sprintf-ptr",
        true,
        r#"#include <stdio.h>
int f(char *buf, const char *base) { return sprintf(buf, "%.*s.%s.cmd", 1, base, base); }
int main(void) { char b[16]; return f(b, "x"); }
"#,
    );
}

#[test]
fn const_pointer_array_parameter_is_modifiable() {
    check_clean(
        "const-ptr-array",
        false,
        r#"int f(const char *const patterns[]) { patterns++; return patterns != 0; }
int main(void) { return f(0); }
"#,
    );
}

#[test]
fn gelf_reloc_macros_are_declared() {
    check_clean(
        "gelf-macros",
        true,
        r#"#include <gelf.h>
unsigned long f(unsigned long info, unsigned char st) {
    return (unsigned long)GELF_R_SYM(info) + (unsigned long)GELF_ST_TYPE(st) +
           (unsigned long)GELF_ST_BIND(st) + (unsigned long)GELF_ST_INFO(0, 1);
}
int main(void) { return f(0, 0) != 0; }
"#,
    );
}

#[test]
fn struct_brace_zero_initializes_union_member() {
    check_clean(
        "brace-zero-union",
        false,
        r#"union U { void (*fn)(int); int x; };
struct S { union U u; int y; };
int main(void) { struct S s = {0}; return s.y; }
"#,
    );
}
