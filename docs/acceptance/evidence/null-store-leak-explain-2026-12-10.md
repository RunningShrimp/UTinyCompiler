# 证据 · check 空指针 store 拦截与 E-UB-LEAK explain 补漏（2026-12-10）

## 范围
对照实验（`docs/verification/ai-fix-experiment-2026-12-10.md`）中两组独立 Doer 均踩中「nil store 漏拦」，据此回溯定位两处同形态缺口与一处存量 explain 遗漏。全部为前端 lowering 层最小切口，不改架构。

## 缺口与修复

### 1. c11 store 语境漏拦（`crates/utiny-frontend-c/src/c11/body/lower_assignment.rs`）
- 现象：`int *p = 0; *p = 1;`（mem-store 路径）与 `q->a = 1`（取地址绕过 load 侧检查）exit 0；而 load 语境 `*p` 报 `E-CHECK-NULL-DEREF`。
- 修复：`lower_assignment` 在 `use_mem_store` match 之前对 `lhs` 的 `Expr::Deref`/`Expr::Arrow` 基址补调 `check_null_pointer_deref`。
- 红→绿：`tests/strict_static_checks.rs::test_c11_null_deref_store_targets` FAILED（红态）→ ok；套件 1→10 passed。

### 2. go1 store 语境漏拦（`crates/utiny-frontend-go/src/go1/body/parse_deref_assign.rs`）
- 现象：`var p *int = nil; *p = 1` 与 `*p++`（`=` 与 `++/--` 两分支均无 nil 检查）exit 0。
- 修复：`parse_deref_assign` 在 `ptr_ir` 就绪后注入 `deref_span`（`star.span.start..ptr_expr.span.end`）+ `check_nil_deref`。
- 红→绿：`test_go1_nil_deref_store_targets` FAILED（红态）→ ok；`strict_static_checks` 11 passed。

### 3. E-UB-LEAK explain 缺口（`crates/utiny-driver/src/diagnostics/ub.rs`，存量遗漏）
- 现象：`cargo test --test m3_feedback_quality_audit` 失败：`missing --explain entries (1/390): ["E-UB-LEAK"]`——P1-4（993c617）新增泄漏码未注册 `--explain` 条目，非本次改动引起。
- 修复：`add_ub_rules` uniform family 追加第 4 条（"heap allocation was never freed"）。
- 绿：`m3_feedback_quality_audit` 4 passed。

### 4. p51d 探针旧口径对齐（`tests/p51d_ub_lifecycle.rs`，存量回归）
- 现象：`t05/t06/t07` 在 HEAD（`git stash` 验证，与本次改动无关）即失败——三者均为「无诊断」断言的 IR 探针，且故意不含释放；993c617 的 definite-leak 语义下属合法 `E-UB-LEAK`。t06 补 `HeapFreeAt` 后另触发 `E-ABI-OWNERSHIP-VIOLATION`（calloc 属 extern 分配器家族，与运行时 `HeapFreeAt` 跨族，ABI-BOUND-09）。
- 修复（测试侧，检测语义不改）：t05/t07 补 `LoadLocal`+`HeapFreeAt` 尾巴（join 在 load 之后释放）；t06 改为 calloc 同族 extern `free`（新增 ImportFunc，`CallExtern{import_idx:1}`）。三处均留痕注释说明 993c617 口径。
- 绿：`p51d_ub_lifecycle` 10 passed。

## 门禁
- fmt OK；clippy `-D warnings`（workspace + 前端两 crate 定向）OK。
- 全仓回归：见提交记录（终验日志 `/tmp/fullrun_final2.log`）。
- 版面棘轮：本轮无新增 >300 行文件；改动文件行数均在限内。
