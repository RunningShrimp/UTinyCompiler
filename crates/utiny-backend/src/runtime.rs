//! Modular on-demand native static runtime (`SPEC-NATIVE-001` AC-NATIVE-05).
//!
//! Phase 1 M2 delivers the `Core` component: an embedded, deterministic C11
//! source compiled lazily by the host `clang` into `<cache-dir>/v4/rt/` and
//! linked strictly on demand. Pure scalar C programs with `--safety-checks off`
//! link **zero** utiny runtime archives.

use std::collections::BTreeSet;

use sha2::{Digest, Sha256};
use utiny_ir::v2::inst::{CastMode, InstructionV2, StdlibBuiltinOp};
use utiny_ir::v2::{IntOp, ProgramIrV2};

/// Modular runtime components linked strictly on demand.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum RuntimeComponent {
    /// No runtime at all (pure C11/C23 straight-line code with `--safety-checks off`).
    None,
    /// Core traps, bounds checks, string/format/parse/utf8 helpers and unified abort reporting.
    Core,
    /// Go slices, strings, maps, interfaces, channels, cooperative goroutines and defer/panic (Phase 1 M3).
    Go,
    /// ADR-017 0.7 polyglot extensions (Rc / RefCell / exceptions / DynValue / BigInt) (Phase 1 M3).
    Poly,
}

impl RuntimeComponent {
    pub fn archive_name(self) -> &'static str {
        match self {
            Self::None => "libutiny_rt_none.a",
            Self::Core => "libutiny_rt_core.a",
            Self::Go => "libutiny_rt_go.a",
            Self::Poly => "libutiny_rt_poly.a",
        }
    }

    /// Embedded C11 source for the component (`None` carries no runtime
    /// source; `Core`/`Go`/`Poly` embed theirs).
    pub fn c_source(self) -> Option<&'static str> {
        match self {
            Self::Core => Some(RT_CORE_C_SOURCE),
            Self::Go => Some(RT_GO_C_SOURCE),
            Self::Poly => Some(RT_POLY_C_SOURCE),
            _ => None,
        }
    }
}

