<!-- SuperProject template v0.1.0 -->
# SPEC-STD-001：语言标准合规补齐与最新标准对齐（ISO C23 & Go 1.27）

| 字段 | 值 |
|---|---|
| 需求 ID | P6-STD-ALIGN（M0–M3） |
| 状态 | M0 已批准（2026-12-03，`add_v04_and_backport_core` + `full_spec_and_impl`） |
| 验收人 | 用户与编译器架构师 |
| 来源 | ISO/IEC 9899:2024（C23，Edition 5，2024-10，WG14 N3220）、Go Language Specification Go 1.27（2026-08-19，含 Go 1.22–1.26 规范演进）、`SPEC-TYPE-002`、`SPEC-MOD-001`、`SPEC-LINK-001`、`SPEC-CHECK-001`、`ADR-015`、`ADR-016` |
| 发布门 | Compiler Oracle + Diagnostics Quality Oracle + Incremental/Parallel Parity + Frontend SPI Contract + Native Differential Oracle（`clang -std=c23` / `go`） |
| 技术约束 | Rust 2024（≥ 1.85）、纯 `std` + 既有 4 依赖（`serde`/`serde_json`/`sha2`/`rayon`）零新增、纯编译器边界零 Agent 编排字段、100% 确定性执行与产物字节级等价 |

## 1. Profile 版本隔离矩阵

| Profile | 绑定 Target | IR 格式 | 语言标准基线 | 兼容与回补策略 |
|---|---|---|---|---|
| `c0-safe/0.1` | `utiny-vm32-v1` | `utiny.ir.v1` | UTiny C0 | **永久冻结**，零回归 |
| `go0/0.1` | `utiny-vm32-v1` | `utiny.ir.v1` | UTiny Go0 | **永久冻结**，零回归 |
| `c11/0.2` | `utiny-vm64-v2` | `utiny.ir.v2` | ISO C11 单工程 | **冻结兼容**，零回归 |
| `go1/0.2` | `utiny-vm64-v2` | `utiny.ir.v2` | Go 1.22 单工程 | **冻结兼容**，零回归 |
| `c11/0.3` | `utiny-vm64-v2` | `utiny.ir.v2` | ISO/IEC 9899:2011/2018（`__STDC_VERSION__ = 201112L`） | **回补 C11/C17 核心缺口**（不启用破坏性 C23 新关键字） |
| `go1/0.3` | `utiny-vm64-v2` | `utiny.ir.v2` | Go 1.22+ 模块工程 | **回补 Go 核心规范缺口**（`defer`/`panic`/`recover`、`fallthrough`、标签跳转、字符串/数组 range、可变参数、分组 `var` 等） |
| `c23/0.4` | `utiny-vm64-v2` | `utiny.ir.v2` | **ISO/IEC 9899:2024（C23）**（`__STDC_VERSION__ = 202311L`） | 全量 C11 核心 + ISO C23 关键字/类型/词法/属性/预处理器/标准头 |
| `go1.27/0.4` | `utiny-vm64-v2` | `utiny.ir.v2` | **Go 1.27（2026-08）**（含 Go 1.22–1.26） | 全量 Go 核心 + Go 1.22–1.27 语言规范 + 确定性虚拟标准库扩展 |
| `asm-cpp/0.1` | `utiny-vm64-v2` | `utiny.ir.v2` | GNU 汇编（`.S`，assembler-with-cpp 语法；FEAT-F-04，2026-12-16 用户裁决） | **仅预处理管线**：utiny 的 C 预处理器执行 `#include`/`#define`/条件编译/宏展开，文本原样交 `asm-emit` 后端下游汇编；中端与 VM 永不参与汇编语义 |

## 2. EARS 需求条款

### 2.1 C11/C17 核心补齐（适用于 `c11/0.3` 与 `c23/0.4`）

- **AC-STD-C11-01（匿名成员与聚合初始化）**：WHEN `struct`/`union` 包含匿名内嵌 `struct`/`union` 成员（ISO C11 §6.7.2.1p13），THEN 编译器 SHALL 将其子成员提升至外层命名空间并生成确定性 `LP64-det` 字段偏移；WHEN 表达式包含复合字面量 `(T){ ... }`（§6.5.2.5）或数组指派初始化器 `{ [idx] = val }`（§6.7.9），THEN 编译器 SHALL 按常量下标求值并执行确定性零填充初始化。
- **AC-STD-C11-02（静态断言、对齐与泛型选择）**：WHEN 源码包含 `_Static_assert(expr, msg)`（§6.7.10），THEN 编译器 SHALL 在编译期求值常量表达式并在为 0 时报 `error[E-C11-STATIC-ASSERT]`；WHEN 包含 `_Alignas(T|N)`（§6.7.5），THEN 编译器 SHALL 解析并校验对齐约束；WHEN 包含 `_Generic(ctrl, T1: e1, ..., default: ed)`（§6.5.1.1），THEN 编译器 SHALL 按控制表达式去限定后的类型在编译期精确选择唯一匹配分支（不求值未选中分支），无匹配且无 `default` 时报 `error[E-C11-GENERIC-NO-MATCH]`。
- **AC-STD-C11-03（指针强转左值与数组退化）**：WHEN 表达式对指针强转结果执行左值解引用赋值（如 `*(uint32_t *)p = v`，§6.5.3.2）、对数组执行显式指针转换 `(T *)arr`（§6.3.2.1p3）或将数组赋值给同元素指针 `T *p = arr`，THEN 编译器 SHALL 正确按数组首元素地址退化并保留内存溯源，不再误报 `E-IR-CAST`。

