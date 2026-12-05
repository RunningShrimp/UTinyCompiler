#pragma once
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
