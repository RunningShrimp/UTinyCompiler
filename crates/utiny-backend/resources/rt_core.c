/* libutiny_rt_core — deterministic native runtime for UTinyCompiler (SPEC-NATIVE-001) */
#include <stdint.h>
#if defined(__wasm__) || defined(__wasm32__)
/* Freestanding wasm has no libc headers; the embedder provides the libc
 * symbols at link time, so declarations suffice (SPEC-NATIVE-001 wasm32
 * freestanding profile). */
typedef struct _UTINY_RT_FILE FILE;
extern int fputs(const char *, FILE *);
extern int fputc(int, FILE *);
extern int snprintf(char *, unsigned long, const char *, ...);
extern void *stderr;
typedef unsigned long size_t;
extern void exit(int);
extern void *malloc(unsigned long);
extern void *memcpy(void *, const void *, unsigned long);
extern unsigned long strlen(const char *);
extern int memcmp(const void *, const void *, unsigned long);
extern int strcmp(const char *, const char *);
extern double strtod(const char *, char **);
extern long long strtoll(const char *, char **, int);
#else
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#endif

typedef struct { const char *ptr; int64_t len; } utiny_str_t;
typedef struct { int64_t value; int8_t ok; } utiny_parse_i64_t;
typedef struct { double value; int8_t ok; } utiny_parse_f64_t;
typedef struct { uint32_t cp; int64_t width; } utiny_utf8_decode_t;

static void utiny_trap_impl(const char *kind) {
    fputs("utiny runtime trap: ", stderr);
    fputs(kind, stderr);
    fputc('\n', stderr);
    exit(1);
}

void utiny_rt_trap_div0(void) { utiny_trap_impl("integer division by zero (E-TRAP-DIVIDE-BY-ZERO)"); }
void utiny_rt_trap_overflow(void) { utiny_trap_impl("arithmetic overflow (E-TRAP-OVERFLOW)"); }
void utiny_rt_trap_bounds(void) { utiny_trap_impl("index out of bounds (E-TRAP-ARRAY-BOUNDS)"); }
void utiny_rt_trap_null(void) { utiny_trap_impl("null pointer dereference (E-TRAP-NULL-DEREF)"); }
void utiny_rt_trap_null_call(void) { utiny_trap_impl("null function pointer call (E-TRAP-NULL-CALL)"); }
void utiny_rt_trap_shift(void) { utiny_trap_impl("invalid shift amount (E-TRAP-SHIFT)"); }
void utiny_rt_trap_cast(void) { utiny_trap_impl("invalid float-to-int conversion (E-TRAP-FLOAT-TO-INT)"); }
void utiny_rt_trap_slice(void) { utiny_trap_impl("invalid slice range (E-TRAP-SLICE-BOUNDS)"); }
void utiny_rt_trap_enum_tag(void) { utiny_trap_impl("tagged enum variant mismatch (E-TRAP-ENUM-TAG)"); }

static char *utiny_alloc(int64_t n) {
    char *p = (char *)malloc(n > 0 ? (size_t)n : 1u);
    if (!p) { utiny_trap_impl("out of memory"); }
    return p;
}

utiny_str_t utiny_str_concat(utiny_str_t a, utiny_str_t b) {
    utiny_str_t r;
    r.len = a.len + b.len;
    char *buf = utiny_alloc(r.len);
    if (a.len > 0) { memcpy(buf, a.ptr, (size_t)a.len); }
    if (b.len > 0) { memcpy(buf + a.len, b.ptr, (size_t)b.len); }
    r.ptr = buf;
    return r;
}

int8_t utiny_str_eq(utiny_str_t a, utiny_str_t b) {
    if (a.len != b.len) { return 0; }
    if (a.len == 0) { return 1; }
    return memcmp(a.ptr, b.ptr, (size_t)a.len) == 0 ? 1 : 0;
}

int32_t utiny_str_cmp(utiny_str_t a, utiny_str_t b) {
    int64_t n = a.len < b.len ? a.len : b.len;
    int c = n > 0 ? memcmp(a.ptr, b.ptr, (size_t)n) : 0;
    if (c != 0) { return c < 0 ? -1 : 1; }
    if (a.len < b.len) { return -1; }
    if (a.len > b.len) { return 1; }
    return 0;
}

utiny_str_t utiny_str_slice(utiny_str_t s, int64_t start, int64_t end) {
    if (start < 0 || end < start || end > s.len) { utiny_rt_trap_slice(); }
    utiny_str_t r;
    r.ptr = s.ptr + start;
    r.len = end - start;
    return r;
}

utiny_str_t utiny_format_i64(int64_t v) {
    char *buf = utiny_alloc(24);
    int n = snprintf(buf, 24, "%lld", (long long)v);
    utiny_str_t r; r.ptr = buf; r.len = n; return r;
}

utiny_str_t utiny_format_u64(uint64_t v) {
    char *buf = utiny_alloc(24);
    int n = snprintf(buf, 24, "%llu", (unsigned long long)v);
    utiny_str_t r; r.ptr = buf; r.len = n; return r;
}

