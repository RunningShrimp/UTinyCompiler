<!-- SuperProject template v0.1.0 -->
# SPEC-TYPE-002：C11 与 Go 全量类型系统、IR v2 与确定性 VM64 v2 规格

| 字段 | 值 |
|---|---|
| 需求 ID | P2-TYPE（M0–M6） |
| 状态 | M0 已批准，2026-12-02；按 M1–M6 分里程碑严格 TDD 实现 |
| 验收人 | 编译器维护者与 Harness 维护者 |
| 来源 | 用户 M0–M6 架构演进授权（2026-12-02）、`docs/specs/SPEC-TYPE-001.md`、`docs/decisions/adr/ADR-006`–`ADR-008`、`docs/architecture/12-c11-go-type-system-and-capabilities.md` |
| OMTM | 两语言确定性闭环通过率（Compiler oracle 先行，随后 Harness contract 2/2） |
| 技术约束 | Rust 2024（最低 Rust 1.85）、Cargo workspace、纯 `std` + 现有直接依赖（`serde`、`serde_json`、`sha2`）、单响应 JSON v1 |

## 范围

本规格在严格冻结 `c0-safe/0.1`、`go0/0.1`、`utiny.ir.v1` 与 `utiny-vm32-v1` 已验收基线的前提下，定义面向 ISO C11 与 Go 1.22+ 全量基础及复合数据类型的版本化语言 profile（`c11/0.2`、`go1/0.2`）、共享 IR v2（`utiny.ir.v2`）与 64 位确定性虚拟执行目标（`utiny-vm64-v2`）。

本规格按六个独立闭环里程碑演进（`M0` 规格冻结 → `M1` 基础标量与数值转换 → `M2` 值语义复合类型与类型定义 → `M3` 确定性堆/句柄内存模型、指针、联合体、字符串与切片 → `M4` 映射、闭包与接口动态派发 → `M5` 确定性通道 `chan` 与 Go 泛型 → `M6` 跨版本兼容、增量 parity 与全量验收归档）。在对应里程碑通过全部验证门禁前，相关能力在 `capabilities` 中必须保持 `recognized_unsupported` 或 `outside_profile`，不得标注 `supported`。

### 目标类型覆盖

1. **C11（`c11/0.2`）**
   - 基础标量：`_Bool`、`char` / `signed char` / `unsigned char`、`short` / `unsigned short`、`int` / `unsigned int`、`long` / `unsigned long`、`long long` / `unsigned long long`、`float`、`double`、`long double`（按 `ADR-006` 映射为确定性 IEEE-754 `f64` 并在 `capabilities` 显式声明）、`float _Complex` / `double _Complex` / `long double _Complex`、`void`。
   - 复合与派生类型：定长数组与变长数组（VLA）、`struct`（含嵌套、位域 bit-field、柔性数组成员）、`union`（确定性小端字节视图与指针溯源保护）、`enum`、指针 `*T` / `void*` / `NULL`（句柄+偏移安全模型）、函数指针、`typedef` 与类型限定符（`const`、`volatile`、`restrict`、`_Atomic` 在单线程确定性模型下的语义与诊断规则）。
   - 核心类型规则：整型提升（integer promotions）、常用算术转换（usual arithmetic conversions）、显式强转、完整/不完整类型校验、数组/函数退化为指针。

2. **Go 1.22+（`go1/0.2`）**
   - 基础标量：`bool`、`string`（不可变 UTF-8 字节视图）、`int` / `uint` / `uintptr`、`int8`/`int16`/`int32`/`int64`、`uint8`/`uint16`/`uint32`/`uint64`、`byte`、`rune`、`float32`、`float64`、`complex64`、`complex128`、递归零值与无类型常量精确求值。
   - 复合与高级类型：数组 `[N]T`、切片 `[]T`（句柄+offset+len+cap、`append`/`copy`/切片表达式）、`struct`（含匿名嵌入字段与方法提升）、指针 `*T`（无指针算术、`nil` 检测）、函数类型与闭包捕获（含 Go 1.22+ 循环变量逐迭代语义）、`interface`（空/非空动态派发、类型断言、`type switch`）、`map[K]V`（可比较键约束、确定性有序迭代）、`chan T` / `<-chan T` / `chan<- T`（无缓冲/缓冲、`close`、`select`、确定性死锁检测）、具名类型与类型别名（`type A B` vs `type A = B`）、泛型类型参数与类型约束（含接口约束、类型并集、`~T` 底层类型约束与 `comparable`）。
   - 核心类型规则：强类型零隐式转换、显式类型转换、可赋值性（assignability）与可比较性（comparability）规则。

