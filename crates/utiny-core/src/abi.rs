//! `utiny.abi.v1` target identity table (SPEC-ABI-001 §3.2).
//!
//! Only the measured targets are supported. Anything else is unsupported by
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
        "wasm32-unknown-unknown" => Some(AbiTarget {
            triple: "wasm32-unknown-unknown",
            cc_id: CcId::WasmAbi,
            endianness: "little",
            pointer_width: 4,
        }),
        // Added 2026-12-10 after the container gate (aarch64 Linux) proved the
        // AAPCS64 layout identical to the darwin row; measured with the
        // rust:1.85 verify image clang (docs/acceptance/evidence/).
        "aarch64-unknown-linux-gnu" => Some(AbiTarget {
            triple: "aarch64-unknown-linux-gnu",
            cc_id: CcId::Aapcs64,
            endianness: "little",
            pointer_width: 8,
        }),
        _ => None,
    }
}

/// Triples in the v1 identity table, in contract order.
pub const SUPPORTED_TARGET_TRIPLES: [&str; 4] = [
    "aarch64-apple-darwin",
    "wasm32-unknown-unknown",
    "x86_64-unknown-linux-gnu",
    "aarch64-unknown-linux-gnu",
];

/// The codegen spelling of a supported target: the triple written into emitted
/// LLVM IR plus its datalayout string.
///
/// The identity table stays exact; this companion record is what the native
/// pipeline stamps into the module so a cross object matches the -target it is
/// compiled with. The native values were measured 2026-12-07 with Apple clang
/// 21.0.0 (docs/acceptance/evidence/abi-clang-baseline-2026-12-07.md); the
/// wasm32 layout was measured 2026-12-09 with the same clang.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AbiCodegenProfile {
    /// Triple written into the module header.
    pub triple: &'static str,
    /// Datalayout string of that triple.
    pub datalayout: &'static str,
}

/// Look up the codegen profile of a supported target; unsupported triples stay
/// `None` exactly like [`abi_target`].
pub fn abi_codegen_profile(triple: &str) -> Option<AbiCodegenProfile> {
    match triple {
        "aarch64-apple-darwin" => Some(AbiCodegenProfile {
            triple: "aarch64-apple-darwin",
            datalayout: "e-m:o-p270:32:32-p271:32:32-p272:64:64-i64:64-i128:128-n32:64-S128-Fn32",
        }),
        "x86_64-unknown-linux-gnu" => Some(AbiCodegenProfile {
            triple: "x86_64-unknown-linux-gnu",
            datalayout: "e-m:e-p270:32:32-p271:32:32-p272:64:64-i64:64-i128:128-f80:128-n8:16:32:64-S128",
        }),
        "wasm32-unknown-unknown" => Some(AbiCodegenProfile {
            triple: "wasm32-unknown-unknown",
            datalayout: "e-m:e-p:32:32-p10:8:8-p20:8:8-i64:64-i128:128-n32:64-S128-ni:1:10:20",
        }),
        // Measured 2026-12-10 with the rust:1.85 verify image clang
        // (`clang --target=aarch64-unknown-linux-gnu -S -emit-llvm`).
        "aarch64-unknown-linux-gnu" => Some(AbiCodegenProfile {
            triple: "aarch64-unknown-linux-gnu",
            datalayout: "e-m:e-i8:8:32-i16:16:32-i64:64-i128:128-n32:64-S128",
        }),
        _ => None,
    }
}

/// ABI-SYM-01: longest exported symbol accepted, in bytes.
pub const MAX_SYMBOL_LEN: usize = 255;

/// ABI-SYM-01: [A-Za-z_][A-Za-z0-9_]{0,254}.
///
/// The grammar is shared by the linker boundary checker (extern imports) and
/// module verification (public exports), so both surfaces agree on what a
/// legal symbol is.
pub fn is_valid_c_symbol(symbol: &str) -> bool {
    let bytes = symbol.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= MAX_SYMBOL_LEN
        && (bytes[0].is_ascii_alphabetic() || bytes[0] == b'_')
        && bytes[1..]
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
}

/// ABI-SYM-02: prefixes reserved for compiler-generated helpers and the
/// runtime. Ordered longest first so the reported prefix is the specific one.
const RESERVED_EXPORT_PREFIXES: [&str; 3] = ["utiny_rt_", "utiny_", "llvm."];

/// The reserved prefix a symbol starts with, if any (ABI-SYM-02).
pub fn reserved_export_prefix(symbol: &str) -> Option<&'static str> {
    RESERVED_EXPORT_PREFIXES
        .iter()
        .copied()
        .find(|prefix| symbol.starts_with(prefix))
}
