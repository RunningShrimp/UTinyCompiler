//! Entry-point wrappers for the C11 compiler pipeline.
//!
//! I-04 集成棘轮拆分：`c11_type.rs` 在合并 G1（GNU 属性布局保真）与 G2
//! （`__int128` 类型检查）两个系列后超过 300 行棘轮，将编译入口函数整体移入
//! 本文件。外部路径 `crate::c11::{compile_project, analyze_project,
//! compile_with_cache, compile_single_tu_module}` 经 `mod.rs` 的 `pub use`
//! 保持不变，`c11_type` 模块内亦保留同名 re-export 兼容旧深层路径。

use super::*;

pub fn compile_project(
    files: &[CapturedFile],
    target: &str,
    snapshot_id: &str,
    require_entry: bool,
) -> C11Result<Option<ProgramIrV2>> {
    compile_with_cache(files, target, snapshot_id, require_entry, None, None, None)
}

pub fn analyze_project(files: &[CapturedFile], facts: &mut AnalysisFacts) -> C11Result<()> {
    compile_with_cache(files, "", "", false, Some(facts), None, None).map(|_| ())
}

pub fn compile_with_cache(
    files: &[CapturedFile],
    target: &str,
    snapshot_id: &str,
    require_entry: bool,
    facts: Option<&mut AnalysisFacts>,
    cache: Option<&mut dyn LexCache>,
    body_cache: Option<&mut dyn BodyCacheV2>,
) -> C11Result<Option<ProgramIrV2>> {
    let (prog, bag) = compile_with_cache_bag(
        files,
        target,
        snapshot_id,
        require_entry,
        facts,
        cache,
        body_cache,
        DiagnosticLimits::default(),
    );
    if let Some(err) = bag.items().iter().find(|d| d.is_error()).cloned() {
        return Err(Box::new(err));
    }
    Ok(prog)
}

/// Compiles a single preprocessed C11 translation unit into a standalone `ModuleIrV2` (`.utmod`).
/// Prototypes without a local body become external `ImportFunc` references (`CallExtern`) to be
/// resolved by the deterministic IR linker.
pub fn compile_single_tu_module(
    module_id: &str,
    source: &str,
    target: &str,
    snapshot_id: &str,
) -> C11Result<ModuleIrV2> {
    let (module_opt, bag) = compile_single_tu_module_bag(
        module_id,
        source,
        target,
        snapshot_id,
        DiagnosticLimits::default(),
    );
    if let Some(err) = bag.items().iter().find(|d| d.is_error()).cloned() {
        return Err(Box::new(err));
    }
    Ok(module_opt.expect("successful module compilation yields ModuleIrV2"))
}
