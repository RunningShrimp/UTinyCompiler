//! Unified target specification and `utiny.abi.v1` identity table (SPEC-ABI-001 §3.2).
//!
//! Only explicitly measured targets are supported; unknown triples return `None`
//! instead of guessing or leaking host `cfg(target_os)` assumptions.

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
    WasmAbi,
}

impl CcId {
    /// Stable spelling used in ABI records and manifests.
    pub fn as_str(self) -> &'static str {
        match self {
            CcId::Aapcs64 => "aapcs64",
            CcId::Sysv64 => "sysv64",
            CcId::WasmAbi => "wasm_abi",
        }
    }
}

/// Unified pure target specification consumed by ABI layout, preprocessor, and codegen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TargetSpec {
    pub triple: &'static str,
    pub arch: &'static str,
    pub os: &'static str,
    pub abi: &'static str,
    pub cc_id: CcId,
    pub endianness: &'static str,
    pub pointer_width: u8,
    pub datalayout: &'static str,
}

impl TargetSpec {
    /// Exact lookup into the supported target table; unknown triples stay `None`.
    pub fn from_triple(triple: &str) -> Option<Self> {
        match triple {
            "aarch64-apple-darwin" => Some(Self {
                triple: "aarch64-apple-darwin",
                arch: "aarch64",
                os: "darwin",
                abi: "macho",
                cc_id: CcId::Aapcs64,
                endianness: "little",
                pointer_width: 8,
                datalayout: "e-m:o-p270:32:32-p271:32:32-p272:64:64-i64:64-i128:128-n32:64-S128-Fn32",
            }),
            "x86_64-unknown-linux-gnu" => Some(Self {
                triple: "x86_64-unknown-linux-gnu",
                arch: "x86_64",
                os: "linux",
                abi: "gnu",
                cc_id: CcId::Sysv64,
                endianness: "little",
                pointer_width: 8,
                datalayout: "e-m:e-p270:32:32-p271:32:32-p272:64:64-i64:64-i128:128-f80:128-n8:16:32:64-S128",
            }),
            "wasm32-unknown-unknown" => Some(Self {
                triple: "wasm32-unknown-unknown",
                arch: "wasm32",
                os: "unknown",
                abi: "wasm",
                cc_id: CcId::WasmAbi,
                endianness: "little",
                pointer_width: 4,
                datalayout: "e-m:e-p:32:32-p10:8:8-p20:8:8-i64:64-i128:128-n32:64-S128-ni:1:10:20",
            }),
            "aarch64-unknown-linux-gnu" => Some(Self {
                triple: "aarch64-unknown-linux-gnu",
                arch: "aarch64",
                os: "linux",
                abi: "gnu",
                cc_id: CcId::Aapcs64,
                endianness: "little",
                pointer_width: 8,
                datalayout: "e-m:e-i8:8:32-i16:16:32-i64:64-i128:128-n32:64-S128",
            }),
            _ => None,
        }
    }

    pub fn is_apple(self) -> bool {
        self.os == "darwin"
    }

    pub fn is_linux(self) -> bool {
        self.os == "linux"
    }

    pub fn is_wasm(self) -> bool {
        self.arch == "wasm32"
    }
}

/// Identity record of a supported target (SPEC-ABI-001 §3.2 compatibility projection).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AbiTarget {
    pub triple: &'static str,
    pub cc_id: CcId,
    pub endianness: &'static str,
    pub pointer_width: u8,
}

/// Look up the target identity table of SPEC-ABI-001 §3.2.
pub fn abi_target(triple: &str) -> Option<AbiTarget> {
    TargetSpec::from_triple(triple).map(|s| AbiTarget {
        triple: s.triple,
        cc_id: s.cc_id,
        endianness: s.endianness,
        pointer_width: s.pointer_width,
    })
}

/// Triples in the v1 identity table, in contract order.
pub const SUPPORTED_TARGET_TRIPLES: [&str; 4] = [
    "aarch64-apple-darwin",
    "wasm32-unknown-unknown",
    "x86_64-unknown-linux-gnu",
    "aarch64-unknown-linux-gnu",
];

/// Codegen triple and LLVM datalayout companion record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AbiCodegenProfile {
    pub triple: &'static str,
    pub datalayout: &'static str,
}

/// Look up the codegen profile of a supported target; unsupported triples stay `None`.
pub fn abi_codegen_profile(triple: &str) -> Option<AbiCodegenProfile> {
    TargetSpec::from_triple(triple).map(|s| AbiCodegenProfile {
        triple: s.triple,
        datalayout: s.datalayout,
    })
}

/// ABI-SYM-01: longest exported symbol accepted, in bytes.
pub const MAX_SYMBOL_LEN: usize = 255;

/// ABI-SYM-01: `[A-Za-z_][A-Za-z0-9_]{0,254}`.
pub fn is_valid_c_symbol(symbol: &str) -> bool {
    let bytes = symbol.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= MAX_SYMBOL_LEN
        && (bytes[0].is_ascii_alphabetic() || bytes[0] == b'_')
        && bytes[1..]
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
}

/// ABI-SYM-02: prefixes reserved for compiler-generated helpers and the runtime.
const RESERVED_EXPORT_PREFIXES: [&str; 3] = ["utiny_rt_", "utiny_", "llvm."];

/// The reserved prefix a symbol starts with, if any (ABI-SYM-02).
pub fn reserved_export_prefix(symbol: &str) -> Option<&'static str> {
    RESERVED_EXPORT_PREFIXES
        .iter()
        .copied()
        .find(|prefix| symbol.starts_with(prefix))
}