### 2.2 ISO/IEC 9899:2024（C23）最新标准对齐（适用于 `c23/0.4`）

- **AC-STD-C23-01（C23 原生关键字与 `nullptr`）**：WHEN `c23/0.4` 代码不引入 `<stdbool.h>` 即使用 `bool`/`true`/`false`、`nullptr`（类型为 `nullptr_t`）、`static_assert(expr)`（单参或双参）、`alignof`/`alignas`，THEN 编译器 SHALL 原生识别并按 C23 §6.4.1 / §6.5.3.4 / §6.7.10 正确编译；`nullptr` 可隐式转换为任意对象指针、`void *`、函数指针或 `bool`（值为 `false`），不可直接隐式转换为整型（报 `E-TYPE-ASSIGN`）。
- **AC-STD-C23-02（`constexpr`、`typeof`、`auto` 与定宽枚举）**：WHEN `c23/0.4` 代码声明 `constexpr` 对象（§6.7.1），THEN 编译器 SHALL 强制其初始化器为编译期常量表达式并允许用于数组长度、`case` 标签、`_Static_assert` 等常量上下文；WHEN 使用 `typeof(expr_or_type)` / `typeof_unqual(expr_or_type)`（§6.7.2.5）或 `auto x = expr;`（§6.7.1），THEN 编译器 SHALL 按 C23 规则在编译期精确推导对象类型；WHEN 声明 `enum E : T { ... }`（§6.7.2.2），THEN 编译器 SHALL 使用 `T` 作为底层类型并校验枚举值可表示性。
- **AC-STD-C23-03（C23 词法、空初始化、`[[attr]]` 与 `_BitInt(N)`）**：WHEN `c23/0.4` 代码使用二进制字面量 `0b`/`0B`、数字分隔符 `'`、`u8'x'`/`u8"..."`、空零初始化器 `{}`、函数定义匿名形参 `int f(int, int x)`、声明前/块尾标签、`_BitInt(N)` / `unsigned _BitInt(N)`（`1 <= N <= 64`，含 `wb`/`uwb` 后缀）或标准属性 `[[nodiscard]]`/`[[maybe_unused]]`/`[[fallthrough]]`/`[[deprecated]]`/`[[noreturn]]`/`[[reproducible]]`/`[[unsequenced]]`，THEN 编译器 SHALL 正确解析、降级并联动 `SPEC-CHECK-001` 警告规则（`[[maybe_unused]]` 抑制 `W-UNUSED-*`、`[[fallthrough]]` 抑制 `W-C11-SWITCH-FALLTHROUGH`、`[[nodiscard]]` 丢弃返回值触发 `W-C23-NODISCARD`、`[[deprecated]]` 调用触发 `W-C23-DEPRECATED`）。
- **AC-STD-C23-04（C23 预处理器与虚拟标准头）**：WHEN `c23/0.4` 预处理器遇到 `#elifdef`、`#elifndef`、`#warning`、`__VA_OPT__(...)` 或宏 `__STDC_VERSION__`，THEN SHALL 展开 `__STDC_VERSION__` 为 `202311L`（`c11/0.3` 保持 `201112L`）并正确执行条件编译与可变参省略；虚拟标准库 SHALL 新增确定性 `<stdbit.h>`（`stdc_leading_zeros_*`、`stdc_trailing_zeros_*`、`stdc_count_ones_*`、`stdc_bit_width_*`、`stdc_has_single_bit_*` 及泛型封装宏）与 `<stdckdint.h>`（`ckd_add`/`ckd_sub`/`ckd_mul`），并在 `<limits.h>` 补全 `CHAR_BIT`/`LLONG_MIN`/`LLONG_MAX`/`ULLONG_MAX`/`BITINT_MAXWIDTH` 及 `<stddef.h>` 补全 `nullptr_t`。

### 2.3 Go 核心规范补齐（适用于 `go1/0.3` 与 `go1.27/0.4`）

- **AC-STD-GO-CORE-01（`defer`、`panic` 与 `recover` 确定性展开）**：WHEN 函数执行一条或多条 `defer call(...)` 语句，THEN 实参 SHALL 在 `defer` 语句执行点立即求值，延迟调用在函数返回（含显式 `return`、隐式落底及 `panic` 展开）前按 LIFO 逆序执行，且延迟闭包可直接读写外层命名返回值；WHEN `panic(v)` 触发且某层延迟函数中调用 `recover()`，THEN `recover()` SHALL 捕获该值、停止展开并从当前函数正常返回（未捕获时报告可定位 `E-VM-PANIC`）。
- **AC-STD-GO-CORE-02（控制流、声明与复合字面量补齐）**：WHEN Go 代码使用 `switch` `fallthrough`、带标签 `break L`/`continue L`、包级或局部 `var (...)` 分组块、`if`/`switch` 多值短声明 init 子句（如 `if v, ok := m[k]; ok`）、`for range` 遍历 `string`（按 UTF-8 码点解码产生 `(byteIndex, rune)`）与定长数组 `[N]T`/`*[N]T`、嵌套复合字面量省略内层类型（`[][]int{{1,2}}` / `[]Point{{0,0}}`）、用户/泛型可变参数（`func f(xs ...T)` 与 `f(s...)`）及自引用结构体/泛型结构体/自引用接口，THEN 编译器 SHALL 严格按 Go 规范解析、类型检查并确定性执行。

### 2.4 Go 1.22–1.27 最新语言规范对齐（适用于 `go1.27/0.4`）

