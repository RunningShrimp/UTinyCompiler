use super::*;

pub fn is_unsupported_host_c_header(name: &str) -> bool {
    matches!(
        name,
        "time.h"
            | "pthread.h"
            | "signal.h"
            | "sys/stat.h"
            | "sys/socket.h"
            | "netinet/in.h"
            | "arpa/inet.h"
    )
}

pub fn virtual_c11_headers() -> BTreeMap<String, String> {
    let mut h = BTreeMap::new();
    h.insert(
        "<stddef.h>".to_owned(),
        include_str!("../../resources/c11_headers/stddef.h").to_owned(),
    );
    h.insert(
        "<stdint.h>".to_owned(),
        include_str!("../../resources/c11_headers/stdint.h").to_owned(),
    );
    h.insert(
        "<stdbool.h>".to_owned(),
        include_str!("../../resources/c11_headers/stdbool.h").to_owned(),
    );
    h.insert(
        "<stdalign.h>".to_owned(),
        include_str!("../../resources/c11_headers/stdalign.h").to_owned(),
    );
    h.insert(
        "<limits.h>".to_owned(),
        include_str!("../../resources/c11_headers/limits.h").to_owned(),
    );
    h.insert(
        "<float.h>".to_owned(),
        include_str!("../../resources/c11_headers/float.h").to_owned(),
    );
    h.insert(
        "<assert.h>".to_owned(),
        include_str!("../../resources/c11_headers/assert.h").to_owned(),
    );
    h.insert(
        "<stdarg.h>".to_owned(),
        include_str!("../../resources/c11_headers/stdarg.h").to_owned(),
    );
    h.insert(
        "<ctype.h>".to_owned(),
        include_str!("../../resources/c11_headers/ctype.h").to_owned(),
    );
    for (key, src) in super::posix_c11_headers_fn::posix_c11_headers() {
        h.insert(key, src);
    }
    h.insert(
        "<string.h>".to_owned(),
        include_str!("../../resources/c11_headers/string.h").to_owned(),
    );
    h.insert(
        "<stdlib.h>".to_owned(),
        include_str!("../../resources/c11_headers/stdlib.h").to_owned(),
    );
    h.insert(
        "<math.h>".to_owned(),
        include_str!("../../resources/c11_headers/math.h").to_owned(),
    );
    let mut stdio = include_str!("../../resources/c11_headers/stdio.h").to_owned();
    stdio.push_str(super::posix_c11_headers_fn::STDIO_HOST_PROTOS);
    h.insert("<stdio.h>".to_owned(), stdio);
    h.insert(
        "<stdbit.h>".to_owned(),
        include_str!("../../resources/c11_headers/stdbit.h").to_owned(),
    );
    h.insert(
        "<stdatomic.h>".to_owned(),
        include_str!("../../resources/c11_headers/stdatomic.h").to_owned(),
    );
    h.insert(
        "<stdckdint.h>".to_owned(),
        include_str!("../../resources/c11_headers/stdckdint.h").to_owned(),
    );
    h
}

pub const LIBC_STRING_SRC: &str = r#"
typedef unsigned long size_t;
void *malloc(size_t size);
void free(void *ptr);
void *memcpy(void *dst, const void *src, size_t n);
void *memmove(void *dst, const void *src, size_t n);
void *memchr(const void *s, int c, size_t n) {
    const unsigned char *p = (const unsigned char *)s;
    unsigned char target = (unsigned char)c;
    for (size_t i = 0; i < n; i = i + 1) {
        if (*(p + i) == target) {
            return (void *)(p + i);
        }
    }
    return (void *)0;
}
char *strchr(const char *s, int c) {
    char target = (char)c;
    size_t i = 0;
    while (1) {
        char ch = *(s + i);
        if (ch == target) {
            return (char *)(s + i);
        }
        if (ch == 0) {
            return (char *)0;
        }
        i = i + 1;
    }
    return (char *)0;
}
void *memset(void *dst, int c, size_t n) {
    unsigned char *d = (unsigned char *)dst;
    unsigned char v = (unsigned char)c;
    for (size_t i = 0; i < n; i = i + 1) {
        *(d + i) = v;
    }
    return dst;
}
int memcmp(const void *a, const void *b, size_t n) {
    const unsigned char *pa = (const unsigned char *)a;
    const unsigned char *pb = (const unsigned char *)b;
    for (size_t i = 0; i < n; i = i + 1) {
        unsigned char ca = *(pa + i);
        unsigned char cb = *(pb + i);
        if (ca != cb) {
            return (int)ca - (int)cb;
        }
    }
    return 0;
}
size_t strlen(const char *s) {
    size_t n = 0;
    while (*(s + n) != 0) {
        n = n + 1;
    }
    return n;
}
int strcmp(const char *a, const char *b) {
    size_t i = 0;
    while (*(a + i) != 0 && *(a + i) == *(b + i)) {
        i = i + 1;
    }
    return (int)(unsigned char)(*(a + i)) - (int)(unsigned char)(*(b + i));
}
int strncmp(const char *a, const char *b, size_t n) {
    for (size_t i = 0; i < n; i = i + 1) {
        unsigned char ca = (unsigned char)(*(a + i));
        unsigned char cb = (unsigned char)(*(b + i));
        if (ca != cb || ca == 0) {
            return (int)ca - (int)cb;
        }
    }
    return 0;
}
char *strcpy(char *dst, const char *src) {
    size_t i = 0;
    while (*(src + i) != 0) {
        *(dst + i) = *(src + i);
        i = i + 1;
    }
    *(dst + i) = 0;
    return dst;
}
char *strncpy(char *dst, const char *src, size_t n) {
    size_t i = 0;
    while (i < n && *(src + i) != 0) {
        *(dst + i) = *(src + i);
        i = i + 1;
    }
    while (i < n) {
        *(dst + i) = 0;
        i = i + 1;
    }
    return dst;
}
"#;

pub const LIBC_CTYPE_SRC: &str = r#"
int isdigit(int c) { return (c >= 48 && c <= 57) ? 1 : 0; }
int isalpha(int c) { return ((c >= 65 && c <= 90) || (c >= 97 && c <= 122)) ? 1 : 0; }
int isalnum(int c) { return (isalpha(c) || isdigit(c)) ? 1 : 0; }
int isspace(int c) { return (c == 32 || c == 9 || c == 10 || c == 11 || c == 12 || c == 13) ? 1 : 0; }
int isxdigit(int c) { return (isdigit(c) || (c >= 65 && c <= 70) || (c >= 97 && c <= 102)) ? 1 : 0; }
int tolower(int c) { return (c >= 65 && c <= 90) ? (c + 32) : c; }
int toupper(int c) { return (c >= 97 && c <= 122) ? (c - 32) : c; }
"#;

pub const LIBC_STDLIB_CORE_SRC: &str = include_str!("../../resources/libc_stdlib_core_src.c");
