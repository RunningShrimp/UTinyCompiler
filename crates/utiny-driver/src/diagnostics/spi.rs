use super::support::*;
use super::*;

// 6. SPI registration and conformance
pub(super) fn add_spi_rules(reg: &mut ExplainRegistry) {
    // SPI

    register_general(
        reg,
        &[
            (
                "E-SPI-DUPLICATE-PROFILE",
                "project_config",
                "project_input",
                "duplicate language profile registered in SPI",
                "each `LanguageFrontend` registered in `FrontendRegistry` must declare a unique `profile` identifier",
                ALL_PROFILES,
                "inspect",
                "language_profiles",
            ),
            (
                "E-SPI-MODE",
                "compiler_limitation",
                "project_input",
                "frontend does not support requested compilation mode",
                "verify `ProfileDescriptor` capabilities before invoking workspace or modular compilation modes",
                ALL_PROFILES,
                "capabilities",
                "language_profile",
            ),
        ],
    );
}
