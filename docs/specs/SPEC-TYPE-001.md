<!-- SuperProject template v0.1.0 -->
# SPEC-TYPE-001：类型能力、兼容基线与扩展边界

| 字段 | 值 |
|---|---|
| 需求 ID | P0-TYPE / P1-TYPE |
| 状态 | P0/P1 设计已批准，2026-12-02；实现未开始 |
| 验收人 | 编译器维护者与 Harness 维护者 |
| 来源 | `docs/architecture/10-type-system-extension.md`、`docs/architecture/11-type-semantics.md` |
| OMTM | 两语言确定性闭环通过率 |

## 范围

本规格冻结 `c0-safe/0.1`、`go0/0.1` 的已实现类型行为，并定义计划中的 `0.2` 类型扩展边界。P0 只交付设计、查询和诊断契约。P1 候选为一个 `f32` 宽度、固定长度数组和基础命名结构体。用户已确认 C0 `float`、Go0 `float32` 映射 canonical `f32`，f32 除零遵循 IEEE，聚合值允许受 64 KiB 限制的按值传参与返回。字符串、切片、指针、枚举、泛型、元组、`f64` 和原生 ABI 延期。

## EARS

- AC-TYPE-01：WHEN 查询 `capabilities`，THEN 系统 SHALL 对每个类型能力返回语言 profile、target、源码支持、类型检查、IR lowering、VM 执行状态、限制、依赖和验收 ID。
- AC-TYPE-02：WHEN 使用 `c0-safe/0.1` 或 `go0/0.1`，THEN 系统 SHALL 保持当前 `I32`、`Bool`、`Unit`、条件和 profile 算术语义，不因 `0.2` 设计改变结果。
- AC-TYPE-03：WHEN 赋值、实参或返回值的类型不精确相等，THEN 系统 SHALL 返回稳定类型诊断，包含 expected、actual、主范围、关联声明范围、constraint_id、explain_id 和下一步。
- AC-TYPE-04：WHEN 类型定义、数组长度、数值语义或转换规则发生变化，THEN 增量分析 SHALL 使相关阶段失效，并与同输入强制全量结果规范化等价。
- AC-TYPE-05：WHEN IR 包含越界 TypeId、循环类型表、非法聚合索引、超限聚合或错误 f32 操作，THEN IR 校验器 SHALL 拒绝执行入口。
- AC-TYPE-06：WHEN P1 浮点语义尚无跨宿主黄金向量证据，THEN 能力查询 SHALL 保持 `recognized_unsupported` 或 `outside_profile`，不得报告 `supported`。

## Given-When-Then

### TYPE-01 兼容基线

- Given 现有 C0 `int main(void) { return 6; }` 和 Go0 `func main() {}`
- When 在 `0.1` 上执行 capabilities、build 和 run
- Then 结果、诊断、产物目标和 VM 行为与当前 P0 验收一致

### TYPE-02 类型能力查询

- Given `capabilities` 请求指定语言和 `utiny-vm32-v1`
- When 查询 `type.scalar.f32`、`type.array.fixed` 和 `type.struct.value`
- Then 返回计划状态、约束、依赖和对应验收 ID

### TYPE-03 浮点实参错误

- Given 计划中的 Go0 `f32` 实参传给 `int` 形参
- When 对快照执行 `check`
- Then 返回 `E-TYPE-ARGUMENT`、实参与形参范围、expected `i32`、actual `f32`，且无未经证明的机器可应用修复

### TYPE-04 固定数组边界

- Given `[3]int` 的合法初始化、常量越界和动态越界三个样例
- When 分别执行 check/build/run
- Then 合法样例成功，常量越界在类型检查失败，动态越界在 VM 返回绑定源范围的运行时诊断

### TYPE-05 结构体值复制

- Given 命名结构体值及其副本
- When 修改源值后读取副本字段
- Then 副本保持原值，证明深复制值语义

### TYPE-06 增量 parity

- Given 修改结构体字段类型或数组长度的 A/B 快照
- When 分别强制全量和增量检查
- Then 类型事实、诊断、TypeTable 摘要、IR 行为、运行结果和证据状态规范化等价

## 版本和兼容

- `0.1` 产物使用 `utiny.ir.v1`，继续可解码和执行。
- 新类型产物使用 `utiny.ir.v2`，携带类型表、`type_rules_version`、`numeric_semantics_version` 和聚合限制。
- `TypeId` 只在单个快照/产物内有效，不跨快照承诺稳定。
- P1 不提供隐式 `int`/`f32`、`bool`/`int` 转换。
- C0 `float` 与 Go0 `float32` 在 IR 中统一为 canonical `f32`。
- f32 除零使用 IEEE Infinity/NaN 语义，不复用整数除零故障码。
- 数组和结构体可作为函数参数和返回值，但单个聚合载荷不得超过 64 KiB。

## 验收

设计验收见 [类型系统扩展验收表](../acceptance/type-system-extension.md)。进入编码前还必须具备浮点黄金向量、IR v2 校验器负例、旧版本兼容测试和增量/全量 parity 证据。验证命令沿用 `cargo test --locked --workspace --all-targets`、Compiler oracle、Harness contract 和覆盖率门禁。

## M0 扩展修订标注（已批准，2026-12-02）

2026-12-02 M0 架构冻结阶段起草的 [SPEC-TYPE-002](./SPEC-TYPE-002.md) 已获用户批准，在完整保留本规格已批准的 `f32` 拼写、IEEE 除零语义、64 KiB 单聚合值传递上限与 `0.1` 兼容红线的基础上，将延期项（C11/Go 全量整型、`f64`、复数、位域、柔性数组、联合体、枚举、VLA、确定性句柄指针、字符串、切片、映射、闭包、接口、单线程确定性通道与 Go 泛型）纳入 `c11/0.2`、`go1/0.2`、`utiny.ir.v2` 与 `utiny-vm64-v2`（分 M1–M6 交付）。
