use super::*;

impl<'a> Preprocessor<'a> {
    /// asm-cpp (`-x assembler-with-cpp`) semantics, measured against clang
    /// 21.1.8 (2026-12-18): an unrecognized `#` line is assembler input, not
    /// a preprocessing error — kernel-style comments (`#Kernel`), line
    /// markers (`# 1 "x.S"`) and misspelled directives (`#includ`) alike —
    /// so the raw line is copied to the output verbatim. C modes keep
    /// rejecting unknown directives.
    pub(crate) fn emit_asm_hash_line(&mut self, raw_line: &str) -> bool {
        if !self.asm_hash_passthrough {
            return false;
        }
        self.output.push_str(raw_line);
        true
    }
}
