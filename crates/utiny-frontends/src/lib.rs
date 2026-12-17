//! Composition root of the built-in frontends (`SPEC-SPI-001`, `ADR-019`).
//!
//! Every path this crate has always exported resolves here: the language
//! frontends, the virtual standard library and the SPI live in their own
//! crates and are re-exported unchanged; [`registry`] and [`stdlib`] stay.

pub use utiny_frontend_c::{asm_cpp, c0, c11};
pub use utiny_frontend_cpp as cpp20;
pub use utiny_frontend_go::{go0, go1};
pub use utiny_frontend_minilang as minilang;
pub use utiny_frontend_python as py3;
pub use utiny_frontend_rust as rust2024;
pub use utiny_frontend_spi::{
    BodyCache, BodyCacheV2, CachedBody, CachedBodyV2, LexCache, TokenSpans, facts, graph, spi,
};

pub mod registry;
pub mod stdlib;
