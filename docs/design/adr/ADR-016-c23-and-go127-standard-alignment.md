# ADR-016：最新语言标准对齐架构（ISO/IEC 9899:2024 C23 与 Go 1.27）

- 状态：已批准（2026-12-03，用户确认 `add_v04_and_backport_core` + `full_spec_and_impl`）
- 关联规格：[SPEC-STD-001](../../specs/SPEC-STD-001.md)、[SPEC-TYPE-002](../../specs/SPEC-TYPE-002.md)、[SPEC-MOD-001](../../specs/SPEC-MOD-001.md)、[SPEC-CHECK-001](../../specs/SPEC-CHECK-001.md)

## 1. 上下文与决策

截至 2026-12，C 与 Go 的最新正式发布标准分别为：
- **ISO/IEC 9899:2024（C23）**（Edition 5，2024-10 发布，公开草案 WG14 N3220）；
- **Go 1.27**（2026-08-19 发布，累计包含 Go 1.22 整数范围循环、Go 1.23 range-over-func 迭代器、Go 1.24 参数化泛型类型别名、Go 1.26 `new(expr)` 与自引用泛型约束、Go 1.27 泛型方法 + 嵌套/提升结构体字面量键 + 赋值上下文泛型函数推导）。

同时，此前真实开源项目差分验证暴露出 C11 与 Go 核心规范仍有若干高价值缺口（C 匿名成员/复合字面量/数组指派/`_Static_assert`/`_Generic`/指针强转左值；Go `defer`/`panic`/`recover`/`fallthrough`/标签跳转/字符串与数组 range/可变参数/嵌套省略类型字面量）。

## 2. 架构设计决策

### 2.1 Profile 版本隔离与零侵入 SPI 接入
- 在 `utiny-core/src/project.rs` 新增常量 `C23_V4_PROFILE = "c23/0.4"` 与 `GO1_27_V4_PROFILE = "go1.27/0.4"`，均绑定 `utiny-vm64-v2` 与 `utiny.ir.v2`，启用工作区清单、虚拟标准库、多模块并行编译与多错误恢复。
- 在 `utiny-frontends/src/registry.rs` 通过既有 `LanguageFrontend` SPI 注册 `C23V4Frontend` 与 `Go127V4Frontend`，**零新增 `utiny-driver`/`utiny-cli` 语言硬编码分支**。
- `c11/0.3` 与 `go1/0.3` 同步获得不破坏向后兼容的核心规范补齐；`c0-safe/0.1`、`go0/0.1`、`c11/0.2`、`go1/0.2` 永久冻结零回归。

### 2.2 C11 → ISO C23 方言开关与确定性降级
- 在 `c11` 前端引入 `CStandardMode { C11, C23 }`（传至预处理器、词法器、声明/类型解析器与函数体降级器）：
  - `CStandardMode::C11`：`__STDC_VERSION__ = 201112L`，`bool`/`true`/`false`/`nullptr`/`constexpr`/`typeof`/`typeof_unqual`/`alignof`/`alignas`/`static_assert` 保持普通标识符，避免破坏既有 C11 代码；
  - `CStandardMode::C23`：`__STDC_VERSION__ = 202311L`，激活 C23 全部新关键字、二进制字面量 `0b` + `'` 数字分隔符、`[[...]]` 标准属性、`{}` 空零初始化器、`enum E : T`、`_BitInt(N)`（1..=64 位，降级为规范化截断/符号扩展的 `I64`/`U64` + 掩码指令，零修改 `utiny.ir.v2` 线格式！）、`constexpr`/`typeof`/`typeof_unqual`/`auto`、`<stdbit.h>` 与 `<stdckdint.h>`。
- **零 IR 线格式破坏原则**：`c23/0.4` 全部新特性均降级至既有已校验 `utiny.ir.v2` 指令集（`BitInt` 用 `I64`/`U64` + 确定性位掩码/符号扩展；`nullptr_t` 降级为 `Ptr(Void)` 的空句柄 `NullPtr`；`<stdbit.h>` 与 `<stdckdint.h>` 全部以可编译链接的确定性 C23 虚拟头实现），确保 `utiny.ir.v2` 二进制兼容性与校验器不变量 100% 稳定。
- **与 `SPEC-CHECK-001` 属性联动**：C23 `[[maybe_unused]]`、`[[fallthrough]]`、`[[nodiscard]]`、`[[deprecated]]` 直接接入静态检查器，精准抑制误报并在违规时触发 `W-C23-NODISCARD` / `W-C23-DEPRECATED`。

