/* libutiny_rt_go — deterministic Go runtime for UTinyCompiler (SPEC-NATIVE-001 M3) */
#include <stdint.h>
#if defined(__wasm__) || defined(__wasm32__)
/* Freestanding wasm has no libc headers; the embedder provides the libc
 * symbols at link time, so declarations suffice (SPEC-NATIVE-001 wasm32
 * freestanding profile). */
typedef struct _UTINY_RT_FILE FILE;
extern int fputs(const char *, FILE *);
extern int fputc(int, FILE *);
extern int snprintf(char *, unsigned long, const char *, ...);
extern FILE *stderr;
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
#include <setjmp.h>
#endif

static void utiny_go_trap(const char *kind) {
    fputs("utiny runtime trap: ", stderr);
    fputs(kind, stderr);
    fputc('\n', stderr);
    exit(1);
}

void utiny_rt_trap_nil_iface(void) { utiny_go_trap("method call on nil interface value (E-TRAP-NIL-INTERFACE)"); }
void utiny_rt_trap_iface_conv(void) { utiny_go_trap("interface conversion failed (E-TRAP-TYPE-ASSERT)"); }
void utiny_rt_trap_nil_map_write(void) { utiny_go_trap("assignment to entry in nil map (E-TRAP-NIL-MAP-WRITE)"); }

static char *utiny_go_alloc(int64_t n) {
    char *p = (char *)malloc(n > 0 ? (size_t)n : 1u);
    if (!p) { utiny_go_trap("out of memory"); }
    return p;
}

/* ==================== deterministic canonical ordered map ==================== */
/* key kinds: 0=bool 1=sint 2=uint/ptr 3=float 4=complex 5=string 6=structural eq_fn */
typedef struct {
    uint8_t *enc;
    int64_t enc_len;
    uint8_t *raw_key;
    uint8_t *val;
} utiny_map_ent_t;

typedef struct {
    int64_t count;
    int64_t cap;
    int64_t nan_seq;
    int32_t kind;
    int32_t ksize;
    int32_t vsize;
    int8_t (*eq_fn)(const void *, const void *);
    utiny_map_ent_t *ents;
} utiny_map_t;

static void put_be64(uint8_t *p, uint64_t v) {
    for (int i = 0; i < 8; i++) { p[i] = (uint8_t)(v >> (56 - i * 8)); }
}
static void put_be32(uint8_t *p, uint32_t v) {
    for (int i = 0; i < 4; i++) { p[i] = (uint8_t)(v >> (24 - i * 8)); }
}

/* sortable total-order transform for f64 (matches VM sortable_f64_bits) */
static uint64_t sortable_f64(uint64_t bits, int *is_nan) {
    double f;
    memcpy(&f, &bits, 8);
    if (f != f) { *is_nan = 1; return 0xFFFFFFFFFFFFFFFFULL; }
    *is_nan = 0;
    uint64_t b = (f == 0.0) ? 0 : bits;
    return (b & 0x8000000000000000ULL) ? ~b : (b ^ 0x8000000000000000ULL);
}
static uint64_t sortable_f32(uint32_t bits, int *is_nan) {
    float f;
    memcpy(&f, &bits, 4);
    if (f != f) { *is_nan = 1; return 0xFFFFFFFFFFFFFFFFULL; }
    *is_nan = 0;
    uint32_t b = (f == 0.0f) ? 0u : bits;
    uint32_t ordered = (b & 0x80000000u) ? ~b : (b ^ 0x80000000u);
    return (uint64_t)ordered;
}

/* encodes the raw key bytes into a canonical, order-preserving byte string.
 * Returns 1 if the key contains a NaN (get must miss; set must uniquify). */