### 本期不做（显式排除）

- 原生机器码、系统链接器、宿主 ABI 承诺与 C/Go FFI 或 `unsafe.Pointer` 裸宿主地址转换。
- 宿主文件系统/网络/环境变量/标准输入输出系统调用与系统 libc / Go 完整标准库导入。
- 隐式目录扫描或隐式头文件搜索（沿用 `SPEC-CAP-001` 显式 manifest 输入模型；C 预处理宏扩展与 `#include` 头文件发现不在本规格范围，遇到时返回稳定 `recognized_unsupported` 诊断）。
- 多宿主 OS 线程并发与非确定性线程调度。
- 未经人工书面批准的新增第三方 Rust crate 依赖。

## EARS

- AC-TYPE2-01（向后兼容红线）：WHEN 输入清单指定 `c0-safe/0.1` 或 `go0/0.1` 与 `utiny-vm32-v1`，THEN 系统 SHALL 保持现有词法、语法、诊断、语义事实、`utiny.ir.v1` 编解码和 `utiny-vm32-v1` 运行结果完全不变。
- AC-TYPE2-02（能力矩阵诚实声明）：WHEN 查询 `capabilities`，THEN 系统 SHALL 按 `language_profile` 与 `target` 返回全部类型能力 ID、数据模型版本（含 `c11.long_double_width = 64`、端序与位宽）、当前阶段状态、限制、依赖与验收 ID；未完成跨宿主黄金向量、IR 校验负例、Compiler oracle 与增量 parity 验收的能力 SHALL NOT 标注 `supported`。
- AC-TYPE2-03（虚拟目标数据模型与数值确定性）：WHEN 在 `c11/0.2` 或 `go1/0.2` 中求值整型、浮点、复数或无类型常量表达式，THEN 前端常量求值与 `utiny-vm64-v2` SHALL 使用同一确定性数值语义模块（固定小端序、精确十进制解析一次 binary32/binary64 舍入、规范化 quiet NaN 位模式、保留 `-0.0`、IEEE 浮点除零、无 FMA 收缩与 fast-math），并在结果中同时报告数值分类与精确位模式。
- AC-TYPE2-04（语言专属转换规则）：WHEN 编译 `c11/0.2` 混合算术表达式，THEN 前端 SHALL 按 ISO C11 整型提升与常用算术转换规则生成显式 `CastAt` IR 指令；WHEN 编译 `go1/0.2` 存在跨类型赋值/传参/运算且无显式转换，THEN 前端 SHALL 静态拒绝并返回稳定 `E-TYPE-*` 诊断（含主范围、关联声明范围、`expected`、`actual`、`constraint_id`、`explain_id` 且不提供未经证明的机器自动改写）。
- AC-TYPE2-05（值语义复合类型与类型定义）：WHEN 编译定长数组、`struct`（含嵌套、C 位域、C 柔性数组与 Go 匿名嵌入）、`enum`、`typedef`、Go 具名类型或类型别名，THEN 系统 SHALL 强制完整类型/字段/位域/名义相等约束，对值赋值与受 64 KiB 上限约束的按值传参/返回执行深复制，并拦截编译期常量越界与运行期动态越界。
- AC-TYPE2-06（确定性内存句柄安全与生命周期）：WHEN 在 `utiny-vm64-v2` 中执行指针、VLA、字符串或切片内存操作，THEN 所有寻址 SHALL 通过确定性 `(alloc_id, offset, generation)` 句柄与溯源表执行，绝不暴露宿主内存地址；空指针、悬垂指针、越界访问、非法对齐、跨分配指针算术、写 `const` 存储或重复释放 SHALL 触发绑定源范围与快照 ID 的确定性 `E-VM-*` 运行时诊断，且不触发 Rust panic。
- AC-TYPE2-07（联合体与限定符确定性）：WHEN 读取/写入 C11 `union` 或带 `const`/`volatile`/`restrict`/`_Atomic` 限定符的对象，THEN 系统 SHALL 按固定小端字节视图与指针溯源规则执行确定性读写，静态拒绝非法限定符丢弃或非法 `_Atomic`/`restrict` 声明，并在单线程模型下保证 `_Atomic` 操作不可分割、`volatile` 访问不被消除。
- AC-TYPE2-08（映射、闭包与接口动态派发）：WHEN 编译与运行 Go `map[K]V`、闭包、`interface`、类型断言与 `type switch`，THEN 前端 SHALL 静态强制键可比较性与方法集实现检查，`utiny-vm64-v2` SHALL 通过确定性有序结构提供可复现 `map` 迭代、通过经校验的虚表（ITable）执行动态派发，并对 `nil` map 写、`nil` 接口调用或未检查失败类型断言返回确定性 `E-VM-*` 诊断。
- AC-TYPE2-09（确定性并发通道与死锁检测）：WHEN 运行含 `go` 协程、`chan T` / 单向通道、`close` 与 `select` 的 `go1/0.2` 程序，THEN `utiny-vm64-v2` SHALL 仅在单线程确定性调度器内按固定时间片与确定性选择策略执行，保证重复运行字节级一致；当全部协程阻塞且 `main` 未结束时 SHALL 立即返回绑定快照与所有阻塞点源范围的 `E-VM-DEADLOCK` 诊断，不得挂起进程。
- AC-TYPE2-10（Go 泛型实例化与约束校验）：WHEN 编译含泛型函数或泛型类型的 `go1/0.2` 程序，THEN 前端 SHALL 校验类型参数数量、类型实参推导与接口/类型集/`~T`/`comparable` 约束，并通过确定性单态化生成具体 `TypeTable` 条目与 `utiny.ir.v2` 函数；不满足约束或无法推导时返回稳定 `E-TYPE-GENERIC-*` 诊断。
- AC-TYPE2-11（IR v2 校验器前置红线）：WHEN 构造或解码 `utiny.ir.v2` 产物，THEN `utiny-ir` 校验器 SHALL 拒绝越界 `TypeId`、非指针按值类型循环、类型深度或单聚合载荷超限、非法字段/位域/ITable/映射键/通道方向/指针算术、栈形失配、未初始化槽、缺失来源范围或摘要不匹配的 IR，绝不允许未校验 IR 进入 VM。
- AC-TYPE2-12（增量缓存失效与全量 parity）：WHEN 源码中的类型定义、布局、位宽/数组长度、接口/泛型约束、数值语义版本或 profile 发生变化，THEN 增量缓存 SHALL 按依赖失效对应阶段，且增量与强制全量（`--full`）在规范化诊断、语义事实、类型表摘要、IR 行为、运行结果与验证证据上逐步严格等价。
- AC-TYPE2-13（零新增第三方依赖与预算保护）：WHEN 执行本规格任意里程碑实现与运行，THEN 工作区 SHALL NOT 未经人工批准修改 `Cargo.toml`/`Cargo.lock` 新增第三方 crate，且 VM SHALL 在 `max_steps`、`max_frames`、`max_memory_bytes`、`max_goroutines` 预算内有界终止。

