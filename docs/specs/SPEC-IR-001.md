<!-- SuperProject template v0.1.0 -->
# SPEC-IR-001：独立编译与执行

| 字段 | 值 |
|---|---|
| 需求 ID | P0-IR |
| 状态 | G2 已确认，2026-12-01 补充独立 CLI 验收 |
| 验收人 | 编译器维护者 |
| 来源 | docs/product/prd/diagnostics-and-verify.md、docs/architecture/04-architecture-overview.md |
| OMTM | 两语言确定性闭环通过率 |

## EARS

- AC-IR-01：WHEN C0 或 Go0 前端成功完成类型检查，THEN 系统 SHALL lower 到共享类型化非 SSA CFG IR。
- AC-IR-02：WHEN IR 含错误目标、类型、槽初始化、来源或终结块，THEN 校验器 SHALL 拒绝构造 VerifiedIr。
- AC-IR-03：WHEN VerifiedIr 在同一入口、参数和预算下运行，THEN 解释器 SHALL 返回确定性值、语言故障或预算状态。
- AC-IR-04：WHEN C0 checked 算术溢出或 Go0 回绕算术发生，THEN 系统 SHALL 遵守各 profile 的执行语义。
- AC-IR-05：WHEN 程序员从空缓存以普通 CLI 编译有效 C0 或 Go0 样例并运行产物，THEN 编译 SHALL 生成目标为 `utiny-vm32-v1` 的 `.utir`，运行 SHALL 校验并执行该产物，分别报告 C0 的完整 `i32` 值或 Go0 的正常无值结束，以及独立的 CLI 成功退出状态。两种语言各自验收，环境中无需 Harness。
- AC-IR-06：WHEN 程序员以普通 CLI 构建含语法或类型错误的样例，THEN CLI SHALL 显示可定位的诊断并以失败状态退出，本次构建不产生可运行产物。WHEN 合法产物运行时发生语言故障或预算耗尽，THEN CLI SHALL 报告不同类别及相应位置或预算信息，并以失败状态退出。两种语言各自验收。

## Given-When-Then

### IR-01 有效程序

- Given 空缓存、一个返回 256 的 C0 入口和一个正常结束的 Go0 无值入口
- When 对每个样例分别用本地 CLI build 及 run
- Then C0 报告完整值 256，Go0 报告正常无值结束，两次 CLI 均成功退出
- And 产物包含目标、来源和摘要

### IR-02 非法 IR

- Given 一个无终结符或错类型槽的程序
- When 调用 verify_ir
- Then 返回结构诊断
- And 不允许进入解释器

## 五层规格

- 战略层：交付用户能独立使用的双语言编译器，共享执行核心支持两种语言和后续工具集成。
- 范围层：I32、Bool、块、直接调用、分支、返回和预算。不做 SSA、优化和宿主 ABI。
- 结构层：frontend → HIR → IR → verify → VM。
- 框架层：固定字段顺序、稳定 ID、产物摘要和执行预算。
- 表现层：N/A（无 UI）。

## 验收与追溯

验证命令：`cargo test --locked --workspace --all-targets`。Compiler oracle 覆盖两种语言的真实 CLI 正反例、语言行为、动态故障和预算边界，通过后验证 Harness contract。
