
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
    char tmp[128];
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
