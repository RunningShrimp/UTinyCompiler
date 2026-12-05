//! Composition root of the built-in frontends (`SPEC-SPI-001`, `ADR-019`).
//!
//! Every path this crate has always exported resolves here: the language
//! modules and the registry are declared below, the SPI, the analysis facts,
//! the caches and the dependency-graph helpers are re-exported from
//! `utiny-frontend-spi`.

pub mod c0;
pub mod c11;
pub mod cpp20;
pub mod go0;
pub mod go1;
pub mod minilang;
pub mod py3;
pub mod registry;
pub mod rust2024;
pub mod stdlib;

pub use utiny_frontend_spi::{
    BodyCache, BodyCacheV2, CachedBody, CachedBodyV2, LexCache, TokenSpans, facts, graph, spi,
};
use utiny_frontend_spi::{local_slot_limit, unsupported_feature};
