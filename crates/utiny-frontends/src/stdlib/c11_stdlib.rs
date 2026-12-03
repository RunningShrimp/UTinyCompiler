use std::collections::BTreeMap;
use std::sync::OnceLock;

use utiny_core::diagnostic::SourceSpan;
use utiny_core::numerics::{DATA_MODEL_VERSION, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION};
use utiny_core::project::{C11_V3_PROFILE, TARGET_VM64_V2};
use utiny_ir::v2::inst::{
    BlockIrV2, CastMode, CompareOpV2, FunctionIrV2, InstructionV2, IntOp, OverflowMode,
    StdlibBuiltinOp, TerminatorV2,
};
use utiny_ir::v2::module::{
    ExportFunc, LibraryArchive, ModuleIrV2, VerifiedLibraryArchive, verify_module_ir_v2,
};
use utiny_ir::v2::types::{Qualifiers, TypeKind, TypeTable};

use crate::c11::compile_single_tu_module;

pub fn is_unsupported_host_c_header(name: &str) -> bool {
    matches!(
        name,
        "unistd.h"
            | "fcntl.h"
            | "time.h"
            | "pthread.h"
            | "signal.h"
            | "sys/types.h"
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
        r#"#pragma once
typedef unsigned long size_t;
typedef long ptrdiff_t;
#ifndef NULL
#define NULL ((void *)0)
#endif
#if __STDC_VERSION__ >= 202311L
typedef typeof(nullptr) nullptr_t;
#endif
"#
        .to_owned(),
    );
    h.insert(
        "<stdint.h>".to_owned(),
        r#"#pragma once
typedef signed char int8_t;
typedef unsigned char uint8_t;
typedef short int16_t;
typedef unsigned short uint16_t;
typedef int int32_t;
typedef unsigned int uint32_t;
typedef long int64_t;
typedef unsigned long uint64_t;
typedef long intptr_t;
typedef unsigned long uintptr_t;
#define INT8_MIN (-128)
#define INT8_MAX 127
#define UINT8_MAX 255
#define INT16_MIN (-32768)
#define INT16_MAX 32767
#define UINT16_MAX 65535
#define INT32_MIN (-2147483647 - 1)
#define INT32_MAX 2147483647
#define UINT32_MAX 4294967295u
#define INT64_MIN (-9223372036854775807L - 1)
#define INT64_MAX 9223372036854775807L
#define UINT64_MAX 18446744073709551615UL
#define INT32_C(x) (x)
#define UINT32_C(x) (x##U)
#define INT64_C(x) (x##L)
#define UINT64_C(x) (x##UL)
"#
        .to_owned(),
    );
    h.insert(
        "<stdbool.h>".to_owned(),
        r#"#pragma once
#if __STDC_VERSION__ < 202311L
typedef _Bool bool;
#define true ((_Bool)1)
#define false ((_Bool)0)
#endif
"#
        .to_owned(),
    );
    h.insert(
        "<limits.h>".to_owned(),
        r#"#pragma once
#define CHAR_BIT 8
#define SCHAR_MIN (-128)
#define SCHAR_MAX 127
#define UCHAR_MAX 255
#define SHRT_MIN (-32768)
#define SHRT_MAX 32767
#define USHRT_MAX 65535
#define INT_MIN (-2147483647 - 1)
#define INT_MAX 2147483647
#define UINT_MAX 4294967295u
#define LONG_MIN (-9223372036854775807L - 1)
#define LONG_MAX 9223372036854775807L
#define ULONG_MAX 18446744073709551615UL
#define LLONG_MIN (-9223372036854775807LL - 1)
#define LLONG_MAX 9223372036854775807LL
#define ULLONG_MAX 18446744073709551615ULL
#define BITINT_MAXWIDTH 64
"#
        .to_owned(),
    );
    h.insert(
        "<float.h>".to_owned(),
        r#"#pragma once
#define FLT_RADIX 2
#define FLT_MANT_DIG 24
#define DBL_MANT_DIG 53
#define DBL_EPSILON 2.2204460492503131e-16
#define DBL_MAX 1.7976931348623157e+308
#define DBL_MIN 2.2250738585072014e-308
"#
        .to_owned(),
    );
    h.insert(
        "<assert.h>".to_owned(),
        r#"#pragma once
#ifndef assert
#define assert(expr) ((void)0)
#endif
"#
        .to_owned(),
    );
    h.insert(
        "<stdarg.h>".to_owned(),
        r#"#pragma once
typedef void *va_list;
"#
        .to_owned(),
    );
    h.insert(
        "<ctype.h>".to_owned(),
        r#"#pragma once
int isdigit(int c);
int isalpha(int c);
int isalnum(int c);
int isspace(int c);
int isxdigit(int c);
int tolower(int c);
int toupper(int c);
"#
        .to_owned(),
    );
    h.insert(
        "<inttypes.h>".to_owned(),
        "#pragma once\n#include <stdint.h>\n".to_owned(),
    );
    h.insert(
        "<memory.h>".to_owned(),
        "#pragma once\n#include <string.h>\n".to_owned(),
    );
    h.insert(
        "<string.h>".to_owned(),
        r#"#pragma once
#include <stddef.h>
void *memcpy(void *dst, const void *src, size_t n);
void *memmove(void *dst, const void *src, size_t n);
void *memset(void *dst, int c, size_t n);
int memcmp(const void *a, const void *b, size_t n);
void *memchr(const void *s, int c, size_t n);
size_t strlen(const char *s);
int strcmp(const char *a, const char *b);
int strncmp(const char *a, const char *b, size_t n);
char *strcpy(char *dst, const char *src);
char *strncpy(char *dst, const char *src, size_t n);
char *strchr(const char *s, int c);
"#
        .to_owned(),
    );
    h.insert(
        "<stdlib.h>".to_owned(),
        r#"#pragma once
#include <stddef.h>
void *malloc(size_t size);
void *calloc(size_t count, size_t size);
void *realloc(void *ptr, size_t size);
void free(void *ptr);
int abs(int x);
long labs(long x);
int atoi(const char *s);
double strtod(const char *nptr, char **endptr);
"#
        .to_owned(),
    );
    h.insert(
        "<math.h>".to_owned(),
        r#"#pragma once
double fabs(double x);
double floor(double x);
double ceil(double x);
double sqrt(double x);
double pow(double x, double y);
double fmod(double x, double y);
double sin(double x);
double cos(double x);
int utiny_isnan(double x);
int utiny_isinf(double x);
#ifndef isnan
#define isnan(x) utiny_isnan((double)(x))
#endif
#ifndef isinf
#define isinf(x) utiny_isinf((double)(x))
#endif
#ifndef INFINITY
#define INFINITY (1.0 / 0.0)
#endif
#ifndef NAN
#define NAN (0.0 / 0.0)
#endif
"#
        .to_owned(),
    );
    h.insert(
        "<stdio.h>".to_owned(),
        r#"#pragma once
#include <stddef.h>
int putchar(int c);
int puts(const char *s);
int utiny_print_int(long x);
int utiny_sprintf_0(char *buf, const char *fmt);
int utiny_sprintf_i(char *buf, const char *fmt, long val);
int utiny_sprintf_d(char *buf, const char *fmt, double val);
int utiny_sprintf_iii(char *buf, const char *fmt, long a, long b, long c);
int utiny_sscanf_d(const char *s, const char *fmt, double *out);
int utiny_printf_0(const char *fmt);
int utiny_printf_s(const char *fmt, const char *s);
int utiny_printf_i(const char *fmt, long val);
int printf(const char *fmt, ...);
int sprintf(char *buf, const char *fmt, ...);
int sscanf(const char *s, const char *fmt, ...);
"#
        .to_owned(),
    );
    h.insert(
        "<stdbit.h>".to_owned(),
        r#"#pragma once
#include <stdint.h>
#define __STDC_VERSION_STDBIT_H__ 202311L
#define __STDC_ENDIAN_LITTLE__ 1234
#define __STDC_ENDIAN_BIG__ 4321
#define __STDC_ENDIAN_NATIVE__ 1234

static unsigned int __utiny_clz_u64(unsigned long long x, unsigned int width) {
    if (x == 0ULL) { return width; }
    unsigned int n = 0u;
    unsigned int i = width;
    while (i > 0u) {
        i = i - 1u;
        if (((x >> i) & 1ULL) != 0ULL) { break; }
        n = n + 1u;
    }
    return n;
}
static unsigned int __utiny_ctz_u64(unsigned long long x, unsigned int width) {
    if (x == 0ULL) { return width; }
    unsigned int n = 0u;
    while (n < width && ((x >> n) & 1ULL) == 0ULL) {
        n = n + 1u;
    }
    return n;
}
static unsigned int __utiny_pop_u64(unsigned long long x) {
    unsigned int c = 0u;
    while (x != 0ULL) {
        x = x & (x - 1ULL);
        c = c + 1u;
    }
    return c;
}

static unsigned int stdc_leading_zeros_uc(unsigned char v) { return __utiny_clz_u64((unsigned long long)v, 8u); }
static unsigned int stdc_leading_zeros_us(unsigned short v) { return __utiny_clz_u64((unsigned long long)v, 16u); }
static unsigned int stdc_leading_zeros_ui(unsigned int v) { return __utiny_clz_u64((unsigned long long)v, 32u); }
static unsigned int stdc_leading_zeros_ul(unsigned long v) { return __utiny_clz_u64((unsigned long long)v, 64u); }
static unsigned int stdc_leading_zeros_ull(unsigned long long v) { return __utiny_clz_u64(v, 64u); }

static unsigned int stdc_trailing_zeros_uc(unsigned char v) { return __utiny_ctz_u64((unsigned long long)v, 8u); }
static unsigned int stdc_trailing_zeros_us(unsigned short v) { return __utiny_ctz_u64((unsigned long long)v, 16u); }
static unsigned int stdc_trailing_zeros_ui(unsigned int v) { return __utiny_ctz_u64((unsigned long long)v, 32u); }
static unsigned int stdc_trailing_zeros_ul(unsigned long v) { return __utiny_ctz_u64((unsigned long long)v, 64u); }
static unsigned int stdc_trailing_zeros_ull(unsigned long long v) { return __utiny_ctz_u64(v, 64u); }

static unsigned int stdc_count_ones_uc(unsigned char v) { return __utiny_pop_u64((unsigned long long)v); }
static unsigned int stdc_count_ones_us(unsigned short v) { return __utiny_pop_u64((unsigned long long)v); }
static unsigned int stdc_count_ones_ui(unsigned int v) { return __utiny_pop_u64((unsigned long long)v); }
static unsigned int stdc_count_ones_ul(unsigned long v) { return __utiny_pop_u64((unsigned long long)v); }
static unsigned int stdc_count_ones_ull(unsigned long long v) { return __utiny_pop_u64(v); }

static unsigned int stdc_bit_width_uc(unsigned char v) { return 8u - stdc_leading_zeros_uc(v); }
static unsigned int stdc_bit_width_us(unsigned short v) { return 16u - stdc_leading_zeros_us(v); }
static unsigned int stdc_bit_width_ui(unsigned int v) { return 32u - stdc_leading_zeros_ui(v); }
static unsigned int stdc_bit_width_ul(unsigned long v) { return 64u - stdc_leading_zeros_ul(v); }
static unsigned int stdc_bit_width_ull(unsigned long long v) { return 64u - stdc_leading_zeros_ull(v); }

static _Bool stdc_has_single_bit_uc(unsigned char v) { return (_Bool)(v != 0 && (v & (v - 1)) == 0); }
static _Bool stdc_has_single_bit_us(unsigned short v) { return (_Bool)(v != 0 && (v & (v - 1)) == 0); }
static _Bool stdc_has_single_bit_ui(unsigned int v) { return (_Bool)(v != 0u && (v & (v - 1u)) == 0u); }
static _Bool stdc_has_single_bit_ul(unsigned long v) { return (_Bool)(v != 0UL && (v & (v - 1UL)) == 0UL); }
static _Bool stdc_has_single_bit_ull(unsigned long long v) { return (_Bool)(v != 0ULL && (v & (v - 1ULL)) == 0ULL); }

#define stdc_leading_zeros(x) _Generic((x), unsigned char: stdc_leading_zeros_uc, unsigned short: stdc_leading_zeros_us, unsigned int: stdc_leading_zeros_ui, unsigned long: stdc_leading_zeros_ul, unsigned long long: stdc_leading_zeros_ull)(x)
#define stdc_trailing_zeros(x) _Generic((x), unsigned char: stdc_trailing_zeros_uc, unsigned short: stdc_trailing_zeros_us, unsigned int: stdc_trailing_zeros_ui, unsigned long: stdc_trailing_zeros_ul, unsigned long long: stdc_trailing_zeros_ull)(x)
#define stdc_count_ones(x) _Generic((x), unsigned char: stdc_count_ones_uc, unsigned short: stdc_count_ones_us, unsigned int: stdc_count_ones_ui, unsigned long: stdc_count_ones_ul, unsigned long long: stdc_count_ones_ull)(x)
#define stdc_bit_width(x) _Generic((x), unsigned char: stdc_bit_width_uc, unsigned short: stdc_bit_width_us, unsigned int: stdc_bit_width_ui, unsigned long: stdc_bit_width_ul, unsigned long long: stdc_bit_width_ull)(x)
#define stdc_has_single_bit(x) _Generic((x), unsigned char: stdc_has_single_bit_uc, unsigned short: stdc_has_single_bit_us, unsigned int: stdc_has_single_bit_ui, unsigned long: stdc_has_single_bit_ul, unsigned long long: stdc_has_single_bit_ull)(x)
"#
        .to_owned(),
    );
    h.insert(
        "<stdatomic.h>".to_owned(),
        r#"#pragma once
#include <stddef.h>
#include <stdint.h>
typedef int atomic_int;
typedef unsigned int atomic_uint;
typedef long atomic_long;
typedef unsigned long atomic_ulong;
typedef size_t atomic_size_t;
typedef _Bool atomic_bool;
typedef int memory_order;
#define memory_order_relaxed 0
#define memory_order_consume 1
#define memory_order_acquire 2
#define memory_order_release 3
#define memory_order_acq_rel 4
#define memory_order_seq_cst 5
#ifndef __ATOMIC_RELAXED
#define __ATOMIC_RELAXED 0
#define __ATOMIC_CONSUME 1
#define __ATOMIC_ACQUIRE 2
#define __ATOMIC_RELEASE 3
#define __ATOMIC_ACQ_REL 4
#define __ATOMIC_SEQ_CST 5
#endif
#define atomic_init(obj, val) (*(obj) = (val))
#define atomic_load(obj) (*(obj))
#define atomic_load_explicit(obj, order) (*(obj))
#define atomic_store(obj, val) (*(obj) = (val))
#define atomic_store_explicit(obj, val, order) (*(obj) = (val))
static int __utiny_atomic_fetch_add_int(int *obj, int arg) {
    int old = *obj;
    *obj = old + arg;
    return old;
}
static int __utiny_atomic_fetch_sub_int(int *obj, int arg) {
    int old = *obj;
    *obj = old - arg;
    return old;
}
static int __utiny_atomic_exchange_int(int *obj, int val) {
    int old = *obj;
    *obj = val;
    return old;
}
#define atomic_fetch_add(obj, arg) __utiny_atomic_fetch_add_int((int *)(obj), (int)(arg))
#define atomic_fetch_add_explicit(obj, arg, order) __utiny_atomic_fetch_add_int((int *)(obj), (int)(arg))
#define atomic_fetch_sub(obj, arg) __utiny_atomic_fetch_sub_int((int *)(obj), (int)(arg))
#define atomic_fetch_sub_explicit(obj, arg, order) __utiny_atomic_fetch_sub_int((int *)(obj), (int)(arg))
#define atomic_exchange(obj, val) __utiny_atomic_exchange_int((int *)(obj), (int)(val))
#define atomic_exchange_explicit(obj, val, order) __utiny_atomic_exchange_int((int *)(obj), (int)(val))
"#
        .to_owned(),
    );
    h.insert(
        "<stdckdint.h>".to_owned(),
        r#"#pragma once
#define __STDC_VERSION_STDCKDINT_H__ 202311L

static _Bool __utiny_ckd_add_i32(int *res, long long a, long long b) {
    unsigned long long ua = (unsigned long long)a;
    unsigned long long ub = (unsigned long long)b;
    unsigned long long sum = ua + ub;
    unsigned int trunc32 = (unsigned int)sum;
    *res = (int)trunc32;
    long long s = (long long)sum;
    return (_Bool)(s < (-2147483647LL - 1LL) || s > 2147483647LL);
}
static _Bool __utiny_ckd_sub_i32(int *res, long long a, long long b) {
    unsigned long long sum = (unsigned long long)a - (unsigned long long)b;
    *res = (int)(unsigned int)sum;
    long long s = (long long)sum;
    return (_Bool)(s < (-2147483647LL - 1LL) || s > 2147483647LL);
}
static _Bool __utiny_ckd_mul_i32(int *res, long long a, long long b) {
    unsigned long long prod = (unsigned long long)a * (unsigned long long)b;
    *res = (int)(unsigned int)prod;
    if (a == 0 || b == 0) { return (_Bool)0; }
    long long s = (long long)prod;
    if (s < (-2147483647LL - 1LL) || s > 2147483647LL) { return (_Bool)1; }
    return (_Bool)((s / a) != b);
}
static _Bool __utiny_ckd_add_u32(unsigned int *res, unsigned long long a, unsigned long long b) {
    unsigned long long s = a + b;
    *res = (unsigned int)s;
    return (_Bool)(s > 4294967295ULL || s < a);
}
static _Bool __utiny_ckd_sub_u32(unsigned int *res, unsigned long long a, unsigned long long b) {
    unsigned long long s = a - b;
    *res = (unsigned int)s;
    return (_Bool)(a < b || s > 4294967295ULL);
}
static _Bool __utiny_ckd_mul_u32(unsigned int *res, unsigned long long a, unsigned long long b) {
    unsigned long long s = a * b;
    *res = (unsigned int)s;
    return (_Bool)(s > 4294967295ULL || (a != 0ULL && (s / a) != b));
}
static _Bool __utiny_ckd_add_i64(long *res, long long a, long long b) {
    unsigned long long ua = (unsigned long long)a;
    unsigned long long ub = (unsigned long long)b;
    unsigned long long s = ua + ub;
    *res = (long)s;
    unsigned long long ov = (~(ua ^ ub) & (ua ^ s)) >> 63;
    return (_Bool)(ov != 0ULL);
}
static _Bool __utiny_ckd_sub_i64(long *res, long long a, long long b) {
    unsigned long long ua = (unsigned long long)a;
    unsigned long long ub = (unsigned long long)b;
    unsigned long long s = ua - ub;
    *res = (long)s;
    unsigned long long ov = ((ua ^ ub) & (ua ^ s)) >> 63;
    return (_Bool)(ov != 0ULL);
}
static _Bool __utiny_ckd_mul_i64(long *res, long long a, long long b) {
    unsigned long long s = (unsigned long long)a * (unsigned long long)b;
    *res = (long)s;
    if (a == 0 || b == 0) { return (_Bool)0; }
    if (a == (-9223372036854775807LL - 1LL) && b == -1LL) { return (_Bool)1; }
    if (b == (-9223372036854775807LL - 1LL) && a == -1LL) { return (_Bool)1; }
    long long sl = (long long)s;
    return (_Bool)((sl / a) != b);
}
static _Bool __utiny_ckd_add_u64(unsigned long *res, unsigned long long a, unsigned long long b) {
    unsigned long long s = a + b;
    *res = (unsigned long)s;
    return (_Bool)(s < a);
}
static _Bool __utiny_ckd_sub_u64(unsigned long *res, unsigned long long a, unsigned long long b) {
    unsigned long long s = a - b;
    *res = (unsigned long)s;
    return (_Bool)(a < b);
}
static _Bool __utiny_ckd_mul_u64(unsigned long *res, unsigned long long a, unsigned long long b) {
    unsigned long long s = a * b;
    *res = (unsigned long)s;
    return (_Bool)(a != 0ULL && (s / a) != b);
}

#define ckd_add(res, a, b) _Generic(*(res), int: __utiny_ckd_add_i32, unsigned int: __utiny_ckd_add_u32, long: __utiny_ckd_add_i64, unsigned long: __utiny_ckd_add_u64)(res, a, b)
#define ckd_sub(res, a, b) _Generic(*(res), int: __utiny_ckd_sub_i32, unsigned int: __utiny_ckd_sub_u32, long: __utiny_ckd_sub_i64, unsigned long: __utiny_ckd_sub_u64)(res, a, b)
#define ckd_mul(res, a, b) _Generic(*(res), int: __utiny_ckd_mul_i32, unsigned int: __utiny_ckd_mul_u32, long: __utiny_ckd_mul_i64, unsigned long: __utiny_ckd_mul_u64)(res, a, b)
"#
        .to_owned(),
    );
    h
}

