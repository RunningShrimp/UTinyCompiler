//! Modular on-demand native static runtime (`SPEC-NATIVE-001` AC-NATIVE-05).
//!
//! Phase 1 M2 delivers the `Core` component: an embedded, deterministic C11
//! source compiled lazily by the host `clang` into `<cache-dir>/v4/rt/` and
//! linked strictly on demand. Pure scalar C programs with `--safety-checks off`
//! link **zero** utiny runtime archives.

use std::collections::BTreeSet;

use sha2::{Digest, Sha256};
use utiny_ir::v2::inst::{CastMode, InstructionV2, StdlibBuiltinOp};
use utiny_ir::v2::{IntOp, ProgramIrV2};

/// Modular runtime components linked strictly on demand.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum RuntimeComponent {
    /// No runtime at all (pure C11/C23 straight-line code with `--safety-checks off`).
    None,
    /// Core traps, bounds checks, string/format/parse/utf8 helpers and unified abort reporting.
    Core,
    /// Go slices, strings, maps, interfaces, channels, cooperative goroutines and defer/panic (Phase 1 M3).
    Go,
    /// ADR-017 0.7 polyglot extensions (Rc / RefCell / exceptions / DynValue / DetBigInt) (Phase 1 M3).
    Poly,
}

impl RuntimeComponent {
    pub fn archive_name(self) -> &'static str {
        match self {
            Self::None => "libutiny_rt_none.a",
            Self::Core => "libutiny_rt_core.a",
            Self::Go => "libutiny_rt_go.a",
            Self::Poly => "libutiny_rt_poly.a",
        }
    }

    /// Embedded C11 source for the component (`None`/`Go`/`Poly` are not yet available).
    pub fn c_source(self) -> Option<&'static str> {
        match self {
            Self::Core => Some(RT_CORE_C_SOURCE),
            Self::Go => Some(RT_GO_C_SOURCE),
            Self::Poly => Some(RT_POLY_C_SOURCE),
            _ => None,
        }
    }
}

/// Scans a whole verified program and determines which runtime components must be linked.
pub fn required_components(
    program: &ProgramIrV2,
    safety_checks: bool,
) -> BTreeSet<RuntimeComponent> {
    let mut comps = BTreeSet::new();
    for f in &program.functions {
        for b in &f.blocks {
            for inst in &b.instructions {
                match inst {
                    // String & UTF-8 helpers live in rt_core
                    InstructionV2::StringConcatAt { .. } | InstructionV2::StringSliceAt { .. } => {
                        comps.insert(RuntimeComponent::Core);
                    }
                    // String comparisons use rt_core helpers
                    InstructionV2::CompareAt { ty, .. }
                        if matches!(
                            program.type_table.get(program.type_table.unwrap_named(*ty)),
                            Some(utiny_ir::v2::TypeKind::String)
                        ) =>
                    {
                        comps.insert(RuntimeComponent::Core);
                    }
                    InstructionV2::BuiltinAt {
                        op:
                            StdlibBuiltinOp::FormatI64
                            | StdlibBuiltinOp::FormatU64
                            | StdlibBuiltinOp::FormatF64
                            | StdlibBuiltinOp::FormatF64Prec
                            | StdlibBuiltinOp::ParseI64
                            | StdlibBuiltinOp::ParseF64
                            | StdlibBuiltinOp::Utf8CharLen
                            | StdlibBuiltinOp::Utf8DecodeChar
                            | StdlibBuiltinOp::Utf8EncodeChar,
                        ..
                    } => {
                        comps.insert(RuntimeComponent::Core);
                    }
                    // Go runtime: deterministic ordered maps, interfaces, channels & scheduler
                    InstructionV2::MapMake { .. }
                    | InstructionV2::MapGetAt { .. }
                    | InstructionV2::MapSetAt { .. }
                    | InstructionV2::MapDeleteAt { .. }
                    | InstructionV2::MapLen(_)
                    | InstructionV2::MapEntriesAt { .. }
                    | InstructionV2::MakeInterface { .. }
                    | InstructionV2::WidenInterface { .. }
                    | InstructionV2::CallInterfaceAt { .. }
                    | InstructionV2::TypeAssertAt { .. }
                    | InstructionV2::InterfaceTypeId(_)
                    | InstructionV2::ChanMakeAt { .. }
                    | InstructionV2::ChanSendAt { .. }
                    | InstructionV2::ChanRecvAt { .. }
                    | InstructionV2::ChanCloseAt { .. }
                    | InstructionV2::ChanLen(_)
                    | InstructionV2::ChanCap(_)
                    | InstructionV2::SpawnGoroutineDirect { .. }
                    | InstructionV2::SpawnGoroutineIndirect { .. }
                    | InstructionV2::SelectAt { .. } => {
                        comps.insert(RuntimeComponent::Go);
                        // channel nil-guards and nil-iface traps live in rt_core
                        if safety_checks {
                            comps.insert(RuntimeComponent::Core);
                        }
                    }
                    // defer / panic / structured exceptions / cleanups (rt_go unwind machinery)
                    InstructionV2::DeferPush { .. }
                    | InstructionV2::DeferRun { .. }
                    | InstructionV2::PanicAt { .. }
                    | InstructionV2::Recover { .. }
                    | InstructionV2::TryPush { .. }
                    | InstructionV2::TryPop
                    | InstructionV2::ThrowAt { .. }
                    | InstructionV2::CatchValue { .. }
                    | InstructionV2::RethrowAt { .. }
                    | InstructionV2::ClearException
                    | InstructionV2::CleanupPush { .. } => {
                        comps.insert(RuntimeComponent::Go);
                        if safety_checks {
                            comps.insert(RuntimeComponent::Core);
                        }
                    }
                    // ScopeExit runs registered cleanups (rt_go machinery)
                    InstructionV2::ScopeEnter | InstructionV2::ScopeExit => {
                        comps.insert(RuntimeComponent::Go);
                    }
                    // Rc / RefCell (rt_poly)
                    InstructionV2::RcNewAt { .. }
                    | InstructionV2::RcClone { .. }
                    | InstructionV2::RcDropAt { .. }
                    | InstructionV2::RcDerefAt { .. }
                    | InstructionV2::RcAsPtrAt { .. }
                    | InstructionV2::RcStrongCount { .. }
                    | InstructionV2::RefCellNewAt { .. }
                    | InstructionV2::RefCellBorrowAt { .. }
                    | InstructionV2::RefCellReleaseAt { .. } => {
                        comps.insert(RuntimeComponent::Poly);
                        if safety_checks {
                            comps.insert(RuntimeComponent::Core);
                        }
                    }
                    // TaggedEnum runtime tag checks live in rt_core
                    InstructionV2::TaggedEnumPayloadAt { .. } if safety_checks => {
                        comps.insert(RuntimeComponent::Core);
                    }
                    // TaggedEnum make/tag are pure compute; no runtime needed
                    InstructionV2::MakeTaggedEnum { .. } | InstructionV2::TaggedEnumTag { .. } => {}
                    // Trap-capable instructions require rt_core when safety checks are enabled
                    InstructionV2::IntOpAt { op, overflow, .. } if safety_checks => {
                        if matches!(
                            (op, overflow),
                            (IntOp::Div, _) | (IntOp::Rem, _) | (IntOp::Shl, _) | (IntOp::Shr, _)
                        ) || matches!(overflow, utiny_ir::v2::OverflowMode::Checked)
                        {
                            comps.insert(RuntimeComponent::Core);
                        }
                    }
                    InstructionV2::CastAt { mode, .. } => {
                        if matches!(
                            mode,
                            CastMode::RunesToString
                                | CastMode::StringToRunes
                                | CastMode::RuneToString
                        ) || (safety_checks && matches!(mode, CastMode::FloatToIntC11))
                        {
                            comps.insert(RuntimeComponent::Core);
                        }
                    }
                    InstructionV2::IndexArrayAt { .. }
                    | InstructionV2::SetArrayElemAt { .. }
                    | InstructionV2::SliceGetAt { .. }
                    | InstructionV2::SliceSetAt { .. }
                    | InstructionV2::SliceSubAt { .. }
                    | InstructionV2::StringIndexAt { .. }
                        if safety_checks =>
                    {
                        comps.insert(RuntimeComponent::Core);
                    }
                    InstructionV2::LoadPtrAt { .. } | InstructionV2::StorePtrAt { .. }
                        if safety_checks =>
                    {
                        comps.insert(RuntimeComponent::Core);
                    }
                    _ => {}
                }
            }
        }
    }
    comps
}

