use super::*;
use crate::c11::C23Attrs;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// GNU `__auto_type name = expr;` (c11-native/0.5, minmax.h:92
    /// behind compiler_types.h:30): block-scope deduction with automatic
    /// storage, clang gnu11 measured semantics (AC-STD-NATIVE-14).
    /// Returns false when the statement is not an `__auto_type`
    /// declaration. `static __auto_type` never reaches this path: it
    /// falls through to the specifier parser, which rejects the
    /// combination (decision 27 keeps initialized mutable static locals
    /// hard-rejected; KNOWN DIFFERENCE vs clang pending user decision).
    pub(super) fn parse_auto_type_decl_maybe(&mut self, attrs: &C23Attrs) -> C11Result<bool> {
        // W5-G (clang gnu11, 2026-12-18): cv qualifiers may lead the
        // deduced type specifier (`const auto s0 = s;` in
        // asm/string_64.h memset16/32/64 behind compiler_types.h:30) and
        // apply to the deduced type's top level. Peek past them and
        // restore the index when this is not a deduced declaration, so
        // ordinary declarations keep their qualifiers.
        let save = self.index;
        let mut quals = Qualifiers::default();
        loop {
            if self.peek_kw("const") {
                quals.is_const = true;
                self.index += 1;
            } else if self.peek_kw("volatile") {
                quals.is_volatile = true;
                self.index += 1;
            } else if self.peek_kw("restrict") {
                quals.is_restrict = true;
                self.index += 1;
            } else {
                break;
            }
        }
        if !self.peek_kw("auto_type") {
            self.index = save;
            return Ok(false);
        }
        let maybe_unused = attrs.maybe_unused;
        let declared = self.lower_auto_type_locals(quals)?;
        if maybe_unused {
            for dname in declared {
                if let Some(loc) = self.find_local_mut(&dname) {
                    loc.suppressed_unused = true;
                }
            }
        }
        Ok(true)
    }
}
