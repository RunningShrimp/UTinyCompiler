//! VM memory: allocation records, pointer handles, lifetime tracking, and the
//! fixed LP64-det little-endian value codec.
//!
//! The root keeps the public API path (`v2::memory::…`) stable through
//! re-exports; the child modules hold the split `impl MemoryStore` blocks and
//! the value codec functions, one responsibility per file (T12).

mod access;
mod allocation;
mod copy;
mod handle;
mod lifecycle;
mod load_store;
mod opaque;
mod store;
mod union_codec;
mod value_load;
mod value_store;

pub use self::allocation::{AllocKind, Allocation};
pub use self::handle::PtrHandle;
pub use self::store::MemoryStore;
pub use self::union_codec::{decode_union_field, encode_union_field};
pub use self::value_load::load_value_from_mem;
pub use self::value_store::store_value_to_mem;