static int utiny_map_encode_key(utiny_map_t *m, const void *key, uint8_t **enc_out, int64_t *len_out) {
    int is_nan = 0;
    switch (m->kind) {
        case 0: { /* bool */
            uint8_t *e = utiny_go_alloc(2);
            e[0] = 0; e[1] = *((const uint8_t *)key) ? 1 : 0;
            *enc_out = e; *len_out = 2; return 0;
        }
        case 1: { /* signed int (i64) */
            uint8_t *e = utiny_go_alloc(9);
            uint64_t v;
            memcpy(&v, key, 8);
            e[0] = 1;
            put_be64(e + 1, v ^ 0x8000000000000000ULL);
            *enc_out = e; *len_out = 9; return 0;
        }
        case 2: { /* unsigned int */
            uint8_t *e = utiny_go_alloc(9);
            uint64_t v;
            memcpy(&v, key, 8);
            e[0] = 2;
            put_be64(e + 1, v);
            *enc_out = e; *len_out = 9; return 0;
        }
        case 3: { /* float (f32 or f64 by ksize) */
            uint64_t ord;
            if (m->ksize == 4) {
                uint32_t b; memcpy(&b, key, 4);
                ord = sortable_f32(b, &is_nan);
                if (is_nan) {
                    uint8_t *e = utiny_go_alloc(9 + 8);
                    e[0] = 3;
                    put_be64(e + 1, 0xFFFFFFFFFFFFFFFFULL);
                    put_be64(e + 9, (uint64_t)m->nan_seq);
                    *enc_out = e; *len_out = 17;
                    return 1;
                }
                uint8_t *e = utiny_go_alloc(9);
                e[0] = 3;
                put_be64(e + 1, ord);
                *enc_out = e; *len_out = 9;
                return 0;
            } else {
                uint64_t b; memcpy(&b, key, 8);
                ord = sortable_f64(b, &is_nan);
                if (is_nan) {
                    uint8_t *e = utiny_go_alloc(9 + 8);
                    e[0] = 3;
                    put_be64(e + 1, 0xFFFFFFFFFFFFFFFFULL);
                    put_be64(e + 9, (uint64_t)m->nan_seq);
                    *enc_out = e; *len_out = 17;
                    return 1;
                }
                uint8_t *e = utiny_go_alloc(9);
                e[0] = 3;
                put_be64(e + 1, ord);
                *enc_out = e; *len_out = 9;
                return 0;
            }
        }
        case 5: { /* string (key bytes are {ptr,len} fat string) */
            const uint8_t *const *sp = (const uint8_t *const *)key;
            int64_t slen;
            memcpy(&slen, (const uint8_t *)key + 8, 8);
            uint8_t *e = utiny_go_alloc(1 + slen);
            e[0] = 5;
            if (slen > 0) { memcpy(e + 1, *sp, (size_t)slen); }
            *enc_out = e; *len_out = 1 + slen;
            return 0;
        }
        case 4: { /* complex: {re, im} floats, kind-fixed widths by ksize */
            int64_t off = (m->ksize == 8) ? 4 : 8;
            uint64_t ro, io;
            int rn = 0, in_ = 0;
            if (m->ksize == 8) {
                uint32_t b;
                memcpy(&b, key, 4); ro = sortable_f32(b, &rn);
                memcpy(&b, (const uint8_t *)key + off, 4); io = sortable_f32(b, &in_);
            } else {
                uint64_t b;
                memcpy(&b, key, 8); ro = sortable_f64(b, &rn);
                memcpy(&b, (const uint8_t *)key + off, 8); io = sortable_f64(b, &in_);
            }
            int any_nan = rn || in_;
            uint8_t *e = utiny_go_alloc(1 + 16 + (any_nan ? 8 : 0));
            e[0] = 4;
            put_be64(e + 1, any_nan ? 0xFFFFFFFFFFFFFFFFULL : ro);
            put_be64(e + 9, any_nan ? (uint64_t)m->nan_seq : io);
            if (!any_nan) { /* second float already written at e+9 */ }
            else { put_be64(e + 17, any_nan ? 0xFFFFFFFFFFFFFFFFULL : 0); }
            /* for the non-NaN case: re at e+1, im at e+9 (tuple ordering) */
            *enc_out = e;
            *len_out = any_nan ? 25 : 17;
            return any_nan;
        }
        default:
            utiny_go_trap("unsupported map key kind");
            return 0;
    }
}

static int enc_cmp(const uint8_t *a, int64_t alen, const uint8_t *b, int64_t blen) {
    int64_t n = alen < blen ? alen : blen;
    int c = n > 0 ? memcmp(a, b, (size_t)n) : 0;
    if (c != 0) { return c; }
    if (alen < blen) { return -1; }
    if (alen > blen) { return 1; }
    return 0;
}

void *utiny_map_make(int32_t kind, int32_t ksize, int32_t vsize) {
    utiny_map_t *m = (utiny_map_t *)utiny_go_alloc((int64_t)sizeof(utiny_map_t));
    m->count = 0; m->cap = 0; m->nan_seq = 1;
    m->kind = kind; m->ksize = ksize; m->vsize = vsize;
    m->eq_fn = (int8_t (*)(const void *, const void *))0;
    m->ents = (utiny_map_ent_t *)0;
    return m;
}

void *utiny_map_make_eq(int32_t ksize, int32_t vsize, int8_t (*eq_fn)(const void *, const void *)) {
    utiny_map_t *m = (utiny_map_t *)utiny_map_make(6, ksize, vsize);
    m->eq_fn = eq_fn;
    return m;
}

static int64_t map_find_eq(utiny_map_t *m, const void *key) {
    for (int64_t i = 0; i < m->count; i++) {
        if (m->eq_fn(m->ents[i].raw_key, key) != 0) { return i; }
    }
    return -1;
}

static int64_t map_lower_bound(utiny_map_t *m, const uint8_t *enc, int64_t enc_len, int *found) {
    int64_t lo = 0, hi = m->count;
    while (lo < hi) {
        int64_t mid = lo + (hi - lo) / 2;
        if (enc_cmp(m->ents[mid].enc, m->ents[mid].enc_len, enc, enc_len) < 0) { lo = mid + 1; }
        else { hi = mid; }
    }
    *found = (lo < m->count && enc_cmp(m->ents[lo].enc, m->ents[lo].enc_len, enc, enc_len) == 0);
    return lo;
}

typedef struct { void *val; int8_t ok; } utiny_map_get_t;
utiny_map_get_t utiny_map_get(void *mp, int32_t kind, const void *key) {
    utiny_map_get_t r; r.val = (void *)0; r.ok = 0;
    if (!mp) { return r; }
    utiny_map_t *m = (utiny_map_t *)mp;
    (void)kind;
    if (m->eq_fn) {
        int64_t idx = map_find_eq(m, key);
        if (idx >= 0) { r.val = m->ents[idx].val; r.ok = 1; }
        return r;
    }
    uint8_t *enc; int64_t enc_len;
    int nan = utiny_map_encode_key(m, key, &enc, &enc_len);
    if (nan) { return r; }
    int found = 0;
    int64_t idx = map_lower_bound(m, enc, enc_len, &found);
    if (found) { r.val = m->ents[idx].val; r.ok = 1; }
    free(enc);
    return r;
}