const LIBC_STRING_SRC: &str = r#"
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

const LIBC_CTYPE_SRC: &str = r#"
int isdigit(int c) { return (c >= 48 && c <= 57) ? 1 : 0; }
int isalpha(int c) { return ((c >= 65 && c <= 90) || (c >= 97 && c <= 122)) ? 1 : 0; }
int isalnum(int c) { return (isalpha(c) || isdigit(c)) ? 1 : 0; }
int isspace(int c) { return (c == 32 || c == 9 || c == 10 || c == 11 || c == 12 || c == 13) ? 1 : 0; }
int isxdigit(int c) { return (isdigit(c) || (c >= 65 && c <= 70) || (c >= 97 && c <= 102)) ? 1 : 0; }
int tolower(int c) { return (c >= 65 && c <= 90) ? (c + 32) : c; }
int toupper(int c) { return (c >= 97 && c <= 122) ? (c - 32) : c; }
"#;

const LIBC_STDLIB_CORE_SRC: &str = r#"
typedef unsigned long size_t;
int abs(int x) { return x < 0 ? -x : x; }
long labs(long x) { return x < 0 ? -x : x; }
int atoi(const char *s) {
    size_t i = 0;
    while (*(s + i) == 32 || *(s + i) == 9 || *(s + i) == 10) {
        i = i + 1;
    }
    int sign = 1;
    if (*(s + i) == 45) {
        sign = -1;
        i = i + 1;
    } else if (*(s + i) == 43) {
        i = i + 1;
    }
    int val = 0;
    while (*(s + i) >= 48 && *(s + i) <= 57) {
        val = val * 10 + ((int)(*(s + i)) - 48);
        i = i + 1;
    }
    return sign * val;
}
double pow(double x, double y);
double floor(double x);
double strtod(const char *nptr, char **endptr) {
    size_t i = 0;
    while (*(nptr + i) == 32 || *(nptr + i) == 9 || *(nptr + i) == 10 || *(nptr + i) == 13) {
        i = i + 1;
    }
    double sign = 1.0;
    if (*(nptr + i) == 45) {
        sign = -1.0;
        i = i + 1;
    } else if (*(nptr + i) == 43) {
        i = i + 1;
    }
    size_t start_digits = i;
    double val = 0.0;
    while (*(nptr + i) >= 48 && *(nptr + i) <= 57) {
        val = val * 10.0 + (double)((int)(*(nptr + i)) - 48);
        i = i + 1;
    }
    if (*(nptr + i) == 46) {
        i = i + 1;
        double frac = 0.1;
        while (*(nptr + i) >= 48 && *(nptr + i) <= 57) {
            val = val + (double)((int)(*(nptr + i)) - 48) * frac;
            frac = frac * 0.1;
            i = i + 1;
        }
    }
    if (i == start_digits) {
        if (endptr != (char **)0) {
            *endptr = (char *)nptr;
        }
        return 0.0;
    }
    if (*(nptr + i) == 101 || *(nptr + i) == 69) {
        size_t exp_save = i;
        i = i + 1;
        int esign = 1;
        if (*(nptr + i) == 45) {
            esign = -1;
            i = i + 1;
        } else if (*(nptr + i) == 43) {
            i = i + 1;
        }
        size_t edigit_start = i;
        int exp = 0;
        while (*(nptr + i) >= 48 && *(nptr + i) <= 57) {
            exp = exp * 10 + ((int)(*(nptr + i)) - 48);
            i = i + 1;
        }
        if (i == edigit_start) {
            i = exp_save;
        } else {
            val = val * pow(10.0, (double)(esign * exp));
        }
    }
    if (endptr != (char **)0) {
        *endptr = (char *)(nptr + i);
    }
    return sign * val;
}
static int utiny_append_i64(char *buf, int pos, long x) {
    if (x == 0) {
        *(buf + pos) = 48;
        return pos + 1;
    }
    unsigned long ux = 0;
    if (x < 0) {
        *(buf + pos) = 45;
        pos = pos + 1;
        ux = (unsigned long)(-(x + 1)) + 1;
    } else {
        ux = (unsigned long)x;
    }
    char digits[24];
    int n = 0;
    while (ux > 0) {
        digits[n] = (char)(48 + (int)(ux % 10));
        ux = ux / 10;
        n = n + 1;
    }
    while (n > 0) {
        n = n - 1;
        *(buf + pos) = digits[n];
        pos = pos + 1;
    }
    return pos;
}
static int utiny_append_hex4(char *buf, int pos, unsigned long v) {
    int shift = 12;
    while (shift >= 0) {
        int nib = (int)((v >> shift) & 15);
        *(buf + pos) = (char)(nib < 10 ? (48 + nib) : (97 + nib - 10));
        pos = pos + 1;
        shift = shift - 4;
    }
    return pos;
}
int utiny_sprintf_0(char *buf, const char *fmt) {
    int i = 0;
    while (*(fmt + i) != 0) {
        *(buf + i) = *(fmt + i);
        i = i + 1;
    }
    *(buf + i) = 0;
    return i;
}
int utiny_sprintf_i(char *buf, const char *fmt, long val) {
    int pos = 0;
    int i = 0;
    while (*(fmt + i) != 0) {
        if (*(fmt + i) == 37) {
            i = i + 1;
            int is_hex4 = 0;
            while (*(fmt + i) >= 48 && *(fmt + i) <= 57) {
                if (*(fmt + i) == 52) {
                    is_hex4 = 1;
                }
                i = i + 1;
            }
            while (*(fmt + i) == 108 || *(fmt + i) == 104 || *(fmt + i) == 122) {
                i = i + 1;
            }
            char spec = *(fmt + i);
            if (spec == 120 || spec == 88) {
                if (is_hex4) {
                    pos = utiny_append_hex4(buf, pos, (unsigned long)val);
                } else {
                    pos = utiny_append_i64(buf, pos, val);
                }
            } else {
                pos = utiny_append_i64(buf, pos, val);
            }
            if (spec != 0) {
                i = i + 1;
            }
        } else {
            *(buf + pos) = *(fmt + i);
            pos = pos + 1;
            i = i + 1;
        }
    }
    *(buf + pos) = 0;
    return pos;
}
int utiny_sprintf_d(char *buf, const char *fmt, double val) {
    (void)fmt;
    int pos = 0;
    if (val < 0.0) {
        *(buf + pos) = 45;
        pos = pos + 1;
        val = -val;
    }
    long whole = (long)floor(val);
    pos = utiny_append_i64(buf, pos, whole);
    double rem = val - (double)whole;
    if (rem > 1e-12) {
        *(buf + pos) = 46;
        pos = pos + 1;
        int max_digits = 9;
        int d = 0;
        int last_nz = pos;
        while (d < max_digits && rem > 1e-12) {
            rem = rem * 10.0;
            int dig = (int)floor(rem + 1e-9);
            if (dig > 9) { dig = 9; }
            *(buf + pos) = (char)(48 + dig);
            pos = pos + 1;
            if (dig != 0) { last_nz = pos; }
            rem = rem - (double)dig;
            if (rem < 0.0) { rem = 0.0; }
            d = d + 1;
        }
        pos = last_nz;
    }
    *(buf + pos) = 0;
    return pos;
}
int utiny_sprintf_iii(char *buf, const char *fmt, long a, long b, long c) {
    int pos = 0;
    int i = 0;
    int arg_idx = 0;
    while (*(fmt + i) != 0) {
        if (*(fmt + i) == 37) {
            i = i + 1;
            if (*(fmt + i) == 37) {
                *(buf + pos) = 37;
                pos = pos + 1;
                i = i + 1;
                continue;
            }
            int is_hex4 = 0;
            while (*(fmt + i) == 45 || *(fmt + i) == 43 || *(fmt + i) == 32
                   || (*(fmt + i) >= 48 && *(fmt + i) <= 57)
                   || *(fmt + i) == 108 || *(fmt + i) == 104 || *(fmt + i) == 122) {
                if (*(fmt + i) == 52) {
                    is_hex4 = 1;
                }
                i = i + 1;
            }
            char spec = *(fmt + i);
            long val = 0;
            if (arg_idx == 0) {
                val = a;
            } else if (arg_idx == 1) {
                val = b;
            } else {
                val = c;
            }
            arg_idx = arg_idx + 1;
            if ((spec == 120 || spec == 88) && is_hex4) {
                pos = utiny_append_hex4(buf, pos, (unsigned long)val);
            } else if (spec == 99) {
                *(buf + pos) = (char)val;
                pos = pos + 1;
            } else {
                pos = utiny_append_i64(buf, pos, val);
            }
            if (spec != 0) {
                i = i + 1;
            }
        } else {
            *(buf + pos) = *(fmt + i);
            pos = pos + 1;
            i = i + 1;
        }
    }
    *(buf + pos) = 0;
    return pos;
}
int utiny_sscanf_d(const char *s, const char *fmt, double *out) {
    (void)fmt;
    char *end = (char *)0;
    double v = strtod(s, &end);
    if (end == s) {
        return 0;
    }
    if (out != (double *)0) {
        *out = v;
    }
    return 1;
}
int putchar(int c);
int puts(const char *s) {
    size_t i = 0;
    while (*(s + i) != 0) {
        putchar((int)(unsigned char)(*(s + i)));
        i = i + 1;
    }
    putchar(10);
    return 1;
}
int utiny_printf_0(const char *fmt) {
    int i = 0;
    while (*(fmt + i) != 0) {
        putchar((int)(unsigned char)(*(fmt + i)));
        i = i + 1;
    }
    return i;
}
int utiny_printf_s(const char *fmt, const char *s) {
    int i = 0;
    int written = 0;
    int used = 0;
    while (*(fmt + i) != 0) {
        if (*(fmt + i) == 37 && *(fmt + i + 1) != 0 && !used) {
            i = i + 2;
            used = 1;
            int j = 0;
            while (s != (const char *)0 && *(s + j) != 0) {
                putchar((int)(unsigned char)(*(s + j)));
                j = j + 1;
                written = written + 1;
            }
        } else {
            putchar((int)(unsigned char)(*(fmt + i)));
            i = i + 1;
            written = written + 1;
        }
    }
    return written;
}
int utiny_printf_i(const char *fmt, long val) {
    char tmp[128];
    int n = utiny_sprintf_i(tmp, fmt, val);
    return utiny_printf_0(tmp) + (n - n);
}
int utiny_print_int(long x) {
    if (x < 0) {
        putchar(45);
        x = -x;
    }
    char digits[24];
    int n = 0;
    if (x == 0) {
        putchar(48);
        return 1;
    }
    while (x > 0) {
        digits[n] = (char)(48 + (x % 10));
        x = x / 10;
        n = n + 1;
    }
    while (n > 0) {
        n = n - 1;
        putchar((int)digits[n]);
    }
    return 1;
}
"#;

