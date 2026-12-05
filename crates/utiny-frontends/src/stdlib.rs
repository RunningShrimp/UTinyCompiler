//! Virtual standard library facade: the data lives in `utiny-stdlib`, the
//! self-compiled C archive with the C frontend.

pub use utiny_frontend_c::c11::stdlib_archive::c11_stdlib_archive;
pub use utiny_stdlib::*;