void utiny_map_set(void *mp, int32_t kind, const void *key, const void *val) {
    if (!mp) { utiny_rt_trap_nil_map_write(); }
    utiny_map_t *m = (utiny_map_t *)mp;
    (void)kind;
    uint8_t *enc = (uint8_t *)0;
    int64_t enc_len = 0;
    int64_t idx = 0;
    if (m->eq_fn) {
        int64_t existing = map_find_eq(m, key);
        if (existing >= 0) {
            memcpy(m->ents[existing].val, val, (size_t)m->vsize);
            return;
        }
        idx = m->count;
    } else {
        int nan = utiny_map_encode_key(m, key, &enc, &enc_len);
        if (nan) { m->nan_seq++; }
        int found = 0;
        idx = map_lower_bound(m, enc, enc_len, &found);
        if (found) {
            memcpy(m->ents[idx].val, val, (size_t)m->vsize);
            free(enc);
            return;
        }
    }
    if (m->count == m->cap) {
        int64_t ncap = m->cap ? m->cap * 2 : 8;
        utiny_map_ent_t *ne = (utiny_map_ent_t *)realloc(m->ents, (size_t)ncap * sizeof(utiny_map_ent_t));
        if (!ne) { utiny_go_trap("out of memory"); }
        m->ents = ne; m->cap = ncap;
    }
    if (idx < m->count) {
        memmove(&m->ents[idx + 1], &m->ents[idx], (size_t)(m->count - idx) * sizeof(utiny_map_ent_t));
    }
    m->ents[idx].enc = enc;
    m->ents[idx].enc_len = enc_len;
    m->ents[idx].raw_key = utiny_go_alloc(m->ksize);
    memcpy(m->ents[idx].raw_key, key, (size_t)m->ksize);
    m->ents[idx].val = utiny_go_alloc(m->vsize);
    memcpy(m->ents[idx].val, val, (size_t)m->vsize);
    m->count++;
}

void utiny_map_delete(void *mp, int32_t kind, const void *key) {
    if (!mp) { return; }
    utiny_map_t *m = (utiny_map_t *)mp;
    (void)kind;
    if (m->eq_fn) {
        int64_t idx = map_find_eq(m, key);
        if (idx >= 0) {
            if (m->ents[idx].enc) { free(m->ents[idx].enc); }
            free(m->ents[idx].raw_key);
            free(m->ents[idx].val);
            memmove(&m->ents[idx], &m->ents[idx + 1], (size_t)(m->count - idx - 1) * sizeof(utiny_map_ent_t));
            m->count--;
        }
        return;
    }
    uint8_t *enc; int64_t enc_len;
    int nan = utiny_map_encode_key(m, key, &enc, &enc_len);
    if (nan) { return; }
    int found = 0;
    int64_t idx = map_lower_bound(m, enc, enc_len, &found);
    if (found) {
        if (m->ents[idx].enc) { free(m->ents[idx].enc); }
        free(m->ents[idx].raw_key);
        free(m->ents[idx].val);
        memmove(&m->ents[idx], &m->ents[idx + 1], (size_t)(m->count - idx - 1) * sizeof(utiny_map_ent_t));
        m->count--;
    }
    free(enc);
}

int64_t utiny_map_len(void *mp) {
    if (!mp) { return 0; }
    return ((utiny_map_t *)mp)->count;
}

/* copies sorted raw keys/vals into caller-provided arrays; returns count */
int64_t utiny_map_entries(void *mp, void *keys_out, void *vals_out) {
    if (!mp) { return 0; }
    utiny_map_t *m = (utiny_map_t *)mp;
    for (int64_t i = 0; i < m->count; i++) {
        if (keys_out) {
            memcpy((uint8_t *)keys_out + i * m->ksize, m->ents[i].raw_key, (size_t)m->ksize);
        }
        if (vals_out) {
            memcpy((uint8_t *)vals_out + i * m->vsize, m->ents[i].val, (size_t)m->vsize);
        }
    }
    return m->count;
}

/* ==================== interface registry lookups ==================== */
/* registry: {i32 count, [K x {i32 iface, i32 concrete, ptr desc}]} */
void *utiny_iface_lookup(const void *registry, uint32_t dst_iface, uint32_t concrete) {
    if (!registry) { return (void *)0; }
    int32_t count;
    memcpy(&count, registry, 4);
    const uint8_t *row = (const uint8_t *)registry + 8;
    for (int32_t i = 0; i < count; i++) {
        int32_t iface, concrete_ty;
        memcpy(&iface, row, 4);
        memcpy(&concrete_ty, row + 4, 4);
        if ((uint32_t)iface == dst_iface && (uint32_t)concrete_ty == concrete) {
            void *desc;
            memcpy(&desc, row + 8, 8);
            return desc;
        }
        row += 16;
    }
    return (void *)0;
}

/* idesc table: {i32 count, [M x {i32 concrete, ptr desc}]} */
void *utiny_iface_idesc(const void *table, uint32_t concrete) {
    if (!table) { return (void *)0; }
    int32_t count;
    memcpy(&count, table, 4);
    const uint8_t *row = (const uint8_t *)table + 8;
    for (int32_t i = 0; i < count; i++) {
        int32_t c;
        memcpy(&c, row, 4);
        if ((uint32_t)c == concrete) {
            void *desc;
            memcpy(&desc, row + 8, 8);
            return desc;
        }
        row += 16;
    }
    return (void *)0;
}

/* ==================== deterministic cooperative goroutine scheduler ==================== */
/* Single-thread round-robin scheduler over native stacks (deterministic):
 * - goroutines yield at channel ops, select, spawn and loop back-edges;
 * - FIFO wake order per channel (wait_order);
 * - E-VM-DEADLOCK-style trap when no runnable goroutine remains. */

#define UTINY_STACK_SIZE (256u * 1024u)
#define UTINY_MAX_GOROS 4096

typedef struct utiny_defer {
    void (*fn)(void *);
    void *env;
    uint8_t has_env;
    struct utiny_defer *prev;
} utiny_defer_t;

typedef struct utiny_frame {
    void *jb;
    utiny_defer_t *defer_base;
    struct utiny_frame *prev;
} utiny_frame_t;

typedef struct utiny_cleanup {
    void (*fn)(void *);
    void *env;
    uint8_t has_env;
    int64_t scope_depth;
    struct utiny_cleanup *prev;
} utiny_cleanup_t;

