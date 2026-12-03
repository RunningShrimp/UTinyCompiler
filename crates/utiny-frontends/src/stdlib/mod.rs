pub mod c11_stdlib;
pub mod cpp20_stdlib;
pub mod go1_stdlib;
pub mod py3_stdlib;
pub mod rust2024_stdlib;

pub use c11_stdlib::{c11_stdlib_archive, is_unsupported_host_c_header, virtual_c11_headers};
pub use go1_stdlib::{go1_stdlib_archive_digest, virtual_go_stdlib_source};
