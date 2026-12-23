
typedef unsigned long size_t;
int putchar(int c);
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
static int utiny_append_u64(char *buf, int pos, unsigned long ux) {
    if (ux == 0) {
        *(buf + pos) = 48;
        return pos + 1;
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
int utiny_sprintf_0(char *buf, const char *fmt) {
    int i = 0;
    int pos = 0;
    while (*(fmt + i) != 0) {
        if (*(fmt + i) == 37 && *(fmt + i + 1) == 37) {
            *(buf + pos) = 37;
            pos = pos + 1;
            i = i + 2;
        } else {
            *(buf + pos) = *(fmt + i);
            pos = pos + 1;
            i = i + 1;
        }
    }
    *(buf + pos) = 0;
    return pos;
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
            } else if (spec == 117) {
                pos = utiny_append_u64(buf, pos, (unsigned long)val);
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
union utiny_f64_bits {
    double d;
    unsigned long u;
};
struct utiny_out {
    char *buf;
    int pos;
    int stream;
};
static void utiny_out_put(struct utiny_out *o, int c) {
    if (o->stream != 0) {
        putchar(c);
    } else if (o->buf != (char *)0) {
        *(o->buf + o->pos) = (char)c;
    }
    o->pos = o->pos + 1;
}
static void utiny_out_repeat(struct utiny_out *o, int c, int n) {
    int k = 0;
    while (k < n) {
        utiny_out_put(o, c);
        k = k + 1;
    }
}
static void utiny_out_u64(struct utiny_out *o, unsigned long ux) {
    if (ux == 0) {
        utiny_out_put(o, 48);
        return;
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
        utiny_out_put(o, (int)(unsigned char)digits[n]);
    }
}
static void utiny_out_i64(struct utiny_out *o, long x) {
    if (x == 0) {
        utiny_out_put(o, 48);
        return;
    }
    unsigned long ux = 0;
    if (x < 0) {
        utiny_out_put(o, 45);
        ux = (unsigned long)(-(x + 1)) + 1;
    } else {
        ux = (unsigned long)x;
    }
    utiny_out_u64(o, ux);
}
static void utiny_out_hex4(struct utiny_out *o, unsigned long v) {
    int shift = 12;
    while (shift >= 0) {
        int nib = (int)((v >> shift) & 15);
        utiny_out_put(o, nib < 10 ? (48 + nib) : (97 + nib - 10));
        shift = shift - 4;
    }
}
static int utiny_fmt_i_run(struct utiny_out *o, const char *fmt, long val) {
    int i = 0;
    while (*(fmt + i) != 0) {
        if (*(fmt + i) != 37) {
            utiny_out_put(o, (int)(unsigned char)(*(fmt + i)));
            i = i + 1;
            continue;
        }
        if (*(fmt + i + 1) == 37) {
            utiny_out_put(o, 37);
            i = i + 2;
            continue;
        }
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
        if ((spec == 120 || spec == 88) && is_hex4 != 0) {
            utiny_out_hex4(o, (unsigned long)val);
        } else if (spec == 117) {
            utiny_out_u64(o, (unsigned long)val);
        } else {
            utiny_out_i64(o, val);
        }
        if (spec != 0) {
            i = i + 1;
        }
    }
    return o->pos;
}
static int utiny_dec_mul_small(unsigned long *limbs, int nlimbs, unsigned long mul) {
    unsigned long carry = 0;
    int j = 0;
    while (j < nlimbs) {
        unsigned long cur = limbs[j] * mul + carry;
        limbs[j] = cur % 1000000000UL;
        carry = cur / 1000000000UL;
        j = j + 1;
    }
    while (carry > 0) {
        limbs[nlimbs] = carry % 1000000000UL;
        carry = carry / 1000000000UL;
        nlimbs = nlimbs + 1;
    }
    return nlimbs;
}
static int utiny_dec_div2(unsigned long *limbs, int nlimbs, int bits, int *out_sticky) {
    int sticky = 0;
    while (bits >= 32) {
        unsigned long rem = 0;
        int i = nlimbs - 1;
        while (i >= 0) {
            unsigned long cur = rem * 1000000000UL + limbs[i];
            limbs[i] = cur / 4294967296UL;
            rem = cur - limbs[i] * 4294967296UL;
            i = i - 1;
        }
        if (rem != 0) {
            sticky = 1;
        }
        while (nlimbs > 0 && limbs[nlimbs - 1] == 0) {
            nlimbs = nlimbs - 1;
        }
        bits = bits - 32;
    }
    if (bits > 0) {
        unsigned long d = 1;
        int k = 0;
        while (k < bits) {
            d = d * 2;
            k = k + 1;
        }
        unsigned long rem = 0;
        int i = nlimbs - 1;
        while (i >= 0) {
            unsigned long cur = rem * 1000000000UL + limbs[i];
            limbs[i] = cur / d;
            rem = cur - limbs[i] * d;
            i = i - 1;
        }
        if (rem != 0) {
            sticky = 1;
        }
        while (nlimbs > 0 && limbs[nlimbs - 1] == 0) {
            nlimbs = nlimbs - 1;
        }
    }
    *out_sticky = sticky;
    return nlimbs;
}
static void utiny_dec_build(double val, char *digits, int *out_n, int *out_point) {
    union utiny_f64_bits vb;
    vb.d = val;
    unsigned long bits = vb.u;
    int raw_exp = (int)((bits >> 52) & 2047);
    unsigned long frac_bits = (bits << 12) >> 12;
    if (raw_exp == 0 && frac_bits == 0) {
        digits[0] = 0;
        *out_n = 1;
        *out_point = 1;
        return;
    }
    unsigned long m = 0;
    int e = 0;
    if (raw_exp == 0) {
        m = frac_bits;
        e = -1074;
    } else {
        m = frac_bits + 4503599627370496UL;
        e = raw_exp - 1075;
    }
    unsigned long limbs[96];
    int nlimbs = 0;
    if (m >= 1000000000UL) {
        limbs[0] = m % 1000000000UL;
        limbs[1] = m / 1000000000UL;
        nlimbs = 2;
    } else {
        limbs[0] = m;
        nlimbs = 1;
    }
    if (e >= 0) {
        int rem = e;
        while (rem >= 30) {
            nlimbs = utiny_dec_mul_small(limbs, nlimbs, 1073741824UL);
            rem = rem - 30;
        }
        if (rem > 0) {
            unsigned long p = 1;
            int k = 0;
            while (k < rem) {
                p = p * 2;
                k = k + 1;
            }
            nlimbs = utiny_dec_mul_small(limbs, nlimbs, p);
        }
    } else {
        int rem = -e;
        while (rem >= 14) {
            nlimbs = utiny_dec_mul_small(limbs, nlimbs, 6103515625UL);
            rem = rem - 14;
        }
        if (rem > 0) {
            unsigned long p = 1;
            int k = 0;
            while (k < rem) {
                p = p * 5;
                k = k + 1;
            }
            nlimbs = utiny_dec_mul_small(limbs, nlimbs, p);
        }
    }
    int n = 0;
    int j = nlimbs - 1;
    while (j >= 0) {
        unsigned long v = limbs[j];
        unsigned long p = 100000000UL;
        if (j == nlimbs - 1) {
            while (p > 1 && v < p) {
                p = p / 10;
            }
        }
        while (p > 0) {
            digits[n] = (char)((int)(v / p));
            n = n + 1;
            v = v % p;
            p = p / 10;
        }
        j = j - 1;
    }
    int point = 0;
    if (e >= 0) {
        point = n;
    } else {
        point = n - (-e);
    }
    while (n > 1 && digits[n - 1] == 0) {
        n = n - 1;
    }
    *out_n = n;
    *out_point = point;
}
static int utiny_dec_build_fast(double val, int keep, char *digits, int *out_n, int *out_point) {
    if (keep < 1 || keep > 16) {
        return 0;
    }
    union utiny_f64_bits vb;
    vb.d = val;
    unsigned long bits = vb.u;
    int raw_exp = (int)((bits >> 52) & 2047);
    unsigned long frac_bits = (bits << 12) >> 12;
    if (raw_exp == 2047) {
        return 0;
    }
    if (raw_exp == 0 && frac_bits == 0) {
        return 0;
    }
    unsigned long m = 0;
    int e = 0;
    if (raw_exp == 0) {
        m = frac_bits;
        e = -1074;
    } else {
        m = frac_bits + 4503599627370496UL;
        e = raw_exp - 1075;
    }
    if (e >= 0) {
        return 0;
    }
    int F = -e;
    double s = val;
    int est = 0;
    while (s >= 1.0e8) {
        s = s / 1.0e8;
        est = est + 8;
    }
    while (s >= 10.0) {
        s = s / 10.0;
        est = est + 1;
    }
    while (s > 0.0 && s < 1.0e-8) {
        s = s * 1.0e8;
        est = est - 8;
    }
    while (s > 0.0 && s < 1.0) {
        s = s * 10.0;
        est = est - 1;
    }
    int q = keep + 1 - est;
    if (q < 0 || q > F) {
        return 0;
    }
    unsigned long limbs[96];
    int nlimbs = 0;
    if (m >= 1000000000UL) {
        limbs[0] = m % 1000000000UL;
        limbs[1] = m / 1000000000UL;
        nlimbs = 2;
    } else {
        limbs[0] = m;
        nlimbs = 1;
    }
    int rem = q;
    while (rem >= 14) {
        nlimbs = utiny_dec_mul_small(limbs, nlimbs, 6103515625UL);
        rem = rem - 14;
    }
    if (rem > 0) {
        unsigned long p = 1;
        int k = 0;
        while (k < rem) {
            p = p * 5;
            k = k + 1;
        }
        nlimbs = utiny_dec_mul_small(limbs, nlimbs, p);
    }
    int sticky = 0;
    nlimbs = utiny_dec_div2(limbs, nlimbs, F - q, &sticky);
    if (nlimbs <= 0 || nlimbs > 3) {
        return 0;
    }
    if (nlimbs == 3 && limbs[2] > 9) {
        return 0;
    }
    unsigned long qval = 0;
    int idx = nlimbs - 1;
    while (idx >= 0) {
        qval = qval * 1000000000UL + limbs[idx];
        idx = idx - 1;
    }
    if (qval == 0) {
        return 0;
    }
    char rev[24];
    int L = 0;
    while (qval > 0) {
        rev[L] = (char)(qval % 10);
        qval = qval / 10;
        L = L + 1;
    }
    if (L < keep + 1 || L > keep + 3) {
        return 0;
    }
    int i = 0;
    while (i < L) {
        digits[i] = rev[L - 1 - i];
        i = i + 1;
    }
    digits[L] = sticky != 0 ? 1 : 0;
    *out_n = L + 1;
    *out_point = L - q;
    return 1;
}
static void utiny_round_to(char *digits, int n, int point, int keep, int *out_n, int *out_point) {
    int rn = n;
    int rp = point;
    if (keep <= 0) {
        int up = 0;
        if (keep == 0 && n > 0) {
            int first = (int)digits[0];
            if (first > 5) {
                up = 1;
            } else if (first == 5) {
                int sticky = 0;
                int k = 1;
                while (k < n) {
                    if (digits[k] != 0) {
                        sticky = 1;
                    }
                    k = k + 1;
                }
                if (sticky != 0) {
                    up = 1;
                }
            }
        }
        if (up != 0) {
            digits[0] = 1;
            rn = 1;
            rp = 1 - keep + point;
        } else {
            digits[0] = 0;
            rn = 1;
            rp = 1;
        }
        *out_n = rn;
        *out_point = rp;
        return;
    }
    if (keep >= n) {
        *out_n = n;
        *out_point = point;
        return;
    }
    int round_digit = (int)digits[keep];
    int sticky = 0;
    int k = keep + 1;
    while (k < n) {
        if (digits[k] != 0) {
            sticky = 1;
        }
        k = k + 1;
    }
    int last_odd = ((int)digits[keep - 1]) & 1;
    int up = 0;
    if (round_digit > 5) {
        up = 1;
    } else if (round_digit == 5 && (sticky != 0 || last_odd != 0)) {
        up = 1;
    }
    if (up != 0) {
        int idx = keep - 1;
        int carry = 1;
        while (idx >= 0 && carry != 0) {
            int v = (int)digits[idx] + carry;
            if (v >= 10) {
                digits[idx] = 0;
                carry = 1;
            } else {
                digits[idx] = (char)v;
                carry = 0;
            }
            idx = idx - 1;
        }
        if (carry != 0) {
            digits[0] = 1;
            rn = 1;
            rp = point + 1;
        } else {
            rn = keep;
            rp = point;
        }
    } else {
        rn = keep;
        rp = point;
    }
    while (rn > 1 && digits[rn - 1] == 0) {
        rn = rn - 1;
    }
    *out_n = rn;
    *out_point = rp;
}
static int utiny_exp_digits(int exp) {
    int ae = exp < 0 ? -exp : exp;
    int d = 1;
    while (ae >= 10) {
        d = d + 1;
        ae = ae / 10;
    }
    if (d < 2) {
        d = 2;
    }
    return d;
}
static int utiny_fixed_len(int point, int prec, int alt) {
    int int_len = point > 0 ? point : 1;
    int frac_len = 0;
    if (prec > 0 || alt != 0) {
        frac_len = 1 + prec;
    }
    return int_len + frac_len;
}
static int utiny_exp_render_len(int frac, int dot_if_empty, int exp) {
    int mlen = 1;
    if (frac > 0 || dot_if_empty != 0) {
        mlen = mlen + 1 + frac;
    }
    return mlen + 1 + 1 + utiny_exp_digits(exp);
}
static void utiny_emit_fixed_body(struct utiny_out *o, char *digits, int n, int point, int prec, int alt) {
    if (point <= 0) {
        utiny_out_put(o, 48);
    } else {
        int i = 0;
        while (i < point) {
            int d = 0;
            if (i < n) {
                d = (int)digits[i];
            }
            utiny_out_put(o, 48 + d);
            i = i + 1;
        }
    }
    if (prec > 0 || alt != 0) {
        utiny_out_put(o, 46);
        int j = 1;
        while (j <= prec) {
            int idx = point + j - 1;
            int d = 0;
            if (idx >= 0 && idx < n) {
                d = (int)digits[idx];
            }
            utiny_out_put(o, 48 + d);
            j = j + 1;
        }
    }
}
static void utiny_emit_exp_body(struct utiny_out *o, char *digits, int n, int frac, int upper, int dot_if_empty, int exp) {
    int d0 = 0;
    if (n > 0) {
        d0 = (int)digits[0];
    }
    utiny_out_put(o, 48 + d0);
    if (frac > 0 || dot_if_empty != 0) {
        utiny_out_put(o, 46);
        int j = 1;
        while (j <= frac) {
            int d = 0;
            if (j < n) {
                d = (int)digits[j];
            }
            utiny_out_put(o, 48 + d);
            j = j + 1;
        }
    }
    utiny_out_put(o, upper != 0 ? 69 : 101);
    int ae = exp;
    if (ae < 0) {
        utiny_out_put(o, 45);
        ae = -ae;
    } else {
        utiny_out_put(o, 43);
    }
    if (ae < 10) {
        utiny_out_put(o, 48);
        utiny_out_put(o, 48 + ae);
    } else {
        utiny_out_u64(o, (unsigned long)ae);
    }
}
static void utiny_field_lead(struct utiny_out *o, char sign_ch, int pad, int left, int zero, int special) {
    if (left != 0) {
        if (sign_ch != 0) {
            utiny_out_put(o, (int)sign_ch);
        }
    } else if (zero != 0 && special == 0) {
        if (sign_ch != 0) {
            utiny_out_put(o, (int)sign_ch);
        }
        utiny_out_repeat(o, 48, pad);
    } else {
        utiny_out_repeat(o, 32, pad);
        if (sign_ch != 0) {
            utiny_out_put(o, (int)sign_ch);
        }
    }
}
static void utiny_field_tail(struct utiny_out *o, int pad, int left) {
    if (left != 0) {
        utiny_out_repeat(o, 32, pad);
    }
}
static void utiny_format_float_conv(struct utiny_out *o, double val, char spec,
                                    int left, int plus, int space, int alt,
                                    int zero, int width, int prec) {
    union utiny_f64_bits vb;
    vb.d = val;
    unsigned long bits = vb.u;
    int neg = (int)(bits >> 63) != 0;
    int raw_exp = (int)((bits >> 52) & 2047);
    unsigned long frac_bits = (bits << 12) >> 12;
    int is_nan = raw_exp == 2047 && frac_bits != 0;
    int is_inf = raw_exp == 2047 && frac_bits == 0;
    char sign_ch = 0;
    if (neg != 0) {
        sign_ch = 45;
    } else if (plus != 0) {
        sign_ch = 43;
    } else if (space != 0) {
        sign_ch = 32;
    }
    int upper = spec == 70 || spec == 69 || spec == 71;
    if (is_nan != 0 || is_inf != 0) {
        int total = 3 + (sign_ch != 0 ? 1 : 0);
        int pad = width > total ? width - total : 0;
        utiny_field_lead(o, sign_ch, pad, left, 0, 1);
        if (is_nan != 0) {
            if (upper != 0) {
                utiny_out_put(o, 78);
                utiny_out_put(o, 65);
                utiny_out_put(o, 78);
            } else {
                utiny_out_put(o, 110);
                utiny_out_put(o, 97);
                utiny_out_put(o, 110);
            }
        } else {
            if (upper != 0) {
                utiny_out_put(o, 73);
                utiny_out_put(o, 78);
                utiny_out_put(o, 70);
            } else {
                utiny_out_put(o, 105);
                utiny_out_put(o, 110);
                utiny_out_put(o, 102);
            }
        }
        utiny_field_tail(o, pad, left);
        return;
    }
    double mag = val;
    if (neg != 0) {
        mag = -val;
    }
    char digits[800];
    int n = 0;
    int point = 0;
    int fast = 0;
    if (spec == 101 || spec == 69) {
        int fp = prec;
        if (fp < 0) {
            fp = 0;
        }
        fast = utiny_dec_build_fast(mag, fp + 1, digits, &n, &point);
    } else if (spec == 103 || spec == 71) {
        int fp = prec;
        if (fp <= 0) {
            fp = 1;
        }
        fast = utiny_dec_build_fast(mag, fp, digits, &n, &point);
    }
    if (fast == 0) {
        utiny_dec_build(mag, digits, &n, &point);
    }
    if (spec == 102 || spec == 70) {
        int p = prec;
        if (p < 0) {
            p = 0;
        }
        int keep = point + p;
        int rn = 0;
        int rp = 0;
        utiny_round_to(digits, n, point, keep, &rn, &rp);
        int body_len = utiny_fixed_len(rp, p, alt);
        int total = body_len + (sign_ch != 0 ? 1 : 0);
        int pad = width > total ? width - total : 0;
        utiny_field_lead(o, sign_ch, pad, left, zero, 0);
        utiny_emit_fixed_body(o, digits, rn, rp, p, alt);
        utiny_field_tail(o, pad, left);
    } else if (spec == 101 || spec == 69) {
        int p = prec;
        if (p < 0) {
            p = 0;
        }
        int keep = p + 1;
        int rn = 0;
        int rp = 0;
        utiny_round_to(digits, n, point, keep, &rn, &rp);
        int exp = rp - 1;
        int body_len = utiny_exp_render_len(p, alt, exp);
        int total = body_len + (sign_ch != 0 ? 1 : 0);
        int pad = width > total ? width - total : 0;
        utiny_field_lead(o, sign_ch, pad, left, zero, 0);
        utiny_emit_exp_body(o, digits, rn, p, upper, alt, exp);
        utiny_field_tail(o, pad, left);
    } else {
        int p = prec;
        if (p <= 0) {
            p = 1;
        }
        int keep = p;
        int exp_pre = point - 1;
        int rn = 0;
        int rp = 0;
        utiny_round_to(digits, n, point, keep, &rn, &rp);
        int exp = rp - 1;
        if (exp < -4 || exp >= p) {
            int frac = p - 1;
            if (alt == 0) {
                frac = rn > 1 ? rn - 1 : 0;
            } else if (exp_pre == p - 1 && exp == p) {
                frac = 0;
            }
            int body_len = utiny_exp_render_len(frac, alt, exp);
            int total = body_len + (sign_ch != 0 ? 1 : 0);
            int pad = width > total ? width - total : 0;
            utiny_field_lead(o, sign_ch, pad, left, zero, 0);
            utiny_emit_exp_body(o, digits, rn, frac, upper, alt, exp);
            utiny_field_tail(o, pad, left);
        } else {
            int frac = 0;
            if (alt != 0) {
                frac = p - 1 - exp;
                if (frac < 0) {
                    frac = 0;
                }
            } else {
                frac = rn - rp;
                if (frac < 0) {
                    frac = 0;
                }
            }
            int body_len = utiny_fixed_len(rp, frac, alt);
            int total = body_len + (sign_ch != 0 ? 1 : 0);
            int pad = width > total ? width - total : 0;
            utiny_field_lead(o, sign_ch, pad, left, zero, 0);
            utiny_emit_fixed_body(o, digits, rn, rp, frac, alt);
            utiny_field_tail(o, pad, left);
        }
    }
}
static int utiny_fmt_d_run(struct utiny_out *o, const char *fmt, double val) {
    int i = 0;
    while (*(fmt + i) != 0) {
        if (*(fmt + i) != 37) {
            utiny_out_put(o, (int)(unsigned char)(*(fmt + i)));
            i = i + 1;
            continue;
        }
        int j = i + 1;
        if (*(fmt + j) == 37) {
            utiny_out_put(o, 37);
            i = j + 1;
            continue;
        }
        int left = 0;
        int plus = 0;
        int space = 0;
        int alt = 0;
        int zero = 0;
        int scanning = 1;
        while (scanning) {
            char flag = *(fmt + j);
            if (flag == 45) {
                left = 1;
                j = j + 1;
            } else if (flag == 43) {
                plus = 1;
                j = j + 1;
            } else if (flag == 32) {
                space = 1;
                j = j + 1;
            } else if (flag == 35) {
                alt = 1;
                j = j + 1;
            } else if (flag == 48) {
                zero = 1;
                j = j + 1;
            } else {
                scanning = 0;
            }
        }
        int width = 0;
        while (*(fmt + j) >= 48 && *(fmt + j) <= 57) {
            width = width * 10 + ((int)(*(fmt + j)) - 48);
            j = j + 1;
        }
        int prec = 6;
        if (*(fmt + j) == 46) {
            j = j + 1;
            prec = 0;
            while (*(fmt + j) >= 48 && *(fmt + j) <= 57) {
                prec = prec * 10 + ((int)(*(fmt + j)) - 48);
                j = j + 1;
            }
        }
        while (*(fmt + j) == 108 || *(fmt + j) == 76 || *(fmt + j) == 104
               || *(fmt + j) == 122 || *(fmt + j) == 116 || *(fmt + j) == 106) {
            j = j + 1;
        }
        char spec = *(fmt + j);
        if (spec != 102 && spec != 70 && spec != 101 && spec != 69
            && spec != 103 && spec != 71) {
            utiny_out_put(o, 37);
            i = i + 1;
            continue;
        }
        utiny_format_float_conv(o, val, spec, left, plus, space, alt, zero, width, prec);
        i = j + 1;
    }
    return o->pos;
}
int utiny_sprintf_d(char *buf, const char *fmt, double val) {
    struct utiny_out o;
    o.buf = buf;
    o.pos = 0;
    o.stream = 0;
    utiny_fmt_d_run(&o, fmt, val);
    if (buf != (char *)0) {
        *(buf + o.pos) = 0;
    }
    return o.pos;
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
            } else if (spec == 117) {
                pos = utiny_append_u64(buf, pos, (unsigned long)val);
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
    int written = 0;
    while (*(fmt + i) != 0) {
        if (*(fmt + i) == 37 && *(fmt + i + 1) == 37) {
            putchar(37);
            written = written + 1;
            i = i + 2;
        } else {
            putchar((int)(unsigned char)(*(fmt + i)));
            written = written + 1;
            i = i + 1;
        }
    }
    return written;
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
    struct utiny_out o;
    o.buf = (char *)0;
    o.pos = 0;
    o.stream = 1;
    return utiny_fmt_i_run(&o, fmt, val);
}
int utiny_printf_d(const char *fmt, double val) {
    struct utiny_out o;
    o.buf = (char *)0;
    o.pos = 0;
    o.stream = 1;
    return utiny_fmt_d_run(&o, fmt, val);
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
