//! Runtime prelude of the emitted translation unit (`c11-emit`).
//!
//! Helpers are emitted only when the lowered module needs them ("the runtime
//! helpers you need and only those"). Every helper is `static`, so a program
//! that keeps one of them unused still links. The trap wording mirrors
//! `runtime.rs`; kind texts must never contain parentheses because the
//! differential test extracts the code between the last `(` and `)`.

use utiny_lir::LirAsmOperand;

/// Which runtime helpers the emitted file must carry.
#[derive(Debug, Default, Clone, Copy)]
pub struct Needs {
    pub is_trap: bool,
    pub has_canon32: bool,
    pub has_canon64: bool,
    pub has_f32_bits: bool,
    pub has_f64_bits: bool,
    pub has_heap_shims: bool,
    pub has_dyn_alloca: bool,
    /// The module is emitted on the freestanding lane (r19-c3): only clang's
    /// freestanding headers, libc-free trap and explicit external prototypes.
    pub freestanding: bool,
}

impl Needs {
    /// Marks `utiny_trap` needed when `safety` is on and at least one asm
    /// operand is rendered as a memory dereference (the emitter checks its
    /// register against NULL before the statement).
    pub fn note_asm_checks(&mut self, operands: &[LirAsmOperand], safety: bool) {
        self.is_trap |= safety && operands.iter().any(|op| op.is_deref_operand());
    }
}

const TRAP_C: &str = r#"static _Noreturn void utiny_trap(const char *kind, const char *code) {
    (void)fprintf(stderr, "utiny runtime trap: %s (%s)\n", kind, code);
    exit(1);
}
"#;

/// Freestanding trap: no stdio, no `exit`, just the compiler's trap builtin.
const FREESTANDING_TRAP_C: &str = r#"static _Noreturn void utiny_trap(const char *kind, const char *code) {
    (void)kind;
    (void)code;
    __builtin_trap();
}
"#;

const CANON_F32_C: &str = r#"static float utiny_canon_f32(float v) {
    if (v == v) { return v; }
    const uint32_t bits = 0x7fc00000u;
    float r;
    memcpy(&r, &bits, sizeof r);
    return r;
}
"#;

const CANON_F64_C: &str = r#"static double utiny_canon_f64(double v) {
    if (v == v) { return v; }
    const uint64_t bits = 0x7ff8000000000000ULL;
    double r;
    memcpy(&r, &bits, sizeof r);
    return r;
}
"#;

const F32_BITS_C: &str = r#"static float utiny_f32_bits(uint32_t bits) {
    float r;
    memcpy(&r, &bits, sizeof r);
    return r;
}
"#;

const F64_BITS_C: &str = r#"static double utiny_f64_bits(uint64_t bits) {
    double r;
    memcpy(&r, &bits, sizeof r);
    return r;
}
"#;

/// Heap shims: the VM zero-fills `malloc` and the growth of `realloc`, and its
/// `free` ignores null. The size list exists so the growth of a `realloc` can
/// be zeroed without asking the host allocator for the old size.
const HEAP_SHIMS_C: &str = r#"struct utiny_heap_rec { void *ptr; size_t size; struct utiny_heap_rec *next; };
static struct utiny_heap_rec *utiny_heap_head = NULL;

static void utiny_trap_oom(void) {
    utiny_trap("out of memory", "E-VM-MEMORY-BUDGET");
}

static void utiny_heap_add(void *p, size_t n) {
    struct utiny_heap_rec *rec = (struct utiny_heap_rec *)malloc(sizeof *rec);
    if (rec == NULL) { utiny_trap_oom(); }
    rec->ptr = p;
    rec->size = n;
    rec->next = utiny_heap_head;
    utiny_heap_head = rec;
}

static size_t utiny_heap_size_of(void *p) {
    struct utiny_heap_rec *rec;
    for (rec = utiny_heap_head; rec != NULL; rec = rec->next) {
        if (rec->ptr == p) { return rec->size; }
    }
    return 0;
}

