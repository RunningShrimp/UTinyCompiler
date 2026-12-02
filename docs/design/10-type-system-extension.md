# 类型系统扩展范围与能力矩阵

## 设计状态

本文是类型系统扩展的设计评审材料，不代表新增能力已经进入实现。当前仓库已交付的类型能力仍以 `c0-safe/0.1`、`go0/0.1` 和 `utiny-vm32-v1` 为准。本文中的 `P0` 是需要先冻结的兼容、查询和诊断契约，`P1` 是进入编码前需要完成语义和可复现性验收的扩展候选。用户于 2026-12-02 确认了 C0/Go0 浮点拼写、f32 除零和聚合值传递边界，见[评审材料](../reviews/type-system-extension-review.md)。

产品访谈没有提供真实类型扩展场景、代码样本或频次数据，相关价值证据记为 `UNKNOWN`。因此范围优先级来自已批准的架构方向、现有编译器能力和可验证风险，而不是外部需求规模推断。

## 已承诺基线

| 能力 | `c0-safe/0.1` | `go0/0.1` | `utiny-vm32-v1` | 当前证据 |
|---|---|---|---|---|
| `i32` / 源码 `int` | 源码、类型检查、IR、VM `supported` | 源码、类型检查、IR、VM `supported` | `supported` | `docs/acceptance/p0.md`、Compiler oracle |
| `bool` | C0 源码不提供独立 bool，条件采用非零 `int` | 源码、类型检查、IR、VM `supported` | `supported` | Go0 测试与 IR 校验 |
| `unit` / C0 `void` 结果 | `supported`（结果类型） | `supported`（无值函数结果） | `supported` | CLI 与 Harness 验收 |
| 整数常量与 profile 算术 | checked | wrapping | `supported` | `SPEC-IR-001`、VM 测试 |
| 隐式数值转换 | `outside_profile` | `outside_profile` | `outside_profile` | 语法参考明确排除 |
| 浮点、数组、结构体 | `recognized_unsupported` 或 `outside_profile`，具体由前端识别结果决定 | 同左 | `outside_profile` | 当前无实现证据 |
| 指针、字符串、切片、枚举、泛型 | 已识别形状返回 `recognized_unsupported`，其他形状按语法规则处理 | 同左 | `outside_profile` | C0 指针与 Go0 `range` 负例 |

`supported` 表示源码、类型检查、IR 降级和 VM 执行均有稳定验收。`recognized_unsupported` 表示前端能识别形状并返回稳定限制诊断。`outside_profile` 表示该能力不属于当前语言或目标的承诺。`UNKNOWN` 仅用于没有证据的未来语言和产品价值判断，不得被误报为支持。

## 扩展能力矩阵

| 类型能力 | C0 计划 profile | Go0 计划 profile | 源码支持 | 类型检查 | IR lowering | VM 执行 | 优先级 | 依赖 | 验收 ID |
|---|---|---|---|---|---|---|---|---|---|
| `i32`、`bool`、`unit` 基线 | `0.1` | `0.1` | supported | supported | supported | supported | P0 | 现有 IR v1 | TYPE-BASE-01 |
| 类型能力矩阵查询 | `0.1` | `0.1` | N/A | supported | N/A | N/A | P0 | capabilities、response-v1 | TYPE-CAP-01 |
| 类型身份、精确可赋值 | `0.1` 保持 | `0.1` 保持 | supported | supported | supported | supported | P0 | 前端规则、IR 校验器 | TYPE-SEM-01 |
| `f32` 标量 | `0.2` | `0.2` | planned | planned | planned | planned | P1 | binary32 语义、IR v2 | TYPE-F32-01..06 |
| 固定长度数组 | `0.2` | `0.2` | planned | planned | planned | planned | P1 | TypeTable、边界检查 | TYPE-ARR-01..06 |
| 命名结构体值 | `0.2` | `0.2` | planned | planned | planned | planned | P1 | 名义类型、值复制 | TYPE-STRUCT-01..06 |
| 显式数值转换 | 待决 | 待决 | candidate | candidate | candidate | candidate | P1 后段 | 转换指令、舍入契约 | TYPE-CONV-01 |
| `f64` | 待决 | 待决 | candidate | candidate | candidate | candidate | 后续 | 第二套数值语义 | UNKNOWN |
| 字符串、切片、指针、枚举、泛型、元组 | UNKNOWN | UNKNOWN | candidate | candidate | candidate | candidate | 后续 | 真实场景与语义证据 | UNKNOWN |

计划 profile `0.2` 只是设计边界。只有通过 P1 阶段验收后，`capabilities` 才能将对应项从 `recognized_unsupported` 改为 `supported`。`0.1` 的既有程序、诊断和产物解释路径不因 `0.2` 的实现而静默改变。用户已批准的 P1 语义为 C0 `float`、Go0 `float32` 统一映射 canonical `f32`，f32 除零遵循 IEEE，数组和结构体允许受 64 KiB 限制的按值传参与返回。

## 用户场景与验收条件

由于当前没有真实用户访谈证据，以下是待验证的代表性场景，用于设计验收，不作为已发生事实。

| 场景 | 用户目标 | 验收条件 | 优先级 |
|---|---|---|---|
| 数值计算 | 编译带小数的确定性计算 | `f32` 常量、运算和比较的位模式在常量求值与 VM 中一致 | P1 |
| 固定数据 | 保存少量同类型值并按索引访问 | `[3]int` 完整初始化、合法索引运行，越界有稳定运行时诊断 | P1 |
| 数据建模 | 传递和复制有命名字段的值 | 结构体字段访问和整体复制可验证，复制后互不影响 | P1 |
| Agent 修复 | 根据类型约束修复调用错误 | 诊断包含实参和形参范围、期望/实际类型、规则解释和复验动作 | P0 |
| 兼容维护 | 扩展后继续运行已有程序 | `0.1` 旧样例的规范化诊断、IR 行为和运行结果不变 | P0 |

## 产品取舍

先完成 P0 的能力查询、诊断和兼容基线，再按 `f32`、固定数组、基础结构体的顺序进入 P1。该顺序先解决标量确定性，再引入边界检查和聚合值复制。字符串、切片、指针、枚举、泛型、元组和第二浮点宽度延期，直到有真实场景与可执行语义证据。

架构方案、分歧和推荐理由见[类型语义设计](./11-type-semantics.md)与[评审材料](../reviews/type-system-extension-review.md)。