/// Computes the deterministic cache key for a lazily compiled runtime archive.
/// Binds `(component, runtime_src_digest, cc_fingerprint, target_triple, opt_level, safety)`.
pub fn runtime_cache_key(
    component: RuntimeComponent,
    cc_fingerprint: &str,
    target_triple: &str,
    opt_level: u8,
    safety_checks: bool,
) -> String {
    let src_digest = component
        .c_source()
        .map(|src| format!("{:x}", Sha256::digest(src.as_bytes())))
        .unwrap_or_default();
    let material = format!(
        "utiny.rt.v3|{}|{}|{}|{}|O{}|safety={}",
        component.archive_name(),
        src_digest,
        cc_fingerprint,
        target_triple,
        opt_level,
        safety_checks
    );
    let digest = Sha256::digest(material.as_bytes());
    format!("{:x}", digest)
}

/// Embedded deterministic C11 source of `libutiny_rt_core`.
///
/// All helpers are pure-compute (no host clock / no randomness / no env reads);
/// trap handlers print a deterministic marker to stderr and `exit(1)`, matching
/// the deterministic `E-VM-*` fault contract of `utiny-vm64-v2`.
pub const RT_CORE_C_SOURCE: &str = r#"/* libutiny_rt_core — deterministic native runtime for UTinyCompiler (SPEC-NATIVE-001) */
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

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

void utiny_rt_trap_div0(void) { utiny_trap_impl("integer division by zero"); }
void utiny_rt_trap_overflow(void) { utiny_trap_impl("arithmetic overflow"); }
void utiny_rt_trap_bounds(void) { utiny_trap_impl("index out of bounds"); }
void utiny_rt_trap_null(void) { utiny_trap_impl("null pointer dereference"); }
void utiny_rt_trap_shift(void) { utiny_trap_impl("invalid shift amount"); }
void utiny_rt_trap_cast(void) { utiny_trap_impl("invalid float-to-int conversion"); }
void utiny_rt_trap_slice(void) { utiny_trap_impl("invalid slice range"); }
void utiny_rt_trap_enum_tag(void) { utiny_trap_impl("tagged enum variant mismatch (E-VM-ENUM-TAG)"); }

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
"#;

/// Embedded deterministic C11 source of `libutiny_rt_go` (maps, interfaces;
/// channels/scheduler/defer land in the same component).
pub const RT_GO_C_SOURCE: &str = r#"/* libutiny_rt_go — deterministic Go runtime for UTinyCompiler (SPEC-NATIVE-001 M3) */
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static void utiny_go_trap(const char *kind) {
    fputs("utiny runtime trap: ", stderr);
    fputs(kind, stderr);
    fputc('\n', stderr);
    exit(1);
}

