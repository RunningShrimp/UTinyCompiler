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
        if !self.peek_kw("auto_type") {
            return Ok(false);
        }
        let maybe_unused = attrs.maybe_unused;
        let declared = self.lower_auto_type_locals()?;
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