fn build_libc_builtins_module() -> ModuleIrV2 {
    let mut table = TypeTable::new_v2();
    let unit_id = table.unit_id();
    let i32_id = table.i32_id();
    let u64_id = table.u64_id();
    let f64_id = table.f64_id();
    let bool_id = table.bool_id();
    let void_ptr = table.intern(TypeKind::Pointer {
        target: unit_id,
        qualifiers: Qualifiers::default(),
        allow_arithmetic: false,
    });
    let const_void_ptr = table.intern(TypeKind::Pointer {
        target: unit_id,
        qualifiers: Qualifiers {
            is_const: true,
            ..Qualifiers::default()
        },
        allow_arithmetic: false,
    });
    let span = SourceSpan {
        file: "libc_builtins.c".to_owned(),
        start: 0,
        end: 1,
    };

    let mut functions = Vec::new();
    let mut exports = Vec::new();
    let mut add_fn = |name: &str, params: Vec<_>, results: Vec<_>, insts: Vec<InstructionV2>| {
        let idx = functions.len();
        let ret_cnt = results.len();
        functions.push(FunctionIrV2 {
            name: name.to_owned(),
            params: params.clone(),
            results: results.clone(),
            entry: 0,
            blocks: vec![BlockIrV2 {
                instructions: insts,
                terminator: TerminatorV2::Return { count: ret_cnt },
            }],
        });
        exports.push(ExportFunc {
            symbol: name.to_owned(),
            local_fn_idx: idx,
            params,
            results,
            is_public: true,
        });
    };

    // malloc(size_t) -> void*
    add_fn(
        "malloc",
        vec![u64_id],
        vec![void_ptr],
        vec![
            InstructionV2::LoadLocal(0),
            InstructionV2::BuiltinAt {
                op: StdlibBuiltinOp::AllocBytes,
                aux_ty: Some(void_ptr),
                source: span.clone(),
            },
        ],
    );
    // calloc(size_t count, size_t size) -> void*
    add_fn(
        "calloc",
        vec![u64_id, u64_id],
        vec![void_ptr],
        vec![
            InstructionV2::LoadLocal(0),
            InstructionV2::LoadLocal(1),
            InstructionV2::IntOpAt {
                ty: u64_id,
                op: IntOp::Mul,
                overflow: OverflowMode::UnsignedWrap,
                source: span.clone(),
            },
            InstructionV2::BuiltinAt {
                op: StdlibBuiltinOp::AllocBytes,
                aux_ty: Some(void_ptr),
                source: span.clone(),
            },
        ],
    );
    // realloc(void*, size_t) -> void*
    add_fn(
        "realloc",
        vec![void_ptr, u64_id],
        vec![void_ptr],
        vec![
            InstructionV2::LoadLocal(0),
            InstructionV2::LoadLocal(1),
            InstructionV2::BuiltinAt {
                op: StdlibBuiltinOp::ReallocBytes,
                aux_ty: Some(void_ptr),
                source: span.clone(),
            },
        ],
    );
    // free(void*)
    add_fn(
        "free",
        vec![void_ptr],
        Vec::new(),
        vec![
            InstructionV2::LoadLocal(0),
            InstructionV2::BuiltinAt {
                op: StdlibBuiltinOp::FreeBytes,
                aux_ty: Some(void_ptr),
                source: span.clone(),
            },
        ],
    );
    // memcpy / memmove: provenance-preserving memory copy (`MemoryStore::copy_within_or_between`)
    for name in ["memcpy", "memmove"] {
        add_fn(
            name,
            vec![void_ptr, const_void_ptr, u64_id],
            vec![void_ptr],
            vec![
                InstructionV2::LoadLocal(0),
                InstructionV2::LoadLocal(1),
                InstructionV2::LoadLocal(2),
                InstructionV2::BuiltinAt {
                    op: StdlibBuiltinOp::MemCopy,
                    aux_ty: Some(void_ptr),
                    source: span.clone(),
                },
            ],
        );
    }
    // putchar(int) -> int
    add_fn(
        "putchar",
        vec![i32_id],
        vec![i32_id],
        vec![
            InstructionV2::LoadLocal(0),
            InstructionV2::BuiltinAt {
                op: StdlibBuiltinOp::WriteStdoutByte,
                aux_ty: None,
                source: span.clone(),
            },
        ],
    );
    // Unary math builtins
    for (name, op) in [
        ("fabs", StdlibBuiltinOp::MathFabs),
        ("floor", StdlibBuiltinOp::MathFloor),
        ("ceil", StdlibBuiltinOp::MathCeil),
        ("sqrt", StdlibBuiltinOp::MathSqrt),
        ("sin", StdlibBuiltinOp::MathSin),
        ("cos", StdlibBuiltinOp::MathCos),
    ] {
        add_fn(
            name,
            vec![f64_id],
            vec![f64_id],
            vec![
                InstructionV2::LoadLocal(0),
                InstructionV2::BuiltinAt {
                    op,
                    aux_ty: None,
                    source: span.clone(),
                },
            ],
        );
    }
    // Binary math builtins
    for (name, op) in [
        ("pow", StdlibBuiltinOp::MathPow),
        ("fmod", StdlibBuiltinOp::MathFmod),
    ] {
        add_fn(
            name,
            vec![f64_id, f64_id],
            vec![f64_id],
            vec![
                InstructionV2::LoadLocal(0),
                InstructionV2::LoadLocal(1),
                InstructionV2::BuiltinAt {
                    op,
                    aux_ty: None,
                    source: span.clone(),
                },
            ],
        );
    }
    // utiny_isnan(double) -> int (x != x)
    add_fn(
        "utiny_isnan",
        vec![f64_id],
        vec![i32_id],
        vec![
            InstructionV2::LoadLocal(0),
            InstructionV2::LoadLocal(0),
            InstructionV2::CompareAt {
                ty: f64_id,
                op: CompareOpV2::Ne,
                source: span.clone(),
            },
            InstructionV2::CastAt {
                from: bool_id,
                to: i32_id,
                mode: CastMode::BoolToInt,
                source: span.clone(),
            },
        ],
    );
    // utiny_isinf(double) -> int (fabs(x) > DBL_MAX)
    add_fn(
        "utiny_isinf",
        vec![f64_id],
        vec![i32_id],
        vec![
            InstructionV2::LoadLocal(0),
            InstructionV2::BuiltinAt {
                op: StdlibBuiltinOp::MathFabs,
                aux_ty: None,
                source: span.clone(),
            },
            InstructionV2::ConstFloat {
                ty: f64_id,
                bits: f64::MAX.to_bits(),
            },
            InstructionV2::CompareAt {
                ty: f64_id,
                op: CompareOpV2::Gt,
                source: span.clone(),
            },
            InstructionV2::CastAt {
                from: bool_id,
                to: i32_id,
                mode: CastMode::BoolToInt,
                source: span,
            },
        ],
    );

    let mut module = ModuleIrV2 {
        module_id: "libc.builtins".to_owned(),
        language_profile: C11_V3_PROFILE.to_owned(),
        target: TARGET_VM64_V2.to_owned(),
        snapshot_id: "sha256:libc-utiny-v1".to_owned(),
        data_model_version: DATA_MODEL_VERSION.to_owned(),
        type_rules_version: TYPE_RULES_VERSION.to_owned(),
        numeric_semantics_version: NUMERIC_SEMANTICS_VERSION.to_owned(),
        interface_digest: String::new(),
        local_type_table: table,
        exports,
        imports: Vec::new(),
        functions,
        init_functions: Vec::new(),
        itables: Vec::new(),
    };
    module.interface_digest = module.compute_interface_digest();
    module
}

