# T27 · 跨函数空指针静态检测（check --miri deref 摘要）· 2026-12-10

## 目标

在 `check --miri` 静态面补齐跨函数空指针解引用检测：被调方摘要新增「每条路径都解引用的参数位」槽位，调用点把 proven-null 常量传入该参数即报 `E-UB-NULL-ARG`；函数内解引用 proven-null 常量报 `E-UB-NULL-DEREF`。与 P5.1f free 效应摘要同构，复用既有 prepare → fixpoint → summarize → report 管线，definite-only 语义（无假阳）。

对照实验（`docs/verification/ai-eval-report.md`）中两组独立 Doer 均踩中 nil 解引用，其中跨函数形态（null 传入被调方解引用参数）此前仅由运行时 VM 门兜底，静态门缺失。

## 实现（六处接线）

| 文件 | 改动 |
|---|---|
| `crates/utiny-ir/src/v2/verify/ub_lifetime/state.rs` | `BlockState` 增 `deref_params: BTreeSet<u32>`（param 来源位），merge 沿 definite-only 交集 |
| `crates/utiny-ir/src/v2/verify/ub_lifetime/trace.rs` | 增 `NULL_ORIGIN`（`PARAM_SITE_BASE - 1`）与 `is_param_origin`；`ConstNull` 臂推 `Some(NULL_ORIGIN)`；`LoadPtrAt`/`StorePtrAt` 臂对 NULL 来源报 `null_deref`、对参数来源记 `deref_params`；`CallDirect` 臂对 proven-null 实参查被调方 deref 摘要报 `null_arg` |
| `crates/utiny-ir/src/v2/verify/ub_lifetime/summary.rs` | 摘要结构 `BTreeSet<usize>` → `FuncSummary { freed, deref }`（PartialEq/Default）；`summarize` 对全部 Return 块收敛态分别取 freed 与 deref 参数位交集 |
| `crates/utiny-ir/src/v2/verify/ub_lifetime/mod.rs` | `summaries` 表改 `Vec<FuncSummary>`，fixpoint 迭代语义不变（callee 先于 caller，≤ 函数数+2 轮） |
| `crates/utiny-ir/src/v2/verify/ub_lifetime/errors.rs` | 新构造器 `null_deref`（E-UB-NULL-DEREF）/ `null_arg`（E-UB-NULL-ARG），`Diagnostic::project_config` + `check:ub:lifecycle:{fn}` anchor 形态对齐 |
| `crates/utiny-driver/src/diagnostics/ub.rs` | uniform family 注册表增两码 `--explain` 条目（m3 审计覆盖） |

来源语义：`ConstNull` 经 `CastAt(PtrToPtr)` 保身份（沿用 P5.1d 结论），故 null 常量穿透隐式指针拓宽后仍可追踪；未知来源一律不报（与 free 摘要同规约）。

## 红态（先于实现）

`tests/p51d_ub_lifecycle.rs` 追加 t11–t15 五测：t11 函数内 null 解引用、t12 跨函数 null 实参、t13 cast 保身份穿透、t14 非 null 实参不报、t15 参数仅部分路径解引用不报。红态运行 `12 passed; 3 failed`（t11/t12/t13 预期 finding 缺失，RED_EXIT=101）；t14/t15 在旧实现下天然成立（作为无假阳哨兵）。

修正留痕：t15 初版 fixture 将解引用放在分叉前块（两条路径共同前缀），语义上「每条路径都解引用」成立，`E-UB-NULL-ARG` 报告正确、测试期望错误——fixture 修正为解引用仅存在于 then 分支块，else 分支不触碰参数。

## 绿态

- `cargo test --locked --test p51d_ub_lifecycle`：**15 passed / 0 failed**（10 存量 + 5 新）。
- `cargo test --locked --test m3_feedback_quality_audit`：**4 passed / 0 failed**（两新码 `--explain` 覆盖入表）。
- `cargo fmt --all -- --check`：OK（import 排序自动修后复验）。
- `cargo clippy --locked -p utiny-ir -p utiny-driver -- -D warnings`：OK；workspace clippy 复验 OK。
- 全仓回归：见下方「回归」节（937 基线 + 5 新测）。

## 回归

全仓 `cargo test --locked --workspace --all-targets`：**147 套 942 passed / 0 failed**（937 基线 + 5 新测），`FULL_EXIT=0`。`bash scripts/self-check.sh` 依赖的全仓门与定向门均已绿。

## 语义边界（definite-only）

- 参数位进入摘要需「所有 Return 路径都解引用」——t15（diamond 单路径解引用）不报。
- 仅 `ConstNull` 来源判空；运行时才能判定的 null（参数再透传、堆值比较等）不报——未来项：跨层 null 传播摘要。
- `FieldPtr`（取字段地址）暂不计为解引用（首版保守面），后续按需扩。
