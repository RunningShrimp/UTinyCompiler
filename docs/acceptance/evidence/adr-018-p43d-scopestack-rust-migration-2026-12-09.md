# ADR-018 · P4.3d — rust 前端作用域栈迁移 ScopeStack 证据（2026-12-09）

## 目标与范围
ADR-018 Phase 4「抽离 utiny-frontends-common」续项：把 utiny-frontend-rust 的三份手写
`Vec<BTreeMap<String, usize>>` 作用域栈迁移到内核 `ScopeStack<V>`（P4.3c 引入）。
侦察确认三个持有者与其用法面（全部 crate 内部类型，无跨 crate 读取）：

- **FnChecker**（sema/sema_2.rs:201 `pub scopes`）：init 根栈、push_scope、
  pop_scope（根层保护 `len() > 1`）、declare（last_mut insert）、
  lookup_local（sema/lookup_local.rs 反向遍历）、
  lower/lower_closure_spec.rs:118 `ck.scopes.first_mut()` 向根层播种闭包捕获名。
- **BorrowCk**（borrowck/place.rs:103 `pub(super) scopes`）：init、analyze 第二遍
  整栈重置（place.rs:150）、declare、lookup（place.rs:194 反向遍历）、push/pop
  （pop 不设根层保护）、scopes_snapshot.rs:6 前向遍历收集存活名。
- **FnLower**（lower/map_enum_ty.rs:129 `pub(super) scopes`）：init、
  destructure_struct_pat.rs:165 lookup_slot（反向遍历）、alloc_cell.rs 三处
  last_mut insert + push/pop（配 ScopeEnter/ScopeExit 指令）、
  struct_pattern_bindings.rs:109 all_bound_names 前向遍历。

语义差评估（对齐 P4.3b「先侦察后迁移」纪律）：三处栈的键与值类型、查找方向、
根层初始化、空栈 no-op define 均与内核 1:1；仅两处需要内核新能力——
sema pop_scope 的根层保护（用既有 `depth()` 表达）与 FnChecker 捕获播种
（新增 `root_mut()`）。BTreeMap 前向遍历用 `iter_scopes_rev().rev()`
（DoubleEndedIterator）保持外层→内层原顺序，不加新 API。

## TDD 红态
- 新增契约 tests/scope_stack.rs::t08_root_mut_seeds_outermost_scope
  （空栈 root_mut=None；root_mut 写入后内层 define 遮蔽、pop 后露出根值）。
- 红态：`cargo test --offline -p utiny-frontends-common --test scope_stack t08`
  → RED_EXIT=101，error[E0599]: no method named `root_mut` found
  （/tmp/utiny-p43d-red.log）。

## 实现
- crates/utiny-frontends-common/src/scope_stack.rs：新增
  `pub fn root_mut(&mut self) -> Option<&mut BTreeMap<String, V>>`
  （first_mut 语义，仅暴露最外层）；lib 单测
  root_mut_targets_outermost_layer_only（初版断言写错被测试抓出后修正：
  root_mut 两次调用均命中根层，lookup_in_current 验证内层不被污染）。
- utiny-frontend-rust 9 文件 25 处迁移：字段类型 `ScopeStack<usize>`（3 个
  持有者）；init/重置 `ScopeStack::from_scope(BTreeMap::new())`；
  push_scope→`push()`；FnChecker pop_scope 根层保护改 `depth() > 1`；
  last_mut insert→`define(name, id)`；反向遍历查找→`lookup(name)`
  （lookup_local/place/destructure 三处）；前向遍历→`iter_scopes_rev().rev()`
  （scopes_snapshot/struct_pattern_bindings 两处）；`first_mut`→`root_mut()`；
  BorrowCk pop 保持无保护 `pop()` 1:1。
- 无 Cargo.toml/Cargo.lock 变化：utiny-frontend-rust 自 P4.3b 起已依赖
  utiny-frontends-common，布局登记无需改动。

## 修复回路
- 内核 lib 单测首版断言错误（期望 root_mut 写内层），失败信息
  `left: Some(2), right: Some(1)` 定位后改为「root_mut 恒命中根层」的正确契约；
  9 文件迁移一次通过 `cargo check --offline -p utiny-frontend-rust
  -p utiny-frontends-common`（CHECK_EXIT=0，无警告）。

## 绿态
- frontends-common：7 lib 单测 + 3 recovery_engine + 8 scope_stack 集成
  全过（/tmp/utiny-p43d-green.log，GREEN_EXIT=0）。
- 目标套件 `cargo test --offline -p utiny-frontend-rust
  -p utiny-frontends-common`：6 个结果块全 ok，0 failed
  （/tmp/utiny-p43d-targeted.log，TARGETED_EXIT=0）。
- fmt：`cargo fmt --all -- --check` EXIT=0。
- 行数：scope_stack.rs 142、tests/scope_stack.rs 109、sema_2.rs 280、
  place.rs 260（全部 <300）。

## 门禁
- clippy：EXIT=0（/tmp/utiny-p43d-clippy.log，--locked --workspace --all-targets -D warnings）
- 布局 crate_file_layout + frontend_crate_layout：EXIT=0（2+6 passed，/tmp/utiny-p43d-layout.log）
- 全量：EXIT=0，128 结果块 / 818 passed / 0 failed / 1 ignored（/tmp/utiny-p43d-full.log）
- self-check：PASS（/tmp/utiny-p43d-selfcheck.log）

## 提交
- feat: 2867a1f「feat(frontends): migrate rust scope stacks into ScopeStack (P4.3d)」（11 文件：frontends-common 2 + rust 9，+64/−47）
- docs: 本证据文档 + 回填后一并提交
