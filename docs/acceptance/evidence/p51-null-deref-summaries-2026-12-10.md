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

## T28 · null 追踪面补全（2026-12-10 同日追加）

T27 留存的两条保守面按 Miri 级语义补全（红态 16 passed/2 failed → 绿态 18 passed/0 failed）：

1. **`FieldPtr` 取字段地址报警**（t16）：`&p->f` 的基址为 proven-null 时报 `E-UB-NULL-DEREF`（取字段地址要求基址指向存活对象，即使不读内存；与 rustc Miri 的 invalid null pointer 语义对齐）。`InstructionV2::FieldPtr` 不携带 span，finding 指向函数；param 来源基址同时记入 `deref_params`。
2. **跨层 null 返回传播**（t17/t18）：`FuncSummary` 增 `returns_null: bool`——单返回值函数且每个可达 Return 块的结果栈顶都是 `NULL_ORIGIN` 时置位（`summarize` 经 replay 收集 `return_tops`）；`CallDirect` 对 returns_null 的被调方把调用结果槽位压为 proven-null，调用方随后的 `LoadPtrAt`/`StorePtrAt`/`FieldPtr` 报 `E-UB-NULL-DEREF`（finding 指向调用方）。返回真实分配的被调方不产生 null 来源（t18 无假阳哨兵）。

实现位置：`trace.rs`（FieldPtr 臂拆出 + CallDirect 结果传播）、`summary.rs`（returns_null 判定）。复用 T27 全部诊断码与管线，无新码、无新依赖。

fixture 修正留痕：FieldPtr 形状验证要求 `ptr_ty` 指向 struct/union 且 `out_ptr_ty` 恰为「指向字段类型」的指针——t16 首版两处类型都不符（E-IR-TYPE / E-IR-TYPE output mismatch），修正为 `Pointer<Struct<Holder{value:i64}>>` 基址 + `Pointer<i64>` 出参；`TypeKind::Struct` 初始化需 `align` 与 `has_flex_array` 字段。

回归：全仓 `cargo test --locked --workspace --all-targets` 结果见 tasks.md T28 行。

## T29 · null 家族深化收口判定（2026-12-10）

「悬垂栈溯源」拆两半实测：经**局部槽位**的 null 传播（`ConstNull`→`StoreLocal`→`LoadLocal`→解引用）已被 origin 通用传递覆盖——固化回归哨兵 `t19_null_provenance_survives_local_roundtrip_is_rejected`（直接绿，p51d **19 passed**，self-check PASS）。经**堆内存**的别名传播需要 per-site 值流追踪（每个分配点记录存入内容），属大改——并入待用户裁决清单（第 5 项）。null 家族的既有管内深化到此收口。