- **AC-STD-GO122-01（Go 1.22 整数范围循环）**：WHEN `for i := range N` 或 `for range N`（`N` 为整型）在 `go1.27/0.4`（及 `go1/0.3` 兼容）执行，THEN SHALL 按 `0, 1, ..., N-1` 迭代（`N <= 0` 时迭代 0 次）。
- **AC-STD-GO123-01（Go 1.23 Range-over-Func 迭代器与 `iter` 包）**：WHEN `for v := range seq`（`seq` 类型为 `func(func(V) bool)` / `iter.Seq[V]`）或 `for k, v := range seq2`（`func(func(K, V) bool)` / `iter.Seq2[K, V]`）执行，THEN 编译器 SHALL 将循环体确定性降级为 `yield` 闭包，支持 `break`（返回 `false` 终止迭代）、`continue`（返回 `true` 继续）与 `return`（外层返回传播），并提供确定性虚拟标准库包 `iter` 与 `slices.All`/`slices.Values`/`slices.Collect`、`maps.Keys`/`maps.Values`。
- **AC-STD-GO124-01（Go 1.24 泛型类型别名）**：WHEN 源码声明参数化类型别名 `type Set[T comparable] = map[T]struct{}` 或 `type Pair[A, B any] = Tuple[A, B]`，THEN 编译器 SHALL 校验类型参数约束并在实例化处透明展开为底层等价类型（而非新建名义类型）。
- **AC-STD-GO126-01（Go 1.26 `new(expr)` 与自引用泛型约束）**：WHEN 源码调用 `new(expr)`（操作数为任意有值表达式而非类型名），THEN 编译器 SHALL 分配对应类型的新变量、初始化为 `expr` 的值并返回 `*T`（同时保持传统 `new(T)` 零值分配兼容）；WHEN 泛型类型约束引用正在声明的类型本身（如 `type Adder[A Adder[A]] interface { Add(A) A }`），THEN 编译器 SHALL 允许自引用约束并完成实例化校验。
- **AC-STD-GO127-01（Go 1.27 泛型方法）**：WHEN 具名类型方法声明自带类型参数（如 `func (r *Box) Transform[U any](fn func(int) U) U`），THEN 编译器 SHALL 支持显式或推导调用 `b.Transform(f)` / `b.Transform[string](f)`；WHEN 接口方法尝试声明类型参数或期望以泛型方法满足接口约束，THEN 编译器 SHALL 按 Go 1.27 规范静态拒绝并报 `E-TYPE-GENERIC-METHOD-IFACE`。
- **AC-STD-GO127-02（Go 1.27 结构体字面量提升/选择器字段键）**：WHEN 结构体字面量使用嵌入提升字段名或字段选择器作为键（如 `Gopher{Name: "G", Burrow: "B42"}` 其中 `Burrow` 来自嵌入结构体 `Habitat`），THEN 编译器 SHALL 静态解析唯一无歧义的嵌套路径并初始化对应内嵌字段（存在路径冲突或重复初始化时报错）。
- **AC-STD-GO127-03（Go 1.27 赋值上下文泛型函数类型推导）**：WHEN 泛型函数未显式写类型实参而被直接赋值给具体函数类型变量、执行显式函数类型转换、放入复合字面量或发送到函数类型通道（如 `var fn func(int) string = GenericFmt`、`[]IntFmt{GenericFmt}`、`IntFmt(GenericFmt)`、`ch <- GenericFmt`），THEN 编译器 SHALL 按目标函数签名统一推导类型实参并完成单态化。
- **AC-STD-GO-STD-01（确定性虚拟标准库扩展）**：虚拟 Go 标准库 SHALL 新增纯确定性包 `iter`、`math/bits`、`hash`（`Hash`/`Hash32`/`Hash64`）与 `encoding/binary`（`LittleEndian`/`BigEndian` 编解码），严禁引入任何非确定性宿主 I/O、时钟或随机源。

### 2.5 仅预处理汇编管线（适用于 `asm-cpp/0.1`，FEAT-F-04，2026-12-16 用户裁决）

用户裁决记录（对话框，2026-12-16）：**"成立：立项 asm 预处理管线"** 与先前裁决 **"`.S` 不允许绕过 utiny 直接交下游"**。据此：`.S` 的唯一合法路径是 utiny 预处理 → `asm-emit` 后端 → `ToolchainDriver` 下游汇编；utiny 只做预处理，不做汇编；下游只做汇编，不做预处理。