/// Scans a whole verified program and determines which runtime components must be linked.
pub fn required_components(
    program: &ProgramIrV2,
    safety_checks: bool,
) -> BTreeSet<RuntimeComponent> {
    let mut comps = BTreeSet::new();
    for f in &program.functions {
        for b in &f.blocks {
            for inst in &b.instructions {
                match inst {
                    // String & UTF-8 helpers live in rt_core
                    InstructionV2::StringConcatAt { .. } | InstructionV2::StringSliceAt { .. } => {
                        comps.insert(RuntimeComponent::Core);
                    }
                    // String comparisons use rt_core helpers
                    InstructionV2::CompareAt { ty, .. }
                        if matches!(
                            program.type_table.get(program.type_table.unwrap_named(*ty)),
                            Some(utiny_ir::v2::TypeKind::String)
                        ) =>
                    {
                        comps.insert(RuntimeComponent::Core);
                    }
                    InstructionV2::BuiltinAt {
                        op:
                            StdlibBuiltinOp::FormatI64
                            | StdlibBuiltinOp::FormatU64
                            | StdlibBuiltinOp::FormatF64
                            | StdlibBuiltinOp::FormatF64Prec
                            | StdlibBuiltinOp::ParseI64
                            | StdlibBuiltinOp::ParseF64
                            | StdlibBuiltinOp::Utf8CharLen
                            | StdlibBuiltinOp::Utf8DecodeChar
                            | StdlibBuiltinOp::Utf8EncodeChar,
                        ..
                    } => {
                        comps.insert(RuntimeComponent::Core);
                    }
                    // Go runtime: deterministic ordered maps, interfaces, channels & scheduler
                    InstructionV2::MapMake { .. }
                    | InstructionV2::MapGetAt { .. }
                    | InstructionV2::MapSetAt { .. }
                    | InstructionV2::MapDeleteAt { .. }
                    | InstructionV2::MapLen(_)
                    | InstructionV2::MapEntriesAt { .. }
                    | InstructionV2::MakeInterface { .. }
                    | InstructionV2::WidenInterface { .. }
                    | InstructionV2::CallInterfaceAt { .. }
                    | InstructionV2::TypeAssertAt { .. }
                    | InstructionV2::InterfaceTypeId(_)
                    | InstructionV2::ChanMakeAt { .. }
                    | InstructionV2::ChanSendAt { .. }
                    | InstructionV2::ChanRecvAt { .. }
                    | InstructionV2::ChanCloseAt { .. }
                    | InstructionV2::ChanLen(_)
                    | InstructionV2::ChanCap(_)
                    | InstructionV2::SpawnGoroutineDirect { .. }
                    | InstructionV2::SpawnGoroutineIndirect { .. }
                    | InstructionV2::SelectAt { .. } => {
                        comps.insert(RuntimeComponent::Go);
                        // channel nil-guards and nil-iface traps live in rt_core
                        if safety_checks {
                            comps.insert(RuntimeComponent::Core);
                        }
                    }
                    // defer / panic / structured exceptions / cleanups (rt_go unwind machinery)
                    InstructionV2::DeferPush { .. }
                    | InstructionV2::DeferRun { .. }
                    | InstructionV2::PanicAt { .. }
                    | InstructionV2::Recover { .. }
                    | InstructionV2::TryPush { .. }
                    | InstructionV2::TryPop
                    | InstructionV2::ThrowAt { .. }
                    | InstructionV2::CatchValue { .. }
                    | InstructionV2::RethrowAt { .. }
                    | InstructionV2::ClearException
                    | InstructionV2::CleanupPush { .. } => {
                        comps.insert(RuntimeComponent::Go);
                        if safety_checks {
                            comps.insert(RuntimeComponent::Core);
                        }
                    }
                    // Rc / RefCell (rt_poly)
                    InstructionV2::RcNewAt { .. }
                    | InstructionV2::RcClone { .. }
                    | InstructionV2::RcDropAt { .. }
                    | InstructionV2::RcDerefAt { .. }
                    | InstructionV2::RcAsPtrAt { .. }
                    | InstructionV2::RcStrongCount { .. }
                    | InstructionV2::RefCellNewAt { .. }
                    | InstructionV2::RefCellBorrowAt { .. }
                    | InstructionV2::RefCellReleaseAt { .. } => {
                        comps.insert(RuntimeComponent::Poly);
                        if safety_checks {
                            comps.insert(RuntimeComponent::Core);
                        }
                    }
                    // DynValue object model (rt_poly): boxing, dynamic ops, containers.
                    InstructionV2::DynBox { .. }
                    | InstructionV2::DynUnboxAt { .. }
                    | InstructionV2::DynConst { .. }
                    | InstructionV2::DynUnaryAt { .. }
                    | InstructionV2::DynBinaryAt { .. }
                    | InstructionV2::DynContainerAt { .. } => {
                        comps.insert(RuntimeComponent::Poly);
                        if safety_checks {
                            comps.insert(RuntimeComponent::Core);
                        }
                    }
                    // TaggedEnum runtime tag checks live in rt_core
                    InstructionV2::TaggedEnumPayloadAt { .. } if safety_checks => {
                        comps.insert(RuntimeComponent::Core);
                    }
                    // TaggedEnum make/tag are pure compute; no runtime needed
                    InstructionV2::MakeTaggedEnum { .. } | InstructionV2::TaggedEnumTag { .. } => {}
                    // Trap-capable instructions require rt_core when safety checks are enabled
                    InstructionV2::IntOpAt { op, overflow, .. } if safety_checks => {
                        if matches!(
                            (op, overflow),
                            (IntOp::Div, _) | (IntOp::Rem, _) | (IntOp::Shl, _) | (IntOp::Shr, _)
                        ) || matches!(overflow, utiny_ir::v2::OverflowMode::Checked)
                        {
                            comps.insert(RuntimeComponent::Core);
                        }
                    }
                    InstructionV2::CastAt { mode, .. } => {
                        if matches!(
                            mode,
                            CastMode::RunesToString
                                | CastMode::StringToRunes
                                | CastMode::RuneToString
                        ) || (safety_checks && matches!(mode, CastMode::FloatToIntC11))
                        {
                            comps.insert(RuntimeComponent::Core);
                        }
                    }
                    InstructionV2::IndexArrayAt { .. }
                    | InstructionV2::SetArrayElemAt { .. }
                    | InstructionV2::SliceGetAt { .. }
                    | InstructionV2::SliceSetAt { .. }
                    | InstructionV2::SliceSubAt { .. }
                    | InstructionV2::StringIndexAt { .. }
                        if safety_checks =>
                    {
                        comps.insert(RuntimeComponent::Core);
                    }
                    InstructionV2::LoadPtrAt { .. } | InstructionV2::StorePtrAt { .. }
                        if safety_checks =>
                    {
                        comps.insert(RuntimeComponent::Core);
                    }
                    _ => {}
                }
            }
        }
    }
    comps
}

