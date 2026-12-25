//! Entry-less unlinked options: the only lane that maps the manifest
//! `stdlib` flag onto `CodegenOptions.freestanding` and the downstream
//! `-ffreestanding` compile flag (r19-c3). Whole-program routes (`--emit exe`
//! included) keep the hosted defaults even when the manifest sets
//! `stdlib=false`.

use utiny_core::diagnostic::DiagnosticResult;

use super::native_build_options::NativeBuildOptions;
use crate::driver::{ToolchainDriver, ToolchainOptions};
use crate::spi::CodegenOptions;

pub(super) fn unlinked_codegen_options(opts: &NativeBuildOptions) -> CodegenOptions {
    CodegenOptions {
        debug: opts.debug,
        safety_checks: opts.safety_checks,
        opt_level: opts.opt_level,
        sources: opts.sources.clone(),
        target_triple: opts.target_triple.clone(),
        freestanding: opts.freestanding,
    }
}

/// Driver for the entry-less LIR route: carries the lane's freestanding flag.
pub(super) fn discover_driver_unlinked(
    opts: &NativeBuildOptions,
) -> DiagnosticResult<ToolchainDriver> {
    ToolchainDriver::discover(ToolchainOptions {
        cc_override: opts.cc_override.clone(),
        linker_override: opts.linker_override.clone(),
        target_triple_override: opts.target_triple.clone(),
        cc_args: opts.cc_args.clone(),
        freestanding: opts.freestanding,
        ..ToolchainOptions::default()
    })
}