- **AC-STD-ASM-01（预处理阶段边界）**：WHEN `asm-cpp/0.1` 工作区编译 `.S` 翻译单元，THEN 前端 SHALL 仅运行 utiny 的 C 预处理器（`#include`/`#define`/函数式宏展开（含 `##`/`#` 操作符）/条件编译），把展开后的全文作为不透明 `AsmUnitV2`（源逻辑路径 + 逐字节文本 + 文本摘要）挂载到 `ProgramIrV2.asm_units`；编译器 SHALL NOT 解析、校验或解释任何汇编语法，`verify_ir_v2` SHALL 拒绝携带任何函数的 asm-cpp 程序（`E-IR-ASM-UNIT`），且校验 SHALL 绑定每单元文本摘要（`E-IR-DIGEST`），使审计文本与下游对象字节同源。
- **AC-STD-ASM-02（预处理保真）**：WHEN 预处理产生输出，THEN 输出 SHALL 保持行结构与汇编语义：`#include` 展开后的宏值进入指令行、带 `##`/`#` 操作符的函数式宏在同一汇编行内拼接、条件编译仅保留被选分支、指令行本身不被重排或改写；`--emit asm` 的审计文本 SHALL 以注释头标明两阶段（stage 1 = utiny 预处理，stage 2 = 下游汇编），注释头 SHALL NOT 改变汇编语义。
- **AC-STD-ASM-03（`.s` 拒绝与结构化诊断）**：WHEN `asm-cpp/0.1` 工作区包含非 `.S` 源（如小写 `.s`），THEN 前端 SHALL 以 `E-ASM-EXTENSION` 结构化拒绝，绝不静默预处理或绕过 utiny；预处理错误（缺失 include、宏用法错误等）SHALL 复用既有 `E-PP-*` 诊断码并遵守 `--deny-warnings`/截断语义。
- **AC-STD-ASM-04（执行与中端拒绝）**：WHEN 对含 `asm_units` 的程序执行 VM 运行类操作或将其交给 `llvm-ir`/`c11-emit` 后端，THEN 系统 SHALL 结构化拒绝（VM 复用 `E-VM-ASM`；IR 后端报 `E-NATIVE-ASM-MODULE`；LIR 路由在下沉前拒绝），汇编文本永不进入 HIR/SSA/LIR。
- **AC-STD-ASM-05（未知 `#` 行透传，2026-12-18 实测裁定）**：WHEN `asm-cpp/0.1` 预处理遇到以 `#` 开头、去空白后不属于受支持指令（`define`/`include`/条件编译/`pragma`/`error`/`warning`/`line` 等）的行——内核式汇编注释（`#Kernel`/`#Setup`）、行标记（`# 1 "x.S"`）与指令拼写错误（`#includ`）——THEN 预处理器 SHALL 把该行逐字节透传进输出且不产生诊断，C 模式（`c11`/`c23`/`c11-native`）SHALL 维持既有 `E-PP-DIRECTIVE` 拒绝。来源与证据：clang 21.1.8 `-x assembler-with-cpp -E` 实测全部透传（2026-12-18 实测）；修复 L2-ASM 整树统计 8 例失败（代表 `arch/x86/boot/header.S:224`，统计来源 L2-ASM 整树统计，2026-12-18）。
- **AC-STD-ASM-06（双引号 `#include` 搜索顺序，2026-12-18 实测裁定）**：WHEN 预处理（`asm-cpp/0.1` 与 C/C++ 模式通用规则）解析 `#include "x"`，THEN 预处理器 SHALL 依次搜索包含者文件所在目录（相对形式允许 `..`，按包含者目录归一化）→ 工作区 `-I`/include_dirs（按命令行顺序）→ 捕获头集合；同名文件多处存在时包含者目录 SHALL 优先；全部未命中 SHALL 维持 `E-PP-INCLUDE-NOT-FOUND`。asm-cpp 的 workspace 头捕获面 SHALL 把 `.S`/`.inc` 与 `.h` 一并纳入，使包含者目录优先规则对汇编片段包含（如 `#include "verify_cpu.S"`、`#include "../../kernel/verify_cpu.S"`）生效。来源与证据：C11 6.10.2p4 与 gcc/clang quoted-include 语义（clang 21.1.8 实测当前目录优先，2026-12-18 实测）；修复 L2-ASM 整树统计 3 例失败（代表 `arch/x86/kernel/head_64.S:422`，统计来源 L2-ASM 整树统计，2026-12-18）。
- **AC-STD-ASM-07（`#` 字符串化的反斜杠规则，2026-12-18 实测裁定）**：WHEN `asm-cpp/0.1` 预处理展开带 `#` 字符串化操作符（含内核 `__stringify` 两级形式与 `__VA_ARGS__` 操作数）的函数式宏，THEN 字符串化结果 SHALL 保持实参原始拼写中的反斜杠逐字节不变，仅对嵌入的 `"` 前补一个 `\`；C 模式（`c11`/`c23`/`c11-native`）SHALL 维持 C11 6.10.3.2p2 的转义（反斜杠翻倍 + 引号转义）。来源与证据：clang 21.1.8 `-x assembler-with-cpp -E` 实测 `#x` 对 `a\b` 输出 `"a\b"`（反斜杠不翻倍）、对 `"q"` 输出 `"\"q\""`（引号转义）（2026-12-18 实测）；A-02 归因：内核 `nospec-branch.h` 的 `__stringify(__FILL_RETURN_BUFFER(\reg,\nr))` 被 utiny 翻倍为 `\\nr`/`\\reg`，致 `arch/x86/entry/entry.o`/`entry_64.o` 宏展开期 `unknown token in expression`、无 `.o` 产出（2026-12-18）。

### 2.6 内核 C 侧语法簇第一波（适用于 `c11-native/0.5`，来源：RP3-L 行级缺口细化，2026-12-18）

本节把 linux-7.3.8 内核源码集上 RP3-L 行级缺口细化（2026-12-18）确认的四类 GNU 方言缺口固化为验收行为。严格 profile（`c11/0.2`、`c11/0.3`、`c23/0.4` 中的既有拒绝条款）不受影响，维持既有诊断码。

