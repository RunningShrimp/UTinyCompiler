//! Go frontends: `go0/0.1` ([`go0`]) and the `go1/0.2`, `go1/0.3` and
//! `go1.27/0.4` compilers ([`go1`]); [`adapters`] holds their
//! `LanguageFrontend` implementations (`SPEC-SPI-001`, `ADR-019`).

pub mod adapters;
pub mod go0;
pub mod go1;
