use super::*;

/// Deterministic content digest of the virtual Rust 2024 standard library catalog.
pub fn rust2024_stdlib_digest() -> String {
    let mut material = Vec::new();
    material.extend_from_slice(b"utiny.rust2024.stdlib.v1\0");
    for m in SUPPORTED_STD_MODULES {
        material.extend_from_slice(m.as_bytes());
        material.push(b'\n');
    }
    for (p, r) in UNSUPPORTED_HOST_STD_PATHS {
        material.extend_from_slice(p.as_bytes());
        material.push(b'=');
        material.extend_from_slice(r.as_bytes());
        material.push(b'\n');
    }
    digest_bytes(&material)
}
