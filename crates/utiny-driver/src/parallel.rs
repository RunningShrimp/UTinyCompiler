//! Language-agnostic wave-parallel compilation of `ModularV2` frontends.

use std::sync::Arc;

mod compile;
mod mixed;
mod package_interfaces;
mod pool;
mod query_publish_fn;
mod schedule;
mod unit;
mod wave;

pub(crate) use compile::*;
pub(crate) use mixed::*;
pub(crate) use package_interfaces::*;
pub use pool::*;

#[allow(dead_code)]
fn _assert_send_sync(_: Arc<crate::cache::Cache>) {}
