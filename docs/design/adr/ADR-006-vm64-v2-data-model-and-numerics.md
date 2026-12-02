# ADR-006：`utiny-vm64-v2` 虚拟目标数据模型、数值语义与确定性陷阱策略

## 状态

已批准，2026-12-02（用户 M0 裁决确认 `LP64-det` 小端、`char=signed`、C11 确定性陷阱与 Go 回绕/浮点转整饱和截断）。适用于新语言 profile `c11/0.2` 与 `go1/0.2` 及新目标 `utiny-vm64-v2`，不改变已验收的 `c0-safe/0.1`、`go0/0.1`、`utiny.ir.v1` 与 `utiny-vm32-v1`。

## 背景

`UTinyCompiler` 需要从 `0.1`（仅 `i32`/`bool`/`unit`、`utiny-vm32-v1`）扩展为完整覆盖 ISO C11 与 Go 1.22+ 全部基础与复合类型的确定性编译器与虚拟机。C11 与 Go 均包含多宽度整型、IEEE-754 浮点与复数、聚合布局（`sizeof`/`_Alignof`/位域/`union` 字节视图）以及不同的未定义/实现定义行为边界。若任由宿主 CPU 架构（x86_64 vs arm64）、宿主 C ABI（LP64 vs LLP64、`char` 符号性、`long double` 80-bit/128-bit）或宿主浮点 NaN 负载渗入编译与执行结果，将直接破坏宪法 C4（绝对确定性与快照绑定）。

因此必须在 M0 阶段冻结独立于宿主的 64 位虚拟目标数据模型与数值语义契约。

## 决策

### 1. 目标与 Profile 隔离

- 保持 `c0-safe/0.1`、`go0/0.1` 绑定 `utiny-vm32-v1` 与 `utiny.ir.v1`，代码路径与行为完全冻结。
- 引入新执行目标 `utiny-vm64-v2`（数据模型版本 `data_model_version = "lp64-det-v2"`）与新语言 profile `c11/0.2`、`go1/0.2`。
- `manifest` 中 `c11/0.2` 与 `go1/0.2` 仅允许指向 `utiny-vm64-v2`；`c0-safe/0.1` 与 `go0/0.1` 仅允许指向 `utiny-vm32-v1`。不匹配时在 `ProjectInput::capture` 阶段拒绝（`E-TARGET-PROFILE-MISMATCH`）。

### 2. 固定 64 位小端数据模型（`LP64-det`）

字节序在所有宿主平台上固定为 **Little-Endian（小端序）**。所有大小与对齐规则独立于宿主平台：

#### C11（`c11/0.2`）标量与派生类型布局

| C11 类型 | 规范化 IR 类型 | 大小（字节） | 对齐（字节） | 语义说明 |
|---|---|---|---|---|
| `void` | `Unit` | 不完整类型（不可 `sizeof`） | N/A | 仅允许作为函数结果或 `void*` 指向类型 |
| `_Bool` | `Bool` | 1 | 1 | 规范化为 `0` 或 `1`；任何非零标量转为 `_Bool` 得 `1` |
| `char` / `signed char` | `Int(I8, signed)` | 1 | 1 | 默认 `char` 为有符号 8 位（`[-128, 127]`），独立类型身份（与 `signed char` 区分，符合 C11 §6.2.5p15） |
| `unsigned char` | `Int(U8, unsigned)` | 1 | 1 | `[0, 255]`，模 \(2^8\) 回绕 |
| `short` / `unsigned short` | `I16` / `U16` | 2 | 2 | 二进制补码 / 模 \(2^{16}\) |
| `int` / `unsigned int` | `I32` / `U32` | 4 | 4 | 二进制补码 / 模 \(2^{32}\) |
| `long` / `unsigned long` | `I64` / `U64` | 8 | 8 | LP64 固定 64 位 |
| `long long` / `unsigned long long` | `I64` / `U64` | 8 | 8 | 固定 64 位，与 `long` 具有独立 C11 类型秩（rank） |
| `size_t` / `uintptr_t` | `U64` | 8 | 8 | 固定 64 位无符号 |
| `ptrdiff_t` / `intptr_t` | `I64` | 8 | 8 | 固定 64 位有符号 |
| `float` | `Float(F32)` | 4 | 4 | IEEE-754 binary32 |
| `double` | `Float(F64)` | 8 | 8 | IEEE-754 binary64 |
| `long double` | `Float(F64)` | 8 | 8 | 确定性映射为 IEEE-754 binary64，在 `capabilities` 显式声明 `c11.long_double_width = 64` |
| `float _Complex` | `Complex(F32)` | 8 | 4 | 等价于 `struct { float re; float im; }` 连续小端布局 |
| `double _Complex` / `long double _Complex` | `Complex(F64)` | 16 | 8 | 等价于 `struct { double re; double im; }` 连续小端布局 |
| `enum E` | `Enum { underlying }` | 4 或 8 | 4 或 8 | 所有枚举值落入 `i32` 时底层为 `int`（4 字节）；否则按 `u32` → `i64` → `u64` 固定选择最小可容纳类型 |
| 指针 `*T` / `void*` / 函数指针 | `Pointer` / `Func` | 8 | 8 | 逻辑布局 8 字节；VM 内部以带溯源句柄存储（见 `ADR-008`） |

