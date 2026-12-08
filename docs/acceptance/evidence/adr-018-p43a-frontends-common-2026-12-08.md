# ADR-018 · P4.3a — utiny-frontends-common 抽离（恢复预算 + 深度守卫内核）

日期：2026-12-08 · 分支：refactor/driver-process-launcher · 基线：84a356e（P4.2b 收口后）

## 目标与依据

ADR-018 Phase 4 要求抽离 `utiny-frontends/common` 并消除前端重复。侦察结论（2026-12-08）：

- 各前端 crate 文件已全部 ≤298 行，"单体大文件"判据此前多轮拆分后已满足；
- 真实重复是 6 份手写恢复预算 + 深度守卫：`max_parse_depth.rs` ×6
  （c11 57 行、cpp 287、rust 282、go 259、minilang 285、python 270，共 1440 行），
  每份各自维护 `recovery_steps`/`max_recovery_steps` 与 `depth` 计数。

## 设计决策

- 新建内部 crate `crates/utiny-frontends-common`，而不是在聚合 facade `utiny-frontends`
  内加模块：IC-5 禁止语言 crate 依赖聚合器，独立 crate 是 ADR 命名 "frontends/common"
  的无环读法。
- 首个消费者：`utiny-frontend-minilang`（P4.3a 迁移）；其余 5 个前端留待 P4.3b 按同法迁移。
- 布局钉：`tests/frontend_crate_layout.rs` FRONTEND_CRATES 9→10 条（facade 允许
  "ten crates above"），minilang 允许依赖加入 `utiny-frontends-common`；
  `tests/crate_file_layout.rs` FRONTEND_CRATES 排除表 [&str;10]→[&str;11]。

## TDD 红态

`crates/utiny-frontends-common/tests/recovery_engine.rs` 3 项：
T01 RecoveryBudget 耗尽即拒绝且计数钉在 max、复制语义保持计数；
T02 DepthGuard enter 达上限拒绝且深度不变、leave 饱和不回绕；
T03 RecoveryBudget::from_limits 与零预算全拒。
红态记录：包未登记时 `cargo test -p utiny-frontends-common` 报
`package ID specification ... did not match any packages`（RED_EXIT=101，
/tmp/utiny-p43a-red.log）。

## 实现

新 crate（布局：lib.rs 门面 pub use 两个类型）：

- `recovery_budget.rs`：`RecoveryBudget::new(steps,max)/from_limits(&DiagnosticLimits)/
  steps()/max()/try_step() -> bool`；耗尽时返回 false 且 `steps` 钉在 `max`
  （重复拒绝不放大计数）。单测 `budget_survives_copying_mid_run`。
- `depth_guard.rs`：`DepthGuard::new(max)/depth()/max()/enter() -> bool/leave()`；
  `enter` 达上限返回 false 且深度不变，`leave` 用 saturating 防回绕。
  单测 `guard_tracks_balanced_nesting`。

minilang 迁移（语义零变更）：

- `Parser` 字段 `recovery_steps/max_recovery_steps` → `recovery: RecoveryBudget`、
  `depth: usize` → `depth: DepthGuard`（均 pub(super) 供兄弟 impl 模块访问）；
- `bump_recovery` → `if !self.recovery.try_step() { drain...; false } else { true }`；
- 锚点前缀 `top:unexpected`/`import:missing_name`/`fn:name`/`item:after_pub`/
  `struct:name` 改用 `self.recovery.steps()`；深度点改 `enter()/leave()`。

登记：根 Cargo.toml members/default-members/workspace.dependencies、minilang Cargo.toml
依赖、两个布局测试（10 条目 / [&str;11]）。仅 utiny-core 一个既有依赖，Cargo.lock 仅增
成员行，符合 R5（无新第三方依赖）。

## 修复回路（红→绿间真实编译错误）

1. E0308：`RecoveryBudget::from_limits(bag.limits())` —— `limits()` 返回所有权值，
   形参是 `&DiagnosticLimits`；且 Parser 字面量 `bag` 字段先行 move。
   修复：字面量前 `let limits = bag.limits();` 预捕获，传 `&limits`。
2. E0616 ×7：新字段漏写 `pub(super)`，兄弟模块（parse_block/parse_fn/parse_item）
   直接字段访问失败。修复：两字段恢复 pub(super)。
3. rustfmt 排序：`parser/mod.rs` 的 `pub use max_parse_depth::parse_file;` 与
   `use max_parse_depth::Parser;` 需按 ASCII 序交换。
4. frontend_crate_layout 数组长度注解 9 未随条目改 10（E0308）。

## 绿态

- frontends-common：2 单测 + 3 集成测试 passed（FC_EXIT=0，/tmp/utiny-p43a-green.log）；
- minilang 全套：ML_EXIT=0（/tmp/utiny-p43a-ml-green.log）；
- fmt：FMT_EXIT=0；布局门：crate_file_layout 2 passed + frontend_crate_layout 6 passed
  （LAYOUT_EXIT=0，/tmp/utiny-p43a-layout2.log）。

## 工作区门禁

- clippy --workspace --all-targets -D warnings：CLIPPY_EXIT=0（/tmp/utiny-p43a-clippy.log）
- 全量 cargo test --locked --workspace --all-targets：FULL_EXIT=0，127 结果块 / 805 passed / 0 failed / 1 ignored（/tmp/utiny-p43a-full.log）
- self-check：SELFCHECK_EXIT=0 PASS（/tmp/utiny-p43a-selfcheck.log）

## 提交

- feat(frontends): extract recovery budget and depth guard into utiny-frontends-common (P4.3a)：0724159
- docs(frontends): P4.3a evidence：PENDING_COMMIT
