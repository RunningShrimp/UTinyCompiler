//! Language-agnostic wave-parallel compilation of `ModularV2` frontends.

use std::sync::Arc;

mod compile;
mod package_interfaces;
mod pool;
mod schedule;
mod unit;
mod wave;

pub(crate) use compile::*;
pub(crate) use package_interfaces::*;
pub use pool::*;

#[allow(dead_code)]
fn _assert_send_sync(_: Arc<crate::cache::Cache>) {}
