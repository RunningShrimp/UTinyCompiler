//! Core Python-level runtime layer (`__py_rt`) for `py3/0.1` (`SPEC-PY-001`, `ADR-017 §2.2`).
//!
//! This module holds the *source text* of the deterministic dynamic-semantics layer that is
//! compiled by the `py3` lowering pipeline into the synthesized `builtins` module ahead of
//! [`PY_BUILTINS_RUNTIME`](utiny_stdlib::py3_stdlib::PY_BUILTINS_RUNTIME). It implements the
//! full object protocol — attribute resolution with C3 MRO, descriptors (`property`,
//! `staticmethod`, `classmethod`), bound methods, `super()`, classes, `isinstance`/
//! `issubclass`, iterators/generators, dunder-based operator dispatch, exception raising,
//! argument binding, and unpacking — on top of the low-level `__utiny_*` IR intrinsics.
//!
//! Everything here is plain deterministic Python 3.12; zero host IO, zero wall clock.

// --- py_core_rt ---
/// Source of the `__py_rt` prelude compiled into every `py3/0.1` program.
pub const PY_CORE_RT: &str = include_str!("../resources/py_core_rt.py");
