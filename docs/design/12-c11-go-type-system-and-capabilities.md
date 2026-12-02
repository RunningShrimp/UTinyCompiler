# C11 与 Go 全量类型系统：能力矩阵、错误码注册表与 M0–M6 演进规划

> **状态**：M0 架构已批准（2026-12-02）。
> 本文件与 `SPEC-TYPE-002`、`ADR-006`、`ADR-007`、`ADR-008` 共同构成已确认的 M0 架构基线，按 M1–M6 严格 TDD 推进。

## 1. Profile 与 Target 版本隔离矩阵

| Profile | 绑定 Target | IR 格式 | 定位 | 兼容承诺 |
|---|---|---|---|---|
| `c0-safe/0.1` | `utiny-vm32-v1` | `utiny.ir.v1` | 已验收 P0 基线 | **永久冻结**，行为/诊断/产物零回归 |
| `go0/0.1` | `utiny-vm32-v1` | `utiny.ir.v1` | 已验收 P0 基线 | **永久冻结**，行为/诊断/产物零回归 |
| `c11/0.2` | `utiny-vm64-v2` | `utiny.ir.v2` | ISO C11 全量基础与复合类型（按 M1–M6 渐进启用） | 新能力未验证前保持 `recognized_unsupported` |
| `go1/0.2` | `utiny-vm64-v2` | `utiny.ir.v2` | Go 1.22+ 全量基础与复合类型（按 M1–M6 渐进启用） | 新能力未验证前保持 `recognized_unsupported` |

> **说明**：`capabilities` 响应在现有 `utiny.response.v1` 兼容信封内新增可选结构化字段 `type_capabilities` 与 `data_model`（仅作为 `result` 对象附加属性，不破坏 `response-v1.schema.json` 既有必填字段与 `0.1` 测试断言）。

## 2. 完整类型能力矩阵（`capabilities` 契约）

所有 M1–M6 能力在通过对应里程碑的跨宿主黄金向量、IR v2 校验负例、Compiler oracle 与增量 parity 验证之前，其 `capabilities` 状态必须保持 `recognized_unsupported` 或 `outside_profile`，**严禁提前标注 `supported`**。

