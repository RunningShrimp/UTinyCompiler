//! The predefined identifier `__func__` (C11 6.4.2.2) and its GNU synonym
//! `__FUNCTION__` (W12-C2): inside a function body they name the
//! `static const char` array that holds the function's name and the
//! terminating NUL. The primary-expression parser yields that string
//! literal in their place, so every context that already handles a literal
//! handles the name: value (decay to `char *`), `sizeof` (name length + 1),
//! subscripting and static initializers. `__PRETTY_FUNCTION__` is not
//! covered.
//!
//! A file-scope initializer has no enclosing function: the synthetic module
//! initializer lowers those, and there the name stays the unknown identifier
//! it always was (clang only warns and yields an empty string).

use super::*;
use crate::c11::CStandardMode;
use crate::c11::body::global_init_fn::GLOBALS_INIT_FN_NAME;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// Whether `name` is the predefined identifier here: `__func__` in every
    /// profile, the GNU `__FUNCTION__` in the native profile, inside a
    /// function body, and no local of that name shadows it (a parameter may
    /// be called so).
    pub(super) fn is_predefined_func_name(&self, name: &str) -> bool {
        !self.function.starts_with(GLOBALS_INIT_FN_NAME)
            && (name == "__func__"
                || (name == "__FUNCTION__" && self.env.mode == CStandardMode::C11Native))
            && self.find_local(name).is_none()
    }
}