- **AC-STD-NATIVE-01（声明符任意位置的 GNU 属性与保留间隙标识符）**：WHEN `c11-native/0.5` 声明符在两个 `*` 之间、`*` 与内层声明符之间、`struct`/`union` 关键字与 tag 之间、声明符尾或参数声明符中出现 `__attribute__((...))` / `[[...]]`（fs/mount.h:71 形态），或声明说明符与声明符之间残留 `__` 前缀保留标识符（`__percpu_qual` 宏链，mm/percpu.c 形态；宿主 gcc/clang 2026-12-18 实测拒绝该字面形态），THEN 编译器 SHALL 接受并跳过这些 token，处理方式与既有已接受位置完全一致（跳过而不解释，不进入 `c11-emit` 输出）；普通误拼声明仍报 `E-C11-SYNTAX`。
- **AC-STD-NATIVE-02（指向零长数组的指针声明符）**：WHEN 声明符呈 `char (*p)[0]` 形态（include/linux/kfifo.h `__STRUCT_KFIFO_PTR`），THEN `c11-native/0.5` SHALL 按指向零长数组的指针接受（`sizeof(*p) == 0`，宿主 gcc/clang `-std=gnu11` x86_64 2026-12-18 实测）；严格 profile 维持 `E-TYPE-ARRAY-LENGTH`；负长度与非常量长度维持既有诊断。
- **AC-STD-NATIVE-03（空匿名/空 union）**：WHEN `c11-native/0.5` 遇到无成员的 `union { };`（CONFIG-off 残留，mm/slab.h slabobj_ext 形态）或 `union E { };`，THEN SHALL 按 GNU 语义接受为完整类型：size 0、align 1，不向所在聚合贡献成员或字节（宿主 clang `-std=gnu11` 2026-12-18 实测 `sizeof(struct{union{};})==0`、`_Alignof==1`；与其它成员并置时按普通对齐布局，不插入占位成员、不改变聚合身份摘要）；严格 profile 维持 `E-TYPE-EMPTY-STRUCT`。
- **AC-STD-NATIVE-04（引号包含兄弟源文件）**：WHEN `#include "x.c"` 的目标是包含者目录（或 `-I` 目录）下的常规文件，THEN 预处理器 SHALL 按 GCC 引号包含规则解析（先包含者目录、后 `-I` 目录），被包含文件的宏与定义对包含者可见（mm/percpu.c:1576 `#include "percpu-km.c"` 形态）；捕获按闭包最小化，仅实际被包含的文件进入 headers 表；`<x.c>` 尖角形式语义不变，不在任何 `-I` 目录时仍报 `E-PP-INCLUDE-NOT-FOUND`。
- **AC-STD-NATIVE-05（GNU `__int128` 类型完整性，K-15）**：WHEN `c11-native/0.5` 在任何声明位置（块作用域、for 初始化、形参、强转、sizeof/_Alignof、复合字面量、指针、数组、typedef 链）使用 `__int128` / `unsigned __int128` / `__uint128`，THEN SHALL 按整数类型说明符处理：size 16、align 16（宿主 clang `-std=gnu11` x86_64 2026-12-18 实测）、整数排名高于 `long long`、有符号/无符号、整数提升、通常算术转换与全部整数运算符/复合赋值/比较/逻辑非/条件运算符的类型规则与 clang 一致、与各整数类型双向转换（截断、符号/零扩展）类型检查通过；函数体进入模块 IR 下降时，128 位算术 SHALL 报一条结构化 `E-ABI-INT128-UNSUPPORTED`（IR v2 标量整数上限 64 位；每函数首条，绝不 panic），而仅声明、初始化、窄化转换与 union 半区拷贝等载体精确路径不受影响；`check` 与 `build` 对带体函数同样执行该门控（严格行为，不做可达性过滤；K-15b 编排者裁定 2026-12-18，仅 analyze（facts）路径不触发）。来源：K-15 修复卡 2026-12-18，orch-probe 片段 n7/r3/r4/G05（clang 全部 rc=0）。
- **AC-STD-NATIVE-09（`offsetof` 成员路径设计符，W4-E）**：WHEN `__builtin_offsetof(TYPE, member-designator)`（虚拟 `stddef.h` 的 `offsetof` 展开，适用于 `c11/0.3` 与 `c11-native/0.5`、全部常量上下文与函数体）的 member-designator 呈多级 `.name` 链与常量 `[expr]` 下标（C11 7.19；内核实源 `include/hyperv/hvgdk_mini.h:588` 的 `offsetof(struct hv_tlb_flush_ex, hv_vp_set.bank_contents)` 与各类 `BUILD_BUG_ON(offsetof(struct x, a.b))` 形态；该行在带 transparent_union 支持的 413 内核 TU 重探中使 7 个 TU 首位失败 `E-TYPE-STRUCT-FIELD`，系 W4-E 任务卡 2026-12-18 转述，utiny 本卡未复探），THEN 编译器 SHALL 在常量上下文（`_Static_assert`、数组长度、typedef 数组长度、case 标签、全局初始化器）与函数体（`check`/`build` 的 LIR 下降）中按段折叠为 `size_t` 整型常量：命名段经 C11 6.7.2.1p13-16 匿名成员提升，union 段计 0，尾随柔性数组成员经布局 `flex_member` 解析（C11 6.7.2.1p18），下标段按数组元素大小跨步；越界下标与负下标按回绕算术接受（clang 21.1.8 `-std=gnu11` x86_64 2026-12-18 实测 rc=0：`arr[9].b`=80、`arr[9]`=76、`arr[4].b`=40、`arr[-1].b`=0、柔性 `data[3]`=32）；不存在的成员与经过位域成员报 `E-TYPE-STRUCT-FIELD`（clang rc=1）；对非数组设计符取下标报 `E-TYPE-STRUCT-FIELD`（clang "offsetof requires array type, 'int' invalid" rc=1；修复前 utiny 常量通道对该形态静默折叠出错误值，红态实测 `pad[1]` 被折叠为 4 使错误的 `_Static_assert` 通过）；单成员形式（含匿名成员直名）维持既有诊断契约：函数体 `E-TYPE-UNKNOWN-FIELD`、常量上下文 `E-TYPE-STRUCT-FIELD`。裁判值（Ubuntu clang 21.1.8 `-std=gnu11` x86_64 编译并运行 2026-12-18）：`in.b`=8、`nest.mid.d`=4、`nest.mid.e`=8、匿名 struct 成员 `c2`=8、匿名 union 成员 `u2`=4、尾成员 `tail`=16、`arr[2].b`=24、`grid[2][1]`=9、`rows[1].y`=32、`data[3]`=32、单成员 `in`=4；utiny VM 运行期 stdout 与各退出码逐一相同。UNKNOWN（2026-12-18）：7 个内核 TU 首位失败对应的具体成员段未逐一定位；`sizeof(全局数组对象)` 在常量通道不可引用（`E-C11-DECLARATION: unknown identifier ... in sizeof`，与本条无关的预先存在限制），故全局数组长度仅以 typedef 数组长度与对象声明覆盖。来源：W4-E 任务卡 2026-12-18；红/绿证据 `tests/c_builtin_offsetof_path.rs`（15 例）与 `fix/w4e/logs/red.txt`、`fix/w4e/logs/green2.txt`；实现为共享设计符 walker `crates/utiny-frontend-c/src/c11/parse_const_unary_fn/offsetof_designator_fn.rs`（常量与函数体两通道复用），无新增诊断码。

