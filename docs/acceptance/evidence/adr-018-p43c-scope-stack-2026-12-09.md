# ADR-018 · P4.3c ScopeStack 内核提取与 minilang 迁移（2026-12-09）

## 目标

ADR-018 Phase 4「抽离 utiny-frontends-common 重构单体大文件」续项：把前端各自手写的嵌套词法作用域符号表（Vec<BTreeMap<String, V>> + 反向遍历 + push/pop 生命周期）提取为 utiny-frontends-common 内核 ScopeStack<V>，并以 minilang 为首消费者验证 API 面。基线 HEAD f313442（P4.3b 闭）。

## 设计决策

- 内核 API（crates/utiny-frontends-common/src/scope_stack.rs，118 行）：new（空栈）/ from_scope（根作用域预置，对应 minilang 参数作用域种子）/ push / pop -> Option<BTreeMap<String, V>> / define（当前层覆盖、空栈 no-op）/ lookup（最内优先）/ lookup_mut（仅最内绑定）/ lookup_in_current（不跨层）/ iter_scopes_rev（最内到最外，供 typo 建议去重）/ root（快照参数作用域）/ depth。
- 语义 1:1 保留 minilang 原行为：define 即 last_mut()+insert（当前层覆盖、无重名检查）；空栈 define 是 no-op（沿用原 last_mut() 守卫，不静默造根作用域）；lookup 即反向遍历。内核不检查载荷：unused-symbol 报告与 typo 建议仍是前端策略，建立在 iter_scopes_rev 与 pop 之上。
- 作用域收窄（沿用 P4.3a/b 一阶段一消费者节奏）：本轮只迁 minilang。其余声明点留后续——rust sema_2.rs:201 / borrowck place.rs:103 / lower map_enum_ty.rs:129 是 Vec<BTreeMap<String, usize>> 索引表；cpp base_init_plan.rs:50 载荷 VInfo；python parse_type_expr.rs:258 是 Vec<Scope>（非 BTreeMap）；c0 symbols.rs:96 与 go0 tokenize_fn.rs:139 是 &str 键。define_checked 等未被任何消费者使用的 API 不做。
- 布局：scope_stack.rs 118 行、lib.rs 20 行、tests/scope_stack.rs 94 行，均远低于 300 行上限；crate 登记沿用 P4.3a（无新依赖边，Cargo.toml/Cargo.lock 零变化）。

## TDD

- 红态证据：/tmp/utiny-p43c-red.log（RED_EXIT=101，error[E0432]: unresolved import utiny_frontends_common::ScopeStack）。复现方式：临时摘除 lib.rs 的 mod scope_stack / pub use scope_stack::ScopeStack 注册后重跑 --test scope_stack，随后逐字节恢复（RESTORED: identical）。测试文件 tests/scope_stack.rs 七项契约：t01 外向查找+遮蔽、t02 当前层覆盖+pop 带最新值、t03 lookup_in_current 不跨层、t04 iter_scopes_rev 最内优先、t05 lookup_mut 只命中最内、t06 空栈 pop=None+depth、t07 from_scope/root。
- 红态迭代两轮修正的是测试而非内核：①t06 pop() 返回 Option<BTreeMap<String, V>>，V 不可推断（E0282）→ 显式 ScopeStack<u8>；②t01/t03/t04/t05 在空栈上 define（内核契约=空栈 no-op，1:1 保留原语义）→ 测试改为先 push() 再 define，建模真实用法。
- 内核内置单测 3 项：default_stack_has_no_scope / define_without_scope_is_a_noop / from_scope_root_survives_pushes。

### 红态复现

- 复现日志：/tmp/utiny-p43c-red.log（RED_EXIT=101，E0432 unresolved import）。初始红态还包括两轮测试修正记录在会话证据：t06 E0282（pop 的 V 不可推断）补显式 ScopeStack<u8>；t01/t03/t04/t05 在空栈上 define（内核契约=空栈 no-op）改为先 push() 再 define。

## minilang 迁移（9 处触点）

- check_lower/mod.rs：新增 use utiny_frontends_common::ScopeStack（插在 utiny_frontend_spi 与 utiny_ir 之间，rustfmt ASCII 序）。
- align_up_fn.rs:169 字段 Vec<BTreeMap<String, LocalVar>> → ScopeStack<LocalVar>；lookup_var/lookup_var_mut（原 230-246 反向遍历）改为委托 self.scopes.lookup / lookup_mut。
- check_unused_scope.rs：attach_ident_typo_help 的 iter().rev() → iter_scopes_rev()；lower_block 的 push(BTreeMap::new()) → push()；pop 出栈 unused 检查形状不变。
- lower_stmt/let_assign.rs：last_mut()+insert(name.to_owned(), ...) → define(name, ...)（impl Into<String> 吸收 &str）。
- check_call_args.rs：构造 FnLowerer 的 vec![param_scope] → ScopeStack::from_scope(param_scope)；scopes.first().cloned() → scopes.root().cloned()。
- BTreeMap 导入在四个文件中仍被其他签名使用（resolve_local_struct、check_unused_scope 参数、param_scope），无需移除。

## 绿态

- frontends-common：lib 3 单测 + scope_stack 集成 7/7；minilang：lib 6 单测（含迁移面覆盖）+ 集成 harness 0 failed；合计 16 passed / 0 failed（ML_EXIT=0）。
- cargo fmt --all -- --check：EXIT 0。
- 涉改文件行数：scope_stack.rs 118 / lib.rs 20 / tests 94 / minilang mod.rs 45 / align_up_fn.rs 237 / check_unused_scope.rs 136 / check_call_args.rs 230 / let_assign.rs 143。

## 门禁

本轮零依赖边变化（git diff HEAD -- Cargo.toml Cargo.lock 为空），--offline 与 --locked 解析等价；命令按实际执行记录。

- cargo clippy --offline --workspace --all-targets -- -D warnings：CLIPPY_EXIT=0（/tmp/utiny-p43c-clippy.log，/tmp/utiny-p43c-clippy.exit）。
- cargo test --offline --test crate_file_layout --test frontend_crate_layout：LAYOUT_EXIT=0（/tmp/utiny-p43c-layout.log，/tmp/utiny-p43c-layout.exit）。
- cargo test --offline --workspace --all-targets：FULL_EXIT=0，128 结果块 / 816 passed / 0 failed / 1 ignored（/tmp/utiny-p43c-full.log，/tmp/utiny-p43c-full.exit）。
- bash scripts/self-check.sh：SELFCHECK_EXIT=0，PASS: self-check（/tmp/utiny-p43c-selfcheck.log）。
- cargo fmt --all -- --check：EXIT 0（迁移当轮已验证）。

## 提交

- feat 40b3e53（8 文件，241 insertions / 37 deletions）
- docs 本提交（证据文档 + PENDING_COMMIT 回填）
