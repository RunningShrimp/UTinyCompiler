//! Composition root of the built-in frontends (`SPEC-SPI-001`, `ADR-019`).
//!
//! Every path this crate has always exported resolves here: the language
//! frontends, the virtual standard library and the SPI live in their own
//! crates and are re-exported unchanged; [`registry`] and [`stdlib`] stay.

pub use utiny_frontend_c::{c_v2, preproc};
pub use utiny_frontend_cpp as cpp20;
pub use utiny_frontend_go::go1;
pub use utiny_frontend_python as py3;
pub use utiny_frontend_rust as rust2024;
pub use utiny_frontend_spi::{
    BodyCacheV2, CachedBodyV2, LexCache, TokenSpans, facts, graph, profiles, spi,
};
pub use utiny_stdlib as stdlib;

pub mod registry;