utiny_str_t utiny_format_f64(double v) {
    if (v != v) {
        utiny_str_t r; r.ptr = "NaN"; r.len = 3; return r;
    }
    if (v > 1.7976931348623157e308 || v < -1.7976931348623157e308) {
        /* unreachable on IEEE-754; kept for clarity */
    }
    if (v == 1.0/0.0) { utiny_str_t r; r.ptr = "+Inf"; r.len = 4; return r; }
    if (v == -1.0/0.0) { utiny_str_t r; r.ptr = "-Inf"; r.len = 4; return r; }
    char tmp[40];
    uint64_t bits; memcpy(&bits, &v, 8);
    for (int prec = 1; prec <= 17; prec++) {
        snprintf(tmp, sizeof tmp, "%.*g", prec, v);
        double back = strtod(tmp, (char **)0);
        uint64_t bbits; memcpy(&bbits, &back, 8);
        if (bbits == bits) {
            int64_t n = (int64_t)strlen(tmp);
            char *buf = utiny_alloc(n);
            memcpy(buf, tmp, (size_t)n);
            utiny_str_t r; r.ptr = buf; r.len = n; return r;
        }
    }
    snprintf(tmp, sizeof tmp, "%.17g", v);
    int64_t n = (int64_t)strlen(tmp);
    char *buf = utiny_alloc(n);
    memcpy(buf, tmp, (size_t)n);
    utiny_str_t r; r.ptr = buf; r.len = n; return r;
}

utiny_str_t utiny_format_f64_prec(double v, int32_t prec) {
    if (v != v) { utiny_str_t r; r.ptr = "nan"; r.len = 3; return r; }
    if (v == 1.0/0.0) { utiny_str_t r; r.ptr = "inf"; r.len = 3; return r; }
    if (v == -1.0/0.0) { utiny_str_t r; r.ptr = "-inf"; r.len = 4; return r; }
    if (prec < 0) { prec = 0; }
    if (prec > 32) { prec = 32; }
    char tmp[64];
    snprintf(tmp, sizeof tmp, "%.*f", (int)prec, v);
    int64_t n = (int64_t)strlen(tmp);
    char *buf = utiny_alloc(n);
    memcpy(buf, tmp, (size_t)n);
    utiny_str_t r; r.ptr = buf; r.len = n; return r;
}

static int64_t trim_start(const char *p, int64_t len) {
    int64_t i = 0;
    while (i < len && (p[i] == ' ' || p[i] == '\t' || p[i] == '\n' || p[i] == '\r' || p[i] == '\v' || p[i] == '\f')) { i++; }
    return i;
}
static int64_t trim_end(const char *p, int64_t len) {
    int64_t i = len;
    while (i > 0 && (p[i-1] == ' ' || p[i-1] == '\t' || p[i-1] == '\n' || p[i-1] == '\r' || p[i-1] == '\v' || p[i-1] == '\f')) { i--; }
    return i;
}

utiny_parse_i64_t utiny_parse_i64(utiny_str_t s) {
    utiny_parse_i64_t r; r.value = 0; r.ok = 0;
    int64_t lo = trim_start(s.ptr, s.len);
    int64_t hi = trim_end(s.ptr, s.len);
    if (lo >= hi) { return r; }
    char *buf = utiny_alloc(hi - lo + 1);
    memcpy(buf, s.ptr + lo, (size_t)(hi - lo));
    buf[hi - lo] = 0;
    char *endp = (char *)0;
    long long v = strtoll(buf, &endp, 10);
    if (endp == buf || *endp != 0) { return r; }
    r.value = (int64_t)v;
    r.ok = 1;
    return r;
}

utiny_parse_f64_t utiny_parse_f64(utiny_str_t s) {
    utiny_parse_f64_t r; r.value = 0.0; r.ok = 0;
    int64_t lo = trim_start(s.ptr, s.len);
    int64_t hi = trim_end(s.ptr, s.len);
    if (lo >= hi) { return r; }
    char *buf = utiny_alloc(hi - lo + 1);
    memcpy(buf, s.ptr + lo, (size_t)(hi - lo));
    buf[hi - lo] = 0;
    char *endp = (char *)0;
    double v = strtod(buf, &endp);
    if (endp == buf || *endp != 0) { return r; }
    if (v != v) {
        uint64_t qnan = 0x7ff8000000000000ULL;
        memcpy(&v, &qnan, 8);
    }
    r.value = v;
    r.ok = 1;
    return r;
}

int64_t utiny_utf8_len(utiny_str_t s) {
    int64_t count = 0;
    int64_t i = 0;
    while (i < s.len) {
        unsigned char c = (unsigned char)s.ptr[i];
        if (c < 0x80) { i += 1; }
        else if ((c >> 5) == 0x6 && i + 1 < s.len) { i += 2; }
        else if ((c >> 4) == 0xE && i + 2 < s.len) { i += 3; }
        else if ((c >> 3) == 0x1E && i + 3 < s.len) { i += 4; }
        else { i += 1; }
        count++;
    }
    return count;
}

