# ADR-018 P3.1m：导出符号名与保留前缀（ABI-SYM-01/02）

日期：2026-12-08
分支：refactor/driver-process-launcher（基线 HEAD fab90b0）
规格：SPEC-ABI-001 draft.9 §6.1/§6.2/§6.4 / §10（TEST-ABI-SYM-01）

## 为什么

P3.1a 的 `abi_boundary` 已经对 `extern` **导入**做了符号文法检查，但**导出**方向一直没有校验：`ModuleIrV2::exports` 只被 manifest 与 header 读取，模块验证器不检查符号名，保留前缀 `utiny_`/`utiny_rt_`/`llvm.` 也没有任何执行点。于是非法 C 名可以一路进到 C ABI 面，`utiny abi header` 与 `utiny abi dump` 各自维护一份本地 `valid_symbol`，三处规则可能漂移。

直接照字面实现 ABI-SYM-02 会打断 stdlib：`crates/utiny-stdlib/src/c11_stdlib/build_libc_builtins_module_fn.rs` 把 `utiny_isnan`/`utiny_isinf` 作为 public export 提供给 C 标准库兼容层。因此契约需要区分“用户导出”与“编译器 helper 导出”。本轮的设计选择是给 `ExportFunc` 增加一个 `is_hidden` 位：hidden helper 保留 `utiny_` 前缀，但不出现在任何 C ABI 面上（header、manifest、export wrapper）。这个例外写进 SPEC §6.4，并作废旧口径“所有 public 导出都受保留前缀拒绝”。

## 做了什么

- `crates/utiny-core/src/abi.rs` 成为单一文法源：新增 `MAX_SYMBOL_LEN = 255`、`is_valid_c_symbol`（`[A-Za-z_][A-Za-z0-9_]{0,254}`，按 bytes 判定）、`RESERVED_EXPORT_PREFIXES = ["utiny_rt_", "utiny_", "llvm."]`（最长优先）与 `reserved_export_prefix`。
- `crates/utiny-ir/src/v2/module/module_format_v1.rs`：`ExportFunc` 新增 `#[serde(default)] pub is_hidden: bool`，旧 IR 反序列化默认 `false`，不破坏既有产物。
- `verified_module_ir_v2.rs` 在导出循环里校验 `is_public && !is_hidden`：先 `E-ABI-SYMBOL-RESERVED`（带前缀），再 `E-ABI-SYMBOL-INVALID`；诊断统一 `stage = "link"`，由 `abi_mod_err` 构造。
- `abi_boundary.rs` 删除本地 `MAX_SYMBOL_LEN`/`valid_symbol`，改用 `utiny_core::abi::is_valid_c_symbol`；`abi_header.rs` 的 `validate_symbol` 改为委托同函数（错误文本不变），两端不再各写一份文法。
- C ABI 面统一过滤 hidden 导出：`abi_header/modules.rs`、`abi_manifest.rs`、`codegen/export_abi.rs` 的两个循环都改为 `is_public && !is_hidden`（wrapper 仍跳过 `main`）。
- libc C 源编译出的 helper 也要 hidden：`crates/utiny-frontend-c/src/c11/stdlib_archive.rs` 新增 `hide_stdlib_helpers`，在 verify 前把 libc 模块里所有保留前缀导出的 `is_hidden` 置真。这些 helper（`utiny_print_int`、`utiny_sprintf_i/d/iii`、`utiny_sscanf_d`、`utiny_printf_s/i`）是 C 标准库实现的一部分，不是用户 ABI 面，但仍需保留模块间链接名。
- stdlib 的 `utiny_isnan`/`utiny_isinf` 用 `is_hidden: true` 标记；`ExportFunc` 新增字段后，全仓 35 处字面量补齐 `is_hidden: false`（前端与既有测试），`tests/abi_manifest.rs` 的示例符号从 `utiny_a/utiny_b` 改为 `abi_a/abi_b`，避免与保留前缀冲突。
- `crates/utiny-driver/src/diagnostics/abi.rs` 新增 `E-ABI-SYMBOL-RESERVED` 的 `ExplainRule`（`--explain` 100% 覆盖要求）。

## 测试

新增 `tests/abi_symbol_names.rs`（5 项）：

1. `test_abi_sym_01_accepts_valid_public_identifiers`：`main`、`_`、`a`、`A_9`、`utiny`、`llvm`、255 字节名全部通过。
2. `test_abi_sym_01_rejects_invalid_public_identifiers`：空串、`9bad`、`-bad`、`bad-name`、`bad.name`、`with space`、`unicode_ü`、256 字节名全部报 `E-ABI-SYMBOL-INVALID`；private 非法名不拦。
3. `test_abi_sym_02_rejects_reserved_public_prefixes`：`utiny_x`、`utiny_isnan`、`utiny_rt_alloc`、`llvm.intr` 报 `E-ABI-SYMBOL-RESERVED`；hidden 的 `utiny_isnan`/`utiny_rt_alloc` 与 private 的 `utiny_isnan` 通过。
4. `test_abi_sym_01_core_grammar_matches_contract`：255/256 边界、`utiny_rt_` 优先于 `utiny_`、`utiny`/`llvm` 本身不保留。
5. `test_abi_sym_02_hidden_helpers_skip_the_c_abi_surface`：同一模块里 hidden `utiny_isnan` 与可见 `abi_visible`，断言 header 与 manifest 只出现后者。