static void utiny_heap_drop(void *p) {
    struct utiny_heap_rec **link = &utiny_heap_head;
    while (*link != NULL) {
        if ((*link)->ptr == p) {
            struct utiny_heap_rec *dead = *link;
            *link = dead->next;
            free(dead);
            return;
        }
        link = &(*link)->next;
    }
}

static void *utiny_rt_malloc(int64_t n) {
    if (n <= 0) { n = 1; }
    void *p = calloc(1, (size_t)n);
    if (p == NULL) { utiny_trap_oom(); }
    utiny_heap_add(p, (size_t)n);
    return p;
}

static void *utiny_rt_calloc(int64_t a, int64_t b) {
    uint64_t total = (uint64_t)a * (uint64_t)b;
    if (total == 0) { total = 1; }
    void *p = calloc(1, (size_t)total);
    if (p == NULL) { utiny_trap_oom(); }
    utiny_heap_add(p, (size_t)total);
    return p;
}

static void *utiny_rt_realloc(void *old, int64_t n) {
    if (n <= 0) { n = 1; }
    size_t old_size = utiny_heap_size_of(old);
    void *p = calloc(1, (size_t)n);
    if (p == NULL) { utiny_trap_oom(); }
    size_t copy = old_size < (size_t)n ? old_size : (size_t)n;
    if (copy > 0) { memcpy(p, old, copy); }
    utiny_heap_drop(old);
    free(old);
    utiny_heap_add(p, (size_t)n);
    return p;
}

static void utiny_rt_free(void *p) {
    if (p == NULL) { return; }
    utiny_heap_drop(p);
    free(p);
}
"#;

/// Dynamic (runtime-sized) allocas: one zero-filled `calloc` block per
/// instruction execution, tracked per function invocation and released at
/// every return, mirroring the lifetime of a VM frame slot.
const DYN_ALLOCA_C: &str = r#"struct utiny_alloca_rec { void *ptr; struct utiny_alloca_rec *next; };

static void *utiny_dyn_alloca(int64_t count, uint64_t elem, struct utiny_alloca_rec **head) {
    int64_t c = count > 0 ? count : 1;
    uint64_t total = elem * (uint64_t)c;
    void *p = calloc(1, (size_t)total);
    if (p == NULL) { utiny_trap("out of memory", "E-VM-MEMORY-BUDGET"); }
    struct utiny_alloca_rec *rec = (struct utiny_alloca_rec *)malloc(sizeof *rec);
    if (rec == NULL) { utiny_trap("out of memory", "E-VM-MEMORY-BUDGET"); }
    rec->ptr = p;
    rec->next = *head;
    *head = rec;
    return p;
}

static void utiny_dyn_release(struct utiny_alloca_rec **head) {
    while (*head != NULL) {
        struct utiny_alloca_rec *rec = *head;
        *head = rec->next;
        free(rec->ptr);
        free(rec);
    }
}
"#;

/// Emits the C source of every helper the module needs, in dependency order.
pub fn write_prelude(w: &mut crate::c11::emit::writer::Writer, needs: &Needs, freestanding: bool) {
    if needs.is_trap {
        w.raw(if freestanding {
            FREESTANDING_TRAP_C
        } else {
            TRAP_C
        });
    }
    if needs.has_canon32 {
        w.raw(CANON_F32_C);
    }
    if needs.has_canon64 {
        w.raw(CANON_F64_C);
    }
    if needs.has_f32_bits {
        w.raw(F32_BITS_C);
    }
    if needs.has_f64_bits {
        w.raw(F64_BITS_C);
    }
    // The heap / dynamic-alloca shims are hosted-runtime helpers; the
    // freestanding pre-scan refuses any module that needs them.
    if !freestanding && needs.has_heap_shims {
        w.raw(HEAP_SHIMS_C);
    }
    if !freestanding && needs.has_dyn_alloca {
        w.raw(DYN_ALLOCA_C);
    }
}
