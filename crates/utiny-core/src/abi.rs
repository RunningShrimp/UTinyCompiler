//! `utiny.abi.v1` target identity table (SPEC-ABI-001 §3.2).
//!
//! Only the two measured targets are supported. Anything else is unsupported by
//! contract (ABI-IDENT-06) and must stay `None` instead of being approximated.

use serde::{Deserialize, Serialize};

/// ABI identity written into cross-module boundaries.
pub const ABI_ID: &str = "utiny.abi.v1";

/// Major/minor ABI version; any layout or calling-convention change bumps it.
pub const ABI_VERSION: &str = "1.0";

/// Calling convention of a supported target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CcId {
    Aapcs64,
    Sysv64,
}

impl CcId {
    /// Stable spelling used in ABI records and manifests.
    pub fn as_str(self) -> &'static str {
        match self {
            CcId::Aapcs64 => "aapcs64",
            CcId::Sysv64 => "sysv64",
        }
    }
}

/// Identity record of a supported target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AbiTarget {
    pub triple: &'static str,
    pub cc_id: CcId,
    pub endianness: &'static str,
    pub pointer_width: u8,
}

/// Look up the target identity table of SPEC-ABI-001 §3.2.
///
/// The match is exact: a triple that is not listed is unsupported, so no
/// partial-triple heuristics are applied here.
pub fn abi_target(triple: &str) -> Option<AbiTarget> {
    match triple {
        "aarch64-apple-darwin" => Some(AbiTarget {
            triple: "aarch64-apple-darwin",
            cc_id: CcId::Aapcs64,
            endianness: "little",
            pointer_width: 8,
        }),
        "x86_64-unknown-linux-gnu" => Some(AbiTarget {
            triple: "x86_64-unknown-linux-gnu",
            cc_id: CcId::Sysv64,
            endianness: "little",
            pointer_width: 8,
        }),
        _ => None,
    }
}
