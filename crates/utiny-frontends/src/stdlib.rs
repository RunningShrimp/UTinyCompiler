//! Virtual standard library facade: the data lives in `utiny-stdlib`, the
//! self-compiled C archive in [`crate::c11::stdlib_archive`].

pub use crate::c11::stdlib_archive::c11_stdlib_archive;
pub use utiny_stdlib::*;