#### C11 聚合布局规则

- **`struct`**：按源码字段顺序排布；每个成员按 `alignof(field)` 向上对齐，整体对齐 `alignof(S) = max(alignof(field))`（空结构体在标准 C11 中拒绝，报 `E-TYPE-EMPTY-STRUCT`），尾部补齐至 `alignof(S)` 的整数倍。
- **位域（bit-field）**：仅允许 `_Bool` 及有符号/无符号整型；在当前存储单元（按声明类型位宽）内从 **LSB 向 MSB** 紧密排布；当剩余位不足或遇到 `: 0` 无名位域时，对齐至下一个同类型存储单元边界；宽度大于类型位宽或命名位域宽度为 0 静态拒绝（`E-TYPE-BITFIELD`）。
- **柔性数组成员（FAM）**：仅允许作为含至少一个具名成员的 `struct` 的最后一个成员；`sizeof(S)` 不计入柔性数组大小（按前置成员与整体对齐计算）；不可作为数组元素或嵌套结构体成员（`E-TYPE-FLEX-ARRAY`）。
- **`union`**：所有成员偏移均为 `0`；整体对齐为成员最大对齐，大小为成员最大尺寸向上取整至整体对齐的倍数；底层采用确定性小端字节缓冲加指针溯源表。

#### Go 1.22+（`go1/0.2`）标量与复合类型布局

| Go 类型 | 规范化 IR 类型 | 逻辑大小（字节） | 对齐（字节） | 语义说明 |
|---|---|---|---|---|
| `bool` | `Bool` | 1 | 1 | 零值 `false` |
| `int8` / `uint8` / `byte` | `I8` / `U8` | 1 | 1 | `byte` 为 `uint8` 类型别名 |
| `int16` / `uint16` | `I16` / `U16` | 2 | 2 | 二进制补码回绕 |
| `int32` / `uint32` / `rune` | `I32` / `U32` | 4 | 4 | `rune` 为 `int32` 类型别名 |
| `int64` / `uint64` | `I64` / `U64` | 8 | 8 | 二进制补码回绕 |
| `int` / `uint` / `uintptr` | `I64` / `U64` / `U64` | 8 | 8 | 固定 64 位，与 `int64`/`uint64` 保持名义独立 |
| `float32` / `float64` | `Float(F32)` / `Float(F64)` | 4 / 8 | 4 / 8 | IEEE-754 binary32 / binary64 |
| `complex64` / `complex128` | `Complex(F32)` / `Complex(F64)` | 8 / 16 | 4 / 8 | `{ real, imag }` |
| `string` | `String` | 16 | 8 | 不可变句柄 `(alloc_id, offset, len)`，UTF-8 字节视图 |
| `[N]T` | `Array(T, N)` | `N * sizeof(T)` | `alignof(T)` | 值语义；零元素数组 `[0]T` 大小 0 |
| `[]T` | `Slice(T)` | 24 | 8 | `(alloc_id, offset, len, cap)`；`nil` 切片 `alloc_id=0` |
| `struct` | `Struct` | 按字段自然对齐 | `max(alignof)` | 空结构体 `struct{}` 大小 0、对齐 1；支持匿名嵌入与字段/方法提升 |
| `*T` | `Pointer(allow_arith=false)` | 8 | 8 | `nil` 为 `alloc_id=0`；禁止指针算术 |
| `func` / 闭包 | `Func(is_closure=true)` | 8 | 8 | `(func_idx, env_alloc_id)`；`nil` 为 `func_idx=0` |
| `interface` / `any` | `Interface` | 16 | 8 | `(concrete_type_id, data)`；`nil` 为 `concrete_type_id=0` |
| `map[K]V` | `Map(K, V)` | 8 | 8 | 句柄 `map_id`；`K` 必须可比较 |
| `chan T` / 单向 | `Chan(T, dir)` | 8 | 8 | 句柄 `chan_id` |