| 能力 ID | 适用 Profile | 目标里程碑 | 当前状态（M6 验收） | 限制与目标声明 | 依赖 | 验收 ID |
|---|---|---|---|---|---|---|
| `type.scalar.baseline_01` | `c0-safe/0.1`, `go0/0.1` | 基线（已验收） | `supported` | `I32`/`Bool`/`Unit` on `utiny-vm32-v1` | `utiny.ir.v1` | `TYPE-BASE-01` |
| `type.scalar.f32` | `c11/0.2`, `go1/0.2` | M1 | `supported` | IEEE binary32，规范化 qNaN `0x7fc00000`，IEEE 除零 | `ADR-006`, `IR v2` | `TEST-M1-F32` |
| `type.scalar.f64` | `c11/0.2`, `go1/0.2` | M1 | `supported` | IEEE binary64，规范化 qNaN `0x7ff8000000000000`；C `long double` 映射为 `f64`（`c11.long_double_width=64`） | `type.scalar.f32` | `TEST-M1-F64` |
| `type.scalar.int_widths` | `c11/0.2`, `go1/0.2` | M1 | `supported` | C `char`/`short`/`int`/`long`/`long long`（`LP64-det`）；Go `int8..64`/`uint8..64`/`int`/`uint`/`uintptr`/`byte`/`rune` | `ADR-006` | `TEST-M1-INT` |
| `type.scalar.bool` | `c11/0.2`, `go1/0.2` | M1 | `supported` | C `_Bool`（0/1 规范化）；Go `bool` | `IR v2` | `TEST-M1-BOOL` |
| `type.scalar.complex` | `c11/0.2`, `go1/0.2` | M1 | `supported` | C `float/double/long double _Complex`；Go `complex64`/`complex128` | `type.scalar.f64` | `TEST-M1-COMPLEX` |
| `type.const.untyped` | `go1/0.2` | M1 | `supported` | 纯 `std` 精确整型/≥256-bit 浮点/复数/布尔/字符/字符串常量求值 | 共享精确数值模块 | `TEST-M1-CONST` |
| `type.conversion.c11_uac` | `c11/0.2` | M1 | `supported` | C11 整型提升、常用算术转换与显式强转；全部降级为 `CastAt` | `type.scalar.int_widths` | `TEST-M1-C11-CONV` |
| `type.conversion.go_explicit` | `go1/0.2` | M1 | `supported` | 零隐式转换；显式 `T(x)`；浮点转整越界策略在 `capabilities` 显式声明 | `type.scalar.int_widths` | `TEST-M1-GO-CONV` |
| `type.array.fixed` | `c11/0.2`, `go1/0.2` | M2 | `supported` | 定长数组，单按值聚合 ≤ `64 KiB`；编译期常量越界 + VM 动态越界 | `TypeTable` | `TEST-M2-ARRAY` |
| `type.struct.value` | `c11/0.2`, `go1/0.2` | M2 | `supported` | 命名/匿名结构体，深复制值语义，单按值聚合 ≤ `64 KiB`，固定 `LP64-det` 布局 | `TypeTable` | `TEST-M2-STRUCT` |
| `type.struct.bitfield` | `c11/0.2` | M2 | `supported` | LSB-first 确定性位域布局，支持无名 `: 0` 对齐，禁止取址 | `type.struct.value` | `TEST-M2-BITFIELD` |
| `type.struct.flex_array` | `c11/0.2` | M2 | `supported` | 仅允许在非空结构体末尾，`sizeof` 计 0，配合 M3 动态分配使用 | `type.struct.value` | `TEST-M2-FAM` |
| `type.struct.embedding` | `go1/0.2` | M2 | `supported` | Go 匿名嵌入字段提升与歧义字段静态检测 | `type.struct.value` | `TEST-M2-EMBED` |
| `type.enum.c11` | `c11/0.2` | M2 | `supported` | C11 `enum` 常量求值与固定底层整型选择规则 | `type.scalar.int_widths` | `TEST-M2-ENUM` |
| `type.alias_and_named` | `c11/0.2`, `go1/0.2` | M2 | `supported` | C `typedef`；Go `type A B`（独立名义类型）vs `type A = B`（类型别名） | `TypeTable` | `TEST-M2-ALIAS` |
| `type.qualifiers.c11` | `c11/0.2` | M2–M3 | `supported` | `const`/`volatile`/`restrict`/`_Atomic` 单线程确定性语义与静态/运行诊断 | `ADR-006`, `ADR-008` | `TEST-M3-QUAL` |
| `type.memory.handle_vm` | `c11/0.2`, `go1/0.2` | M3 | `supported` | `(alloc_id, offset, gen)` 句柄+溯源内存，默认 `16 MiB` 预算，零宿主地址 | `ADR-008` | `TEST-M3-MEM` |
| `type.pointer.c11` | `c11/0.2` | M3 | `supported` | `*T`、`void*`、`NULL`、数组/函数退化、指针算术（同分配）、生命周期检测 | `type.memory.handle_vm` | `TEST-M3-CPTR` |
| `type.func_pointer.c11` | `c11/0.2` | M3 | `supported` | C 函数指针、`CallIndirectAt`、非空与签名校验 | `type.pointer.c11` | `TEST-M3-FPTR` |
| `type.union.c11` | `c11/0.2` | M3 | `supported` | 确定性小端字节视图 + 指针溯源防伪造 | `type.memory.handle_vm` | `TEST-M3-UNION` |
| `type.array.vla` | `c11/0.2` | M3 | `supported` | 作用域栈帧分配 `StackAlloc`，离开作用域自动失效 | `type.memory.handle_vm` | `TEST-M3-VLA` |
| `type.pointer.go` | `go1/0.2` | M3 | `supported` | `*T`、`nil` 检测、逃逸堆分配、禁止指针算术 | `type.memory.handle_vm` | `TEST-M3-GOPTR` |
| `type.string.go` | `go1/0.2` | M3 | `supported` | 不可变 UTF-8 字节视图、拼接/切片/索引、`string`/`[]byte`/`[]rune` 显式转换 | `type.memory.handle_vm` | `TEST-M3-STR` |
| `type.slice.go` | `go1/0.2` | M3 | `supported` | `(alloc_id, offset, len, cap)`、共享底层数组、`make`/`len`/`cap`/`append`/`copy`/三索引切片 | `type.memory.handle_vm` | `TEST-M3-SLICE` |
| `type.map.go` | `go1/0.2` | M4 | `supported` | `BTreeMap` 确定性存储与升序迭代、可比较键约束、`NaN` 键规则、`nil` 写陷阱 | `type.memory.handle_vm` | `TEST-M4-MAP` |
| `type.closure.go` | `go1/0.2` | M4 | `supported` | 函数值、堆捕获单元、Go 1.22+ 循环变量逐迭代捕获 | `type.memory.handle_vm` | `TEST-M4-CLOSURE` |
| `type.interface.go` | `go1/0.2` | M4 | `supported` | 方法集（含嵌入提升）、静态 ITable 动态派发、空/非空接口、类型断言、`type switch` | `type.struct.embedding`, `ADR-008` | `TEST-M4-IFACE` |
| `type.chan.go` | `go1/0.2` | M5 | `supported` | 单线程确定性协程调度、`chan T`/`<-chan T`/`chan<- T`、`close`、`select`、`E-VM-DEADLOCK` | `ADR-008` | `TEST-M5-CHAN` |
| `type.generics.go` | `go1/0.2` | M5 | `supported` | 类型参数、类型实参推导、接口/并集/`~T`/`comparable` 约束、确定性单态化 | `type.interface.go` | `TEST-M5-GEN` |
| `type.compat.incremental_v2` | 全部 profile | M6 | `supported` | 全类型变更 100 步/语言增量 parity + `0.1` 零回归 + 完整验收归档 | M1–M5 | `TEST-M6-PARITY` |

