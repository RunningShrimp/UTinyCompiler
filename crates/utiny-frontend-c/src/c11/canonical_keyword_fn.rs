//! Canonical C keyword behind a GNU double-underscore spelling. Extracted
//! from restore_tokens_fn.rs (W9-J2, 2026-12-19) to keep that file within the
//! 300-line module layout gate.

/// Canonical C keyword behind a GNU double-underscore spelling. Real kernel
/// headers typedef the fixed-width types as `typedef __signed__ char __s8;`,
/// so the GNU spellings must tokenize as their canonical keywords; the
/// parser only matches canonical names.
pub(super) fn canonical_keyword(word: &str) -> Option<&'static str> {
    match word {
        "__signed__" | "__signed" => Some("signed"),
        "__const__" => Some("const"),
        "__volatile__" => Some("volatile"),
        // GNU `__inline` (kernel asm/alternative.h expands `asm_inline` to
        // `asm __inline volatile(...)` at segment.h vdso_read_cpunode).
        "__inline__" | "__inline" => Some("inline"),
        "__alignof__" | "__alignof" => Some("_Alignof"),
        "__typeof__" | "__typeof" => Some("typeof"),
        // GNU `__typeof_unqual__` (kernel rwonce.h READ_ONCE family expands
        // to it through __unqual_scalar_typeof under CC_HAS_TYPEOF_UNQUAL).
        "__typeof_unqual__" | "__typeof_unqual" => Some("typeof_unqual"),
        // GNU `__auto_type` (include/linux/compiler_types.h:30 `# define
        // auto __auto_type`; minmax.h:92/132): canonical spelling
        // `auto_type` (AC-STD-NATIVE-14).
        "__auto_type" => Some("auto_type"),
        // GNU `__restrict__` / `__restrict` (kernel string-routine
        // prototypes write `char *__restrict__ dst`): canonical `restrict`,
        // which the pointer-star parsers already accept. A keyword in the
        // strict profile too, as under clang `-std=c11`.
        "__restrict__" | "__restrict" => Some("restrict"),
        _ => None,
    }
}
