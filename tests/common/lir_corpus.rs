//! Differential corpus for the 0.8 Phase 2 LIR tests (P2-3 PassManager,
//! P2-4 c11-emit). Every program is C11 that lowers to LIR; the VM
//! (utiny-vm64-v2) is the oracle, so the expected exit status is pinned here
//! to prove the oracle actually ran the program to completion.

/// `(tag, source, VM exit status)` - programs that terminate normally.
pub const RETURNING: &[(&str, &str, i32)] = &[
    (
        "scalar-loop",
        "int sum_to(int limit) { int sum = 0; int i = 0; while (i < limit) { sum = sum + i; i = i + 1; } return sum; }\nint main(void) { return sum_to(6); }\n",
        15,
    ),
    (
        "branch-phi",
        "int f(int x) { int y; if (x > 0) { y = x * 2; } else { y = -x; } return y + 1; }\nint main(void) { return f(3) + f(-3); }\n",
        11,
    ),
    (
        "ptr-return",
        "#include <stdlib.h>\nint *make(void) { int *p = (int *)malloc(4); p[0] = 3; return p; }\nint main(void) { int *q = make(); int r = q[0]; free(q); return r; }\n",
        3,
    ),
    (
        "switch",
        "int main(void) {\n    int s = 0;\n    for (int i = 0; i < 6; i = i + 1) {\n        switch (i) {\n            case 0: s = s + 1; break;\n            case 1:\n            case 2: s = s + 10; break;\n            default: s = s + 100;\n        }\n    }\n    return s;\n}\n",
        321,
    ),
    (
        "do-while",
        "int main(void) { int n = 5; int f = 1; do { f = f * n; n = n - 1; } while (n > 0); return f; }\n",
        120,
    ),
    (
        "unsigned",
        "int main(void) {\n    unsigned u = 4000000000u;\n    unsigned v = u + u;\n    unsigned w = v >> 3;\n    int neg = -8;\n    int a = neg >> 1;\n    unsigned long long big = 0xffffffffffffffffULL;\n    unsigned long long r = big >> 60;\n    return (int)(w & 255u) + a + (int)r;\n}\n",
        11,
    ),
    (
        "float",
        "#include <math.h>\nint main(void) {\n    double x = 2.0;\n    double y = sqrt(x);\n    float f = 1.5f;\n    double z = y * (double)f;\n    int i = (int)z;\n    double p = pow(2.0, 10.0);\n    return i + (int)p / 100;\n}\n",
        12,
    ),
    (
        "string-stdio",
        "#include <stdio.h>\n#include <string.h>\nint main(void) {\n    char buf[16];\n    const char *src = \"hello utiny!\";\n    int n = 0;\n    while (src[n] != 0) { n = n + 1; }\n    memcpy(buf, src, n + 1);\n    for (int i = 0; i < n; i = i + 1) {\n        if (buf[i] >= 'a' && buf[i] <= 'z') { buf[i] = (char)(buf[i] - 32); }\n    }\n    puts(buf);\n    printf(\"%d\\n\", n);\n    return buf[0];\n}\n",
        72,
    ),
    (
        "recursion",
        "int fib(int n) { if (n < 2) { return n; } return fib(n - 1) + fib(n - 2); }\nint main(void) { return fib(15); }\n",
        610,
    ),
    (
        "void-fn",
        "void swap(int *a, int *b) { int t = *a; *a = *b; *b = t; }\nint main(void) { int x = 3; int y = 8; swap(&x, &y); return x * 10 + y; }\n",
        83,
    ),
    (
        "file-scope-var",
        // R2-01 stopgap (decision 27): mutable file-scope globals are
        // rejected with E-UNSUPPORTED-FEATURE until cross-function global
        // storage lands, so this entry covers const global reads through a
        // helper call instead.
        "const int g = 5;\nint use_g(void) { return g; }\nint main(void) { return use_g() + g; }\n",
        10,
    ),
    (
        "char-widening",
        "int main(void) {\n    char c = 'A';\n    c = (char)(c + 1);\n    unsigned char u = 200;\n    u = (unsigned char)(u + 100);\n    short s = -5;\n    long l = s;\n    unsigned long ul = 3;\n    return (int)c + (int)u + (int)s + (int)l + (int)ul;\n}\n",
        103,
    ),
    (
        "goto",
        "int main(void) { int i = 0; int s = 0; again: s = s + i; i = i + 1; if (i < 5) goto again; return s; }\n",
        10,
    ),
    (
        "ternary-logic",
        "int main(void) {\n    int a = 0;\n    int b = 5;\n    int c = (a || b) ? 1 : 0;\n    int d = (a && b) ? 1 : 0;\n    int e = !a + !b;\n    int f = a ? 3 : b ? 7 : 9;\n    return c * 100 + d * 10 + e + f;\n}\n",
        108,
    ),
    (
        "heap-realloc",
        "#include <stdio.h>\n#include <stdlib.h>\nint main(void) {\n    int n = 6;\n    int *a = (int *)malloc(n * sizeof(int));\n    for (int i = 0; i < n; i = i + 1) { a[i] = i * i; }\n    int *b = (int *)realloc(a, 2 * n * sizeof(int));\n    int s = 0;\n    for (int i = n; i < 2 * n; i = i + 1) { b[i] = i; }\n    for (int i = 0; i < 2 * n; i = i + 1) { s = s + b[i]; }\n    free(b);\n    printf(\"%d\\n\", s);\n    return s & 127;\n}\n",
        106,
    ),
    (
        "mutual-recursion",
        "#include <stdio.h>\nint g(int x);\nint f(int x) { return g(x) + 1; }\nint g(int x) { return x < 1 ? 0 : f(x - 1); }\nint main(void) { printf(\"%d\\n\", f(4)); return f(3); }\n",
        4,
    ),
    (
        "int-to-f32-rounding",
        // One below the f32 midpoint between (2^24 - 1) * 2^38 and 2^62: one
        // rounding goes down, rounding through f64 first lands on the midpoint
        // and goes up. Bit 0 / bit 1 say "rounded once" for the signed and the
        // unsigned conversion.
        "int main(void) {\n    long long x = 4611685880988434431LL;\n    float f = (float)x;\n    unsigned long long u = 4611685880988434431ULL;\n    float g = (float)u;\n    int r = 0;\n    if (f == (float)4611685743549480960LL) { r = r + 1; }\n    if (g == (float)4611685743549480960ULL) { r = r + 2; }\n    return r;\n}\n",
        3,
    ),
];