## 3. 稳定错误码注册表

### 3.1 项目输入与配置错误（`stage: project_input`）

- `E-TARGET-PROFILE-MISMATCH`：`language_profile` 与 `target` 组合不兼容（例如 `c11/0.2` 搭配 `utiny-vm32-v1`）。
- 既有 `E-PROJECT-*`、`E-TARGET-UNSUPPORTED`、`E-UNSUPPORTED-FEATURE` 保持不变。

### 3.2 类型检查与前端语义错误（`stage: type_check` / `bind`）

| 错误码 | 触发场景 | 必填诊断字段 |
|---|---|---|
| `E-TYPE-ASSIGN` | 赋值或初始化两侧类型不满足语言可赋值规则（含 Go 禁止隐式转换） | `primary`, `related`, `expected`, `actual`, `constraint_id`, `explain_id` |
| `E-TYPE-ARGUMENT` | 函数/方法调用实参与形参类型不匹配 | 同上（`related` 指向形参声明） |
| `E-TYPE-RETURN` | `return` 表达式类型或数量与签名不匹配 | 同上（`related` 指向函数签名） |
| `E-TYPE-OPERATOR` | 一元/二元运算符操作数类型非法 | `primary`, `expected`, `actual`, `constraint_id` |
| `E-TYPE-CONVERSION` | 显式类型转换 `(T)x` 或 `T(x)` 在源语言规则下非法 | `primary`, `expected`, `actual`, `constraint_id` |
| `E-TYPE-CONST-OVERFLOW` | 编译期常量/Go 无类型常量无法表示为目标类型 | `primary`, `expected`, `actual`, `constraint_id` |
| `E-TYPE-INCOMPLETE` | 对不完整类型（`void`、前向声明未定义 `struct`、未定长数组）求值/`sizeof`/定义对象 | `primary`, `related`, `constraint_id` |
| `E-TYPE-CONST-ASSIGN` | 写入 `const` 限定左值或 Go 不可寻址/只读位置 | `primary`, `related`, `constraint_id` |
| `E-TYPE-QUALIFIER-DISCARD` | 隐式丢弃 `const`/`volatile`/`restrict` 限定符 | `primary`, `expected`, `actual`, `constraint_id` |
| `E-TYPE-RESTRICT-NON-PTR` | C11 `restrict` 用于非对象指针类型 | `primary`, `constraint_id` |
| `E-TYPE-ATOMIC-INVALID` | C11 `_Atomic` 用于函数类型、数组类型或重复限定 | `primary`, `constraint_id` |
| `E-TYPE-ARRAY-LENGTH` | 数组长度为负、非常量（非 VLA 上下文）或超限 | `primary`, `expected`, `actual`, `constraint_id` |
| `E-TYPE-ARRAY-INIT` | 数组初始化元素个数或类型不合法 | `primary`, `expected`, `actual`, `constraint_id` |
| `E-TYPE-ARRAY-BOUNDS` | 编译期可判定常量索引 `< 0` 或 `>= len` | `primary`, `expected`, `actual`, `constraint_id` |
| `E-TYPE-VLA-SCOPE` | C11 VLA 用于文件作用域、`static` 或 `struct`/`union` 成员 | `primary`, `constraint_id` |
| `E-TYPE-EMPTY-STRUCT` | C11 空结构体或空联合体 | `primary`, `constraint_id` |
| `E-TYPE-STRUCT-FIELD` | 结构体重复字段名、非法递归值字段或 Go 嵌入字段歧义 | `primary`, `related`, `constraint_id` |
| `E-TYPE-STRUCT-INIT` | 结构体字面量缺字段、重复字段或类型不匹配 | `primary`, `related`, `constraint_id` |
| `E-TYPE-BITFIELD` | C11 位域基础类型非法、宽度超限、负宽或对位域取址/`sizeof` | `primary`, `constraint_id` |
| `E-TYPE-FLEX-ARRAY` | 柔性数组成员不在末尾、位于唯一成员结构体或作为数组元素 | `primary`, `constraint_id` |
| `E-TYPE-UNKNOWN-FIELD` | 访问未定义字段或方法 | `primary`, `related`, `constraint_id` |
| `E-TYPE-UNION-INIT` | C11 联合体初始化字段非法或多重初始化冲突 | `primary`, `constraint_id` |
| `E-TYPE-ENUM` | C11 枚举常量溢出或重复枚举标识符 | `primary`, `related`, `constraint_id` |
| `E-TYPE-PTR-ARITH` | Go 对 `*T` 执行指针算术，或 C11 对 `void*`/函数指针执行算术 | `primary`, `constraint_id` |
| `E-TYPE-NOT-COMPARABLE` | Go 对不可比较类型执行 `==`/`!=` 或作为 `map` 键 | `primary`, `actual`, `constraint_id` |
| `E-TYPE-MAP-KEY` | Go `map[K]V` 键类型不满足可比较约束 | `primary`, `actual`, `constraint_id` |
| `E-TYPE-INTERFACE-UNSATISFIED` | 具体类型未实现目标接口（给出缺失或签名不匹配的方法名） | `primary`, `related`, `expected`, `actual`, `constraint_id` |
| `E-TYPE-CHAN-DIR` | Go 向只读通道发送、从只写通道接收或关闭只读通道 | `primary`, `expected`, `actual`, `constraint_id` |
| `E-TYPE-GENERIC-ARITY` | 泛型类型实参个数不匹配 | `primary`, `related`, `expected`, `actual`, `constraint_id` |
| `E-TYPE-GENERIC-CONSTRAINT` | 类型实参不满足泛型类型参数约束 | `primary`, `related`, `expected`, `actual`, `constraint_id` |
| `E-TYPE-GENERIC-INFER` | 无法推导泛型类型实参，要求显式提供 | `primary`, `related`, `constraint_id` |