## Given-When-Then

### TYPE2-01 `0.1` 基线零回归

- Given 既有 `c0-safe/0.1` 与 `go0/0.1` 夹具及已生成的 `utiny.ir.v1` 产物
- When 在引入 `utiny.ir.v2` 与 `utiny-vm64-v2` 后执行 `compiler_cli`、`compiler_oracle`、`ir_vm`、`harness`
- Then 所有 `0.1` 行为、诊断、产物解码、VM 执行与 OMTM 2/2 与 P0 基线完全一致

### TYPE2-02 语言专属数值转换差异（C11 UAC vs Go 强类型）

- Given C11 片段 `unsigned int u = 1u; int s = -2; double r = u + s;` 与 Go 片段 `var a int32 = 1; var b float32 = a`
- When 分别对两者执行 `check` / `build` / `run`
- Then C11 按 C11 §6.3.1.8 将 `s` 转为 `unsigned int`（`0xFFFF_FFFEu`），求和得 `0xFFFF_FFFFu`（`4294967295u`），再转为 `double`（精确位模式 `0x41EF_FFFF_FFE0_0000`）并绑定快照；Go 编译期拒绝并返回 `E-TYPE-ASSIGN`（主范围、`expected: float32`、`actual: int32`、关联声明范围、`constraint_id`、`suggestions: []`）

