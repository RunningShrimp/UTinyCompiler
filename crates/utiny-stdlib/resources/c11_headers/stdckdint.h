#pragma once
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
