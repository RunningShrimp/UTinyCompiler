/// 64-bit FNV-1a content fingerprint (stable, dependency-free).
const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

pub fn fingerprint_bytes(bytes: &[u8]) -> u64 {
    let mut hash = FNV_OFFSET;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(FNV_PRIME);
    }
    hash
}

pub fn fingerprint_str(text: &str) -> u64 {
    fingerprint_bytes(text.as_bytes())
}

/// Identity of one input plus the content fingerprint observed at query time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InputStamp {
    pub input_id: String,
    pub fingerprint: u64,
}

impl InputStamp {
    pub fn new(input_id: impl Into<String>, fingerprint: u64) -> Self {
        Self {
            input_id: input_id.into(),
            fingerprint,
        }
    }
}