void utiny_rt_trap_nil_iface(void) { utiny_go_trap("method call on nil interface value"); }
void utiny_rt_trap_iface_conv(void) { utiny_go_trap("interface conversion failed"); }
void utiny_rt_trap_nil_map_write(void) { utiny_go_trap("assignment to entry in nil map"); }

static char *utiny_go_alloc(int64_t n) {
    char *p = (char *)malloc(n > 0 ? (size_t)n : 1u);
    if (!p) { utiny_go_trap("out of memory"); }
    return p;
}

/* ==================== deterministic canonical ordered map ==================== */
/* key kinds (match CanonicalMapKey ordering): 0=bool 1=sint 2=uint 3=float 4=complex 5=string */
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
    m->ents = (utiny_map_ent_t *)0;
    return m;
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
    uint8_t *enc; int64_t enc_len;
    int nan = utiny_map_encode_key(m, key, &enc, &enc_len);
    if (nan) { m->nan_seq++; }
    int found = 0;
    int64_t idx = map_lower_bound(m, enc, enc_len, &found);
    if (found) {
        memcpy(m->ents[idx].val, val, (size_t)m->vsize);
        free(enc);
        return;
    }
    if (m->count == m->cap) {
        int64_t ncap = m->cap ? m->cap * 2 : 8;
        utiny_map_ent_t *ne = (utiny_map_ent_t *)realloc(m->ents, (size_t)ncap * sizeof(utiny_map_ent_t));
        if (!ne) { utiny_go_trap("out of memory"); }
        m->ents = ne; m->cap = ncap;
    }
    memmove(&m->ents[idx + 1], &m->ents[idx], (size_t)(m->count - idx) * sizeof(utiny_map_ent_t));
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
    uint8_t *enc; int64_t enc_len;
    int nan = utiny_map_encode_key(m, key, &enc, &enc_len);
    if (nan) { return; }
    int found = 0;
    int64_t idx = map_lower_bound(m, enc, enc_len, &found);
    if (found) {
        free(m->ents[idx].enc);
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
/* Single-thread round-robin scheduler over native stacks (mirrors utiny-vm64-v2):
 * - goroutines yield at channel ops, select, spawn and loop back-edges;
 * - FIFO wake order per channel (wait_order);
 * - E-VM-DEADLOCK-style trap when no runnable goroutine remains. */

#define UTINY_STACK_SIZE (256u * 1024u)
#define UTINY_MAX_GOROS 4096

typedef struct utiny_defer {
    void (*fn)(void *);
    void *env;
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
    uint64_t ctx[13];        /* x19..x28, fp, lr, sp (arm64) | rbx,rbp,r12..r15,rsp,rip (x86_64) */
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
    ".text\n"
    ".globl _utiny_ctx_switch\n"
    ".p2align 2\n"
    "_utiny_ctx_switch:\n"
    "    mov x9, sp\n"
    "    stp x19, x20, [x0, #0]\n"
    "    stp x21, x22, [x0, #16]\n"
    "    stp x23, x24, [x0, #32]\n"
    "    stp x25, x26, [x0, #48]\n"
    "    stp x27, x28, [x0, #64]\n"
    "    stp x29, x30, [x0, #80]\n"
    "    str x9, [x0, #96]\n"
    "    ldp x19, x20, [x1, #0]\n"
    "    ldp x21, x22, [x1, #16]\n"
    "    ldp x23, x24, [x1, #32]\n"
    "    ldp x25, x26, [x1, #48]\n"
    "    ldp x27, x28, [x1, #64]\n"
    "    ldp x29, x30, [x1, #80]\n"
    "    ldr x9, [x1, #96]\n"
    "    mov sp, x9\n"
    "    ret\n"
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
            utiny_go_trap("fatal error: all goroutines are asleep - deadlock!");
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
    uint64_t sp = ((uint64_t)g->stack_mem + UTINY_STACK_SIZE) & ~15ULL;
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
    if (ch->closed) { utiny_go_trap("send on closed channel"); }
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
        if (ch->closed) { utiny_go_trap("send on closed channel"); }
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
    if (ch->closed) { utiny_go_trap("send on closed channel"); }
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
    if (ch->closed) { utiny_go_trap("close of closed channel"); }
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

void utiny_defer_push(void (*fn)(void *), void *env) {
    utiny_sched_ensure_main();
    utiny_goro_t *g = utiny_cur;
    utiny_defer_t *d = (utiny_defer_t *)utiny_go_alloc((int64_t)sizeof(utiny_defer_t));
    d->fn = fn;
    d->env = env;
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
        d->fn(d->env);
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
    fputs("panic: unrecovered panic\n", stderr);
}

void utiny_panic(const void *any16) {
    utiny_sched_ensure_main();
    utiny_goro_t *g = utiny_cur;
    memcpy(g->panic_value, any16, 16);
    g->in_panic_unwind = 1;
    g->panic_recovered = 0;
    utiny_frame_t *f = g->frame_top;
    while (f) {
        /* run ALL of this frame's defers in LIFO order first (VM semantics:
         * remaining defers still execute even after a successful recover) */
        while (g->defer_top != f->defer_base) {
            utiny_defer_t *d = g->defer_top;
            g->defer_top = d->prev;
            d->fn(d->env);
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

static void utiny_run_cleanups_to(utiny_goro_t *g, utiny_cleanup_t *base) {
    while (g->cleanup_top != base) {
        utiny_cleanup_t *c = g->cleanup_top;
        g->cleanup_top = c->prev;
        g->in_cleanup_unwind = 1;
        c->fn(c->env);
        g->in_cleanup_unwind = 0;
        free(c);
    }
}

void utiny_throw(uint32_t ty, const void *val, int64_t size) {
    utiny_sched_ensure_main();
    utiny_goro_t *g = utiny_cur;
    if (g->in_cleanup_unwind) {
        utiny_go_trap("exception thrown during cleanup unwind (std::terminate)");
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
    /* uncaught exception: deterministic trap */
    utiny_go_trap("uncaught exception (no matching handler)");
}

void utiny_catch_value(void *out, uint32_t ty) {
    utiny_sched_ensure_main();
    utiny_goro_t *g = utiny_cur;
    if (!g->exc_active || g->exc_ty != ty) {
        utiny_go_trap("catch value type mismatch (E-VM-EXCEPTION-TYPE)");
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
        c->fn(c->env);
        free(c);
    }
    if (d > 0) { g->scope_depth--; }
}

/* RAII frame markers (VM `Return` drains ALL remaining cleanups of a frame
 * before it pops, regardless of scope depth — see utiny-vm64-v2). */
void *utiny_cleanup_frame_enter(void) {
    utiny_sched_ensure_main();
    return utiny_cur->cleanup_top;
}

void utiny_cleanup_frame_exit(void *marker) {
    utiny_goro_t *g = utiny_cur;
    while (g->cleanup_top != marker) {
        utiny_cleanup_t *c = g->cleanup_top;
        g->cleanup_top = c->prev;
        c->fn(c->env);
        free(c);
    }
}
"#;

/// Embedded deterministic C11 source of `libutiny_rt_poly` (Rc / RefCell;
/// tagged-enum helpers and DynValue/DetBigInt land in the same component).
pub const RT_POLY_C_SOURCE: &str = r#"/* libutiny_rt_poly — polyglot runtime for UTinyCompiler (SPEC-NATIVE-001 M3) */
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static void utiny_poly_trap(const char *kind) {
    fputs("utiny runtime trap: ", stderr);
    fputs(kind, stderr);
    fputc('\n', stderr);
    exit(1);
}

static char *utiny_poly_alloc(int64_t n) {
    char *p = (char *)malloc(n > 0 ? (size_t)n : 1u);
    if (!p) { utiny_poly_trap("out of memory"); }
    return p;
}

/* ==================== deterministic Rc<T> ==================== */
typedef struct {
    uint64_t strong;
    int mutable_flag;
    int64_t size;
    uint8_t data[];
} utiny_rc_t;

void *utiny_rc_new(const void *val, int64_t size, int mutable_flag) {
    utiny_rc_t *rc = (utiny_rc_t *)utiny_poly_alloc((int64_t)sizeof(utiny_rc_t) + (size > 0 ? size : 1));
    rc->strong = 1;
    rc->mutable_flag = mutable_flag;
    rc->size = size;
    if (size > 0) { memcpy(rc->data, val, (size_t)size); }
    return rc;
}

void *utiny_rc_clone(void *rp) {
    if (!rp) { return (void *)0; }
    utiny_rc_t *rc = (utiny_rc_t *)rp;
    rc->strong++;
    return rp;
}

void utiny_rc_drop(void *rp) {
    if (!rp) { return; }
    utiny_rc_t *rc = (utiny_rc_t *)rp;
    if (rc->strong == 0) { utiny_poly_trap("double free of Rc (E-VM-DOUBLE-FREE)"); }
    rc->strong--;
    if (rc->strong == 0) {
        rc->strong = 0xFFFFFFFFFFFFFFFFULL; /* poison: later deref traps as dangling */
        /* backing memory intentionally freed on process exit (arena semantics) */
    }
}

static utiny_rc_t *rc_live(void *rp, const char *what) {
    if (!rp) { utiny_poly_trap(what); }
    utiny_rc_t *rc = (utiny_rc_t *)rp;
    if (rc->strong == 0 || rc->strong == 0xFFFFFFFFFFFFFFFFULL) {
        utiny_poly_trap("dangling pointer after Rc drop (E-VM-DANGLING-PTR)");
    }
    return rc;
}

void utiny_rc_deref(void *rp, void *out) {
    utiny_rc_t *rc = rc_live(rp, "null Rc dereference (E-VM-NULL-DEREF)");
    memcpy(out, rc->data, (size_t)rc->size);
}

void *utiny_rc_as_ptr(void *rp) {
    utiny_rc_t *rc = rc_live(rp, "null Rc dereference (E-VM-NULL-DEREF)");
    return rc->data;
}

uint64_t utiny_rc_strong_count(void *rp) {
    if (!rp) { return 0; }
    utiny_rc_t *rc = (utiny_rc_t *)rp;
    if (rc->strong == 0xFFFFFFFFFFFFFFFFULL) { return 0; }
    return rc->strong;
}

/* ==================== deterministic RefCell<T> ==================== */
typedef struct {
    int64_t borrow_state; /* 0=free, >0 shared count, -1 exclusive */
    int64_t size;
    uint8_t data[];
} utiny_refcell_t;

void *utiny_refcell_new(const void *val, int64_t size) {
    utiny_refcell_t *c = (utiny_refcell_t *)utiny_poly_alloc((int64_t)sizeof(utiny_refcell_t) + (size > 0 ? size : 1));
    c->borrow_state = 0;
    c->size = size;
    if (size > 0) { memcpy(c->data, val, (size_t)size); }
    return c;
}

void *utiny_refcell_borrow(void *cp, int mutable_flag) {
    if (!cp) { utiny_poly_trap("null RefCell borrow"); }
    utiny_refcell_t *c = (utiny_refcell_t *)cp;
    if (mutable_flag) {
        if (c->borrow_state != 0) {
            utiny_poly_trap("RefCell borrow conflict (E-VM-REFCELL-BORROW)");
        }
        c->borrow_state = -1;
    } else {
        if (c->borrow_state < 0) {
            utiny_poly_trap("RefCell borrow conflict (E-VM-REFCELL-BORROW)");
        }
        c->borrow_state++;
    }
    return c->data;
}

void utiny_refcell_release(void *cp, int mutable_flag) {
    if (!cp) { utiny_poly_trap("null RefCell release"); }
    utiny_refcell_t *c = (utiny_refcell_t *)cp;
    if (mutable_flag) {
        if (c->borrow_state != -1) {
            utiny_poly_trap("RefCell release mismatch (E-VM-REFCELL-BORROW)");
        }
        c->borrow_state = 0;
    } else {
        if (c->borrow_state <= 0) {
            utiny_poly_trap("RefCell release mismatch (E-VM-REFCELL-BORROW)");
        }
        c->borrow_state--;
    }
}

/* ==================== DetBigInt (ADR-017 §2.2, Phase 1 M3-d) ====================
 * Canonical sign-magnitude arbitrary-precision integer, little-endian base-2^32
 * limbs, no trailing zero limbs, non-negative zero, hard 65,536-bit budget.
 * Mirrors `utiny_ir::v2::bigint::DetBigInt` byte-for-byte (determinism oracle).
 * Opaque handle: a NULL pointer represents a decode/budget error surfaced via
 * `utiny_bigint_last_error`; callers treat arithmetic on NULL as a trap. */
#define UTINY_BIGINT_MAX_BITS 65536u
#define UTINY_BIGINT_MAX_LIMBS (UTINY_BIGINT_MAX_BITS / 32u)

typedef struct {
    int neg;             /* sign; always 0 when len == 0 (canonical non-negative zero) */
    uint32_t len;        /* number of active limbs (<= UTINY_BIGINT_MAX_LIMBS) */
    uint32_t cap;        /* allocated limb capacity */
    uint32_t *limbs;     /* little-endian magnitude */
} utiny_bigint_t;

static const char *utiny_bigint_err = 0;
const char *utiny_bigint_last_error(void) { return utiny_bigint_err; }
static void utiny_bigint_set_err(const char *e) { utiny_bigint_err = e; }

static uint32_t utiny_bigint_bit_len_limbs(const uint32_t *limbs, uint32_t len) {
    if (len == 0) { return 0; }
    uint32_t top = limbs[len - 1];
    uint32_t lz = 0;
    for (int i = 31; i >= 0; i--) { if ((top >> i) & 1u) { break; } lz++; }
    return (len - 1u) * 32u + (32u - lz);
}

static utiny_bigint_t *utiny_bigint_alloc(uint32_t cap) {
    utiny_bigint_t *b = (utiny_bigint_t *)utiny_poly_alloc((int64_t)sizeof(utiny_bigint_t));
    b->neg = 0;
    b->len = 0;
    b->cap = cap < 4u ? 4u : cap;
    b->limbs = (uint32_t *)utiny_poly_alloc((int64_t)sizeof(uint32_t) * (int64_t)b->cap);
    return b;
}

utiny_bigint_t *utiny_bigint_zero(void) { return utiny_bigint_alloc(4u); }

static void utiny_bigint_reserve(utiny_bigint_t *b, uint32_t need) {
    if (need <= b->cap) { return; }
    uint32_t nc = b->cap;
    while (nc < need) { nc *= 2u; }
    uint32_t *nl = (uint32_t *)realloc(b->limbs, (size_t)nc * sizeof(uint32_t));
    if (!nl) { utiny_poly_trap("out of memory"); }
    b->limbs = nl;
    b->cap = nc;
}

/* Drop trailing zero limbs; canonicalise zero as non-negative. Enforce budget. */
static int utiny_bigint_normalize(utiny_bigint_t *b) {
    while (b->len > 0 && b->limbs[b->len - 1] == 0u) { b->len--; }
    if (b->len == 0) { b->neg = 0; }
    if (b->len > UTINY_BIGINT_MAX_LIMBS ||
        utiny_bigint_bit_len_limbs(b->limbs, b->len) > UTINY_BIGINT_MAX_BITS) {
        utiny_bigint_set_err("budget");
        return 0;
    }
    return 1;
}

void utiny_bigint_free(utiny_bigint_t *b) {
    /* Arena semantics (matching Rc): backing memory reclaimed at process exit. */
    (void)b;
}

utiny_bigint_t *utiny_bigint_from_i64(int64_t v) {
    if (v == 0) { return utiny_bigint_zero(); }
    utiny_bigint_t *b = utiny_bigint_alloc(2u);
    uint64_t mag = (v < 0) ? ((uint64_t)(-(v + 1)) + 1u) : (uint64_t)v;
    b->limbs[0] = (uint32_t)(mag & 0xFFFFFFFFu);
    b->len = 1;
    uint32_t hi = (uint32_t)(mag >> 32);
    if (hi != 0u) { b->limbs[1] = hi; b->len = 2; }
    b->neg = (v < 0);
    return b;
}

utiny_bigint_t *utiny_bigint_from_u64(uint64_t v) {
    if (v == 0) { return utiny_bigint_zero(); }
    utiny_bigint_t *b = utiny_bigint_alloc(2u);
    b->limbs[0] = (uint32_t)(v & 0xFFFFFFFFu);
    b->len = 1;
    uint32_t hi = (uint32_t)(v >> 32);
    if (hi != 0u) { b->limbs[1] = hi; b->len = 2; }
    return b;
}

int utiny_bigint_is_zero(const utiny_bigint_t *b) { return b->len == 0; }
int utiny_bigint_is_negative(const utiny_bigint_t *b) { return b->neg && b->len > 0; }

utiny_bigint_t *utiny_bigint_neg(const utiny_bigint_t *b) {
    if (b->len == 0) { return utiny_bigint_zero(); }
    utiny_bigint_t *r = utiny_bigint_alloc(b->len);
    utiny_bigint_reserve(r, b->len);
    memcpy(r->limbs, b->limbs, (size_t)b->len * sizeof(uint32_t));
    r->len = b->len;
    r->neg = !b->neg;
    return r;
}

utiny_bigint_t *utiny_bigint_abs(const utiny_bigint_t *b) {
    utiny_bigint_t *r = utiny_bigint_alloc(b->len);
    utiny_bigint_reserve(r, b->len);
    memcpy(r->limbs, b->limbs, (size_t)b->len * sizeof(uint32_t));
    r->len = b->len;
    r->neg = 0;
    return r;
}

/* Magnitude compare: -1 / 0 / +1. */
static int utiny_bigint_cmp_mag(const uint32_t *a, uint32_t an, const uint32_t *b, uint32_t bn) {
    if (an != bn) { return an < bn ? -1 : 1; }
    for (uint32_t i = an; i-- > 0;) {
        if (a[i] != b[i]) { return a[i] < b[i] ? -1 : 1; }
    }
    return 0;
}

int utiny_bigint_cmp(const utiny_bigint_t *x, const utiny_bigint_t *y) {
    int xn = utiny_bigint_is_negative(x);
    int yn = utiny_bigint_is_negative(y);
    if (xn && !yn) { return -1; }
    if (!xn && yn) { return 1; }
    int m = utiny_bigint_cmp_mag(x->limbs, x->len, y->limbs, y->len);
    return xn ? -m : m;
}

/* out = a + b (magnitudes). Returns limb count written (out has >= max(an,bn)+1 cap). */
static uint32_t utiny_bigint_add_mag(uint32_t *out, const uint32_t *a, uint32_t an,
                                     const uint32_t *b, uint32_t bn) {
    uint32_t n = an > bn ? an : bn;
    uint64_t carry = 0;
    uint32_t i;
    for (i = 0; i < n; i++) {
        uint64_t av = i < an ? a[i] : 0u;
        uint64_t bv = i < bn ? b[i] : 0u;
        uint64_t s = av + bv + carry;
        out[i] = (uint32_t)s;
        carry = s >> 32;
    }
    if (carry) { out[i++] = (uint32_t)carry; }
    return i;
}

/* out = a - b; requires cmp_mag(a,b) >= 0. Returns limb count. */
static uint32_t utiny_bigint_sub_mag(uint32_t *out, const uint32_t *a, uint32_t an,
                                     const uint32_t *b, uint32_t bn) {
    int64_t borrow = 0;
    uint32_t i;
    for (i = 0; i < an; i++) {
        int64_t av = (int64_t)a[i];
        int64_t bv = i < bn ? (int64_t)b[i] : 0;
        int64_t diff = av - bv - borrow;
        if (diff < 0) { diff += (int64_t)1 << 32; borrow = 1; } else { borrow = 0; }
        out[i] = (uint32_t)diff;
    }
    while (i > 0 && out[i - 1] == 0u) { i--; }
    return i;
}

utiny_bigint_t *utiny_bigint_add(const utiny_bigint_t *x, const utiny_bigint_t *y) {
    utiny_bigint_t *r = utiny_bigint_alloc((x->len > y->len ? x->len : y->len) + 2u);
    if (x->neg == y->neg) {
        utiny_bigint_reserve(r, (x->len > y->len ? x->len : y->len) + 1u);
        r->len = utiny_bigint_add_mag(r->limbs, x->limbs, x->len, y->limbs, y->len);
        r->neg = x->neg;
    } else {
        int m = utiny_bigint_cmp_mag(x->limbs, x->len, y->limbs, y->len);
        if (m == 0) { r->len = 0; r->neg = 0; }
        else if (m > 0) {
            utiny_bigint_reserve(r, x->len);
            r->len = utiny_bigint_sub_mag(r->limbs, x->limbs, x->len, y->limbs, y->len);
            r->neg = x->neg;
        } else {
            utiny_bigint_reserve(r, y->len);
            r->len = utiny_bigint_sub_mag(r->limbs, y->limbs, y->len, x->limbs, x->len);
            r->neg = y->neg;
        }
    }
    if (!utiny_bigint_normalize(r)) { return 0; }
    return r;
}

utiny_bigint_t *utiny_bigint_sub(const utiny_bigint_t *x, const utiny_bigint_t *y) {
    utiny_bigint_t *ny = utiny_bigint_neg(y);
    utiny_bigint_t *r = utiny_bigint_add(x, ny);
    return r;
}

utiny_bigint_t *utiny_bigint_mul(const utiny_bigint_t *x, const utiny_bigint_t *y) {
    if (x->len == 0 || y->len == 0) { return utiny_bigint_zero(); }
    if (x->len + y->len > UTINY_BIGINT_MAX_LIMBS + 1u) {
        utiny_bigint_set_err("budget");
        return 0;
    }
    utiny_bigint_t *r = utiny_bigint_alloc(x->len + y->len + 1u);
    utiny_bigint_reserve(r, x->len + y->len);
    uint32_t n = x->len + y->len;
    for (uint32_t i = 0; i < n; i++) { r->limbs[i] = 0u; }
    for (uint32_t i = 0; i < x->len; i++) {
        uint64_t carry = 0;
        uint64_t av = x->limbs[i];
        for (uint32_t j = 0; j < y->len; j++) {
            uint64_t prod = av * (uint64_t)y->limbs[j] + (uint64_t)r->limbs[i + j] + carry;
            r->limbs[i + j] = (uint32_t)prod;
            carry = prod >> 32;
        }
        r->limbs[i + y->len] = (uint32_t)((uint64_t)r->limbs[i + y->len] + carry);
    }
    r->len = n;
    r->neg = x->neg != y->neg;
    if (!utiny_bigint_normalize(r)) { return 0; }
    return r;
}

/* Divide magnitude by a small divisor; returns remainder, fills q (cap >= xn). */
static uint32_t utiny_bigint_div_rem_small(const utiny_bigint_t *x, uint32_t d,
                                           uint32_t *q, uint32_t *rem_out) {
    uint64_t rem = 0;
    for (uint32_t i = x->len; i-- > 0;) {
        uint64_t cur = (rem << 32) | (uint64_t)x->limbs[i];
        q[i] = (uint32_t)(cur / d);
        rem = cur % d;
    }
    uint32_t ql = x->len;
    while (ql > 0 && q[ql - 1] == 0u) { ql--; }
    *rem_out = (uint32_t)rem;
    return ql;
}

/* Truncated division (sign of dividend). Writes freshly-allocated *q_out / *r_out.
 * Returns 1 on success, 0 on divide-by-zero / budget. */
static int utiny_bigint_trunc_div_mod(const utiny_bigint_t *x, const utiny_bigint_t *y,
                                      utiny_bigint_t **q_out, utiny_bigint_t **r_out) {
    if (y->len == 0) { utiny_bigint_set_err("div0"); return 0; }
    if (x->len == 0) { *q_out = utiny_bigint_zero(); *r_out = utiny_bigint_zero(); return 1; }
    if (utiny_bigint_cmp_mag(x->limbs, x->len, y->limbs, y->len) < 0) {
        *q_out = utiny_bigint_zero();
        utiny_bigint_t *r = utiny_bigint_alloc(x->len);
        utiny_bigint_reserve(r, x->len);
        memcpy(r->limbs, x->limbs, (size_t)x->len * sizeof(uint32_t));
        r->len = x->len;
        r->neg = x->neg;
        *r_out = r;
        return 1;
    }
    if (y->len == 1) {
        utiny_bigint_t *q = utiny_bigint_alloc(x->len);
        utiny_bigint_reserve(q, x->len);
        uint32_t rem;
        q->len = utiny_bigint_div_rem_small(x, y->limbs[0], q->limbs, &rem);
        q->neg = x->neg != y->neg;
        utiny_bigint_t *r = utiny_bigint_from_u64(rem);
        r->neg = x->neg && r->len > 0;
        if (!utiny_bigint_normalize(q)) { return 0; }
        if (!utiny_bigint_normalize(r)) { return 0; }
        *q_out = q; *r_out = r;
        return 1;
    }
    /* Binary long division on magnitude (deterministic, bounded by MAX_BIGINT_BITS). */
    uint32_t total_bits = utiny_bigint_bit_len_limbs(x->limbs, x->len);
    utiny_bigint_t *q = utiny_bigint_alloc(x->len);
    utiny_bigint_reserve(q, x->len);
    for (uint32_t i = 0; i < x->len; i++) { q->limbs[i] = 0u; }
    q->len = x->len;
    q->neg = x->neg != y->neg;
    utiny_bigint_t *rem = utiny_bigint_zero();
    utiny_bigint_t *yabs = utiny_bigint_abs(y);
    for (uint32_t bit_idx = total_bits; bit_idx-- > 0;) {
        /* rem <<= 1 (per-BIT left shift with carry propagation, NOT per-limb). */
        utiny_bigint_reserve(rem, rem->len + 1u);
        uint32_t carry = 0;
        for (uint32_t i = 0; i < rem->len; i++) {
            uint32_t nv = (rem->limbs[i] << 1) | carry;
            carry = rem->limbs[i] >> 31;
            rem->limbs[i] = nv;
        }
        if (carry) { rem->limbs[rem->len++] = carry; }
        uint32_t word = bit_idx / 32u, bit = bit_idx % 32u;
        if ((x->limbs[word] >> bit) & 1u) { rem->limbs[0] |= 1u; if (rem->len == 0) { rem->len = 1; } }
        /* drop a possible leading zero limb created by the shift */
        while (rem->len > 0 && rem->limbs[rem->len - 1] == 0u) { rem->len--; }
        if (utiny_bigint_cmp_mag(rem->limbs, rem->len, yabs->limbs, yabs->len) >= 0) {
            uint32_t *tmp = (uint32_t *)utiny_poly_alloc((int64_t)sizeof(uint32_t) * (int64_t)(rem->len + 1u));
            uint32_t nl = utiny_bigint_sub_mag(tmp, rem->limbs, rem->len, yabs->limbs, yabs->len);
            memcpy(rem->limbs, tmp, (size_t)nl * sizeof(uint32_t));
            rem->len = nl;
            q->limbs[word] |= (1u << bit);
        }
    }
    while (q->len > 0 && q->limbs[q->len - 1] == 0u) { q->len--; }
    rem->neg = x->neg && rem->len > 0;
    if (!utiny_bigint_normalize(q)) { return 0; }
    if (!utiny_bigint_normalize(rem)) { return 0; }
    *q_out = q; *r_out = rem;
    return 1;
}

/* Python floor division & modulo: q = floor(x/y), r has the sign of y. */
int utiny_bigint_floor_div_mod(const utiny_bigint_t *x, const utiny_bigint_t *y,
                               utiny_bigint_t **q_out, utiny_bigint_t **r_out) {
    utiny_bigint_t *q, *r;
    if (!utiny_bigint_trunc_div_mod(x, y, &q, &r)) { return 0; }
    if (r->len > 0 && (r->neg != y->neg)) {
        utiny_bigint_t *one = utiny_bigint_from_i64(1);
        utiny_bigint_t *nq = utiny_bigint_sub(q, one);
        utiny_bigint_t *nr = utiny_bigint_add(r, y);
        q = nq; r = nr;
    }
    *q_out = q; *r_out = r;
    return 1;
}

/* Parse a base-`radix` (2..=36) literal with optional +/- and `_` separators. */
utiny_bigint_t *utiny_bigint_parse_radix(const char *s, uint32_t radix) {
    if (radix < 2u || radix > 36u || !s) { utiny_bigint_set_err("literal"); return 0; }
    while (*s == ' ' || *s == '\t' || *s == '\n' || *s == '\r') { s++; }
    if (*s == 0) { utiny_bigint_set_err("literal"); return 0; }
    int neg = 0;
    if (*s == '-') { neg = 1; s++; } else if (*s == '+') { s++; }
    if (*s == 0) { utiny_bigint_set_err("literal"); return 0; }
    utiny_bigint_t *acc = utiny_bigint_zero();
    int saw = 0;
    for (; *s; s++) {
        char c = *s;
        if (c == '_') { continue; }
        uint32_t d;
        if (c >= '0' && c <= '9') { d = (uint32_t)(c - '0'); }
        else if (c >= 'a' && c <= 'z') { d = (uint32_t)(c - 'a') + 10u; }
        else if (c >= 'A' && c <= 'Z') { d = (uint32_t)(c - 'A') + 10u; }
        else { utiny_bigint_set_err("literal"); return 0; }
        if (d >= radix) { utiny_bigint_set_err("literal"); return 0; }
        saw = 1;
        /* acc = acc * radix + d */
        utiny_bigint_reserve(acc, acc->len + 1u);
        uint64_t carry = d;
        for (uint32_t i = 0; i < acc->len; i++) {
            uint64_t v = (uint64_t)acc->limbs[i] * (uint64_t)radix + carry;
            acc->limbs[i] = (uint32_t)v;
            carry = v >> 32;
        }
        if (carry) { acc->limbs[acc->len++] = (uint32_t)carry; }
        if (!utiny_bigint_normalize(acc)) { return 0; }
    }
    if (!saw) { utiny_bigint_set_err("literal"); return 0; }
    acc->neg = neg && acc->len > 0;
    if (!utiny_bigint_normalize(acc)) { return 0; }
    return acc;
}

utiny_bigint_t *utiny_bigint_parse_decimal(const char *s) {
    return utiny_bigint_parse_radix(s, 10u);
}

/* Render to a freshly-allocated decimal C string (caller-owned, arena semantics). */
char *utiny_bigint_to_decimal(const utiny_bigint_t *b) {
    if (b->len == 0) {
        char *z = (char *)utiny_poly_alloc(2);
        z[0] = '0'; z[1] = 0;
        return z;
    }
    /* Collect base-1e9 chunks (little-endian). */
    uint32_t chunks_cap = b->len * 2u + 2u;
    uint32_t *chunks = (uint32_t *)utiny_poly_alloc((int64_t)sizeof(uint32_t) * (int64_t)chunks_cap);
    uint32_t nchunks = 0;
    utiny_bigint_t *cur = utiny_bigint_abs(b);
    while (cur->len > 0) {
        uint32_t *q = (uint32_t *)utiny_poly_alloc((int64_t)sizeof(uint32_t) * (int64_t)(cur->len + 1u));
        uint32_t rem;
        uint32_t ql = utiny_bigint_div_rem_small(cur, 1000000000u, q, &rem);
        chunks[nchunks++] = rem;
        memcpy(cur->limbs, q, (size_t)ql * sizeof(uint32_t));
        cur->len = ql;
    }
    /* Worst-case: sign + 10 digits per 1e9 chunk + NUL. */
    int64_t out_cap = 2 + (int64_t)nchunks * 10;
    char *out = (char *)utiny_poly_alloc(out_cap);
    int64_t pos = 0;
    if (b->neg) { out[pos++] = '-'; }
    pos += snprintf(out + pos, (size_t)(out_cap - pos), "%u", chunks[nchunks - 1]);
    for (uint32_t i = nchunks - 1; i-- > 0;) {
        pos += snprintf(out + pos, (size_t)(out_cap - pos), "%09u", chunks[i]);
    }
    out[pos] = 0;
    return out;
}

int64_t utiny_bigint_to_i64(const utiny_bigint_t *b, int *ok) {
    if (b->len == 0) { *ok = 1; return 0; }
    if (b->len > 2) { *ok = 0; return 0; }
    uint64_t mag = (uint64_t)b->limbs[0] | ((uint64_t)(b->len > 1 ? b->limbs[1] : 0u) << 32);
    if (b->neg) {
        if (mag == ((uint64_t)9223372036854775807ULL) + 1u) { *ok = 1; return (int64_t)(-9223372036854775807LL - 1); }
        if (mag <= (uint64_t)9223372036854775807ULL) { *ok = 1; return -(int64_t)mag; }
        *ok = 0; return 0;
    }
    if (mag <= (uint64_t)9223372036854775807ULL) { *ok = 1; return (int64_t)mag; }
    *ok = 0; return 0;
}
"#;
