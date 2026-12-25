//! r18 card 3: the native profile's virtual stdlib surface covers the hosted
//! POSIX/Linux headers kernel build tools and userland programs include.

use std::fs;
use std::path::PathBuf;

use utiny_compiler::{ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!("utiny-host-vh-{tag}-{}", std::process::id()));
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
fn hosted_posix_virtual_headers_check_clean() {
    let p = TempProject::new("all");
    p.write(
        "main.c",
        r#"#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <strings.h>
#include <ctype.h>
#include <stdarg.h>
#include <stdint.h>
#include <inttypes.h>
#include <sys/types.h>
#include <sys/stat.h>
#include <sys/time.h>
#include <sys/mman.h>
#include <sys/select.h>
#include <sys/ioctl.h>
#include <sys/resource.h>
#include <sys/sendfile.h>
#include <sys/wait.h>
#include <sys/socket.h>
#include <netinet/in.h>
#include <arpa/inet.h>
#include <time.h>
#include <signal.h>
#include <pthread.h>
#include <fnmatch.h>
#include <regex.h>
#include <byteswap.h>
#include <endian.h>
#include <getopt.h>
#include <dirent.h>
#include <termios.h>
#include <unistd.h>
#include <fcntl.h>
#include <errno.h>
#include <linux/errno.h>
#include <linux/limits.h>
#include <asm/types.h>
#include <asm/posix_types.h>
#include <asm/byteorder.h>
#include <elf.h>
#include <libelf.h>
#include <gelf.h>
#include <malloc.h>
#include <alloca.h>
#include <libintl.h>

int main(void) {
    struct stat st;
    struct timespec ts;
    struct timeval tv;
    fd_set fds;
    struct sigaction sa;
    struct rlimit rl;
    struct sockaddr_in addr;
    Elf64_Ehdr ehdr;
    GElf_Shdr shdr;
    regex_t rx;
    int f = O_RDONLY;
    FD_ZERO(&fds);
    sa.sa_handler = SIG_DFL;
    memset(&st, 0, sizeof(st));
    memset(&ts, 0, sizeof(ts));
    memset(&tv, 0, sizeof(tv));
    memset(&sa, 0, sizeof(sa));
    memset(&rl, 0, sizeof(rl));
    memset(&addr, 0, sizeof(addr));
    memset(&ehdr, 0, sizeof(ehdr));
    memset(&shdr, 0, sizeof(shdr));
    memset(&rx, 0, sizeof(rx));
    (void)f;
    return (int)(st.st_size + ts.tv_sec + tv.tv_sec + rl.rlim_cur + addr.sin_port + fnmatch("a", "a", 0) + (int)sizeof(fds) + ehdr.e_type + shdr.sh_type + (int)sizeof(rx));
}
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
        "hosted virtual headers must check clean, got: {msgs:?}"
    );
}
