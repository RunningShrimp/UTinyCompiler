mod body;
pub mod packages;

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::ops::Range;
use std::path::Path;
use utiny_core::diagnostic::{
    Diagnostic, DiagnosticLimits, DiagnosticResult, RelatedSpan, SourceSpan,
};
use utiny_core::diagnostic_bag::DiagnosticBag;
use utiny_core::numerics::{
    BigInt, DATA_MODEL_VERSION, ExactFloat, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION,
};
use utiny_core::project::GO1_PROFILE;
use utiny_core::source::{CapturedFile, digest_bytes};
use utiny_frontend_spi::facts::{AnalysisFacts, EntityKind};
use utiny_frontend_spi::{BodyCacheV2, CachedBodyV2, LexCache, TokenSpans};
use utiny_ir::v2::inst::{
    BlockIrV2, FunctionIrV2, ITableDef, InstructionV2, ProgramIrV2, SelectCaseOp, TerminatorV2,
};
use utiny_ir::v2::types::{
    ChanDir, IntWidth, InterfaceMethodSig, MAX_BY_VALUE_AGGREGATE_BYTES, NominalId, Qualifiers,
    StructFieldDef, TypeId, TypeKind, TypeTable,
};

mod capture_raw_func_fn;
mod capture_type_until_fn;
mod compile_merged_workspace_with_cache_fn;
mod compile_with_cache_bag_inner_fn;
mod consume_type_with_templates;
mod function_decl;
mod go_standard_mode;
mod matches_interface_type_terms;
mod parse_const_decl_fn;
mod parse_generic_type_params_fn;
mod parse_interface_type_fn;
mod parse_named_struct_type_with_templates_fn;
mod parse_type_with_resolver_and_templates_fn;
mod resolve_promoted_struct_field_path;
mod resolve_selector;
mod restore_tokens_fn;
mod sync_go_top_level_fn;
mod synthesize_method_wrapper;
mod tokenize_fn;

use capture_raw_func_fn::{
    ParsedFile, RawConstDecl, RawVarDecl, capture_raw_func, check_package, declaration_environment,
    parse_var_decl, require_main,
};
pub(crate) use capture_type_until_fn::instantiate_generic_type_struct_with_templates;
use capture_type_until_fn::{
    capture_type_expr_tokens, capture_type_until, parse_named_struct_type, resolve_one_type,
    strip_pkg_mangle_prefix,
};
pub use compile_merged_workspace_with_cache_fn::{
    compile_check_bag, compile_merged_workspace_bag, compile_merged_workspace_with_cache,
    compile_merged_workspace_with_mode_bag, compile_unit_package_bag, compile_with_cache_bag,
};
use compile_with_cache_bag_inner_fn::compile_with_cache_bag_inner;
use consume_type_with_templates::insert_semicolon;
pub(crate) use function_decl::Cursor;
pub(crate) use go_standard_mode::{
    GenericFuncTemplate, GenericMethodTemplate, GenericTemplates, GenericTypeParam,
    GenericTypeTemplate, GoInterfaceDef, GoInterfaceMethod, GoNamedDef, GoStructDef, GoStructField,
    GoType, GoTypeEnv, MethodSigInfo,
};
pub use go_standard_mode::{Go1Result, GoStandardMode};
pub(crate) use parse_const_decl_fn::{FunctionDecl, Parameter, ReceiverSpec, Token};
use parse_const_decl_fn::{
    capture_optional_const_type, consume_until_semicolon_or_rparen, parse_const_decl,
};
use parse_generic_type_params_fn::{parse_generic_type_params, try_parse_generic_func_or_method};
use parse_interface_type_fn::{parse_func_type_sig_with_resolver, parse_interface_type};
use parse_named_struct_type_with_templates_fn::{
    parse_named_struct_type_with_templates, parse_type_with_resolver,
};
use parse_type_with_resolver_and_templates_fn::{
    RawFuncTokens, parse_type_with_resolver_and_templates, resolve_type_name,
};
pub(crate) use parse_type_with_resolver_and_templates_fn::{align_up, parse_go_array_len};
pub(crate) use resolve_selector::{ConstDef, ConstValue};
pub use resolve_selector::{
    analyze_project, compile_merged_workspace, compile_project, compile_with_cache,
};
use restore_tokens_fn::restore_tokens;
pub(crate) use restore_tokens_fn::tokenize_bag;
use sync_go_top_level_fn::{
    RawTypeDecl, cached_v2_valid_for_env, parse_raw_type_decl, resolve_type_declarations_bag,
    sync_go_top_level,
};
pub(crate) use tokenize_fn::{go1_error, is_identifier, tokenize};
use tokenize_fn::{is_keyword, starts_identifier};
