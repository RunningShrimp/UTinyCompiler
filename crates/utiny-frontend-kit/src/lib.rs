//! Shared infrastructure kit for UTinyCompiler language frontends.
//!
//! Replaces the minimal `utiny-frontends-common` crate with reusable,
//! zero-IO, zero-`unsafe` building blocks shared across C, C++, Go, Python,
//! and Rust frontends:
//! - [`depth`]: `DepthGuard` and `RecoveryBudget`
//! - [`scope`]: `ScopeStack` with innermost-first typo suggestion lookup
//! - [`token_stream`]: generic `TokenStream` with checkpoint/rewind and bounded sync
//! - [`layout`]: `TargetSpec`-backed struct/union layout helpers
//! - [`diag`]: single-source-of-truth Levenshtein/suggestion and diagnostic builders

pub mod depth;
/// C-family aggregate layout helpers backed by `utiny_abi::TargetSpec`.
pub mod layout {
    use utiny_abi::TargetSpec;

    /// Byte size and natural alignment of one aggregate field.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct FieldSpec {
        pub size: u64,
        pub align: u64,
    }

    /// Computed layout for a C-family `struct`.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct StructLayout {
        pub offsets: Vec<u64>,
        pub size: u64,
        pub align: u64,
    }

    /// Computed layout for a C-family `union`.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct UnionLayout {
        pub size: u64,
        pub align: u64,
    }

    /// Rounds `offset` up to the next multiple of `align` (power of two >= 1),
    /// returning `None` on zero/non-power-of-two alignment or `u64` overflow.
    pub fn align_up(offset: u64, align: u64) -> Option<u64> {
        if align == 0 || !align.is_power_of_two() {
            return None;
        }
        let mask = align - 1;
        offset.checked_add(mask).map(|v| v & !mask)
    }

    /// Computes offsets, total padded size, and effective alignment for a struct.
    ///
    /// Honors `packed` (sets field alignment to 1) and `min_align` (e.g.
    /// `__attribute__((aligned(N)))`). Returns `None` on invalid alignment or
    /// arithmetic overflow.
    pub fn compute_struct_layout(
        fields: &[FieldSpec],
        packed: bool,
        min_align: u64,
    ) -> Option<StructLayout> {
        if min_align != 0 && !min_align.is_power_of_two() {
            return None;
        }
        let mut offsets = Vec::with_capacity(fields.len());
        let mut cur: u64 = 0;
        let mut max_align: u64 = min_align.max(1);
        for field in fields {
            let f_align = if packed { 1 } else { field.align.max(1) };
            if !f_align.is_power_of_two() {
                return None;
            }
            cur = align_up(cur, f_align)?;
            offsets.push(cur);
            cur = cur.checked_add(field.size)?;
            max_align = max_align.max(f_align);
        }
        let size = align_up(cur, max_align)?;
        Some(StructLayout {
            offsets,
            size,
            align: max_align,
        })
    }

    /// Computes total padded size and effective alignment for a union.
    pub fn compute_union_layout(
        fields: &[FieldSpec],
        packed: bool,
        min_align: u64,
    ) -> Option<UnionLayout> {
        if min_align != 0 && !min_align.is_power_of_two() {
            return None;
        }
        let mut max_size: u64 = 0;
        let mut max_align: u64 = min_align.max(1);
        for field in fields {
            let f_align = if packed { 1 } else { field.align.max(1) };
            if !f_align.is_power_of_two() {
                return None;
            }
            max_size = max_size.max(field.size);
            max_align = max_align.max(f_align);
        }
        let size = align_up(max_size, max_align)?;
        Some(UnionLayout {
            size,
            align: max_align,
        })
    }

    /// Pointer byte size and alignment for `target`.
    pub fn ptr_layout(target: &TargetSpec) -> FieldSpec {
        let bytes = u64::from(target.pointer_width);
        FieldSpec {
            size: bytes,
            align: bytes,
        }
    }

    /// Scalar integer layout matching `TargetSpec`'s `i64:64-i128:128` datalayout.
    /// Returns `None` for zero-width or unsupported widths (`> 128`).
    pub fn scalar_int_layout(_target: &TargetSpec, bits: u32) -> Option<FieldSpec> {
        let bytes = match bits {
            1..=8 => 1,
            9..=16 => 2,
            17..=32 => 4,
            33..=64 => 8,
            65..=128 => 16,
            _ => return None,
        };
        Some(FieldSpec {
            size: bytes,
            align: bytes,
        })
    }
}
pub mod scope;

/// Unified frontend diagnostic helpers delegating to `utiny-base` (single source of truth).
pub mod diag {
    use utiny_base::diagnostic::{Diagnostic, SourceSpan, find_similar_name, levenshtein_distance};

