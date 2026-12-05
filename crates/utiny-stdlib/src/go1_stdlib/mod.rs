use utiny_core::source::digest_bytes;

mod go_std_math_bits;
mod go_std_sort;
mod go_std_strings;
mod go_std_utf8;
mod virtual_go_stdlib_source_fn;

use go_std_math_bits::{GO_STD_ENCODING_BINARY, GO_STD_HASH, GO_STD_MATH_BITS};
use go_std_sort::{GO_STD_MAPS, GO_STD_SLICES, GO_STD_SORT};
use go_std_strings::{GO_STD_BYTES, GO_STD_STRCONV, GO_STD_STRINGS};
use go_std_utf8::{GO_STD_FMT, GO_STD_ITER, GO_STD_UTF8};
pub use virtual_go_stdlib_source_fn::{go1_stdlib_archive_digest, virtual_go_stdlib_source};
