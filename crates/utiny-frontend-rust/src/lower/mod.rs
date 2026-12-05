//! Rust 2024 -> `utiny.ir.v2` lowering (deterministic Drop RAII, TaggedEnum, Rc/RefCell,
//! closures, iterators, `dyn Trait` dynamic dispatch) — see `SPEC-RUST-001` & `ADR-017`.

use super::ast::{
    BinOp, Block, Expr, ExprKind, LitExpr, MatchArm, Pattern, PatternKind, Stmt, StmtKind, UnaryOp,
};
use super::sema::{BodyOut, FnChecker, LocalInfo, span_key_pub};
use super::types::{
    BuiltinMethod, Callee, CheckedCrate, EnumId, FnDef, FnId, ImplDef, StructId, TraitId,
    TraitMethodSig, Ty,
};
use std::collections::{BTreeMap, BTreeSet};
use utiny_core::diagnostic::{Diagnostic, SourceSpan};
use utiny_core::diagnostic_bag::DiagnosticBag;
use utiny_ir::v2::{
    BlockIrV2, CastMode, CompareOpV2, FunctionIrV2, ITableDef, InstructionV2, IntOp, IntWidth,
    InterfaceMethodSig, NominalId, ProgramIrV2, StdlibBuiltinOp, StructFieldDef, TaggedVariantDef,
    TerminatorV2, TypeId, TypeKind, TypeTable,
};

mod adapter_next_fn;
mod alloc_cell;
mod build_cmp_fn;
mod build_filter_next;
mod build_format_string;
mod build_take_skip_next;
mod consumer_loop;
mod destructure_struct_pat;
mod display_value_of;
mod drop_val_glue_for;
mod glue_builder;
mod lower_block;
mod lower_builtin_call;
mod lower_closure_spec;
mod lower_ctor_pattern_test;
mod lower_expr;
mod lower_fn_instantiation;
mod lower_for_loop;
mod lower_index;
mod lower_iterator_method;
mod lower_lit;
mod lower_macro;
mod lower_option_combine;
mod lower_pattern_bindings;
mod lower_pattern_test;
mod lower_program_fn;
mod lower_refcell_borrow;
mod lower_result_combine;
mod lower_struct_lit;
mod lower_unary;
mod make_map_iterator;
mod make_slice_iterator;
mod make_str_bytes_iterator;
mod map_enum_ty;
mod map_ty;
mod place_ptr_of_receiver;
mod register_drop_for;
mod store_into_place;
mod str_chars_next_fn;
mod str_split_next_fn;
mod struct_pattern_bindings;
mod trait_method_fn_sig;

use build_cmp_fn::{FormatPiece, IterBuilder, is_place_expr, peel_ty, peels_to_dyn};
use glue_builder::GlueBuilder;
pub use lower_program_fn::{ClosureSpec, Cx, Lowerer, SynthSpec, lower_program};
use lower_program_fn::{dummy_span, mangle_fn};
pub use map_enum_ty::{EnvLayout, FnLower};
use map_enum_ty::{Inst, collect_trait_methods_pub, infer_impl_args};