/// Returns the deterministic self-compiled `libc-utiny` `.utlib` archive (compiled once per process).
pub fn c11_stdlib_archive() -> &'static VerifiedLibraryArchive {
    static ARCHIVE: OnceLock<VerifiedLibraryArchive> = OnceLock::new();
    ARCHIVE.get_or_init(|| {
        let m_str = verify_module_ir_v2(
            compile_single_tu_module(
                "libc.string",
                LIBC_STRING_SRC,
                TARGET_VM64_V2,
                "sha256:libc-utiny-v1",
            )
            .expect("compile libc.string"),
        )
        .expect("verify libc.string");
        let m_ct = verify_module_ir_v2(
            compile_single_tu_module(
                "libc.ctype",
                LIBC_CTYPE_SRC,
                TARGET_VM64_V2,
                "sha256:libc-utiny-v1",
            )
            .expect("compile libc.ctype"),
        )
        .expect("verify libc.ctype");
        let m_std = verify_module_ir_v2(
            compile_single_tu_module(
                "libc.stdlib_core",
                LIBC_STDLIB_CORE_SRC,
                TARGET_VM64_V2,
                "sha256:libc-utiny-v1",
            )
            .expect("compile libc.stdlib_core"),
        )
        .expect("verify libc.stdlib_core");
        let m_bi = verify_module_ir_v2(build_libc_builtins_module()).expect("verify libc.builtins");
        let archive =
            LibraryArchive::from_modules("libc-utiny", "0.3.0", vec![m_str, m_ct, m_std, m_bi])
                .expect("pack libc-utiny");
        let bytes = archive.encode().expect("encode libc-utiny");
        LibraryArchive::decode_and_verify(&bytes).expect("decode libc-utiny")
    })
}