typedef struct utiny_try {
    void *jb;
    uint32_t exc_ty;
    utiny_cleanup_t *cleanup_base;
    struct utiny_try *prev;
} utiny_try_t;

typedef struct utiny_goro utiny_goro_t;
struct utiny_goro {
    int state; /* 0=ready 1=blocked 2=done */
    uint64_t id;
    utiny_goro_t *next;      /* ready queue link */
    void *wait_chan;
    uint64_t wait_order;
    void *wait_val;          /* malloc'd elem-size slot for blocked send value */
    int wait_ok;
    int in_select;
    utiny_goro_t *next_wait; /* per-channel wait queue link */
    void (*entry)(void *);
    void *arg;
    uint64_t ctx[24];        /* x19..x28, fp, lr, sp, d8..d15 (arm64) | rbx,rbp,r12..r15,rsp,rip (x86_64) */
    void *stack_mem;
    /* defer / exception / cleanup chains (M3-c) */
    utiny_defer_t *defer_top;
    utiny_frame_t *frame_top;
    utiny_try_t *try_top;
    utiny_cleanup_t *cleanup_top;
    int64_t scope_depth;
    int in_panic_unwind;
    int panic_recovered;
    int in_cleanup_unwind;
    uint8_t panic_value[16]; /* Go `any` {hdr, payload} */
    uint32_t exc_ty;
    void *exc_value;
    int64_t exc_size;
    int exc_active;
};

static utiny_goro_t *utiny_goros[UTINY_MAX_GOROS];
static int utiny_goro_n = 0;
static utiny_goro_t *utiny_cur = (utiny_goro_t *)0;
static utiny_goro_t *utiny_ready_head = (utiny_goro_t *)0;
static utiny_goro_t *utiny_ready_tail = (utiny_goro_t *)0;
static uint64_t utiny_wait_seq = 1;

extern void utiny_ctx_switch(uint64_t *save, const uint64_t *load);

__asm__(
#if defined(__aarch64__)
/* Darwin prefixes C symbols with "_"; ELF (Linux) does not. The register
 * save/restore body is identical for both ABIs (AAPCS64 callee-saved). */
#if defined(__ELF__)
    ".text\n"
    ".globl utiny_ctx_switch\n"
    ".p2align 2\n"
    "utiny_ctx_switch:\n"
#else
    ".text\n"
    ".globl _utiny_ctx_switch\n"
    ".p2align 2\n"
    "_utiny_ctx_switch:\n"
#endif
    "    mov x9, sp\n"
    "    stp x19, x20, [x0, #0]\n"
    "    stp x21, x22, [x0, #16]\n"
    "    stp x23, x24, [x0, #32]\n"
    "    stp x25, x26, [x0, #48]\n"
    "    stp x27, x28, [x0, #64]\n"
    "    stp x29, x30, [x0, #80]\n"
    "    str x9, [x0, #96]\n"
    "    stp d8, d9, [x0, #104]\n"
    "    stp d10, d11, [x0, #120]\n"
    "    stp d12, d13, [x0, #136]\n"
    "    stp d14, d15, [x0, #152]\n"
    "    ldp x19, x20, [x1, #0]\n"
    "    ldp x21, x22, [x1, #16]\n"
    "    ldp x23, x24, [x1, #32]\n"
    "    ldp x25, x26, [x1, #48]\n"
    "    ldp x27, x28, [x1, #64]\n"
    "    ldp x29, x30, [x1, #80]\n"
    "    ldr x9, [x1, #96]\n"
    "    ldp d8, d9, [x1, #104]\n"
    "    ldp d10, d11, [x1, #120]\n"
    "    ldp d12, d13, [x1, #136]\n"
    "    ldp d14, d15, [x1, #152]\n"
    "    mov sp, x9\n"
    "    ret\n"
#if defined(__ELF__)
    ".pushsection .note.GNU-stack,\"\",@progbits\n"
    ".popsection\n"
#endif
#elif defined(__x86_64__)
    ".text\n"
    ".globl utiny_ctx_switch\n"
    ".p2align 4\n"
    "utiny_ctx_switch:\n"
    "    movq %rsp, 48(%rdi)\n"
    "    movq %rbx, 0(%rdi)\n"
    "    movq %rbp, 8(%rdi)\n"
    "    movq %r12, 16(%rdi)\n"
    "    movq %r13, 24(%rdi)\n"
    "    movq %r14, 32(%rdi)\n"
    "    movq %r15, 40(%rdi)\n"
    "    movq (%rsp), %rax\n"
    "    movq %rax, 56(%rdi)\n"
    "    movq 48(%rsi), %rsp\n"
    "    movq 0(%rsi), %rbx\n"
    "    movq 8(%rsi), %rbp\n"
    "    movq 16(%rsi), %r12\n"
    "    movq 24(%rsi), %r13\n"
    "    movq 32(%rsi), %r14\n"
    "    movq 40(%rsi), %r15\n"
    "    movq 56(%rsi), %rax\n"
    "    movq %rax, (%rsp)\n"
    "    ret\n"
#if defined(__ELF__)
    ".pushsection .note.GNU-stack,\"\",@progbits\n"
    ".popsection\n"
#endif
#else
#error "utiny_ctx_switch: unsupported architecture"
#endif
);

static void utiny_ready_push(utiny_goro_t *g) {
    g->state = 0;
    g->next = (utiny_goro_t *)0;
    if (utiny_ready_tail) { utiny_ready_tail->next = g; }
    else { utiny_ready_head = g; }
    utiny_ready_tail = g;
}

static utiny_goro_t *utiny_ready_pop(void) {
    utiny_goro_t *g = utiny_ready_head;
    if (g) {
        utiny_ready_head = g->next;
        if (!utiny_ready_head) { utiny_ready_tail = (utiny_goro_t *)0; }
        g->next = (utiny_goro_t *)0;
    }
    return g;
}