### 3. 确定性浮点、复数与无类型常量语义（`numeric_semantics_version = "ieee754-det-v2"`）

1. **纯 `std` 精确常量求值与十进制解析**：
   - 沿用并扩展 `crates/utiny-frontends/src/go0/integer.rs` 的纯 `std` 任意精度整数实现，构建共享精确数值模块（大整数 + 精确十进制/有理数 + ≥256 位尾数高精度浮点，满足 Go 规范对无类型常量精度的硬性要求）。
   - 十进制与十六进制浮点字面量在精确域解析后，执行**单次** IEEE-754 round-to-nearest-even 舍入到 binary32 或 binary64 位模式；禁止调用宿主 `strtof`/`strtod` 或依赖 Rust `Display` 文本作为黄金判定依据。
2. **NaN 规范化**：
   - `f32` 唯一规范化 quiet NaN 位模式：`0x7fc0_0000_u32`。
   - `f64` 唯一规范化 quiet NaN 位模式：`0x7ff8_0000_0000_0000_u64`。
   - 任何产生 NaN 的常量求值、算术、复数运算或窄化/拓宽转换，输出前均强制规范化为上述固定位模式（消除 x86_64 与 arm64 在 NaN 符号位与负载传播上的硬件差异）。
3. **零值、无穷与除零**：
   - 严格保留 `-0.0`（`0x8000_0000` / `0x8000_0000_0000_0000`）；`+0.0 == -0.0` 为 `true`。
   - 浮点除零沿用 `ADR-005` 已批准的 IEEE 规则：非零除以 `±0.0` 得 `±Inf`，`±0.0 / ±0.0` 得规范化 qNaN，不复用整型 `E-VM-DIVIDE-BY-ZERO`。
   - 禁止 fast-math 与 FMA 乘加收缩（`a * b + c` 必须分步舍入）。
4. **复数运算**：
   - 加减乘按分步 IEEE 实部/虚部公式计算并规范化 NaN；复数除法采用 Smith/Baudin 缩放算法（先按 `max(|c|, |d|)` 缩放避免中间平方上溢），并遵循 C11 Annex G / Go 规范对 `Inf`/`NaN` 的边界规则，所有 NaN 分量规范化。
5. **结果序列化**：
   - 机器输出（JSON v1 / `verify` 证据）对浮点结果同时给出 `class`（`"finite"` | `"neg_zero"` | `"pos_inf"` | `"neg_inf"` | `"nan"`）与十六进制/无符号整数 `bits`。

### 4. 语言专属类型转换与 C11 UB 确定性陷阱策略

- **C11 隐式提升与转换**：
  - 整型提升（C11 §6.3.1.1）：秩低于 `int` 的整型（`_Bool`、`char`、`signed char`、`unsigned char`、`short`、`unsigned short` 及对应位域）提升为 `int`（因 `int` 可容纳全部取值）。
  - 常用算术转换（C11 §6.3.1.8）：`long double`（按 `f64` 处理）→ `double` → `float` → 整型提升后按秩与符号性转换；所有转换在前端降级为显式 `CastAt` IR 指令。
  - 数组/函数退化：表达式上下文中（`sizeof`、`_Alignof`、一元 `&` 及字符串初始化数组外）`T[N]` 退化为 `T*`，函数设计符退化为函数指针。