### 3.3 IR v2 校验器错误（`stage: project_input` / `verify_ir`）

- `E-IR-TARGET`、`E-IR-DIGEST`、`E-IR-TYPE-ID`、`E-IR-TYPE-CYCLE`、`E-IR-TYPE-DEPTH`、`E-IR-AGGREGATE-SIZE`、`E-IR-FIELD`、`E-IR-BITFIELD`、`E-IR-FLEX-ARRAY`、`E-IR-PTR-ARITH`、`E-IR-MAP-KEY`、`E-IR-CHAN-DIR`、`E-IR-ITABLE`、`E-IR-CAST`、`E-IR-GLOBAL`、`E-IR-SCOPE`、`E-IR-SHAPE`、`E-IR-TYPE`、`E-IR-LOCAL`、`E-IR-UNINITIALIZED`、`E-IR-JUMP`、`E-IR-CALL`、`E-IR-SOURCE-SPAN`。

### 3.4 `utiny-vm64-v2` 运行时故障与预算错误（`category: runtime_fault` / `project_config`）

- **算术与转换**：`E-VM-DIVIDE-BY-ZERO`、`E-VM-OVERFLOW`、`E-VM-SHIFT-OVERFLOW`、`E-VM-NEGATIVE-SHIFT`、`E-VM-FLOAT-TO-INT`。
- **数组/切片/字符串**：`E-VM-ARRAY-BOUNDS`、`E-VM-SLICE-BOUNDS`、`E-VM-SLICE-CAP`、`E-VM-STRING-BOUNDS`。
- **句柄内存与指针**：`E-VM-NULL-DEREF`、`E-VM-DANGLING-PTR`、`E-VM-PTR-BOUNDS`、`E-VM-PTR-ALIGN`、`E-VM-PTR-PROVENANCE`、`E-VM-CONST-WRITE`、`E-VM-DOUBLE-FREE`、`E-VM-NULL-CALL`、`E-VM-FUNC-SIG`。
- **映射与接口**：`E-VM-NIL-MAP-WRITE`、`E-VM-NIL-INTERFACE`、`E-VM-TYPE-ASSERT`。
- **通道与调度**：`E-VM-SEND-CLOSED-CHAN`、`E-VM-CLOSE-NIL-CHAN`、`E-VM-CLOSE-CLOSED-CHAN`、`E-VM-DEADLOCK`。
- **资源预算**：`E-VM-BUDGET`、`E-VM-FRAME-BUDGET`、`E-VM-MEMORY-BUDGET`、`E-VM-GOROUTINE-BUDGET`。

