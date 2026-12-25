use std::collections::BTreeMap;

/// Hosted C/POSIX declarations for functions stdio.h uses with format strings.
pub(super) const STDIO_HOST_PROTOS: &str = "\
int snprintf(char *buf, size_t size, const char *fmt, ...);
int vprintf(const char *fmt, va_list ap);
int vfprintf(FILE *stream, const char *fmt, va_list ap);
int vsprintf(char *buf, const char *fmt, va_list ap);
int vsnprintf(char *buf, size_t size, const char *fmt, va_list ap);
int fscanf(FILE *stream, const char *fmt, ...);
int scanf(const char *fmt, ...);
FILE *popen(const char *command, const char *type);
int pclose(FILE *stream);
int asprintf(char **strp, const char *fmt, ...);
int vasprintf(char **strp, const char *fmt, va_list ap);
";

fn entry(h: &mut BTreeMap<String, String>, key: &str, src: &str) {
    h.insert(key.to_owned(), src.to_owned());
}

/// POSIX / Linux host-tool virtual headers. Declarations only: native codegen
/// binds them to the host toolchain layer at link time; deterministic VM
/// profiles keep rejecting the host-dependent subset at include time.
pub(super) fn posix_c11_headers() -> BTreeMap<String, String> {
    let mut h = BTreeMap::new();
    entry(
        &mut h,
        "<inttypes.h>",
        include_str!("../../resources/c11_headers/inttypes.h"),
    );
    entry(&mut h, "<memory.h>", "#pragma once\n#include <string.h>\n");
    entry(
        &mut h,
        "<sys/time.h>",
        include_str!("../../resources/c11_headers/sys_time.h"),
    );
    entry(
        &mut h,
        "<sys/types.h>",
        include_str!("../../resources/c11_headers/sys_types.h"),
    );
    entry(
        &mut h,
        "<unistd.h>",
        include_str!("../../resources/c11_headers/unistd.h"),
    );
    entry(
        &mut h,
        "<sys/random.h>",
        "#pragma once\n#include <sys/types.h>\n#define GRND_NONBLOCK 0x0001\n#define GRND_RANDOM 0x0002\nssize_t getrandom(void *buf, unsigned long buflen, unsigned int flags);\n",
    );
    entry(
        &mut h,
        "<fcntl.h>",
        include_str!("../../resources/c11_headers/fcntl.h"),
    );
    entry(
        &mut h,
        "<errno.h>",
        include_str!("../../resources/c11_headers/errno.h"),
    );
    entry(
        &mut h,
        "<sys/mman.h>",
        include_str!("../../resources/c11_headers/sys_mman.h"),
    );
    entry(
        &mut h,
        "<sys/stat.h>",
        include_str!("../../resources/c11_headers/sys_stat.h"),
    );
    entry(
        &mut h,
        "<sys/select.h>",
        include_str!("../../resources/c11_headers/sys_select.h"),
    );
    entry(
        &mut h,
        "<time.h>",
        include_str!("../../resources/c11_headers/time.h"),
    );
    entry(
        &mut h,
        "<signal.h>",
        include_str!("../../resources/c11_headers/signal.h"),
    );
    entry(
        &mut h,
        "<pthread.h>",
        include_str!("../../resources/c11_headers/pthread.h"),
    );
    entry(
        &mut h,
        "<fnmatch.h>",
        include_str!("../../resources/c11_headers/fnmatch.h"),
    );
    entry(
        &mut h,
        "<sys/socket.h>",
        include_str!("../../resources/c11_headers/sys_socket.h"),
    );
    entry(
        &mut h,
        "<netinet/in.h>",
        include_str!("../../resources/c11_headers/netinet_in.h"),
    );
    entry(
        &mut h,
        "<arpa/inet.h>",
        include_str!("../../resources/c11_headers/arpa_inet.h"),
    );
    entry(
        &mut h,
        "<regex.h>",
        include_str!("../../resources/c11_headers/regex.h"),
    );
    entry(
        &mut h,
        "<byteswap.h>",
        include_str!("../../resources/c11_headers/byteswap.h"),
    );
    entry(
        &mut h,
        "<endian.h>",
        include_str!("../../resources/c11_headers/endian.h"),
    );
    entry(
        &mut h,
        "<getopt.h>",
        include_str!("../../resources/c11_headers/getopt.h"),
    );
    entry(
        &mut h,
        "<dirent.h>",
        include_str!("../../resources/c11_headers/dirent.h"),
    );
    entry(
        &mut h,
        "<termios.h>",
        include_str!("../../resources/c11_headers/termios.h"),
    );
    entry(
        &mut h,
        "<sys/ioctl.h>",
        include_str!("../../resources/c11_headers/sys_ioctl.h"),
    );
    entry(
        &mut h,
        "<sys/resource.h>",
        include_str!("../../resources/c11_headers/sys_resource.h"),
    );
    entry(
        &mut h,
        "<sys/sendfile.h>",
        include_str!("../../resources/c11_headers/sys_sendfile.h"),
    );
    entry(
        &mut h,
        "<sys/wait.h>",
        include_str!("../../resources/c11_headers/sys_wait.h"),
    );
    entry(
        &mut h,
        "<linux/errno.h>",
        include_str!("../../resources/c11_headers/linux_errno.h"),
    );
    entry(
        &mut h,
        "<linux/limits.h>",
        include_str!("../../resources/c11_headers/linux_limits.h"),
    );
    entry(
        &mut h,
        "<strings.h>",
        include_str!("../../resources/c11_headers/strings.h"),
    );
    entry(
        &mut h,
        "<alloca.h>",
        include_str!("../../resources/c11_headers/alloca.h"),
    );
    entry(
        &mut h,
        "<malloc.h>",
        include_str!("../../resources/c11_headers/malloc.h"),
    );
    entry(
        &mut h,
        "<libintl.h>",
        include_str!("../../resources/c11_headers/libintl.h"),
    );
    entry(
        &mut h,
        "<asm/types.h>",
        include_str!("../../resources/c11_headers/asm_types.h"),
    );
    entry(
        &mut h,
        "<asm/posix_types.h>",
        include_str!("../../resources/c11_headers/asm_posix_types.h"),
    );
    entry(
        &mut h,
        "<asm/byteorder.h>",
        include_str!("../../resources/c11_headers/asm_byteorder.h"),
    );
    entry(
        &mut h,
        "<elf.h>",
        include_str!("../../resources/c11_headers/elf.h"),
    );
    entry(
        &mut h,
        "<libelf.h>",
        include_str!("../../resources/c11_headers/libelf.h"),
    );
    entry(
        &mut h,
        "<gelf.h>",
        include_str!("../../resources/c11_headers/gelf.h"),
    );
    h
}
