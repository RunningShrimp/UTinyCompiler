//! The registration `TEST-LAYOUT-07` keeps for the files outside the frontend
//! crates that are over the 300-line limit (`docs/tasks.md`, T12).
//!
//! Each entry is the path from the workspace root, the line count the file
//! had when it was registered and the reason. `TEST-LAYOUT-08` holds the
//! table to that: the file must exist with exactly that many lines, the count
//! must be over the limit and the reason must not be empty. So a registered
//! file cannot grow past its registration, any other change in its length has
//! to change the table too, and the table stays sorted by path.
//!
//! Registered on 2026-12-06 for the round that cuts these files (`docs/INSTANCE.md`
//! 第三十八节, item 12). An entry leaves the table with the commit that
//! brings its file within the limit.

/// (path from the workspace root, line cap, why the file is over the limit).
pub const OVERSIZE_FILES: [(&str, usize, &str); 29] = [
    (
        "crates/utiny-backend/src/codegen.rs",
        6208,
        "`impl FuncCodegen` (4,348 lines, `emit_inst` alone 2,116), `impl Emitter` (779) and \
         `impl EqGen` (395) are cut into sibling `impl` blocks; `emit_inst` then needs a real \
         decomposition (T12)",
    ),
    (
        "crates/utiny-backend/src/driver.rs",
        859,
        "`impl ToolchainDriver` (704 lines) is cut into sibling `impl` blocks; what stays holds \
         the process calls the write scanner refuses to write again (T12)",
    ),
    (
        "crates/utiny-backend/src/pipeline.rs",
        466,
        "26 items are cut into pieces (T12)",
    ),
    (
        "crates/utiny-backend/src/runtime.rs",
        4131,
        "the embedded C sources `RT_POLY_C_SOURCE` (2,566 lines) and `RT_GO_C_SOURCE` (1,049) \
         become `include_str!` files with the same bytes (T12)",
    ),
    (
        "crates/utiny-cli/src/main.rs",
        835,
        "the binary crate root: its items move to modules under `src/`, the root keeps the \
         `mod` lines and the re-exports (T12)",
    ),
    (
        "crates/utiny-cli/src/render.rs",
        594,
        "23 items are cut into pieces; the inline `mod tests` stays in the root (T12)",
    ),
    (
        "crates/utiny-core/src/diagnostic.rs",
        721,
        "`impl Diagnostic` (282 lines) and 36 more items are cut into pieces (T12)",
    ),
    (
        "crates/utiny-core/src/numerics.rs",
        1344,
        "`impl ExactFloat` (377 lines) and 53 more items are cut into pieces (T12)",
    ),
    (
        "crates/utiny-core/src/project.rs",
        496,
        "45 items are cut into pieces (T12)",
    ),
    (
        "crates/utiny-core/src/workspace.rs",
        1659,
        "42 items are cut into pieces (T12)",
    ),
    (
        "crates/utiny-driver/src/artifact_io.rs",
        535,
        "44 items are cut into pieces (T12)",
    ),
    (
        "crates/utiny-driver/src/cache.rs",
        1000,
        "`impl Cache` (238 lines) and 48 more items are cut into pieces (T12)",
    ),
    (
        "crates/utiny-driver/src/diagnostics.rs",
        2732,
        "`core_explain_registry` (2,223 lines) needs a real decomposition (T12); the other 43 \
         items are cut into pieces",
    ),
    (
        "crates/utiny-driver/src/lib.rs",
        830,
        "the crate root: its items move to modules under `src/`, the root keeps the `mod` lines \
         and the re-exports (T12)",
    ),
    (
        "crates/utiny-driver/src/parallel.rs",
        430,
        "`compile_modular_v2_parallel` (315 lines) needs a real decomposition (T12)",
    ),
    (
        "crates/utiny-ir/src/v2/artifact.rs",
        316,
        "18 items are cut into pieces (T12)",
    ),
    (
        "crates/utiny-ir/src/v2/bigint.rs",
        652,
        "`impl DetBigInt` (595 lines) and 11 more items are cut into pieces (T12)",
    ),
    (
        "crates/utiny-ir/src/v2/dyn_runtime.rs",
        1937,
        "`impl DynArena` (1,345 lines) is cut into sibling `impl` blocks; \
         `eval_container_non_call` (454) then needs a real decomposition (T12)",
    ),
    (
        "crates/utiny-ir/src/v2/inst.rs",
        703,
        "`enum InstructionV2` (405 lines) cannot be cut: it stays registered with its reason; \
         the other 22 items move out (T12)",
    ),
    (
        "crates/utiny-ir/src/v2/linker.rs",
        1372,
        "`relocate_inst` (472 lines) and `link_modules_v2_bag_extern` (320) need a real \
         decomposition (T12); the other 18 items are cut into pieces",
    ),
    (
        "crates/utiny-ir/src/v2/memory.rs",
        1056,
        "`impl MemoryStore` (534 lines) and 15 more items are cut into pieces (T12)",
    ),
    (
        "crates/utiny-ir/src/v2/module.rs",
        541,
        "29 items are cut into pieces (T12)",
    ),
    (
        "crates/utiny-ir/src/v2/types.rs",
        987,
        "`impl TypeTable` (726 lines) is cut into sibling `impl` blocks; `visit_type` (354) \
         then needs a real decomposition (T12)",
    ),
    (
        "crates/utiny-ir/src/v2/verify.rs",
        2353,
        "`verify_block_with_imports` (1,743 lines) needs a real decomposition (T12); the other \
         31 items are cut into pieces",
    ),
    (
        "crates/utiny-ir/src/v2/vm.rs",
        5031,
        "`run_function_v2` (3,014 lines) needs a real decomposition (T12); the other 64 items \
         are cut into pieces",
    ),
    (
        "crates/utiny-ir/src/verify.rs",
        347,
        "22 items are cut into pieces (T12)",
    ),
    (
        "crates/utiny-ir/src/vm.rs",
        312,
        "23 items are cut into pieces (T12)",
    ),
    (
        "crates/utiny-lir/src/lib.rs",
        740,
        "the crate root: its items move to modules under `src/`, the root keeps the `mod` lines \
         and the re-exports (T12)",
    ),
    (
        "crates/utiny-lir/src/lower.rs",
        1326,
        "`impl Lowerer` (1,141 lines) is cut into sibling `impl` blocks; `lower_inst` (451) then \
         needs a real decomposition (T12)",
    ),
];
