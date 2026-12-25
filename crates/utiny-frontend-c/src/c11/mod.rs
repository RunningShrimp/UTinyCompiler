mod body;
pub mod stdlib_archive;

pub use preproc::CStandardMode;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use utiny_core::diagnostic::{
    Diagnostic, DiagnosticLimits, DiagnosticResult, RelatedSpan, SourceSpan,
};
use utiny_core::diagnostic_bag::DiagnosticBag;
use utiny_core::numerics::{
    BigInt, DATA_MODEL_VERSION, ExactFloat, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION,
};
use utiny_core::project::{C11_PROFILE, C11_V3_PROFILE};
use utiny_core::source::{CapturedFile, digest_bytes};
pub use utiny_frontend_cpreproc as preproc;
pub(crate) use utiny_frontend_cpreproc::c11_error;
use utiny_frontend_spi::facts::{AnalysisFacts, EntityKind};
use utiny_frontend_spi::{BodyCacheV2, CachedBodyV2, LexCache, TokenSpans};
use utiny_ir::v2::inst::{FunctionIrV2, InstructionV2, ProgramIrV2};
use utiny_ir::v2::module::{ExportFunc, ImportFunc, ModuleIrV2};
use utiny_ir::v2::types::{
    BitFieldSpec, FloatWidth, IntWidth, MAX_BY_VALUE_AGGREGATE_BYTES, NominalId, Qualifiers,
    StructFieldDef, StructFlexMember, TypeId, TypeKind, TypeTable, UnionFieldDef,
};

mod attr_capture;
mod c11_enum_scope_fn;
mod c11_env_lookup;
mod c11_result;
mod c11_tag_scope_fn;
mod c11_type;
mod c11_type_entry_fn;
mod c11_type_env;
mod c11_type_env_display_fn;
mod c11_va_list_type;
mod canonical_keyword_fn;
mod compile_single_tu_module_bag_fn;
mod compile_tu_module_with_mode_bag_fn;
mod compile_with_cache_bag_fn;
mod count_init_items_fn;
mod global_var_decl;
mod incomplete_record_guard_fn;
mod incomplete_record_ir_fn;
mod is_type_specifier_start_fn;
mod parse_abstract_type_name_fn;
mod parse_array_suffixes_fn;
mod parse_c11_int_literal_fn;
mod parse_c23_attributes_fn;
mod parse_const_eq_fn;
mod parse_const_ternary_fn;
mod parse_const_unary_fn;
mod parse_const_val;
mod parse_declaration_attribute_fn;
mod parse_declarator_impl_fn;
mod parse_enum_specifier_fn;
mod parse_fn_param_list_fn;
mod parse_struct_specifier_fn;
mod parse_top_level;
mod parse_type_specifier_with_quals_fn;
mod parse_typeof_expr_fn;
mod parse_union_bitfield_fn;
mod parse_union_specifier_fn;
mod predicate_summary;
mod reserved_init_name_fn;
pub(crate) use reserved_init_name_fn::reject_reserved_init_name;
mod restore_tokens_fn;
mod string_escape_decode_fn;
mod sync_c11_top_level_fn;
use string_escape_decode_fn::decode_escape_at;
mod tokenize_bag_with_mode_fn;
mod tokenize_wide_literal_fn;

pub(crate) use attr_capture::{
    TypeAttrFacts, capture_field_align, capture_type_attr_facts, member_packed_bitfield_error,
    wrap_field_aligned,
};
pub use c11_result::C11Result;
pub(crate) use c11_result::{
    C11EnumDef, C11Field, C11StructDef, C11Type, C11TypeEnv, C11UnionDef, C23Attrs, TypedefBinding,
    flex_member_elem_type,
};
pub use c11_type_entry_fn::{
    analyze_project, compile_project, compile_single_tu_module, compile_with_cache,
};
use canonical_keyword_fn::canonical_keyword;
pub use compile_single_tu_module_bag_fn::{
    compile_single_tu_module_bag, compile_tu_module_with_facts_bag,
};
pub use compile_tu_module_with_mode_bag_fn::compile_tu_module_with_mode_bag;
pub use compile_with_cache_bag_fn::compile_with_cache_bag;
use count_init_items_fn::count_unsized_array_items;
use global_var_decl::DeclParser;
pub(crate) use global_var_decl::GlobalVarDecl;
use incomplete_record_guard_fn::DeferredIncompleteRecord;
use is_type_specifier_start_fn::parse_param_declarator;
pub(crate) use is_type_specifier_start_fn::{
    collapse_fn_ptr_base, is_type_specifier_start, parse_declarator, parse_member_declarator,
    parse_pointer_stars,
};
pub(crate) use parse_array_suffixes_fn::parse_array_suffixes;
use parse_c11_int_literal_fn::cached_tokens;
pub(crate) use parse_c11_int_literal_fn::{parse_c11_float_literal, parse_c11_int_literal};
pub(crate) use parse_c23_attributes_fn::{parse_c23_attributes, parse_static_assert_decl};
pub(crate) use parse_const_eq_fn::parse_const_i128;
use parse_const_ternary_fn::parse_const_ternary;
pub(crate) use parse_const_unary_fn::choose_expr_arg_range;
use parse_const_unary_fn::{consume_trailing_quals, parse_const_u64, parse_const_unary};
use parse_const_val::ConstVal;
use parse_declaration_attribute_fn::{
    consume_declaration_attribute, consume_declaration_attribute_attrs,
    is_declaration_attribute_start, parse_leading_attrs,
};
use parse_declarator_impl_fn::parse_declarator_impl;
use parse_enum_specifier_fn::{align_up, expect_slice_sym, parse_enum_specifier};
use parse_struct_specifier_fn::parse_struct_specifier;
pub(crate) use parse_type_specifier_with_quals_fn::parse_type_specifier_with_quals;
pub(crate) use parse_typeof_expr_fn::{typeof_expr_type, typeof_expr_typed};
use parse_union_specifier_fn::parse_union_specifier;
use restore_tokens_fn::{
    decode_char_literal, is_float_text, is_keyword_for_mode, restore_tokens, tokenize, tokenize_bag,
};
pub(crate) use sync_c11_top_level_fn::{
    FunctionDecl, Parameter, Signature, Token, TokenKind, c11_types_compatible,
};
use sync_c11_top_level_fn::{
    declaration_environment, signatures_compatible, sync_c11_top_level, try_load_cached_c11,
};
use tokenize_bag_with_mode_fn::tokenize_bag_with_mode;

use parse_declaration_attribute_fn::parse_pointer_stars_with_attrs;