static void utiny_sched_ensure_main(void) {
    if (utiny_cur) { return; }
    utiny_goro_t *g = (utiny_goro_t *)utiny_go_alloc((int64_t)sizeof(utiny_goro_t));
    memset(g, 0, sizeof(*g));
    g->state = 0;
    g->id = 0;
    g->stack_mem = (void *)0;
    utiny_goros[utiny_goro_n++] = g;
    utiny_cur = g;
}

static int utiny_any_blocked(void) {
    for (int i = 0; i < utiny_goro_n; i++) {
        if (utiny_goros[i]->state == 1) { return 1; }
    }
    return 0;
}

static int utiny_any_alive_besides(utiny_goro_t *self) {
    for (int i = 0; i < utiny_goro_n; i++) {
        utiny_goro_t *g = utiny_goros[i];
        if (g != self && g->state != 2) { return 1; }
    }
    return 0;
}

void utiny_sched_yield(void) {
    utiny_sched_ensure_main();
    utiny_goro_t *self = utiny_cur;
    if (self->state == 0) { utiny_ready_push(self); }
    utiny_goro_t *next = utiny_ready_pop();
    if (!next) {
        if (utiny_any_blocked()) {
            utiny_go_trap("fatal error: all goroutines are asleep - deadlock! (E-TRAP-DEADLOCK)");
        }
        return; /* nothing else runnable: continue on the current stack */
    }
    utiny_cur = next;
    utiny_ctx_switch(self->ctx, next->ctx);
}

static void utiny_goro_trampoline(void) {
    utiny_goro_t *self = utiny_cur;
    self->entry(self->arg);
    self->state = 2; /* done */
    /* park forever: never returns here */
    for (;;) {
        utiny_sched_yield();
    }
}

void utiny_sched_spawn(void (*entry)(void *), void *arg) {
    utiny_sched_ensure_main();
    if (utiny_goro_n >= UTINY_MAX_GOROS) {
        utiny_go_trap("goroutine count reached max_goroutines (4096)");
    }
    utiny_goro_t *g = (utiny_goro_t *)utiny_go_alloc((int64_t)sizeof(utiny_goro_t));
    memset(g, 0, sizeof(*g));
    g->state = 0;
    g->id = (uint64_t)utiny_goro_n;
    g->entry = entry;
    g->arg = arg;
    g->stack_mem = utiny_go_alloc(UTINY_STACK_SIZE);
    uint64_t sp = ((uint64_t)g->stack_mem + UTINY_STACK_SIZE - 16) & ~15ULL;
    memset(g->ctx, 0, sizeof(g->ctx));
#if defined(__aarch64__)
    g->ctx[11] = (uint64_t)&utiny_goro_trampoline; /* lr (x30) */
    g->ctx[12] = sp;                               /* sp */
#else
    g->ctx[6] = sp;                /* rsp */
    g->ctx[7] = (uint64_t)&utiny_goro_trampoline; /* rip */
    /* x86_64 switch loads rip by writing it to the stack top */
    *(uint64_t *)sp = (uint64_t)&utiny_goro_trampoline;
#endif
    utiny_goros[utiny_goro_n++] = g;
    utiny_ready_push(g);
}

/* ==================== deterministic channels ==================== */
typedef struct utiny_chan {
    int64_t cap;
    int64_t count;
    int64_t esize;
    int closed;
    uint8_t *buffer;
    int64_t head; /* pop index */
    int64_t tail; /* push index */
    utiny_goro_t *send_q;
    utiny_goro_t *recv_q;
} utiny_chan_t;

static void utiny_select_notify(void *chan);

static void wait_push(utiny_goro_t **q, utiny_goro_t *g) {
    g->next_wait = (utiny_goro_t *)0;
    if (!*q) { *q = g; return; }
    utiny_goro_t *cur = *q;
    while (cur->next_wait) { cur = cur->next_wait; }
    cur->next_wait = g;
}

static utiny_goro_t *wait_pop(utiny_goro_t **q) {
    utiny_goro_t *g = *q;
    if (g) { *q = g->next_wait; g->next_wait = (utiny_goro_t *)0; }
    return g;
}

static void wait_remove(utiny_goro_t **q, utiny_goro_t *g) {
    utiny_goro_t **pp = q;
    while (*pp) {
        if (*pp == g) { *pp = g->next_wait; g->next_wait = (utiny_goro_t *)0; return; }
        pp = &(*pp)->next_wait;
    }
}

void *utiny_chan_make(int64_t cap, int64_t esize) {
    if (cap < 0) { utiny_go_trap("negative channel capacity (E-TRAP-CHAN-CAP)"); }
    utiny_chan_t *ch = (utiny_chan_t *)utiny_go_alloc((int64_t)sizeof(utiny_chan_t));
    ch->cap = cap;
    ch->count = 0;
    ch->esize = esize;
    ch->closed = 0;
    ch->buffer = utiny_go_alloc(cap > 0 ? cap * esize : 1);
    memset(ch->buffer, 0, (size_t)(cap > 0 ? cap * esize : 1));
    ch->head = 0;
    ch->tail = 0;
    ch->send_q = (utiny_goro_t *)0;
    ch->recv_q = (utiny_goro_t *)0;
    return ch;
}

static void goro_block(utiny_goro_t **wait_q, utiny_chan_t *ch) {
    utiny_goro_t *self = utiny_cur;
    self->state = 1;
    self->wait_chan = ch;
    self->wait_order = utiny_wait_seq++;
    wait_push(wait_q, self);
    /* a newly blocked peer changes select readiness on this channel */
    utiny_select_notify(ch);
    utiny_sched_yield();
}