### TYPE2-03 跨宿主确定性浮点与复数黄金向量

- Given 包含十进制边界舍入、`+0.0`/`-0.0`、`1.0/0.0`、`0.0/0.0`、NaN 比较与 `complex64`/`complex128` 除法的 C11 与 Go 测试样例
- When 分别在常量求值与 `utiny-vm64-v2` 中执行并重复运行
- Then 所有结果按 `f32`/`f64` 精确位模式与分类一致，所有 NaN 输出规范化为 `0x7fc00000` / `0x7ff8000000000000`

### TYPE2-04 值语义复合类型（数组、位域、嵌入、名义类型）

- Given C11 含位域与柔性数组的结构体、`typedef`、`enum`，以及 Go 含匿名嵌入方法提升与 `type Meters int64` vs `type Alias = int64` 的样例
- When 执行 `check`、`build`、`run`
- Then 合法用例按固定布局与深复制规则通过；`Meters` 与 `int64` 混用报 `E-TYPE-ASSIGN`；数组常量越界报 `E-TYPE-ARRAY-BOUNDS`、动态越界报 `E-VM-ARRAY-BOUNDS`

### TYPE2-05 确定性内存句柄安全（正例与反例）

- Given (A) C11 对结构体成员取址 `&p.x` 并读写、Go 共享底层数组的切片写入；(B) 空指针解引用、越界指针读写、返回局部栈变量地址后解引用
- When 在 `utiny-vm64-v2` 上重复执行
- Then (A) 每次运行结果与摘要字节级一致且无任何宿主地址泄露；(B) 分别确定性触发 `E-VM-NULL-DEREF`、`E-VM-PTR-BOUNDS`、`E-VM-DANGLING-PTR`，绑定快照 ID 与源范围，不触发 Rust panic

### TYPE2-06 联合体字节视图与指针溯源保护

- Given C11 `union U { uint32_t u; float f; int *p; }`：先写 `u = 0x3f800000u` 再读 `f`；以及先写整数再以 `p` 解引用
- When 在 `utiny-vm64-v2` 执行
- Then 前者确定性读出 `1.0f`（位模式 `0x3f800000`）；后者因缺失有效指针溯源确定性触发 `E-VM-PTR-PROVENANCE`

### TYPE2-07 Go `map`、闭包与接口动态派发

- Given Go 含 `map[string]int` 迭代、捕获循环变量的闭包切片、实现接口的指针/值接收者、`v, ok := x.(T)` 与 `type switch`
- When 执行 `check`、`build`、`run`
- Then `map` 迭代顺序跨运行恒定；非可比较键（如 `map[[]int]int`）编译期报 `E-TYPE-MAP-KEY`；动态派发与类型断言正确路由；未检查失败断言触发 `E-VM-TYPE-ASSERT`

### TYPE2-08 Go 确定性通道、`select` 与死锁检测

- Given (A) 两个单线程调度协程通过无缓冲/缓冲 `chan int` 及 `select` 收发并 `close`；(B) `main` 从永无发送者的通道接收
- When 在 `utiny-vm64-v2` 上执行
- Then (A) 按固定调度与确定性选择策略重复产出一致结果；(B) 调度器立即检测到全阻塞并返回 `E-VM-DEADLOCK`（绑定快照 ID 与阻塞点源范围），不挂起进程

### TYPE2-09 Go 泛型实例化与约束负例