/// Computes the deterministic cache key for a lazily compiled runtime archive.
/// Binds `(component, runtime_src_digest, cc_fingerprint, target_triple, opt_level, safety, sanitizers)`.
pub fn runtime_cache_key(
    component: RuntimeComponent,
    cc_fingerprint: &str,
    target_triple: &str,
    opt_level: u8,
    safety_checks: bool,
    sanitizers: &[String],
) -> String {
    let src_digest = component
        .c_source()
        .map(|src| format!("{:x}", Sha256::digest(src.as_bytes())))
        .unwrap_or_default();
    let material = format!(
        "utiny.rt.v3|{}|{}|{}|{}|O{}|safety={}|san={}",
        component.archive_name(),
        src_digest,
        cc_fingerprint,
        target_triple,
        opt_level,
        safety_checks,
        sanitizers.join(",")
    );
    let digest = Sha256::digest(material.as_bytes());
    format!("{:x}", digest)
}

/// Embedded deterministic C11 source of `libutiny_rt_core`.
///
/// All helpers are pure-compute (no host clock / no randomness / no env reads);
/// trap handlers print a deterministic marker to stderr and `exit(1)`.
pub const RT_CORE_C_SOURCE: &str = include_str!("../resources/rt_core.c");

/// Embedded deterministic C11 source of `libutiny_rt_go` (maps, interfaces;
/// channels/scheduler/defer land in the same component).
pub const RT_GO_C_SOURCE: &str = include_str!("../resources/rt_go.c");

/// Embedded deterministic C11 source of `libutiny_rt_poly` (Rc / RefCell;
/// tagged-enum helpers and DynValue/BigInt land in the same component).
pub const RT_POLY_C_SOURCE: &str = include_str!("../resources/rt_poly.c");

#[cfg(test)]
mod tests {
    use super::{RuntimeComponent, runtime_cache_key};

    #[test]
    fn runtime_cache_key_differentiates_sanitizers() {
        let none = runtime_cache_key(
            RuntimeComponent::Core,
            "cc-fp",
            "x86_64-unknown-linux-gnu",
            2,
            true,
            &[],
        );
        let asan = runtime_cache_key(
            RuntimeComponent::Core,
            "cc-fp",
            "x86_64-unknown-linux-gnu",
            2,
            true,
            &["address".to_owned()],
        );
        let asan_ubsan = runtime_cache_key(
            RuntimeComponent::Core,
            "cc-fp",
            "x86_64-unknown-linux-gnu",
            2,
            true,
            &["address".to_owned(), "undefined".to_owned()],
        );
        assert_ne!(none, asan);
        assert_ne!(asan, asan_ubsan);
        assert_eq!(
            asan,
            runtime_cache_key(
                RuntimeComponent::Core,
                "cc-fp",
                "x86_64-unknown-linux-gnu",
                2,
                true,
                &["address".to_owned()],
            )
        );
    }
}