void utiny_chan_send(void *chan, const void *val) {
    utiny_sched_ensure_main();
    utiny_chan_t *ch = (utiny_chan_t *)chan;
    if (ch->closed) { utiny_go_trap("send on closed channel (E-TRAP-SEND-CLOSED-CHAN)"); }
    if (ch->cap == 0) {
        /* unbuffered: direct rendezvous with the first blocked receiver */
        utiny_goro_t *r = ch->recv_q;
        if (r) {
            wait_pop(&ch->recv_q);
            memcpy(r->wait_val, val, (size_t)ch->esize);
            r->wait_ok = 1;
            utiny_ready_push(r);
            utiny_select_notify(chan);
            return;
        }
        /* block until a receiver arrives */
        utiny_goro_t *self = utiny_cur;
        self->wait_val = utiny_go_alloc(ch->esize);
        memcpy(self->wait_val, val, (size_t)ch->esize);
        goro_block(&ch->send_q, ch);
        if (ch->closed) { utiny_go_trap("send on closed channel (E-TRAP-SEND-CLOSED-CHAN)"); }
        free(self->wait_val);
        self->wait_val = (void *)0;
        return;
    }
    if (ch->count < ch->cap) {
        memcpy(ch->buffer + ch->tail * ch->esize, val, (size_t)ch->esize);
        ch->tail = (ch->tail + 1) % ch->cap;
        ch->count++;
        utiny_goro_t *r = wait_pop(&ch->recv_q);
        if (r) { utiny_ready_push(r); }
        utiny_select_notify(chan);
        return;
    }
    /* full: block; a later receiver pops one and enqueues ours */
    utiny_goro_t *self = utiny_cur;
    self->wait_val = utiny_go_alloc(ch->esize);
    memcpy(self->wait_val, val, (size_t)ch->esize);
    goro_block(&ch->send_q, ch);
    if (ch->closed) { utiny_go_trap("send on closed channel (E-TRAP-SEND-CLOSED-CHAN)"); }
    free(self->wait_val);
    self->wait_val = (void *)0;
}

void utiny_chan_recv(void *chan, void *out, int8_t *ok_out) {
    utiny_sched_ensure_main();
    utiny_chan_t *ch = (utiny_chan_t *)chan;
    utiny_goro_t *self = utiny_cur;
    for (;;) {
        if (ch->count > 0) {
            memcpy(out, ch->buffer + ch->head * ch->esize, (size_t)ch->esize);
            ch->head = (ch->head + 1) % ch->cap;
            ch->count--;
            *ok_out = 1;
            utiny_goro_t *s = wait_pop(&ch->send_q);
            if (s) {
                memcpy(ch->buffer + ch->tail * ch->esize, s->wait_val, (size_t)ch->esize);
                ch->tail = (ch->tail + 1) % ch->cap;
                ch->count++;
                utiny_ready_push(s);
            }
            utiny_select_notify(chan);
            return;
        }
        if (ch->cap == 0 && ch->send_q != (utiny_goro_t *)0) {
            utiny_goro_t *s = ch->send_q;
            wait_pop(&ch->send_q);
            memcpy(out, s->wait_val, (size_t)ch->esize);
            *ok_out = 1;
            utiny_ready_push(s);
            utiny_select_notify(chan);
            return;
        }
        if (ch->closed) {
            memset(out, 0, (size_t)ch->esize);
            *ok_out = 0;
            return;
        }
        /* block until a sender arrives or the channel closes, then re-check */
        self->wait_val = out;
        self->wait_ok = 0;
        goro_block(&ch->recv_q, ch);
        if (self->wait_ok) {
            /* direct rendezvous delivery (unbuffered send): value already in `out` */
            *ok_out = 1;
            return;
        }
        /* otherwise: woken by a buffered send or by close — loop and re-check */
    }
}

void utiny_chan_close(void *chan) {
    utiny_sched_ensure_main();
    utiny_chan_t *ch = (utiny_chan_t *)chan;
    if (ch->closed) { utiny_go_trap("close of closed channel (E-TRAP-CLOSE-CLOSED-CHAN)"); }
    ch->closed = 1;
    utiny_goro_t *s;
    while ((s = wait_pop(&ch->send_q)) != (utiny_goro_t *)0) {
        utiny_ready_push(s);
    }
    utiny_goro_t *r;
    while ((r = wait_pop(&ch->recv_q)) != (utiny_goro_t *)0) {
        memset(r->wait_val, 0, (size_t)ch->esize);
        r->wait_ok = 0;
        utiny_ready_push(r);
    }
    utiny_select_notify(chan);
}

int64_t utiny_chan_len(void *chan) {
    if (!chan) { return 0; }
    return ((utiny_chan_t *)chan)->count;
}

int64_t utiny_chan_cap(void *chan) {
    if (!chan) { return 0; }
    return ((utiny_chan_t *)chan)->cap;
}

/* non-blocking select probes (VM SelectAt ready-case semantics) */
int utiny_chan_send_ready(void *chan) {
    utiny_chan_t *ch = (utiny_chan_t *)chan;
    if (!ch) { return 0; }
    return ch->closed || ch->count < ch->cap || ch->recv_q != (utiny_goro_t *)0;
}
int utiny_chan_recv_ready(void *chan) {
    utiny_chan_t *ch = (utiny_chan_t *)chan;
    if (!ch) { return 0; }
    return ch->count > 0 || ch->closed || ch->send_q != (utiny_goro_t *)0;
}

/* blocking-select registry: the parked goroutine registers every case here;
 * any channel operation on a registered channel wakes the parked goroutine. */
#define UTINY_MAX_SELECT_REGS 256
typedef struct {
    utiny_goro_t *goro;
    void *chan;
    int is_send;
    void *send_val;
    int64_t esize;
    int consumed;
} utiny_select_reg_t;

static utiny_select_reg_t utiny_select_regs[UTINY_MAX_SELECT_REGS];
static int utiny_select_reg_n = 0;