- Given 泛型函数 `func Min[T ~int | ~float64](a, b T) T` 与结构体 `type Box[T comparable] struct { V T }` 的合法实例化及违背约束实例化（如 `Box[[]int]`）
- When 执行 `check`、`build`、`run`
- Then 合法实例单态化通过并正确运行；违背 `comparable` 或类型集约束的调用在编译期返回 `E-TYPE-GENERIC-CONSTRAINT` 并附关联约束定义范围

### TYPE2-10 IR v2 校验器负例拦截

- Given 手工构造的非法 `utiny.ir.v2`（含越界 `TypeId`、值递归结构体环、超 64 KiB 聚合、对 Go `*T` 做指针算术、对 `<-chan` 发射 `ChanSendAt`、非可比较 `MapMake`、非法 ITable）
- When 调用 `verify_ir_v2` 或 `Artifact::decode_and_verify`
- Then 全部在进入 VM 前被拒绝并返回对应稳定 `E-IR-*` 诊断

### TYPE2-11 全类型增量与强制全量 parity

- Given 覆盖标量位宽变更、结构体字段/位域修改、联合体修改、指针/切片变更、接口方法集变更、泛型约束变更与 `0.1`/`0.2` profile 切换的编辑序列
- When 逐步执行默认增量模式与 `--full` 强制全量模式
- Then 每一步的规范化诊断、语义事实、`type_table_digest`、IR 行为、运行结果与验证证据严格等价

## 五层规格

- **战略层**：将 `UTinyCompiler` 从 `0.1` 教学子集演进为覆盖 ISO C11 与 Go 1.22+ 全量基础与复合数据类型的确定性双语言编译器与虚拟机，同时坚守“编译器优先、Agent 增强同一核心、绝对确定性与快照绑定”。
- **范围层**：保留 `c0-safe/0.1`、`go0/0.1`、`utiny.ir.v1`、`utiny-vm32-v1` 不变；新增 `c11/0.2`、`go1/0.2`、`utiny.ir.v2`、`utiny-vm64-v2`，按 M1–M6 分里程碑逐段交付与验收。原生后端、OS I/O、标准库、宏预处理器与宿主多线程排除。
- **结构层**：`CLI / Rust API → Driver（Snapshot + Cache + Evidence）→ C11 / Go1 Frontend（Lexer/Parser/Binder/TypeChecker/ConstEval/Monomorphizer/HIR）→ AnalysisFacts + Typed CFG IR v2（TypeTable + ITable + Globals）→ IR v2 Verifier → utiny-vm64-v2（Handle Memory + Deterministic GC + ITable Dispatch + Single-Thread Goroutine/Chan Scheduler）`。
- **框架层**：版本化 `utiny.ir.v2` 信封、确定性 `TypeTable` 与 `type_table_digest`、固定 `LP64-det` 小端数据模型、规范化 IEEE-754 qNaN、单响应 JSON v1 兼容扩展、固定资源预算与稳定 `E-TYPE-*` / `E-IR-*` / `E-VM-*` 错误码。
- **表现层**：N/A（本地 CLI 与 Rust 库，无 GUI/Web UI）。

## 对既有已确认决策的修订与待人工批准项

以下变更涉及对已确认文档（`constitution.md`、`SPEC-TYPE-001`、`ADR-005`）的范围扩展，均标注为**待人工批准**，须在 M0 硬性暂停点获用户书面确认后方可生效并进入 M1 编码：