- **AC-STD-NATIVE-06（可变静态局部变量带常量初始化器，W4-B2 B1）**：WHEN 任何 C profile 的块作用域声明呈 `static T name = 常量初始化器;`（可变静态局部，含数组/列表初始化；内核实源 `arch/x86/boot/video-vga.c:233` 的 `card_name`/`mode_lists`/`mode_count` 与 `arch/x86/include/asm/apic.h:398` 的 static_call 地址常量初始化），THEN SHALL 按 C11 6.2.4p4 语义下降：对象获得程序级唯一存储（`__utiny_sl_<函数>_<名>` GlobalCell），初始化器在首次执行到该声明的调用中恰好应用一次（零填充守卫单元 `__utiny_sl_init_<函数>_<名>` 保证不重放），跨调用保值、`&name` 稳定、经指针写回可见，同名静态局部在不同函数是不同对象；初始化器必须是常量表达式（算术/sizeof/字符串字面量/枚举常量/文件作用域对象的地址常量及其常量偏移运算、以及全部元素合格的列表初始化器），非常量初始化器报 `E-C11-STATIC-INIT`（clang 21.1.8 `-std=gnu11 -O0` x86_64 2026-12-18 实测裁判：`static long cache = 7; cache++` 三次调用 `7 8 19`；非常量初始化器报 "initializer element is not a compile-time constant"，rc=1）。`static const` 的值语义路径维持既有行为不变。UNKNOWN（2026-12-18）：同一函数内 `static T *p = &前一个静态局部;`（clang 接受的地址常量边角）与浮点/复数初始化器的完整常量性未逐一核对。来源：W4-B2 任务卡 2026-12-18，红/绿证据 `tests/c_static_local_init.rs`。
- **AC-STD-NATIVE-07（GNU case 范围标签，W4-C）**：WHEN `c11-native/0.5` 的 `switch` 体内出现 `case LOW ... HIGH:`（LOW/HIGH 为整型常量表达式；内核实源 `include/linux/printk.h:25` 的 `case '0' ... '7':` + `case 'c':` 共享函数体），THEN SHALL 按闭区间语义下降：标签等价于区间内每个整数常量各一个 case 标签，下降为 `scrut >= LOW` 与 `scrut <= HIGH` 两个串联比较块（不逐值展开，内核大范围保持常数尺寸），操作数复用单值 case 的常量下降路径；端点不是整型常量表达式报 `E-C11-SYNTAX`（clang 21.1.8 2026-12-18 实测 "expression is not an integer constant expression"，rc=1）；单值重复、范围与单值/范围重叠报 `E-C11-DUP-CASE`（clang "duplicate case value"，rc=1）；LOW > HIGH 仅发 `W-C11-EMPTY-CASE-RANGE` 警告（clang "empty case range specified"，rc=0），标签永不命中；范围纳入枚举穷尽判定。ISO `c11/0.3` 及其他非 c11-native profile 行为不变：`...` 不被消费，维持既有 `expected symbol :` 语法错误。裁判值（Ubuntu clang 21.1.8 `-std=gnu11 -O0` x86_64 2026-12-18 实测，探针 p1-p8）：端点命中/端点外/负区间/default/混用程序输出 `1 1 1 0 | 99 10 10 20 99 30 40 40 99 | 1 2 | 1 2 3 3`；printk 形状 `51 99 0`；空区间 build rc=0 且运行时 0。UNKNOWN（2026-12-18）：端点值超出 switch 控制类型整型提升范围（如 char 控制 + 200 端点）与负端点配无符号控制表达式的 clang 收窄/分裂语义未实现未核对。来源：W4-C 任务卡 2026-12-18，红/绿证据 `tests/c_gnu_case_range.rs` 与 `logs/c2-red.txt` / `logs/c2-green.txt`。

## 3. 新增诊断码与 `--explain` 注册