void utiny_select_wait_register(void *chan, int is_send_case, void *val, int64_t esize) {
    utiny_sched_ensure_main();
    if (utiny_select_reg_n >= UTINY_MAX_SELECT_REGS) {
        utiny_go_trap("select case budget exceeded");
    }
    utiny_select_reg_t *r = &utiny_select_regs[utiny_select_reg_n++];
    r->goro = utiny_cur;
    r->chan = chan;
    r->is_send = is_send_case;
    r->esize = esize;
    r->consumed = 0;
    if (is_send_case) {
        r->send_val = utiny_go_alloc(esize);
        memcpy(r->send_val, val, (size_t)esize);
    } else {
        r->send_val = (void *)0;
    }
}

/* called after every channel send/recv/close: wake parked selects on this chan */
static void utiny_select_notify(void *chan) {
    for (int i = 0; i < utiny_select_reg_n; i++) {
        utiny_select_reg_t *r = &utiny_select_regs[i];
        if (!r->consumed && r->chan == chan && r->goro->state == 1) {
            r->consumed = 1;
            r->goro->state = 0;
            utiny_ready_push(r->goro);
        }
    }
}

/* park the current goroutine until any registered channel operation wakes it */
void utiny_select_wait_park(void) {
    utiny_goro_t *self = utiny_cur;
    self->state = 1;
    utiny_sched_yield();
}

/* drop all registrations of the current goroutine (post-wake cleanup) */
void utiny_select_wait_cleanup(void) {
    utiny_goro_t *self = utiny_cur;
    int out = 0;
    for (int i = 0; i < utiny_select_reg_n; i++) {
        utiny_select_reg_t *r = &utiny_select_regs[i];
        if (r->goro != self) {
            utiny_select_regs[out++] = *r;
        } else if (r->send_val) {
            free(r->send_val);
        }
    }
    utiny_select_reg_n = out;
}

/* ==================== defer / panic / recover (M3-c) ==================== */
#include <setjmp.h>

static void utiny_defer_call(utiny_defer_t *d) {
    if (d->has_env) { d->fn(d->env); }
    else { ((void (*)(void))d->fn)(); }
}

void utiny_defer_push(void (*fn)(void *), void *env) {
    utiny_sched_ensure_main();
    utiny_goro_t *g = utiny_cur;
    utiny_defer_t *d = (utiny_defer_t *)utiny_go_alloc((int64_t)sizeof(utiny_defer_t));
    d->fn = fn;
    d->env = env;
    d->has_env = 1;
    d->prev = g->defer_top;
    g->defer_top = d;
}

void utiny_defer_push_plain(void (*fn)(void)) {
    utiny_sched_ensure_main();
    utiny_goro_t *g = utiny_cur;
    utiny_defer_t *d = (utiny_defer_t *)utiny_go_alloc((int64_t)sizeof(utiny_defer_t));
    d->fn = (void (*)(void *))fn;
    d->env = (void *)0;
    d->has_env = 0;
    d->prev = g->defer_top;
    g->defer_top = d;
}

void utiny_defer_run(void) {
    utiny_sched_ensure_main();
    utiny_goro_t *g = utiny_cur;
    utiny_frame_t *f = g->frame_top;
    utiny_defer_t *base = f ? f->defer_base : (utiny_defer_t *)0;
    while (g->defer_top != base) {
        utiny_defer_t *d = g->defer_top;
        g->defer_top = d->prev;
        utiny_defer_call(d);
        free(d);
    }
}

void *utiny_frame_push(void *jb) {
    utiny_sched_ensure_main();
    utiny_goro_t *g = utiny_cur;
    utiny_frame_t *f = (utiny_frame_t *)utiny_go_alloc((int64_t)sizeof(utiny_frame_t));
    f->jb = jb;
    f->defer_base = g->defer_top;
    f->prev = g->frame_top;
    g->frame_top = f;
    return f;
}

void utiny_frame_pop(void) {
    utiny_goro_t *g = utiny_cur;
    if (g->frame_top) {
        utiny_frame_t *f = g->frame_top;
        g->frame_top = f->prev;
        free(f);
    }
}

static void utiny_panic_print_value(utiny_goro_t *g) {
    (void)g;
    fputs("utiny runtime trap: panic: unrecovered panic (E-TRAP-PANIC)\n", stderr);
}

void utiny_panic(const void *any16) {
    utiny_sched_ensure_main();
    utiny_goro_t *g = utiny_cur;
    memcpy(g->panic_value, any16, 16);
    g->in_panic_unwind = 1;
    g->panic_recovered = 0;
    utiny_frame_t *f = g->frame_top;
    while (f) {
        /* run ALL of this frame's defers in LIFO order first (remaining defers
         * still execute even after a successful recover) */
        while (g->defer_top != f->defer_base) {
            utiny_defer_t *d = g->defer_top;
            g->defer_top = d->prev;
            utiny_defer_call(d);
            free(d);
        }
        if (g->panic_recovered) {
            g->in_panic_unwind = 0;
            /* resume at the frame's recover_block via its landing pad */
            longjmp(f->jb, 1);
        }
        /* defers complete without recover: propagate to the caller frame */
        g->frame_top = f->prev;
        free(f);
        f = g->frame_top;
    }
    g->in_panic_unwind = 0;
    utiny_panic_print_value(g);
    exit(1);
}

/* Go recover(): returns 1 and writes the recovered `any` value when called
 * during a panic unwind; otherwise returns 0 and zeroes the output. */
int8_t utiny_recover(uint8_t *out16) {
    utiny_sched_ensure_main();
    utiny_goro_t *g = utiny_cur;
    if (g->in_panic_unwind) {
        memcpy(out16, g->panic_value, 16);
        g->panic_recovered = 1;
        g->in_panic_unwind = 0;
        return 1;
    }
    memset(out16, 0, 16);
    return 0;
}

/* ==================== structured exceptions (M3-c) ==================== */