| 编号 | 原文档与条款 | 原已确认承诺 | M0 拟议修订（待人工批准） | 兼容保障 |
|---|---|---|---|---|
| REV-01 | `docs/specs/constitution.md` C8（范围纪律） | 首版只承诺 C0、Go0、`utiny-vm32-v1`、共享 CFG IR 等 | 新增 C8.2（0.2+ 演进范围）：在保持 `0.1` 基线完整冻结的前提下，批准 `c11/0.2`、`go1/0.2`、`utiny.ir.v2`、`utiny-vm64-v2`（确定性堆/句柄内存、动态派发、单线程确定性协程调度）；原生后端、系统标准库、包管理、网络服务、MCP、IDE、自动源码修改继续延期 | `0.1` 全部条款不变 |
| REV-02 | `docs/specs/SPEC-TYPE-001.md` 范围与版本条款 | 0.2 仅含 `f32`、固定数组、命名结构体；禁止隐式转换；字符串/切片/指针/枚举/泛型/`f64` 延期 | 由 `SPEC-TYPE-002` 承接并扩展至 C11/Go 全量类型（M1–M6）；`SPEC-TYPE-001` 的 `f32` 拼写、IEEE 除零与 64 KiB 值聚合上限作为 M1–M2 子集决策完整保留 | `c0-safe/0.1`、`go0/0.1` 不受影响 |
| REV-03 | `docs/decisions/adr/ADR-005-type-table-and-ir-v2.md` | 仅定义 `f32`/数组/结构体 `TypeTable`，不承诺内存模型、指针、动态派发或并发 | 由 `ADR-006`（数据模型与数值语义）、`ADR-007`（全量 `TypeTable` 与 IR v2）与 `ADR-008`（`utiny-vm64-v2` 句柄内存、动态派发与单线程调度器）系统化扩展 | `utiny.ir.v1` 与 `utiny-vm32-v1` 完整保留 |
| REV-04 | 虚拟目标数据模型默认值（`ADR-006`） | 首版仅有 `utiny-vm32-v1`（32 位 `i32`） | 拟定 `utiny-vm64-v2` 采用 `LP64-det` 小端模型：C `int=32`、`long=64`、`long long=64`、`long double=f64`、`char=signed`；Go `int`/`uint`/`uintptr=64` | 独立 target ID 隔离 |
 | REV-05 | C11 UB 与浮点转整越界策略（`ADR-006`） | C0 仅规定 32 位 `int` checked 算术 | 拟定 C11 有符号溢出/非法移位/浮点转整越界/非法指针均触发确定性 `E-VM-*` 陷阱；Go 整型补码回绕、浮点转整越界采用确定性饱和截断（或待裁决） | 仅作用于 `0.2` profiles |
 | REV-6 | `crates/utiny-ir/src/v2/types.rs` 值聚合上限 | `MAX_BY_VALUE_AGGREGATE_BYTES = 65_536`（64 KiB，`SPEC-TYPE-001` 子集决策） | 2026-12-13 r2 审查动作 10（裁决 31(a)，R2-41）上调为 `16_777_216`（16 MiB）；超限诊断带位置与 help；`c-lz4` 棘轮基线 2→0 | `0.1` 行为随共享 IR 验证器同步放宽；ABI 边界按值 16 字节上限（ABI-CC-03）不变 |

## 验收与追溯

- 详细能力矩阵、错误码表与 M1–M6 TDD 测试 ID 见 [C11/Go 类型系统能力与演进设计](../architecture/12-c11-go-type-system-and-capabilities.md)。
- 每个里程碑完成后必须执行全量验证链：
  - `cargo build --locked --workspace`
  - `cargo fmt --all -- --check`
  - `cargo clippy --locked --workspace --all-targets -- -D warnings`
  - `cargo test --locked --workspace --test compiler_cli`
  - `cargo test --locked --workspace --test compiler_oracle`
  - `cargo test --locked --workspace --test ir_vm`
  - `cargo test --locked --workspace --test incremental_parity`
  - `cargo test --locked --workspace --test verification`
  - `cargo test --locked --workspace --test harness`
  - `cargo test --locked --workspace --all-targets`
  - `cargo llvm-cov --locked --all-features --workspace --lcov --output-path lcov.info --fail-under-lines 80`
  - `bash scripts/self-check.sh`

## 0.3 演进衔接（待人工批准，2026-12-03）

- `c11/0.2` 与 `go1/0.2` 类型系统与 `utiny-vm64-v2` 核心已于 2026-12-02 验收固化。在此之上，`c11/0.3` 与 `go1/0.3` 扩展跨模块 `TypeTable` 归一化重映射、模块级全局/静态变量、C11 预处理器、Go 多包导入/包级 `var`/`init()` 与确定性虚拟标准库原语（含确定性 `stdout`/`stderr` 缓冲），具体规则见 `SPEC-MOD-001`、`SPEC-LINK-001` 与 `SPEC-GRAPH-001`。
