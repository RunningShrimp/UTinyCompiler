//! C-family frontend: industrial C11/C23/GNU11 preprocessor ([`preproc`]),
//! parser/sema/SSA IR v3 lowering ([`c_v2`]), and `LanguageFrontend` SPI
//! adapter ([`adapters`]).

pub mod adapters;
pub mod c_v2;
pub mod preproc;