void *utiny_try_push(void *jb, uint32_t exc_ty) {
    utiny_sched_ensure_main();
    utiny_goro_t *g = utiny_cur;
    utiny_try_t *t = (utiny_try_t *)utiny_go_alloc((int64_t)sizeof(utiny_try_t));
    t->jb = jb;
    t->exc_ty = exc_ty;
    t->cleanup_base = g->cleanup_top;
    t->prev = g->try_top;
    g->try_top = t;
    return t;
}

void utiny_try_pop(void) {
    utiny_goro_t *g = utiny_cur;
    if (g->try_top) {
        utiny_try_t *t = g->try_top;
        g->try_top = t->prev;
        free(t);
    }
}

static void utiny_cleanup_call(utiny_cleanup_t *c) {
    if (c->has_env) { c->fn(c->env); }
    else { ((void (*)(void))c->fn)(); }
}

static void utiny_run_cleanups_to(utiny_goro_t *g, utiny_cleanup_t *base) {
    while (g->cleanup_top != base) {
        utiny_cleanup_t *c = g->cleanup_top;
        g->cleanup_top = c->prev;
        g->in_cleanup_unwind = 1;
        utiny_cleanup_call(c);
        g->in_cleanup_unwind = 0;
        free(c);
    }
}

void utiny_throw(uint32_t ty, const void *val, int64_t size) {
    utiny_sched_ensure_main();
    utiny_goro_t *g = utiny_cur;
    if (g->in_cleanup_unwind) {
        utiny_go_trap("exception thrown during cleanup unwind: std::terminate (E-TRAP-DOUBLE-THROW)");
    }
    if (g->exc_value) { free(g->exc_value); }
    g->exc_ty = ty;
    g->exc_size = size;
    g->exc_value = utiny_go_alloc(size > 0 ? size : 1);
    if (size > 0) { memcpy(g->exc_value, val, (size_t)size); }
    g->exc_active = 1;
    utiny_try_t *t = g->try_top;
    while (t) {
        if (t->exc_ty == ty) {
            /* matching handler: run cleanups above the handler's scope, then land */
            void *jb = t->jb;
            utiny_run_cleanups_to(g, t->cleanup_base);
            g->try_top = t->prev;
            free(t);
            longjmp(jb, 1);
        }
        g->try_top = t->prev;
        free(t);
        t = g->try_top;
    }
    /* uncaught exception: unwind remaining RAII cleanups before trapping */
    utiny_run_cleanups_to(g, (utiny_cleanup_t *)0);
    utiny_go_trap("uncaught exception: no matching handler (E-TRAP-UNCAUGHT-EXCEPTION)");
}

void utiny_catch_value(void *out, uint32_t ty) {
    utiny_sched_ensure_main();
    utiny_goro_t *g = utiny_cur;
    if (!g->exc_active || g->exc_ty != ty) {
        utiny_go_trap("catch value type mismatch (E-TRAP-EXCEPTION-TYPE)");
    }
    memcpy(out, g->exc_value, (size_t)g->exc_size);
}

void utiny_rethrow(void) {
    utiny_sched_ensure_main();
    utiny_goro_t *g = utiny_cur;
    if (!g->exc_active) {
        utiny_go_trap("rethrow with no active exception");
    }
    uint32_t ty = g->exc_ty;
    void *val = g->exc_value;
    int64_t size = g->exc_size;
    g->exc_value = (void *)0;
    utiny_throw(ty, val, size);
}

void utiny_clear_exception(void) {
    utiny_sched_ensure_main();
    utiny_goro_t *g = utiny_cur;
    if (g->exc_value) {
        free(g->exc_value);
        g->exc_value = (void *)0;
    }
    g->exc_active = 0;
}

void utiny_cleanup_push(void (*fn)(void *), void *env) {
    utiny_sched_ensure_main();
    utiny_goro_t *g = utiny_cur;
    utiny_cleanup_t *c = (utiny_cleanup_t *)utiny_go_alloc((int64_t)sizeof(utiny_cleanup_t));
    c->fn = fn;
    c->env = env;
    c->has_env = 1;
    c->scope_depth = g->scope_depth;
    c->prev = g->cleanup_top;
    g->cleanup_top = c;
}

void utiny_cleanup_push_plain(void (*fn)(void)) {
    utiny_sched_ensure_main();
    utiny_goro_t *g = utiny_cur;
    utiny_cleanup_t *c = (utiny_cleanup_t *)utiny_go_alloc((int64_t)sizeof(utiny_cleanup_t));
    c->fn = (void (*)(void *))fn;
    c->env = (void *)0;
    c->has_env = 0;
    c->scope_depth = g->scope_depth;
    c->prev = g->cleanup_top;
    g->cleanup_top = c;
}

void utiny_scope_enter(void) {
    utiny_sched_ensure_main();
    utiny_cur->scope_depth++;
}

void utiny_scope_exit(void) {
    utiny_goro_t *g = utiny_cur;
    int64_t d = g->scope_depth;
    while (g->cleanup_top && g->cleanup_top->scope_depth >= d) {
        utiny_cleanup_t *c = g->cleanup_top;
        g->cleanup_top = c->prev;
        utiny_cleanup_call(c);
        free(c);
    }
    if (d > 0) { g->scope_depth--; }
}

/* RAII frame markers: drain ALL remaining cleanups of a frame before returning. */
void *utiny_cleanup_frame_enter(void) {
    utiny_sched_ensure_main();
    return utiny_cur->cleanup_top;
}

void utiny_cleanup_frame_exit(void *marker) {
    utiny_goro_t *g = utiny_cur;
    while (g->cleanup_top != marker) {
        utiny_cleanup_t *c = g->cleanup_top;
        g->cleanup_top = c->prev;
        utiny_cleanup_call(c);
        free(c);
    }
}
