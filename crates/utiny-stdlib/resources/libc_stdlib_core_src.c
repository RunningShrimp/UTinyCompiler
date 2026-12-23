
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
static int utiny_float_round_up(int digit, double rem, int last_odd) {
    if (digit > 5) {
        return 1;
    }
    if (digit < 5) {
        return 0;
    }
    if (rem > 0.0) {
        return 1;
    }
    return last_odd;
}
static int utiny_fmt_fixed_body(char *out, double val, int prec, int alt) {
    int pos = 0;
    if (prec < 0) {
        prec = 0;
    }
    if (prec > 30) {
        prec = 30;
    }
    double whole_d = floor(val);
    long whole = (long)whole_d;
    double rem = val - whole_d;
    if (rem < 0.0) {
        rem = 0.0;
    }
    int digits[32];
    int round_digit = 0;
    int k = 0;
    while (k < prec + 1) {
        rem = rem * 10.0;
        int d = (int)floor(rem);
        if (d < 0) {
            d = 0;
        }
        if (d > 9) {
            d = 9;
        }
        rem = rem - (double)d;
        if (rem < 0.0) {
            rem = 0.0;
        }
        if (k < prec) {
            digits[k] = d;
        } else {
            round_digit = d;
        }
        k = k + 1;
    }
    int last_odd = 0;
    if (prec > 0) {
        last_odd = (digits[prec - 1] & 1) != 0;
    } else {
        last_odd = (whole % 2) != 0;
    }
    if (utiny_float_round_up(round_digit, rem, last_odd)) {
        int i = prec - 1;
        int carry = 1;
        while (i >= 0 && carry) {
            digits[i] = digits[i] + carry;
            if (digits[i] >= 10) {
                digits[i] = 0;
                carry = 1;
            } else {
                carry = 0;
            }
            i = i - 1;
        }
        if (carry) {
            whole = whole + 1;
        }
    }
    pos = utiny_append_i64(out, pos, whole);
    if (prec > 0 || alt) {
        *(out + pos) = 46;
        pos = pos + 1;
        int j = 0;
        while (j < prec) {
            *(out + pos) = (char)(48 + digits[j]);
            pos = pos + 1;
            j = j + 1;
        }
    }
    return pos;
}
static int utiny_fmt_exp_body(char *out, double val, int prec, int upper, int alt) {
    int pos = 0;
    if (prec < 0) {
        prec = 0;
    }
    if (prec > 30) {
        prec = 30;
    }
    int sig[32];
    int exp = 0;
    double m = val;
    if (m == 0.0) {
        int j = 0;
        while (j <= prec) {
            sig[j] = 0;
            j = j + 1;
        }
    } else {
        while (m >= 10.0) {
            m = m / 10.0;
            exp = exp + 1;
        }
        while (m < 1.0) {
            m = m * 10.0;
            exp = exp - 1;
        }
        int j = 0;
        while (j <= prec) {
            int d = (int)floor(m);
            if (d < 0) {
                d = 0;
            }
            if (d > 9) {
                d = 9;
            }
            sig[j] = d;
            m = (m - (double)d) * 10.0;
            j = j + 1;
        }
        int round_digit = (int)floor(m);
        if (round_digit < 0) {
            round_digit = 0;
        }
        if (round_digit > 9) {
            round_digit = 9;
        }
        double rem = m - (double)round_digit;
        if (rem < 0.0) {
            rem = 0.0;
        }
        int last_odd = (sig[prec] & 1) != 0;
        if (utiny_float_round_up(round_digit, rem, last_odd)) {
            int k = prec;
            int carry = 1;
            while (k >= 0 && carry) {
                sig[k] = sig[k] + carry;
                if (sig[k] >= 10) {
                    sig[k] = 0;
                    carry = 1;
                } else {
                    carry = 0;
                }
                k = k - 1;
            }
            if (carry) {
                sig[0] = 1;
                int q = 1;
                while (q <= prec) {
                    sig[q] = 0;
                    q = q + 1;
                }
                exp = exp + 1;
            }
        }
    }
    *(out + pos) = (char)(48 + sig[0]);
    pos = pos + 1;
    if (prec > 0 || alt) {
        *(out + pos) = 46;
        pos = pos + 1;
        int j = 1;
        while (j <= prec) {
            *(out + pos) = (char)(48 + sig[j]);
            pos = pos + 1;
            j = j + 1;
        }
    }
    if (upper) {
        *(out + pos) = 69;
    } else {
        *(out + pos) = 101;
    }
    pos = pos + 1;
    if (exp < 0) {
        *(out + pos) = 45;
        pos = pos + 1;
    } else {
        *(out + pos) = 43;
        pos = pos + 1;
    }
    int ae = exp;
    if (ae < 0) {
        ae = -ae;
    }
    if (ae < 10) {
        *(out + pos) = 48;
        pos = pos + 1;
        *(out + pos) = (char)(48 + ae);
        pos = pos + 1;
    } else {
        pos = utiny_append_i64(out, pos, (long)ae);
    }
    return pos;
}
static int utiny_fmt_g_body(char *out, double val, int prec, int upper, int alt) {
    int pos = 0;
    if (prec <= 0) {
        prec = 1;
    }
    if (prec > 30) {
        prec = 30;
    }
    int sig[32];
    int exp = 0;
    double m = val;
    if (m == 0.0) {
        int j = 0;
        while (j < prec) {
            sig[j] = 0;
            j = j + 1;
        }
    } else {
        while (m >= 10.0) {
            m = m / 10.0;
            exp = exp + 1;
        }
        while (m < 1.0) {
            m = m * 10.0;
            exp = exp - 1;
        }
        int j = 0;
        while (j < prec) {
            int d = (int)floor(m);
            if (d < 0) {
                d = 0;
            }
            if (d > 9) {
                d = 9;
            }
            sig[j] = d;
            m = (m - (double)d) * 10.0;
            j = j + 1;
        }
        int round_digit = (int)floor(m);
        if (round_digit < 0) {
            round_digit = 0;
        }
        if (round_digit > 9) {
            round_digit = 9;
        }
        double rem = m - (double)round_digit;
        if (rem < 0.0) {
            rem = 0.0;
        }
        int last_odd = (sig[prec - 1] & 1) != 0;
        if (utiny_float_round_up(round_digit, rem, last_odd)) {
            int k = prec - 1;
            int carry = 1;
            while (k >= 0 && carry) {
                sig[k] = sig[k] + carry;
                if (sig[k] >= 10) {
                    sig[k] = 0;
                    carry = 1;
                } else {
                    carry = 0;
                }
                k = k - 1;
            }
            if (carry) {
                sig[0] = 1;
                int q = 1;
                while (q < prec) {
                    sig[q] = 0;
                    q = q + 1;
                }
                exp = exp + 1;
            }
        }
    }
    int sci = exp < -4 || exp >= prec;
    int j = 0;
    if (sci) {
        int last = prec - 1;
        if (!alt) {
            while (last > 0 && sig[last] == 0) {
                last = last - 1;
            }
        }
        *(out + pos) = (char)(48 + sig[0]);
        pos = pos + 1;
        if (last > 0 || alt) {
            *(out + pos) = 46;
            pos = pos + 1;
            j = 1;
            while (j <= last) {
                *(out + pos) = (char)(48 + sig[j]);
                pos = pos + 1;
                j = j + 1;
            }
        }
        if (upper) {
            *(out + pos) = 69;
        } else {
            *(out + pos) = 101;
        }
        pos = pos + 1;
        if (exp < 0) {
            *(out + pos) = 45;
            pos = pos + 1;
        } else {
            *(out + pos) = 43;
            pos = pos + 1;
        }
        int ae = exp;
        if (ae < 0) {
            ae = -ae;
        }
        if (ae < 10) {
            *(out + pos) = 48;
            pos = pos + 1;
            *(out + pos) = (char)(48 + ae);
            pos = pos + 1;
        } else {
            pos = utiny_append_i64(out, pos, (long)ae);
        }
    } else if (exp >= 0) {
        j = 0;
        while (j <= exp && j < prec) {
            *(out + pos) = (char)(48 + sig[j]);
            pos = pos + 1;
            j = j + 1;
        }
        int frac_end = prec - 1;
        if (!alt) {
            while (frac_end > exp && sig[frac_end] == 0) {
                frac_end = frac_end - 1;
            }
        }
        if (frac_end > exp || alt) {
            *(out + pos) = 46;
            pos = pos + 1;
            j = exp + 1;
            while (j <= frac_end && j < prec) {
                *(out + pos) = (char)(48 + sig[j]);
                pos = pos + 1;
                j = j + 1;
            }
        }
    } else {
        *(out + pos) = 48;
        pos = pos + 1;
        int lead = -exp - 1;
        int frac_end = prec - 1;
        if (!alt) {
            while (frac_end >= 0 && sig[frac_end] == 0) {
                frac_end = frac_end - 1;
            }
        }
        int frac_count = lead + frac_end + 1;
        if (frac_count > 0 || alt) {
            *(out + pos) = 46;
            pos = pos + 1;
            j = 0;
            while (j < lead) {
                *(out + pos) = 48;
                pos = pos + 1;
                j = j + 1;
            }
            j = 0;
            while (j <= frac_end) {
                *(out + pos) = (char)(48 + sig[j]);
                pos = pos + 1;
                j = j + 1;
            }
        }
    }
    return pos;
}
int utiny_sprintf_d(char *buf, const char *fmt, double val) {
    int pos = 0;
    int i = 0;
    while (*(fmt + i) != 0) {
        if (*(fmt + i) != 37) {
            *(buf + pos) = *(fmt + i);
            pos = pos + 1;
            i = i + 1;
            continue;
        }
        int j = i + 1;
        if (*(fmt + j) == 37) {
            *(buf + pos) = 37;
            pos = pos + 1;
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
            *(buf + pos) = 37;
            pos = pos + 1;
            i = i + 1;
            continue;
        }
        union utiny_f64_bits val_bits;
        val_bits.d = val;
        int val_neg = (val_bits.u >> 63) != 0;
        // Ordered comparison: the llvm-ir backend lowers `!=` to `fcmp one`,
        // which is false for NaN, so test NaN with the ordered `>=` instead.
        int is_nan = !(val >= val);
        int neg = val_neg;
        double aval = val;
        if (neg) {
            aval = -val;
        }
        char sign_ch = 0;
        if (neg) {
            sign_ch = 45;
        } else if (plus) {
            sign_ch = 43;
        } else if (space) {
            sign_ch = 32;
        }
        char conv[512];
        int cp = 0;
        if (sign_ch != 0) {
            conv[cp] = sign_ch;
            cp = cp + 1;
        }
        int special = 0;
        int upper = spec == 70 || spec == 69 || spec == 71;
        if (is_nan) {
            special = 1;
            if (upper) {
                conv[cp] = 78;
            } else {
                conv[cp] = 110;
            }
            cp = cp + 1;
            if (upper) {
                conv[cp] = 65;
            } else {
                conv[cp] = 97;
            }
            cp = cp + 1;
            if (upper) {
                conv[cp] = 78;
            } else {
                conv[cp] = 110;
            }
            cp = cp + 1;
        } else if (aval > 0.0 && aval * 0.5 == aval) {
            special = 1;
            if (upper) {
                conv[cp] = 73;
            } else {
                conv[cp] = 105;
            }
            cp = cp + 1;
            if (upper) {
                conv[cp] = 78;
            } else {
                conv[cp] = 110;
            }
            cp = cp + 1;
            if (upper) {
                conv[cp] = 70;
            } else {
                conv[cp] = 102;
            }
            cp = cp + 1;
        } else if (spec == 102 || spec == 70) {
            cp = cp + utiny_fmt_fixed_body(conv + cp, aval, prec, alt);
        } else if (spec == 101 || spec == 69) {
            cp = cp + utiny_fmt_exp_body(conv + cp, aval, prec, upper, alt);
        } else {
            cp = cp + utiny_fmt_g_body(conv + cp, aval, prec, upper, alt);
        }
        int pad = width - cp;
        if (pad < 0) {
            pad = 0;
        }
        if (left) {
            int q = 0;
            while (q < cp) {
                *(buf + pos) = conv[q];
                pos = pos + 1;
                q = q + 1;
            }
            q = 0;
            while (q < pad) {
                *(buf + pos) = 32;
                pos = pos + 1;
                q = q + 1;
            }
        } else if (zero && !special) {
            int q = 0;
            if (cp > 0 && (conv[0] == 45 || conv[0] == 43 || conv[0] == 32)) {
                *(buf + pos) = conv[0];
                pos = pos + 1;
                q = 0;
                while (q < pad) {
                    *(buf + pos) = 48;
                    pos = pos + 1;
                    q = q + 1;
                }
                q = 1;
                while (q < cp) {
                    *(buf + pos) = conv[q];
                    pos = pos + 1;
                    q = q + 1;
                }
            } else {
                q = 0;
                while (q < pad) {
                    *(buf + pos) = 48;
                    pos = pos + 1;
                    q = q + 1;
                }
                q = 0;
                while (q < cp) {
                    *(buf + pos) = conv[q];
                    pos = pos + 1;
                    q = q + 1;
                }
            }
        } else {
            int q = 0;
            while (q < pad) {
                *(buf + pos) = 32;
                pos = pos + 1;
                q = q + 1;
            }
            q = 0;
            while (q < cp) {
                *(buf + pos) = conv[q];
                pos = pos + 1;
                q = q + 1;
            }
        }
        i = j + 1;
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
int utiny_printf_d(const char *fmt, double val) {
    char tmp[512];
    int n = utiny_sprintf_d(tmp, fmt, val);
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