### 2.3 Go 核心与 Go 1.22–1.27 确定性降级
- 在 `go1` 前端引入 `GoStandardMode { Go1_22, Go1_27 }`：
  - **`defer` / `panic` / `recover` 确定性实现**：
    - `defer` 在每个包含 `defer` 的函数内维护编译期 LIFO 延迟帧槽（参数在 `defer` 点立即求值并存入局部槽，函数所有 `return` 与落底路径统一汇聚至单一 `epilogue` 块按 LIFO 逆序执行延迟调用，最后从命名返回值槽读取最终返回结果！）；
    - 为支持跨函数 `panic` 展开与 `recover()`，在 `utiny-vm64-v2` 中为带 `defer` 的调用帧提供轻量确定性 `Panic` / `DeferPush` / `DeferRun` / `Recover` 语义（或受控展开通道），保证未捕获 `panic` 产出确定性 `E-VM-PANIC` 含源码跨度，且 `recover()` 在 `defer` 内严格按 Go 规范捕获并返回 `any` 值、恢复正常控制流！
  - **Go 1.23 Range-over-Func（`iter.Seq[V]` / `iter.Seq2[K, V]`）**：
    - 编译期将 `for v := range seq { body }` 降级为捕获循环外局部变量的匿名 `yield` 闭包 `func(v V) bool { ...; return true }`，循环内 `break` 降级为 `return false`，`continue` 降级为 `return true`，外层 `return` 通过状态标志槽传播至循环后立即返回；100% 复用于已验证的确定性闭包与 `CallIndirectAt` 机制！
  - **Go 1.24 泛型类型别名**：扩展 `Go1TypeAliasTemplate { type_params, target_tokens }`，在类型解析遇到 `Alias[T1, T2]` 时校验约束、绑定类型参数并透明解析目标类型，无需新增名义类型 ID。
  - **Go 1.26 `new(expr)` 与自引用泛型约束**：`new(...)` 先试探解析类型名，若非类型名（或后跟运算符等表达式）则解析任意表达式 `expr`，分配堆指针并写入求值结果；类型参数约束校验在注册泛型接口/类型自身占位符号后执行，原生支持 `type Adder[A Adder[A]] interface { Add(A) A }`。
  - **Go 1.27 泛型方法、结构体字面量提升键与赋值上下文泛型推导**：
    - 扩展方法模板记录独立 `method_type_params`，方法调用 `recv.M[U](args)` 或 `recv.M(args)` 按接收者类型实参与方法类型实参联合单态化，并在接口定义/实现校验中严格按 Go 1.27 规范拒绝接口泛型方法（`E-TYPE-GENERIC-METHOD-IFACE`）；
    - 结构体字面量键解析若顶层字段未命中，则在嵌入结构体树中进行 BFS/深度路径搜索，定位唯一无歧义字段路径（支持单层及多层嵌入提升字段与 `A.B` 选择器形式），若存在歧义或冲突则报 `E-TYPE-STRUCT-LIT-KEY`；
    - 表达式求值与类型检查在变量声明/赋值/显式函数类型转换/复合字面量元素/通道发送的目标类型为具体 `GoType::Func` 时，若右值为未实例化泛型函数名，自动对参数与返回类型执行统一推导并单态化生成函数值！

### 2.4 依赖与门禁约束
- 遵循 R5：**零新增任何第三方 Rust crate**，仅使用 Rust `std` 与已批准的 4 个依赖（`serde`/`serde_json`/`sha2`/`rayon`）。
- 遵循 R2：所有能力严格先写失败测试（TDD 红态），实现后再验证绿态，并补充原生 `Apple clang -std=c23` 与原生 `go` 差分对比。
