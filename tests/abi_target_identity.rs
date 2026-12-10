//! TEST-ABI-TARGET-IDENTITY: the frozen `utiny.abi.v1` target table.
//!
//! SPEC-ABI-001 §3.2 lists exactly three supported triples. Every other triple is
//! unsupported by contract (ABI-IDENT-06), so `abi_target` must answer `None`
//! instead of guessing a convention from a partial triple match.

use utiny_core::abi::{ABI_ID, ABI_VERSION, AbiTarget, CcId, abi_target};

#[test]
fn abi_identity_constants_are_frozen() {
    assert_eq!(ABI_ID, "utiny.abi.v1");
    assert_eq!(ABI_VERSION, "1.0");
}

#[test]
fn cc_id_strings_match_the_contract_spelling() {
    assert_eq!(CcId::Aapcs64.as_str(), "aapcs64");
    assert_eq!(CcId::Sysv64.as_str(), "sysv64");
    assert_eq!(CcId::WasmAbi.as_str(), "wasm_abi");
}

#[test]
fn aarch64_apple_darwin_is_aapcs64_little_endian_64_bit() {
    assert_eq!(
        abi_target("aarch64-apple-darwin"),
        Some(AbiTarget {
            triple: "aarch64-apple-darwin",
            cc_id: CcId::Aapcs64,
            endianness: "little",
            pointer_width: 8,
        })
    );
}

#[test]
fn x86_64_unknown_linux_gnu_is_sysv64_little_endian_64_bit() {
    assert_eq!(
        abi_target("x86_64-unknown-linux-gnu"),
        Some(AbiTarget {
            triple: "x86_64-unknown-linux-gnu",
            cc_id: CcId::Sysv64,
            endianness: "little",
            pointer_width: 8,
        })
    );
}

#[test]
fn wasm32_unknown_unknown_is_wasm_abi_little_endian_32_bit() {
    assert_eq!(
        abi_target("wasm32-unknown-unknown"),
        Some(AbiTarget {
            triple: "wasm32-unknown-unknown",
            cc_id: CcId::WasmAbi,
            endianness: "little",
            pointer_width: 4,
        })
    );
}

#[test]
fn every_other_triple_is_unsupported() {
    for triple in [
        "x86_64-apple-darwin",
        "i686-unknown-linux-gnu",
        "wasm64-unknown-unknown",
        "",
    ] {
        assert_eq!(
            abi_target(triple),
            None,
            "triple {triple:?} must be rejected, not approximated"
        );
    }
}

// 2026-12-10: aarch64-unknown-linux-gnu joined the identity table after the
// container gate measured its layout with the verify-image clang (ABI-IDENT-06
// revision; previously this triple was asserted unsupported).
#[test]
fn aarch64_linux_is_aapcs64_little_pointer8() {
    let target = abi_target("aarch64-unknown-linux-gnu").expect("supported since 2026-12-10");
    assert_eq!(target.cc_id, utiny_core::abi::CcId::Aapcs64);
    assert_eq!(target.endianness, "little");
    assert_eq!(target.pointer_width, 8);
}

#[test]
fn cc_id_serializes_as_snake_case() {
    assert_eq!(
        serde_json::to_string(&CcId::Aapcs64).expect("serialize aapcs64"),
        "\"aapcs64\""
    );
    assert_eq!(
        serde_json::to_string(&CcId::Sysv64).expect("serialize sysv64"),
        "\"sysv64\""
    );
    assert_eq!(
        serde_json::to_string(&CcId::WasmAbi).expect("serialize wasm_abi"),
        "\"wasm_abi\""
    );
}
#[test]
fn supported_triples_are_the_contract_list() {
    assert_eq!(
        utiny_core::abi::SUPPORTED_TARGET_TRIPLES,
        [
            "aarch64-apple-darwin",
            "wasm32-unknown-unknown",
            "x86_64-unknown-linux-gnu",
            "aarch64-unknown-linux-gnu",
        ]
    );
}

#[test]
fn codegen_profiles_cover_exactly_the_supported_triples() {
    let arm = utiny_core::abi::abi_codegen_profile("aarch64-apple-darwin")
        .expect("arm64 profile must exist");
    assert_eq!(arm.triple, "aarch64-apple-darwin");
    assert_eq!(
        arm.datalayout,
        "e-m:o-p270:32:32-p271:32:32-p272:64:64-i64:64-i128:128-n32:64-S128-Fn32"
    );
    let x86 = utiny_core::abi::abi_codegen_profile("x86_64-unknown-linux-gnu")
        .expect("x86_64 profile must exist");
    assert_eq!(x86.triple, "x86_64-unknown-linux-gnu");
    assert_eq!(
        x86.datalayout,
        "e-m:e-p270:32:32-p271:32:32-p272:64:64-i64:64-i128:128-f80:128-n8:16:32:64-S128"
    );
    let wasm = utiny_core::abi::abi_codegen_profile("wasm32-unknown-unknown")
        .expect("wasm32 profile must exist");
    assert_eq!(wasm.triple, "wasm32-unknown-unknown");
    assert_eq!(
        wasm.datalayout,
        "e-m:e-p:32:32-p10:8:8-p20:8:8-i64:64-i128:128-n32:64-S128-ni:1:10:20"
    );
    // 2026-12-10: measured with the rust:1.85 verify image clang.
    let arm_linux = utiny_core::abi::abi_codegen_profile("aarch64-unknown-linux-gnu")
        .expect("aarch64 linux profile must exist");
    assert_eq!(arm_linux.triple, "aarch64-unknown-linux-gnu");
    assert_eq!(
        arm_linux.datalayout,
        "e-m:e-i8:8:32-i16:16:32-i64:64-i128:128-n32:64-S128"
    );
    for triple in ["x86_64-apple-darwin", "wasm64-unknown-unknown", ""] {
        assert!(
            utiny_core::abi::abi_codegen_profile(triple).is_none(),
            "codegen profile must not approximate {triple:?}"
        );
    }
}
