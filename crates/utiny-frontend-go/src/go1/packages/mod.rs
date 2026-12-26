use super::{Token, go1_error, is_identifier, tokenize, tokenize_bag};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use utiny_base::diagnostic::{Diagnostic, DiagnosticLimits, DiagnosticResult, SourceSpan};
use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_base::source::{CapturedFile, digest_bytes};
use utiny_base::workspace_model::WorkspaceSnapshot;
use utiny_frontend_spi::graph::{find_cycles, topo_layers_deps_first};

mod collect_top_level_decls_fn;
mod import_spec;
mod is_exported_fn;
mod prepare_multi_package_go1_bag_fn;
mod remap_diagnostic_spans_fn;
mod rewrite_go_file_fn;

use collect_top_level_decls_fn::collect_top_level_decls;
pub use import_spec::{
    ImportSpec, MultiPackagePlan, PackageHeader, SpanMap, is_known_virtual_go_stdlib,
    is_unsupported_host_go_stdlib, prepare_multi_package_go1, scan_workspace_go_packages,
    scan_workspace_go_packages_bag,
};
use is_exported_fn::is_exported;
pub use is_exported_fn::make_source_span;
pub use prepare_multi_package_go1_bag_fn::prepare_multi_package_go1_bag;
pub use remap_diagnostic_spans_fn::remap_diagnostic_spans;
use remap_diagnostic_spans_fn::{collect_exported_interface, parse_pkg_and_imports};
use rewrite_go_file_fn::rewrite_go_file;