## 4. M1–M6 分里程碑 TDD 计划与 Crate 分工

每个里程碑严格执行：**失败测试（保留红态输出） → `utiny-core` → `utiny-ir` → `utiny-frontends` → `utiny-driver` → `utiny-cli` → 绿态测试 → 全量门禁**。

| 里程碑 | 核心交付 | 涉及 Crates | 关键测试 ID 与验证目标 |
|---|---|---|---|
| **M1** | 共享精确数值模块（纯 `std`）、`TypeTable + TypeId + IR v2` 骨架、`utiny-vm64-v2` 标量执行、`c11/0.2` & `go1/0.2` 全量基础标量（`f32`/`f64`/全宽整型/`bool`/`_Bool`/`char`/`rune`/复数/Go 无类型常量/C11 UAC/显式转换） | `utiny-core`（profile/target/numerics）、`utiny-ir`（`v2` 骨架/校验/VM 标量）、`utiny-frontends`（`c11`/`go1` 标量前端）、`utiny-driver`、`utiny-cli` | `TEST-M1-GOLD-*`（跨宿主位模式黄金向量）、`TEST-M1-CONV-*`、`TEST-M1-IRV2-*`、`TEST-M1-INC-*` |
| **M2** | 定长数组、`struct`（嵌套、C11 位域、C11 柔性数组声明校验、Go 匿名嵌入）、C11 `enum`/`typedef`、Go 具名类型与别名、深复制与越界诊断 | `utiny-ir`（聚合类型/布局/位域指令/校验/VM）、`utiny-frontends`（类型定义表与聚合 lowering）、`utiny-driver`（语义事实类型投影与声明环境失效） | `TEST-M2-ARR-*`、`TEST-M2-STRUCT-*`、`TEST-M2-BITFIELD-*`、`TEST-M2-EMBED-*`、`TEST-M2-ALIAS-*`、`TEST-M2-INC-*` |
| **M3** | 确定性 `(alloc_id, offset, gen)` 内存 + 溯源表 + 作用域释放 + 确定性 GC；C11 指针/`void*`/函数指针/`union`/VLA/限定符；Go `*T`/`string`/`[]T` | `utiny-ir`（`MemoryStore`、GC、内存/切片/字符串指令与校验）、`utiny-frontends`（寻址/逃逸/VLA/切片/字符串）、`utiny-driver`（`RunLimitsV2` 内存预算） | `TEST-M3-PTR-*`（含空/越界/悬垂/溯源/只读负例）、`TEST-M3-UNION-*`、`TEST-M3-VLA-*`、`TEST-M3-SLICE-*`、`TEST-M3-STR-*` |
| **M4** | Go `map[K]V`（`BTreeMap` 有序存储与 `NaN` 键规则）、函数值与闭包捕获（Go 1.22+ 循环语义）、方法集、`interface` ITable 动态派发、类型断言、`type switch` | `utiny-ir`（Map/Closure/ITable 指令与校验）、`utiny-frontends`（闭包逃逸、方法集、ITable 构建）、`utiny-driver`（方法/接口事实查询） | `TEST-M4-MAP-*`、`TEST-M4-CLOSURE-*`、`TEST-M4-IFACE-*`、`TEST-M4-SWITCH-*` |
| **M5** | 单线程确定性协程调度器、`chan T`/单向通道/`close`/`select`/`E-VM-DEADLOCK`、Go 泛型类型参数/约束检查/确定性单态化 | `utiny-ir`（Scheduler/Channel/Select 指令与校验）、`utiny-frontends`（通道类型与泛型单态化）、`utiny-driver`（死锁关联范围与并发预算） | `TEST-M5-CHAN-*`、`TEST-M5-SELECT-*`、`TEST-M5-DEADLOCK-*`、`TEST-M5-GEN-*` |
| **M6** | `0.1` 完整零回归验证、全类型变更增量 parity（每语言 ≥ 100 步跨标量/聚合/指针/接口/泛型/profile 切换序列）、`capabilities` 最终状态核对与验收归档 | 全 workspace + `tests/` + `docs/acceptance/` | `TEST-M6-COMPAT-*`、`TEST-M6-PARITY-*`、双发布门（Compiler oracle + Harness contract 2/2 + `llvm-cov ≥ 80%`） |

## 5. 与既有已确认文档的差异清单及待人工批准项

详见 `SPEC-TYPE-002` §对既有已确认决策的修订与待人工批准项（`REV-01` 至 `REV-05`）。核心待确认项汇总如下：

1. **范围与架构放行（`REV-01`–`REV-03`）**：批准 `SPEC-TYPE-002`、`ADR-006`、`ADR-007`、`ADR-008` 与对 `constitution.md` C8 的 `0.2+` 范围增补（不修改 `0.1` 条款），保留 `Cargo.toml`/`Cargo.lock` 零新增依赖。
2. **虚拟目标数据模型（`REV-04`）**：确认 `utiny-vm64-v2` 采用 `LP64-det` 小端模型（C `int=32`/`long=64`/`long double=f64`/`char=signed`，Go `int`/`uint`/`uintptr=64`），或选择替代方案（`LLP64-det` / `unsigned char`）。
3. **C11 UB 与浮点转整越界策略（`REV-05`）**：确认 C11 有符号溢出/非法移位/浮点转整越界触发确定性 `E-VM-*` 陷阱、Go 整型回绕且浮点转整越界采用确定性饱和截断，或选择替代策略。