- **Go 零隐式转换**：
  - 仅无类型常量按 Go 规范的可表示性规则隐式物化到目标类型或默认类型（`bool`/`int`/`rune`/`float64`/`complex128`/`string`）。
  - 任何两个不同具名或基础类型之间必须使用显式转换 `T(x)`，否则静态报 `E-TYPE-*`。
- **C11 UB 确定性陷阱（零宿主 UB）**：
  - 有符号整型溢出（含 `INT_MIN / -1`、`INT_MIN % -1`）：触发 `E-VM-OVERFLOW`（延续 C0 `0.1` 的确定性检查理念；若人工批准选择回绕模式则改为 `Overflow::Wrapping`）。
  - 整型除零/取余零：C11 与 Go 均触发 `E-VM-DIVIDE-BY-ZERO`。
  - 移位越界：C11 移位量 `< 0` 或 `>= width` 触发 `E-VM-SHIFT-OVERFLOW`；Go 负移位量触发 `E-VM-NEGATIVE-SHIFT`，移位量 `>= width` 按 Go 规范归零或符号填充。
  - 浮点转整型越界/NaN：C11 触发 `E-VM-FLOAT-TO-INT`；Go 采用确定性饱和截断（`NaN -> 0`，超出上下界钳位至目标最小/最大值，并在 `capabilities` 显式声明 `go1.float_to_int_overflow = "saturate_zero_nan"`）。
  - 指针、内存与并发违规：见 `ADR-008`。

## 备选方案

| 议题 | 备选方案 | 优点 | 风险/代价 | 结论 |
|---|---|---|---|---|
| 64 位数据模型 | `LLP64-det`（C `long=32`） | 贴近 Windows ABI | 与 Linux/macOS 64 位主流 C 代码预期不符 | 不推荐（保留作 M0 用户裁决选项） |
| 64 位数据模型 | **`LP64-det`（C `long=64`，`char=signed`）** | 贴近主流 Unix x86_64 C11 与 Go 64 位一致 | 需在 `capabilities` 显式声明以免与 arm64 `unsigned char` 混淆 | **推荐** |
| C `long double` | 软实现 IEEE binary128（`f128`） | 更高精度 | 纯 `std` 实现复杂度高、边界舍入审计成本大 | 延期，采用确定性 `f64` 映射并在 `capabilities` 显式声明 |
| C11 有符号溢出 | 二补码确定性回绕 | 兼容部分依赖回绕的旧 C 代码 | 与 C0 `0.1` 检查溢出理念不一致，掩盖 UB 缺陷 | 默认推荐确定性陷阱（保留作 M0 用户裁决选项） |
| 浮点常量解析 | 使用宿主 `str::parse::<f64>()` | 实现简单 | 跨 Rust 版本/平台边界和 Go 256-bit 无类型常量精度无法保证 | 不采用；使用纯 `std` 精确数值模块 |

## 后果

- 正面后果：跨 macOS arm64、Linux x86_64、Windows 宿主实现 100% 比特级一致的编译常量、布局与 VM 运行结果；零新增第三方依赖；C11 与 Go 语言语义边界彻底清晰，不会污染 `0.1`。
- 代价：需要在 `utiny-core`/`utiny-ir` 维护纯 `std` 精确数值解析与 IEEE 规范化辅助模块，并对所有类型转换生成显式 IR 指令。

## 验证

- M1 建立覆盖 `f32`/`f64`/`complex64`/`complex128`/各整型宽度/十进制临界舍入/`±0.0`/`±Inf`/规范化 qNaN/C11 UAC/Go 无类型常量的跨宿主黄金位模式向量测试（`TEST-M1-GOLD-*`）。
- 验证常量求值与 `utiny-vm64-v2` 对同一表达式产出完全一致的位模式与分类。
- 回归执行 `cargo test --locked --workspace --test compiler_oracle` 与 `ir_vm`，确认 `utiny-vm32-v1` 零变化。