utiny_utf8_decode_t utiny_utf8_decode(utiny_str_t s, int64_t off) {
    utiny_utf8_decode_t r; r.cp = 0; r.width = 0;
    if (off < 0 || off >= s.len) { return r; }
    const unsigned char *p = (const unsigned char *)s.ptr + off;
    int64_t rem = s.len - off;
    unsigned char c = p[0];
    if (c < 0x80) { r.cp = c; r.width = 1; return r; }
    if ((c >> 5) == 0x6 && rem >= 2 && (p[1] & 0xC0) == 0x80) {
        r.cp = ((uint32_t)(c & 0x1F) << 6) | (uint32_t)(p[1] & 0x3F);
        r.width = 2; return r;
    }
    if ((c >> 4) == 0xE && rem >= 3 && (p[1] & 0xC0) == 0x80 && (p[2] & 0xC0) == 0x80) {
        r.cp = ((uint32_t)(c & 0x0F) << 12) | ((uint32_t)(p[1] & 0x3F) << 6) | (uint32_t)(p[2] & 0x3F);
        r.width = 3; return r;
    }
    if ((c >> 3) == 0x1E && rem >= 4 && (p[1] & 0xC0) == 0x80 && (p[2] & 0xC0) == 0x80 && (p[3] & 0xC0) == 0x80) {
        r.cp = ((uint32_t)(c & 0x07) << 18) | ((uint32_t)(p[1] & 0x3F) << 12) | ((uint32_t)(p[2] & 0x3F) << 6) | (uint32_t)(p[3] & 0x3F);
        r.width = 4; return r;
    }
    r.cp = 0xFFFD; r.width = 1; return r;
}

utiny_str_t utiny_utf8_encode(uint32_t cp) {
    if (cp > 0x10FFFF || (cp >= 0xD800 && cp <= 0xDFFF)) { cp = 0xFFFD; }
    char *buf = utiny_alloc(4);
    int64_t n;
    if (cp < 0x80) {
        buf[0] = (char)cp; n = 1;
    } else if (cp < 0x800) {
        buf[0] = (char)(0xC0 | (cp >> 6));
        buf[1] = (char)(0x80 | (cp & 0x3F)); n = 2;
    } else if (cp < 0x10000) {
        buf[0] = (char)(0xE0 | (cp >> 12));
        buf[1] = (char)(0x80 | ((cp >> 6) & 0x3F));
        buf[2] = (char)(0x80 | (cp & 0x3F)); n = 3;
    } else {
        buf[0] = (char)(0xF0 | (cp >> 18));
        buf[1] = (char)(0x80 | ((cp >> 12) & 0x3F));
        buf[2] = (char)(0x80 | ((cp >> 6) & 0x3F));
        buf[3] = (char)(0x80 | (cp & 0x3F)); n = 4;
    }
    utiny_str_t r; r.ptr = buf; r.len = n; return r;
}

/* []rune ([]i32) -> UTF-8 string */
utiny_str_t utiny_runes_to_str(const int32_t *runes, int64_t len) {
    int64_t cap = len * 4 + 1;
    char *buf = utiny_alloc(cap);
    int64_t n = 0;
    for (int64_t i = 0; i < len; i++) {
        uint32_t cp = (uint32_t)runes[i];
        if (cp > 0x10FFFF || (cp >= 0xD800 && cp <= 0xDFFF)) { cp = 0xFFFD; }
        if (cp < 0x80) {
            buf[n++] = (char)cp;
        } else if (cp < 0x800) {
            buf[n++] = (char)(0xC0 | (cp >> 6));
            buf[n++] = (char)(0x80 | (cp & 0x3F));
        } else if (cp < 0x10000) {
            buf[n++] = (char)(0xE0 | (cp >> 12));
            buf[n++] = (char)(0x80 | ((cp >> 6) & 0x3F));
            buf[n++] = (char)(0x80 | (cp & 0x3F));
        } else {
            buf[n++] = (char)(0xF0 | (cp >> 18));
            buf[n++] = (char)(0x80 | ((cp >> 12) & 0x3F));
            buf[n++] = (char)(0x80 | ((cp >> 6) & 0x3F));
            buf[n++] = (char)(0x80 | (cp & 0x3F));
        }
    }
    utiny_str_t r; r.ptr = buf; r.len = n; return r;
}

/* UTF-8 string -> []rune ([]i32 slice {ptr, len, cap}).
 * Returned through an explicit out-parameter so the LLVM `{ptr, i64, i64}`
 * call contract is ABI-compatible on both arm64 and x86_64 (a 24-byte struct
 * return would lower differently in C (sret) vs raw LLVM struct returns). */
typedef struct { int32_t *ptr; int64_t len; int64_t cap; } utiny_i32_slice_t;
void utiny_str_to_runes(utiny_str_t s, utiny_i32_slice_t *out) {
    int64_t cap = s.len > 0 ? s.len : 1;
    int32_t *buf = (int32_t *)utiny_alloc(cap * 4);
    int64_t n = 0;
    int64_t i = 0;
    while (i < s.len) {
        utiny_utf8_decode_t d = utiny_utf8_decode(s, i);
        if (d.width <= 0) { break; }
        buf[n++] = (int32_t)d.cp;
        i += d.width;
    }
    out->ptr = buf; out->len = n; out->cap = cap;
}
