//! C-family frontends: the `c11/0.2`, `c11/0.3`, `c23/0.4` and `c11-native/0.5`
//! compilers ([`c11`]); [`adapters`] holds their `LanguageFrontend`
//! implementations (`SPEC-SPI-001`, `ADR-019`).

pub mod adapters;
pub mod c11;
pub mod c_v2;
pub mod preproc;