| 诊断码 | 级别 | 语言/Profile | 触发条件 |
|---|---|---|---|
| `E-C11-STATIC-ASSERT` | `error` | `c11/0.3`, `c23/0.4` | `_Static_assert` / `static_assert` 常量条件求值为 0 |
| `E-C11-GENERIC-NO-MATCH` | `error` | `c11/0.3`, `c23/0.4` | `_Generic` 控制表达式无匹配分支且无 `default`（或存在重复兼容类型关联） |
| `E-C23-CONSTEXPR` | `error` | `c23/0.4` | `constexpr` 对象初始化器非常量、或尝试修改 `constexpr` 对象 |
| `E-C23-BITINT` | `error` | `c23/0.4` | `_BitInt(N)` 宽度非法（有符号 `< 2`、无符号 `< 1` 或 `> 64`） |
| `W-C23-NODISCARD` | `warning` | `c23/0.4` | 丢弃带 `[[nodiscard]]` 属性的函数返回值（`--deny-warnings` 升格） |
| `W-C23-DEPRECATED` | `warning` | `c23/0.4` | 调用带 `[[deprecated]]` 属性的函数或符号（`--deny-warnings` 升格） |
| `E-TYPE-GENERIC-METHOD-IFACE` | `error` | `go1.27/0.4` | 接口方法声明类型参数，或试图以泛型方法实现接口方法 |
| `E-TYPE-STRUCT-LIT-KEY` | `error` | `go1/0.3`, `go1.27/0.4` | 结构体字面量提升/选择器字段键不存在、存在歧义或与外层字段初始化冲突 |
| `E-VM-PANIC` | `error` (runtime) | `go1/0.3`, `go1.27/0.4` | Go `panic` 未被任何 `defer` 中的 `recover()` 捕获 |
| `E-ASM-EXTENSION` | `error` | `asm-cpp/0.1` | 工作区包含非 `.S` 源（如小写 `.s`）：`.s` 不经预处理、不在本管线范围 |
| `E-IR-ASM-UNIT` | `error` | `asm-cpp/0.1` | asm-cpp 程序携带函数或不含任何预处理汇编单元（`verify_ir_v2` 形状校验） |
| `E-ABI-INT128-UNSUPPORTED` | `error` | `c11-native/0.5` | `__int128`/`unsigned __int128` 的算术/移位/比较/一元整数运算进入模块 IR 下降（IR v2 标量整数上限 64 位；每函数一条，绝不 panic） |
| `E-C11-STATIC-INIT` | `error` | 全部 C profile | 可变静态局部变量的初始化器不是常量表达式（C11 6.2.4p4）；一次性初始化见 AC-STD-NATIVE-06 |
| `E-C11-DUP-CASE` | `error` | `c11-native/0.5` | case 单值重复、GNU case 范围与单值/范围重叠（clang "duplicate case value"） |
| `W-C11-EMPTY-CASE-RANGE` | `warning` | `c11-native/0.5` | `case LOW ... HIGH:` 中 LOW > HIGH（clang "empty case range specified" 仅警告；`--deny-warnings` 升格） |

所有新增诊断码 MUST 100% 注册于 `ExplainRegistry`（`utiny --explain CODE`）。

## 4. 验收测试 ID 与门禁

- C11 核心补齐：`TEST-STD-C11-ANON`、`TEST-STD-C11-COMPOUND`、`TEST-STD-C11-STATIC-ASSERT`、`TEST-STD-C11-GENERIC`、`TEST-STD-C11-CAST-LVALUE`
- 内核 C 侧 `__int128` 类型完整性（K-15，2026-12-18）：`TEST-STD-NATIVE-INT128`（`tests/c_int128_typecheck.rs`，11 例：类型完整性 check/build 通过 ×3、严格下降门 ×7（check ×5、build ×2，check 与 build 同语义）、union 半区运行 ×1）
- ISO C23 对齐：`TEST-STD-C23-KEYWORDS`、`TEST-STD-C23-CONSTEXPR-TYPEOF-AUTO`、`TEST-STD-C23-LITERALS-BITINT`、`TEST-STD-C23-ATTRS`、`TEST-STD-C23-PREPROC-STDLIB`、`TEST-STD-C23-ORACLE`（与 `clang -std=c23` 差分）
- Go 核心补齐：`TEST-STD-GO-DEFER-PANIC-RECOVER`、`TEST-STD-GO-CONTROL-RANGE`、`TEST-STD-GO-VARIADIC-DECL-LIT`
- Go 1.22–1.27 对齐：`TEST-STD-GO122-RANGE-INT`、`TEST-STD-GO123-ITER-SEQ`、`TEST-STD-GO124-GENERIC-ALIAS`、`TEST-STD-GO126-NEW-SELFREF`、`TEST-STD-GO127-GENERIC-METHOD`、`TEST-STD-GO127-STRUCT-KEY-INFER`、`TEST-STD-GO-STDLIB-EXT`
- 仅预处理汇编管线（`tests/asm_cpp_pipeline.rs`）：`TEST-ASM-CPP-01`（manifest 注册）、`TEST-ASM-CPP-02`（check 预处理通过）、`TEST-ASM-CPP-03/04`（`E-PP-*` 结构化预处理诊断）、`TEST-ASM-CPP-05`（`.s` 拒绝）、`TEST-ASM-CPP-06`（`utiny info` 注册）、`TEST-ASM-CPP-07..10`（`--emit asm` 保真：include/`##` 拼接/条件编译）、`TEST-ASM-CPP-11`（端到端 `.o` 链接运行）、`TEST-ASM-CPP-12..14`（VM/`llvm-ir`/`c11-emit` 结构化拒绝）、`TEST-ASM-CPP-15`（`--explain` 接入）、`TEST-ASM-CPP-16`（两阶段审计）、`TEST-ASM-CPP-17/18`（未知 `#` 行透传与 C 模式维持拒绝，`tests/asm_cpp_hash_passthrough.rs`）、`TEST-ASM-CPP-19..21`（双引号 include 搜索顺序：包含者目录解析/`-I` 遮蔽/C 模式回归，`tests/quote_include_current_dir.rs`）
- 内核 C 侧语法簇第一波（`tests/c_syntax_wave1.rs`，21 例）：声明符属性位置 ×8（含保留间隙标识符与回归锁）、零长数组指针 ×7（含严格 profile 锁）、空匿名 union ×3（含严格 profile 锁）、引号包含兄弟源文件 ×3（含尖角反例锁）
- 全量门禁：`cargo fmt --all -- --check`、`cargo clippy --locked --workspace --all-targets -- -D warnings`、`cargo test --locked --workspace --all-targets`、`cargo llvm-cov --locked --all-features --workspace --lcov --output-path lcov.info --fail-under-lines 80`、`bash scripts/self-check.sh`、`bash scripts/acceptance/github-real-projects.sh`。