## 红 → 绿

实现后临时给两个 helper 加 `UTINY_ABI_RED` 环境钩子（`is_valid_c_symbol` 恒真、`reserved_export_prefix` 恒 `None`）跑测试：2 passed / 3 failed，失败分别是空串未被拒、保留前缀未被拒、`utiny_x` 未被拒；恢复实现后 5 passed / 0 failed。临时钩子已删除（`grep UTINY_ABI_RED` 无命中）。

## 聚焦与门禁

- 聚焦：`cargo test --locked --workspace --test abi_symbol_names` 5 passed / 0 failed。
- `cargo fmt --all -- --check` exit 0（首次检查因新测试的 `assert!` 换行被 fmt 改写，格式化后重跑通过）。
- `cargo clippy --locked --workspace --all-targets -- -D warnings` exit 0。
- 布局：`crate_file_layout` 2 passed、`frontend_crate_layout` 6 passed。
- 全量：105 结果块 / 691 passed / 0 failed / 1 ignored，RC=0（`/tmp/utiny-p31m-final2.log`，最终树）。
- 提交：`6195fa7` feat(abi): enforce export symbol names and reserved prefixes (P3.1m)；本文档随 docs 提交。

## 过程问题（已修复）

把 `tests/abi_manifest.rs` 的示例符号从 `utiny_a/utiny_b` 改为 `abi_a/abi_b` 时，一次宽替换误伤了 `use utiny_backend::...`，产生 `abi_backend` 未解析的 E0433；新测试最初也照抄了这个坏导入。两处已改回 `utiny_backend`，并用 `grep -r abi_backend` 确认零残留。这个错误在提交前被 targeted 编译抓到，没有进入全量门禁。

第一次全量（`/tmp/utiny-p31m-full.log`）在 6 个结果块后中止：`test_m6_cli_all_four_profiles_end_to_end` 失败，`verify libc.stdlib_core` 报 `E-ABI-SYMBOL-RESERVED`，符号是 `utiny_print_int`——libc C 源里的运行时 helper 也是 public export。修复见上一条 `hide_stdlib_helpers`；`cargo test -p utiny-cli --test m6_cli` 重跑通过后再次全量（`/tmp/utiny-p31m-full2.log`）。这说明契约的 hidden 例外必须同时覆盖 IR 层构造的 helper（`build_libc_builtins_module`）与 C 源编译出的 helper（stdlib archive），只改前者会漏。

第三次全量（`/tmp/utiny-p31m-final.log`）在 29 个结果块后中止：`tests/frontend_spi_contract.rs` 两项失败。根因是 minilang 的模块限定导出名（如 `util::double_with_bias`）被 ABI-SYM-01 拒绝，连带同一 build 的 import 绑定失败（`E-MINILANG-BIND unknown type util::Vec2`）。这些名字是**内部链接**（同一编译内跨模块解析），不是程序 C ABI 面。修复：`crates/utiny-frontend-minilang/src/check_lower/compile_module_fn/assembly.rs` 对不满足 `is_valid_c_symbol` 的 canonical name 置 `is_hidden = true`；它们仍参与模块间链接，但不进 header/manifest/wrapper。`cargo test --test frontend_spi_contract` 4 passed。

## 边界（未覆盖项）

- `E-ABI-SYMBOL-COLLISION`（ABI-SYM-06）已有 header/manifest 侧拒绝，但模块验证层的双 span 诊断仍待补。
- `nm` 导出集合差分（ABI-SYM-04）未实现；目前只保证 hidden 不进入 utiny 自己的 C ABI 面，没有验证产物符号表。
- 未实现 ELF `.hidden` / Mach-O `private_extern` 属性，hidden helper 仍以普通符号出现在模块间链接名中。
- ABI-CC-07 变参、ABI-CC-12 并行字节一致仍为 TODO。

## DAG 位置

Phase 3 P3.1 的第十二块：TEST-ABI-SYM-01 从 TODO 变为已实现，SPEC-ABI-001 升 draft.9（§2.1 符号名/可见性两行、§6.1/§6.2/§6.4 执行点、§10 行、§16 登记）。剩余 P3.1 项：ABI-CC-07、ABI-CC-12、ABI-SYM-04 的 `nm` 断言、ABI-SYM-06 双 span、BOUND 正负例、over-aligned 槽建模；manifest schema v2 仍等 §15 DECISION-2 的 M0 决策。