    /// Single-source-of-truth Levenshtein edit distance delegated to `utiny-base`.
    pub fn edit_distance(a: &str, b: &str) -> usize {
        levenshtein_distance(a, b)
    }

    /// Suggests the closest identifier from `candidates` using `utiny-base`'s distance policy.
    pub fn suggest_identifier<'a>(
        target: &str,
        candidates: impl IntoIterator<Item = &'a str>,
    ) -> Option<&'a str> {
        find_similar_name(target, candidates)
    }

    /// Formats a consistent `"did you mean `{suggestion}`?"` suffix when present.
    pub fn did_you_mean_message(suggestion: Option<&str>) -> String {
        match suggestion {
            Some(name) => format!("did you mean `{name}`?"),
            None => String::new(),
        }
    }

    /// Constructs a syntax-stage diagnostic with a source span.
    pub fn syntax_error(
        code: &str,
        message: impl Into<String>,
        span: SourceSpan,
        help: impl Into<String>,
    ) -> Box<Diagnostic> {
        Diagnostic::user_source_with_span(code, "parse", message, span, help)
    }

    /// Constructs a bind-stage diagnostic with a source span.
    pub fn bind_error(
        code: &str,
        message: impl Into<String>,
        span: SourceSpan,
        help: impl Into<String>,
    ) -> Box<Diagnostic> {
        Diagnostic::user_source_with_span(code, "bind", message, span, help)
    }

    /// Constructs a type-check-stage diagnostic with a source span.
    pub fn type_error(
        code: &str,
        message: impl Into<String>,
        span: SourceSpan,
        help: impl Into<String>,
    ) -> Box<Diagnostic> {
        Diagnostic::user_source_with_span(code, "type_check", message, span, help)
    }
}

/// Generic slice-backed token stream with checkpoint/rewind and bounded recovery.
pub mod token_stream {
    use crate::depth::RecoveryBudget;

    /// Deterministic slice-backed token stream shared by recursive-descent parsers.
    #[derive(Debug, Clone)]
    pub struct TokenStream<'a, T> {
        tokens: &'a [T],
        pos: usize,
    }

    impl<'a, T> TokenStream<'a, T> {
        pub fn new(tokens: &'a [T]) -> Self {
            Self { tokens, pos: 0 }
        }

        pub fn pos(&self) -> usize {
            self.pos
        }

        pub fn len(&self) -> usize {
            self.tokens.len()
        }

        pub fn is_empty(&self) -> bool {
            self.tokens.is_empty()
        }

        pub fn is_eof(&self) -> bool {
            self.pos >= self.tokens.len()
        }

        pub fn peek(&self) -> Option<&'a T> {
            self.tokens.get(self.pos)
        }

        pub fn peek_nth(&self, offset: usize) -> Option<&'a T> {
            self.pos
                .checked_add(offset)
                .and_then(|idx| self.tokens.get(idx))
        }

        pub fn bump(&mut self) -> Option<&'a T> {
            let tok = self.tokens.get(self.pos)?;
            self.pos += 1;
            Some(tok)
        }

        pub fn bump_if(&mut self, pred: impl FnOnce(&T) -> bool) -> Option<&'a T> {
            let tok = self.peek()?;
            if pred(tok) {
                self.pos += 1;
                Some(tok)
            } else {
                None
            }
        }

        pub fn checkpoint(&self) -> usize {
            self.pos
        }

        pub fn rewind(&mut self, checkpoint: usize) {
            self.pos = checkpoint.min(self.tokens.len());
        }

        pub fn remaining(&self) -> &'a [T] {
            &self.tokens[self.pos..]
        }

        /// Advances until `pred(token)` holds, charging one step from `budget` per
        /// skipped token. Returns `true` only if a matching token is reached.
        /// If `budget` is exhausted before matching, drains to EOF and returns
        /// `false`; if EOF is reached without matching, returns `false`.
        pub fn sync_until(
            &mut self,
            mut pred: impl FnMut(&T) -> bool,
            budget: &mut RecoveryBudget,
        ) -> bool {
            while let Some(tok) = self.peek() {
                if pred(tok) {
                    return true;
                }
                if !budget.try_step() {
                    self.pos = self.tokens.len();
                    return false;
                }
                self.pos += 1;
            }
            false
        }
    }
}

pub use depth::{DepthGuard, RecoveryBudget};
pub use diag::{
    bind_error, did_you_mean_message, edit_distance, suggest_identifier, syntax_error, type_error,
};
pub use layout::{
    FieldSpec, StructLayout, UnionLayout, align_up, compute_struct_layout, compute_union_layout,
    ptr_layout, scalar_int_layout,
};
pub use scope::ScopeStack;
pub use token_stream::TokenStream;
pub use utiny_abi::TargetSpec;
