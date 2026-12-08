# ADR-018 · P4.3b DepthGuard 迁移证据（2026-12-09）

## 目标

把 `utiny-frontends-common` 的 `DepthGuard` 接入 cpp/python/rust/go 四个前端的解析器，消除各前端手写的递归深度守卫；这是 Phase 4「抽离 utiny-frontends/common」的第二步（P4.3a 建立内核 + minilang 迁移之后的范围扩展）。

## 前提修正（作废留痕）

P4.3a 证据文档（adr-018-p43a-frontends-common-2026-12-08.md）记载「其余 5 个 max_parse_depth.rs 与 minilang 同源，共 6 前端约 1440 行复制内核」。本轮逐文件侦察推翻该结论：

- c11（57 行）：守卫分散在 parse_expr/parse_block/parse_postfix，恢复预算以 `&mut usize` 穿过公共解析 API，语义与内核不一致，整体不在迁移面。
- cpp（287 行）：深度守卫语义 1:1，但恢复预算用 `&mut usize`；只迁移 DepthGuard。
- rust（282 行）：恢复预算按 recovery 扫描 token 计数（语义不同）；只迁移 DepthGuard。
- go（259 行）：expr/block 两个独立深度字段，预算 `&mut usize`；只迁移 DepthGuard。
- python（270 行）：恢复预算 sync_to_stmt 先加后判（off-by-one 风格不同）；parse_if/parse_simple_stmt 的 depth 是局部括号匹配计数而非递归守卫，均不在迁移面；parse_named_expr/parse_suite 与 fstring 子解析器在迁移面。

结论：P4.3b 只迁移语义 1:1 的 `DepthGuard`；`RecoveryBudget` 不迁移（各前端预算语义各异，强迁会改变行为）。

## TDD 红态

- 内核新增 `DepthGuard::resumed(depth, max)`（继承外层深度的子解析器构造）与单测 `guard_resumes_inherited_depth`（crates/utiny-frontends-common/src/depth_guard.rs）。
- 迁移后四前端 `cargo check --offline` 首轮暴露漏改点：rust try_parse_expr_lit.rs 两处字面量、parse_matches_macro_args_fn.rs 一处、go lower_function_impl_fn.rs 第二处字面量、python parse_fstring_parts.rs `cannot add integer to DepthGuard`（改用 `resumed`）。修复后编译绿。

## 实现（36 edit + 5 补丁）

- cpp：parser/max_parse_depth.rs 持有私有 `depth: DepthGuard`（`DepthGuard::new(96)`），enter_depth/leave_depth 委托，调用点零改动。
- python：max_parse_depth.rs 持有 DepthGuard；parse_assign_or_expr_stmt.rs 的 parse_named_expr/parse_suite 内联守卫改为 enter/leave；parse_fstring_parts.rs 子解析器改为 `DepthGuard::resumed(self.depth.depth() + 1, MAX_PARSE_DEPTH)`。
- rust：max_parse_depth.rs `check_depth` 改为 `depth_enter_or_error`；parse_expr_bp.rs、parse_type_expr_inner.rs、parse_outer_attrs.rs、parse_enum_item.rs 调用点；try_parse_expr_lit.rs ×2 与 parse_matches_macro_args_fn.rs 字面量改 `MAX_PARSE_DEPTH`。
- go：go1/body/expr.rs 的 expr_depth/block_depth 两字段改 `DepthGuard`（MAX_PARSE_DEPTH=48）；max_parse_depth.rs ×2、lower_function_impl_fn.rs ×2、parse_for_range/function.rs 字面量；parse_for_init.rs、skip_failed_expr_tail.rs 守卫点；parse_call_arg_list.rs 仅检查点改为 `self.expr_depth.depth() >= MAX_PARSE_DEPTH`（原实现无配对 leave）。
- 登记：cpp/python/rust/go 四个 Cargo.toml 加 `utiny-frontends-common.workspace = true`；tests/frontend_crate_layout.rs 对应条目加白名单；Cargo.lock +4 行（均为工作区内部依赖边，R5 合规）。

## 验证

- 目标套件（frontends-common + 四前端 + minilang + 根包，--lib --tests）：`cargo test --locked -p utiny-frontends-common -p utiny-frontend-python -p utiny-frontend-rust -p utiny-frontend-go -p utiny-frontend-cpp -p utiny-frontend-minilang -p utiny-compiler`，结果 **74 个结果块 / 528 passed / 0 failed / 1 ignored**（/tmp/utiny-p43b-targeted.log，TARGETED_EXIT=0）。
- `cargo fmt --all -- --check` EXIT=0。

## 门禁（PENDING_GATE）

- clippy：`cargo clippy --locked --workspace --all-targets -- -D warnings` → EXIT=0（/tmp/utiny-p43b-clippy.log）
- 布局：crate_file_layout + frontend_crate_layout → EXIT=0（crate_file_layout 2 passed + frontend_crate_layout 6 passed）（/tmp/utiny-p43b-layout.log）
- 全量：`cargo test --locked --workspace --all-targets` → EXIT=0，127 个结果块 / 806 passed / 0 failed / 1 ignored（/tmp/utiny-p43b-full.log）
- self-check → EXIT=0（PASS: self-check）（/tmp/utiny-p43b-selfcheck.log）

## 提交（PENDING_COMMIT）

- feat 33001ca（25 文件，111 insertions / 58 deletions）
- docs 本提交（证据文档 + PENDING_COMMIT 回填）

## 影响面

新增/修改 25 个文件（四前端 Cargo.toml ×4、前端源文件 ×18、frontends-common depth_guard.rs、tests/frontend_crate_layout.rs、Cargo.toml 无变化、Cargo.lock）；c11 与 minilang 未触碰（minilang 已在 P4.3a 迁移）。