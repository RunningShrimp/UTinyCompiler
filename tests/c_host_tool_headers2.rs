//! r18 card 5: additional hosted POSIX/ELF declarations used by host tools.

use std::fs;
use std::path::PathBuf;

use utiny_compiler::{ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!("utiny-host-h2-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }

    fn write(&self, rel: &str, contents: &str) {
        fs::write(self.0.join(rel), contents).expect("write file");
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn extra_host_tool_declarations_check_clean() {
    let p = TempProject::new("h2");
    p.write(
        "main.c",
        r#"#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <strings.h>
#include <signal.h>
#include <sys/stat.h>
#include <elf.h>
#include <libelf.h>
#include <gelf.h>

int probe(const char *src, Elf *elf) {
    stack_t ss;
    struct stat st;
    char buf[32];
    char *out = 0;
    FILE *pipe = popen("true", "r");
    if (pipe)
        pclose(pipe);
    asprintf(&out, "%s", src);
    if (out)
        free(out);
    strlcpy(buf, src, sizeof(buf));
    strlcat(buf, "x", sizeof(buf));
    char *save = 0;
    if (strsep(&save, ":"))
        buf[0] = 0;
    if (strchrnul(src, 'x') && strcasestr(src, "x") && memmem(src, 1, src, 1))
        buf[0] = 0;
    ss.ss_sp = malloc(SIGSTKSZ);
    ss.ss_flags = 0;
    ss.ss_size = SIGSTKSZ;
    if (ss.ss_sp)
        sigaltstack(&ss, 0);
    return (int)(S_IXUSR + S_IRWXU + R_386_8 + R_386_16 + R_386_PC8 + R_386_PC16 +
                 R_ARM_ABS32 + R_ARM_CALL + R_LARCH_ALIGN + R_MIPS_LO16 + R_RISCV_SUB32 +
                 (int)sizeof(st) + (int)sizeof(Elf32_Rel)) +
           (elf32_getehdr(elf) != 0) + (elf64_getehdr(elf) != 0);
}
int main(void) { return probe("x", 0) == 0; }
"#,
    );
    p.write(
        "project.json",
        r#"{"language_profile":"c11-native/0.5","target":"utiny-vm64-v2","files":["main.c"],"stdlib":true}"#,
    );
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    let out = Session::new().check(&input);
    let msgs: Vec<String> = out
        .diagnostics
        .iter()
        .map(|d| format!("[{}] {}", d.code, d.message))
        .collect();
    assert!(
        out.ok,
        "extra host header declarations must check clean, got: {msgs:?}"
    );
}
