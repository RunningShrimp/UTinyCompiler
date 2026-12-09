# ADR-018 T21 证据 · 高频机械拆分文件的语义化重命名与拆分器命名约束（2026-12-10）

任务：OPT-08 · Wave 2 · T21（docs/tasks.md L227）。分支 `refactor/driver-process-launcher`。

## 交付内容

1. **语义重命名（挂线同步，残留 0）**：
   - `crates/utiny-cli/src/render/tab_width.rs` → `error_format.rs`（挂线：`render.rs` mod/use、`render/json_fn.rs` use、`render/error_format_fn.rs` 内部 use）。
   - `crates/utiny-core/src/diagnostic/default_max_diagnostics.rs` → `model.rs`（挂线：`diagnostic.rs` mod/use）。
   - `crates/utiny-frontend-cpreproc/src/max_include_depth.rs` → `limits.rs`（挂线：`lib.rs` mod/use）。
2. **拆分器命名约束（防回潮）**：`scripts/refactor/split_files.py` `default_name` 拒绝以 `const`/`static` 为首项的分组缺 `names` 语义映射——报错 `"<NAME>` is a const; a piece is not named after a constant: name the piece in `names`"`。
3. **重放链语义映射（split_fixes.py，34 条目）**：13 个常量首项 piece 全部落表——`go_std_*`→`*_source`（go1_stdlib 4）、`py_std_*`→`*_source` + `virtual_py3_stdlib_modules`→`modules_registry`（py3_stdlib 8）、`supported_std_modules`→`std_modules_registry`、`max_include_depth`→`limits`（cpreproc）、`priv_struct_marker`→`sentinel`（minilang check_lower 两形态）、frontends 中间态 `minilang_profile`→`profile_table`、`max_parse_depth`/`max_template_depth`/`max_macro_depth`→`limits`、`builtins_module`→`builtins`、`py_core_rt`→`runtime_source`、`cid_object`→`cid_objects`、`prelude_mod`→`prelude`。
   - 注：stdlib/py3/rust2024/minilang/frontends 中间态条目越出 T21 声明写入边界（`scripts/refactor/split_fixes.py`），属拆分计划重放链的最小增量修复，无产品代码变更。

## TDD 红绿

- 红态（`test_split_files.py` Naming 类两测 + 旧路径存在断言）：`test_a_piece_is_never_named_after_a_constant`、`test_constant_named_entry_files_are_gone` 均红（拆分器当时放行裸常量名、三个旧文件在盘）。
- 绿态：Python `unittest discover` **138 tests OK**（128→138，+Naming 2 +Registration 8）；Rust 全仓 `cargo test --locked --workspace --all-targets` **144 块 905 passed / 0 failed / 1 ignored**（T20 基线 905 持平，无回归）；`cargo fmt --all -- --check` OK；`cargo clippy --locked --workspace --all-targets -- -D warnings` OK。

## 边界说明

- `utiny-driver` 无改动（三文件均不在 driver）。
- 测试 905 passed 与 T20 基线一致：T21 为重命名/拆分器约束，无新 Rust 契约测试；Python 侧 +10。