- **AC-STD-NATIVE-02（GNU 属性布局语义：packed/aligned 保真）**：WHEN `c11-native/0.5` 的 record/成员/typedef 声明位出现 `__attribute__((packed))` 或 `__attribute__((aligned(N)))`（含内核宏展开后的拼写），THEN utiny 前端折叠的 sizeof/offsetof/对齐常量与 clang 对同一源程序的取值一致（x86_64、clang 21.1.8 实测 2026-12-18：packed 结构体 7 字节、对齐 1；成员 aligned(8) → 偏移 8、record 16 字节；typedef aligned(32) 只抬升 `_Alignof` 不改 `sizeof` 并传导成员布局，数组步长按元素对齐取整；packed union 对齐 1；成员级 packed（三种拼写 `packed`/`__packed__`/内核宏 `__packed`，声明器前位与声明器后位）只把该成员的布局对齐降为 1，聚合类型成员整体按对齐 1 放置，union 成员 packed 后 union 对齐仍由未 packed 成员决定：char/int/char → size 6、off 1/5、record 对齐 1；int packed+aligned(2) → 偏移 2、record 对齐 2；packed int 后随 int → 偏移 8、record 12（clang 21.1.8 x86_64 编译并运行实测 2026-12-18，W4-D））；影响类型而未实现的属性（`mode`、`address_space`、`transparent_union`、`copy`、`force`）与位域成员上的成员级 `packed` 发 `E-C11-ATTR-UNSUPPORTED`，不再静默丢弃；普通成员上的成员级 `packed` 已实现（W4-D 2026-12-18）。范围说明：c11-emit 的 LIR 仅含标量类型、再生成 C 中不存在用户 record/typedef 声明（按值聚合被 E-ABI-CC-UNSUPPORTED 拒绝），故不涉及向再生成 C 透传属性文本。证据：`tests/kernel_attr_layout_fidelity.rs`、`tests/c_gnu_member_packed.rs`（clang 当裁判、运行期实测期望值）；设计 `fix/k31/DESIGN.md`；W4-D 成员级 packed。UNKNOWN（2026-12-18）：枚举前缀位置的 packed（尾随已实现）、空 record 与 aligned 组合、位域成员上的 aligned；位域成员上的成员级 packed 维持显式拒绝（W4-D 2026-12-18）。
- **AC-STD-NATIVE-08（transparent_union 形参调用兼容性，W4-A）**：WHEN `c11-native/0.5` 的函数形参类型是带 `__attribute__((transparent_union))` 的 union（typedef 尾随、tag 前缀、`}` 尾随三种登记写法；include/linux/mm.h:2265 release_pages_arg 形态），THEN 调用处 SHALL 接受该 union 本身或任一成员类型的实参（忽略实参顶层限定符），成员值经 IR `MakeUnion` 按值直传；实参类型既非该 union 也非成员类型时报与普通赋值一致的 `E-TYPE-ASSIGN`；成员尺寸与 union 尺寸不一致时在下降处发 `E-C11-CALL-TYPE` 结构化诊断（GCC 对此类定义整体拒绝，utiny 保留定义、仅拒绝传参）。语义依据 GCC 手册 "attribute transparent_union"；全部用例先过 clang `-std=gnu11`（2026-12-18 实测：clang 对非成员实参仅告警不拒绝，utiny 拒绝为更严格方向）。证据：`tests/c_transparent_union.rs`（8 用例：7 通过 1 运行期 ignore；红态 `E-C11-ATTR-UNSUPPORTED` rc=101 → 绿态）；真实 TU 验证 kcopy 10 个 mm.h:2268 首阻断 TU 用 utiny-w4a（commit aa68021）复跑，mm.h:2268 不再是首阻断。本条目取代上一条 AC-STD-NATIVE-02（GNU 属性布局语义）未实现属性清单中的 `transparent_union`；`mode`、`address_space`、`copy`、`force` 维持 `E-C11-ATTR-UNSUPPORTED` 不变；成员级 `packed` 已由 W4-D 实现并从上一条的未实现清单移出（集成注记 2026-12-18）。UNKNOWN（2026-12-18）：kernel 形态（不完整 record 二级指针成员、`printf("%d", n)` 格式化）VM 运行期 stdout 为空（编译期 check 不受影响）；成员尺寸不一致 union 定义是否应在声明处拒绝；union 定义在前的 `typedef union Tag Alias __attribute__((transparent_union))` 别名登记。
