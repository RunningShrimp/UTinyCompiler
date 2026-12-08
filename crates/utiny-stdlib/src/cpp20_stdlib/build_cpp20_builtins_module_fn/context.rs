//! Shared state and registration helpers for the C++20 builtin module.

use super::*;

/// State shared by the modules that build the C++20 standard library.
pub(super) struct BuiltinsCtx<'a> {
    pub(super) functions: &'a mut Vec<FunctionIrV2>,
    pub(super) exports: &'a mut Vec<ExportFunc>,
    pub(super) span: SourceSpan,
    pub(super) bool_id: TypeId,
    pub(super) i8_id: TypeId,
    pub(super) u8_id: TypeId,
    pub(super) i32_id: TypeId,
    pub(super) i64_id: TypeId,
    pub(super) u64_id: TypeId,
    pub(super) f64_id: TypeId,
    pub(super) str_id: TypeId,
    pub(super) void_ptr: TypeId,
    pub(super) const_void_ptr: TypeId,
    pub(super) char_ptr: TypeId,
    pub(super) const_char_ptr: TypeId,
    pub(super) u8_ptr: TypeId,
    pub(super) const_u8_ptr: TypeId,
    pub(super) u8_slice: TypeId,
}

/// Registers a single-block builtin and its public export.
pub(super) fn add_simple(
    ctx: &mut BuiltinsCtx<'_>,
    name: &str,
    params: Vec<TypeId>,
    results: Vec<TypeId>,
    insts: Vec<InstructionV2>,
) {
    let idx = ctx.functions.len();
    let ret_cnt = results.len();
    ctx.functions.push(FunctionIrV2 {
        name: name.to_owned(),
        params: params.clone(),
        results: results.clone(),
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: insts,
            terminator: TerminatorV2::Return { count: ret_cnt },
        }],
    });
    ctx.exports.push(ExportFunc {
        symbol: name.to_owned(),
        local_fn_idx: idx,
        params,
        results,
        is_public: true,
        is_hidden: false,
        source: Some(ctx.span.clone()),
    });
}

/// Registers a builtin from explicit IR blocks and its public export.
pub(super) fn add_blocks(
    ctx: &mut BuiltinsCtx<'_>,
    name: &str,
    params: Vec<TypeId>,
    results: Vec<TypeId>,
    blocks: Vec<BlockIrV2>,
) {
    let idx = ctx.functions.len();
    ctx.functions.push(FunctionIrV2 {
        name: name.to_owned(),
        params: params.clone(),
        results: results.clone(),
        entry: 0,
        blocks,
    });
    ctx.exports.push(ExportFunc {
        symbol: name.to_owned(),
        local_fn_idx: idx,
        params,
        results,
        is_public: true,
        is_hidden: false,
        source: Some(ctx.span.clone()),
    });
}
