//! Single canonical hashing utilities for `utiny-base` and downstream crates.
//!
//! - `blake3_*`: fast content-addressed hashing for `utiny-db` and internal caches.
//! - `sha256_prefixed`: single wire-compatible `"sha256:<64-hex>"` helper retained
//!   for `SPEC-ABI-001` and `Snapshot::id`.

use sha2::{Digest, Sha256};

/// Returns the 32-byte BLAKE3 digest of `bytes`.
pub fn blake3_digest(bytes: &[u8]) -> [u8; 32] {
    *blake3::hash(bytes).as_bytes()
}

/// Returns the lowercase 64-character hex BLAKE3 digest of `bytes`.
pub fn blake3_hex(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

/// Returns `"blake3:<64-hex>"` for `bytes`.
pub fn blake3_prefixed(bytes: &[u8]) -> String {
    format!("blake3:{}", blake3_hex(bytes))
}

/// Returns the lowercase 64-character hex SHA-256 digest of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("{:x}", hasher.finalize())
}

/// Returns `"sha256:<64-hex>"` for `SPEC-ABI-001` and `Snapshot::id` wire compatibility.
pub fn sha256_prefixed(bytes: &[u8]) -> String {
    format!("sha256:{}", sha256_hex(bytes))
}

/// Length-prefixed field writer for deterministic structured SHA-256 hashes.
pub fn sha256_write_field(hasher: &mut Sha256, value: &str) {
    let bytes = value.as_bytes();
    hasher.update((bytes.len() as u64).to_be_bytes());
    hasher.update(bytes);
}

/// Length-prefixed field writer for deterministic structured BLAKE3 hashes.
pub fn blake3_write_field(hasher: &mut blake3::Hasher, value: &[u8]) {
    hasher.update(&(value.len() as u64).to_be_bytes());
    hasher.update(value);
}

/// Pure wrapper for length-prefixed SHA-256 wire digests (`Snapshot::id`).
#[derive(Default)]
pub struct Sha256Builder {
    inner: Sha256,
}

impl Sha256Builder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn field(&mut self, value: &str) {
        sha256_write_field(&mut self.inner, value);
    }

    pub fn finish_prefixed(self) -> String {
        format!("sha256:{:x}", self.inner.finalize())
    }
}

#[cfg(test)]
mod tests {
    use super::{blake3_digest, blake3_hex, blake3_prefixed, sha256_prefixed};

    #[test]
    fn hash_helpers_are_deterministic_and_formatted() {
        assert_eq!(blake3_digest(b"abc"), blake3_digest(b"abc"));
        assert_ne!(blake3_digest(b"abc"), blake3_digest(b"abd"));
        assert_eq!(blake3_hex(b"abc").len(), 64);
        assert!(blake3_prefixed(b"abc").starts_with("blake3:"));
        let sha = sha256_prefixed(b"abc");
        assert!(sha.starts_with("sha256:"));
        assert_eq!(sha.len(), 7 + 64);
    }
}