/// `(tag, source, VM fault code)` - programs that fault in the VM.
pub const TRAPPING: &[(&str, &str, &str)] = &[
    (
        "trap-oob",
        "int main(void) { int a[2]; int s = 0; for (int i = 0; i < 3; i = i + 1) { s = s + a[i]; } return s; }\n",
        "E-VM-ARRAY-BOUNDS",
    ),
    (
        "trap-div-zero",
        "int main(void) { int z = 3; z = z - 3; return 7 / z; }\n",
        "E-VM-DIVIDE-BY-ZERO",
    ),
    (
        "trap-shl-overflow",
        "int sh(int a, int b) { return a << b; }\nint main(void) { return sh(1, 31); }\n",
        "E-VM-OVERFLOW",
    ),
    (
        "trap-float-to-int",
        "int cv(double d) { return (int)d; }\nint main(void) { return cv(3e9); }\n",
        "E-VM-FLOAT-TO-INT",
    ),
    (
        "trap-null-deref",
        "static int *pick(int c) { int x = 1; int *a = 0; int *b = &x; if (c) { return a; } return b; }\nint main(void) { int *p = pick(1); return *p; }\n",
        "E-VM-NULL-DEREF",
    ),
    (
        "trap-negative-shift",
        "int sh(int a, int b) { return a >> b; }\nint main(void) { return sh(1, -1); }\n",
        "E-VM-SHIFT-OVERFLOW",
    ),
    (
        "trap-vla-zero",
        "int vla(int n) { int a[n]; a[0] = 5; return a[0]; }\nint main(void) { return vla(0); }\n",
        "E-VM-ARRAY-BOUNDS",
    ),
];
