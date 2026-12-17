//! C-family frontends: `c0-safe/0.1` ([`c0`]) and the `c11/0.2`, `c11/0.3` and
//! `c23/0.4` compilers ([`c11`]); [`adapters`] holds their `LanguageFrontend`
//! implementations (`SPEC-SPI-001`, `ADR-019`) including the preprocess-only
//! assembly frontend ([`asm_cpp`], FEAT-F-04).

pub mod adapters;
pub mod asm_cpp;
pub mod c0;
pub mod c11;
