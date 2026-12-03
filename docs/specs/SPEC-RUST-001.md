<!-- SuperProject template v0.1.0 -->
# SPEC-RUST-001：Rust 2024（`rust2024/0.1`）核心标准级前端、借用检查与虚拟 `core`/`std` 规格

| 字段 | 值 |
|---|---|
| 需求 ID | P7-POLYGLOT-RUST（M0–M4） |
| 状态 | M0 已批准（2026-12-03） |
| 验收人 | 用户与首席多语言编译器架构师 |
| 来源 | 多语言高覆盖标准扩展需求（2026-12-03）、`ADR-017`、`SPEC-SPI-001`、`SPEC-CHECK-001`、`SPEC-LINK-001` |
| 发布门 | Compiler Oracle + Diagnostics Quality Oracle + Incremental/Parallel Parity + Frontend SPI Contract |
| 技术约束 | Rust 2024（≥ 1.85）、纯编译器边界（零 Harness/Loop/Agent 协议）、经 `LanguageFrontend` SPI 零侵入接入、`utiny.ir.v2` + `utiny-vm64-v2`、零新增第三方 Rust crate、完全离线确定性 |

## 1. Profile 与目标绑定

- Profile 标识：`rust2024/0.1`（`language_family: "rust"`，`ir_version: V2`，`target: "utiny-vm64-v2"`）。
- 源文件扩展名：`.rs`；工作区离线发现入口：`project.json` 或 `Cargo.toml`（支持单 crate `src/main.rs`·`src/lib.rs` 及 `[workspace] members` 路径成员；遇到未本地化的外部 crates.io 依赖时静态拒绝报 `E-RUST-EXTERNAL-CRATE-UNSUPPORTED`，严禁联网拉包）。
- 入口契约：`EntrySignaturePolicy::UnitReturn`——`fn main()` 返回 `()`（若返回 `Result<(), E>` 由前端包装为入口调用并在 `Err` 时向确定性 `stderr` 打印错误后触发确定性非零陷阱/诊断）。

## 2. EARS 验收需求

- **AC-RUST-01（多模块可见性与离线 `Cargo.toml` 发现）**：WHEN 用户提供单 crate 或多 crate `Cargo.toml` 工作区，THEN `rust2024/0.1` SHALL 离线发现 crate 根与子模块（内联 `mod foo { ... }` 与文件模块 `foo.rs` / `foo/mod.rs`），精确执行 `pub`、`pub(crate)`、`pub(super)` 与私有可见性检查（越权报 `E-RUST-VISIBILITY`），解析 `use` 路径（含别名 `as`、分组 `{a, b}`、`self`/`super`/`crate`），并向 `utiny graph` 发射模块/crate 依赖边与虚拟 `std` 边。
- **AC-RUST-02（声明宏 `macro_rules!` 与展开源映射）**：WHEN 源码定义并调用声明宏 `macro_rules! name { (pattern) => { expansion }; }`（支持 `$x:expr`/`ident`/`ty`/`pat`/`stmt`/`block`/`item`/`literal`/`tt` 片段说明符、重复 `$(...)*`/`$(...)+`/`$(...)?` 与分隔符）或调用内置标准宏（`println!`/`print!`/`eprintln!`/`format!`/`vec!`/`assert!`/`assert_eq!`/`assert_ne!`/`panic!`/`matches!`/`unreachable!`/`todo!`），THEN 宏展开器 SHALL 按有界递归深度上限 `64` 确定性展开（超限报 `E-RUST-MACRO-DEPTH`），并保留宏调用点 `primary` 与宏定义点 `related` 双重源映射。
- **AC-RUST-03（类型系统、代数 `enum` 与穷尽性 `match`）**：WHEN 源码使用完整标量（`bool`/`char`/`i8`/`i16`/`i32`/`i64`/`isize`/`u8`/`u16`/`u32`/`u64`/`usize`/`f32`/`f64`/`str`，其中 `isize`/`usize` 固定为 `LP64-det` 64 位）、元组、定长数组 `[T; N]`、切片 `&[T]`/`&mut [T]`、命名/元组/单元结构体及**带载荷代数 `enum`**（基于 `ADR-017` `TypeKind::TaggedEnum`），THEN 前端 SHALL 完整支持 `match`、`if let`、`while let` 模式匹配（变体解构、结构体/元组解构、字面量与闭/半开范围 `1..=5`、`a | b` 或模式、`ref`/`mut` 绑定、守卫 `if cond`、`..` 与 `_` 通配），并在静态期执行**穷尽性矩阵检查**——存在未覆盖变体/模式时报 `E-RUST-NON-EXHAUSTIVE-MATCH` 并明确列出遗漏的变体模式；冗余分支报 `W-RUST-UNREACHABLE-PATTERN`。
- **AC-RUST-04（`impl`、Trait、关联类型、泛型单态化与 `dyn Trait`）**：WHEN 源码定义 `trait`（含默认方法、关联类型 `type Item;`、超 Trait `trait B: A`、泛型参数）、固有 `impl` 与 `impl Trait for Type`、泛型函数/结构体/枚举（含 `where` 从句约束）及对象安全 Trait 对象 `&dyn Trait` / `Box<dyn Trait>`，THEN 前端 SHALL 校验 Trait 约束与实现完整性（缺方法或签名不符报 `E-RUST-TRAIT-MISSING-METHOD` / `E-RUST-TRAIT-BOUND`，同时标注调用点、Trait 定义与类型声明），通过单态化生成特化 IR，并通过经校验虚表实现 `dyn Trait` 动态派发。
- **AC-RUST-05（所有权 Move 语义与借用/生命周期检查器）**：WHEN 检查函数体与跨语句数据流，THEN 借用检查器 SHALL 在编译期执行真实 `rustc` 级静态所有权与借用分析（NLL 非词法生命周期近似，基于 CFG 活性区间，有界不动点收敛）：
  - **Move 语义**：区分 `Copy` 类型（标量、不可变引用 `&T`、全 `Copy` 元组/数组及 `#[derive(Copy, Clone)]` 结构体/枚举）与非 `Copy` 类型；使用已移动变量（含部分字段移动）报 `E-RUST-USE-AFTER-MOVE`，**同时附 3 处精准标签**：变量声明处（说明类型未实现 `Copy`）、Move 发生处、以及 Move 后再次使用处，并给出克制 `help:`；
  - **借用冲突**：不可变借用 `&T` 与可变借用 `&mut T` 活性重叠、或两个 `&mut T` 活性重叠、或在存在活跃借用期间修改/移动原所有者时，报 `E-RUST-BORROW-CONFLICT`，**同时附 3 处精准标签**：首次借用点、冲突借用/修改点、以及首次借用后续使用点；
  - **可变性强制**：对未标记 `mut` 的绑定赋值或取 `&mut` 报 `E-RUST-BORROW-MUT-REQUIRED`；
  - **悬垂借用与基础生命周期**：拦截返回局部变量的引用（`E-RUST-DANGLING-BORROW`）以及显式/省略生命周期标注（`fn first<'a>(x: &'a str, y: &'a str) -> &'a str`）中输出引用存活长于输入引用的违规（`E-RUST-LIFETIME`）。
- **AC-RUST-06（确定性 `Drop` RAII、`Option`/`Result` + `?` 与闭包）**：WHEN 值实现 `Drop` 或包含需要析构的资源（`Box`/`Vec`/`String`/`Rc`/`Ref`/`RefMut`），THEN 前端 SHALL 结合 drop-flag 与 `ADR-017` `CleanupPush` 在作用域退出、早期 `return`/`break`/`continue` 与 `panic!` 展开时严格按声明逆序调用 `Drop::drop(&mut self)`（已 Move 出的值跳过析构）；完整支持 `Option<T>`/`Result<T, E>` 与 `?` 运算符（含 `From` 错误转换校验，不兼容报 `E-RUST-TRY-TYPE`）以及闭包捕获推断（`Fn`/`FnMut`/`FnOnce`、`move ||`）。
- **AC-RUST-07（智能指针、容器与确定性虚拟 `core`/`std`）**：WHEN Rust 代码使用内置与标准库类型，THEN 前端 SHALL 离线提供确定性虚拟 `core`/`alloc`/`std` 核心子集：
  - 智能指针与内部可变性：`Box<T>`（确定性堆分配与作用域 `Drop` 释放）、`Rc<T>`（基于 `ADR-017` `TypeKind::Rc` 确定性引用计数，`Rc::new`/`Rc::clone`/`Rc::strong_count`）、`RefCell<T>`（基于 `ADR-017` `TypeKind::RefCell`，`borrow()`/`borrow_mut()` 附自动 `Drop` 守卫释放，运行期重叠冲突确定性触发 `E-VM-REFCELL-BORROW`）；
  - 核心集合与字符串：`Vec<T>`（`new`/`with_capacity`/`push`/`pop`/`len`/`is_empty`/`get`/`iter`/`iter_mut`/`into_iter`/`extend`/`sort`/`reverse`/`contains`/`as_slice`/`drain`/`clear`）、`String` & `&str`（`new`/`from`/`push`/`push_str`/`len`/`is_empty`/`chars`/`bytes`/`split`/`trim`/`starts_with`/`ends_with`/`contains`/`replace`/`parse`/`as_str`）、`BTreeMap<K, V>`（确定性键升序、`new`/`insert`/`get`/`get_mut`/`remove`/`contains_key`/`len`/`is_empty`/`iter`/`keys`/`values`/`entry`）与 `HashMap<K, V>`（底层确定性有序实现，迭代顺序跨运行稳定）；
  - 核心 Trait、枚举与迭代器：`Option<T>`（`Some`/`None`/`unwrap`/`unwrap_or`/`unwrap_or_else`/`map`/`and_then`/`is_some`/`is_none`/`ok_or`）、`Result<T, E>`（`Ok`/`Err`/`unwrap`/`expect`/`map`/`map_err`/`and_then`/`is_ok`/`is_err`）、`Clone`/`Copy`/`PartialEq`/`Eq`/`PartialOrd`/`Ord`/`Default`/`Drop`/`From`/`Into`/`TryFrom`/`TryInto`/`Display`/`Debug`、`#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]`、`Iterator`（`next`/`map`/`filter`/`filter_map`/`enumerate`/`zip`/`take`/`skip`/`rev`/`fold`/`sum`/`product`/`any`/`all`/`find`/`position`/`count`/`collect`）。
- **AC-RUST-08（`rustc` 级严格静态警告与 100% `--explain`）**：WHEN 源码含未使用变量（`_` 前缀豁免）、不必要的 `mut`、死代码函数/字段、不可达语句/分支、未使用 `use` 导入或常量除零/越界，THEN 编译器 SHALL 按下表发射精确 `error`/`warning`，`--deny-warnings` 将全部 `warning` 升格为 `error` 且阻止 `.utir` 发布，全部错误/警告码 100% 通过 `LanguageFrontend::explain_rules()` 接入 `utiny --explain CODE`。
- **AC-RUST-09（并行与增量字节级等价）**：WHEN 多模块/多 crate `rust2024/0.1` 工程在 `--jobs 1/2/4/8`、冷全量 `--full` 与跨进程暖增量（Early Cutoff）下编译运行，THEN `.utir` 摘要、`graph` 输出、`short`/`human`/`json` 诊断与 VM stdout/stderr SHALL 逐字节一致。

## 3. 严格静态检查错误与警告码表（100% 接入 `--explain`）

| 诊断码 | 默认级别 | `--deny-warnings` | 阶段 | 主范围 / 关联范围 | 触发条件 |
|---|---|---|---|---|---|
| `E-RUST-SYNTAX` | `error` | N/A | `parse` | 主：出错记号 | Rust 2024 语法错误（按 `;`/`}`/项边界有界恢复） |
| `E-RUST-MACRO-EXPAND` | `error` | N/A | `preprocess` | 主：宏调用点；关：宏规则定义处 | `macro_rules!` 无匹配分支或展开结果非法 |
| `E-RUST-MACRO-DEPTH` | `error` | N/A | `preprocess` | 主：宏调用点 | 声明宏递归展开超过深度上限 `64` |
| `E-RUST-BIND` | `error` | N/A | `type_check` | 主：未定义路径；关：相似符号声明（编辑距离 ≤ 2） | 未定义变量/函数/类型/模块，附拼写纠错 `help:` |
| `E-RUST-TYPE` | `error` | N/A | `type_check` | 主：表达式；关：期望类型来源处 | 类型不匹配（无隐式数值转换，给出 `expected`/`actual`） |
| `E-RUST-USE-AFTER-MOVE` | `error` | N/A | `borrow_check` | 主：再次使用点；关：声明点（非 `Copy` 说明）+ Move 发生点 | 使用已移动的非 `Copy` 值（附 `.clone()` 克制提示） |
| `E-RUST-BORROW-CONFLICT` | `error` | N/A | `borrow_check` | 主：冲突借用/修改点；关：首次借用点 + 首次借用后续使用点 | `&T` 与 `&mut T` 重叠、多重 `&mut T` 或借用期间修改/移动原值 |
| `E-RUST-BORROW-MUT-REQUIRED` | `error` | N/A | `borrow_check` | 主：赋值或 `&mut` 处；关：不可变 `let` 声明处 | 修改不可变绑定或借用其可变引用 |
| `E-RUST-DANGLING-BORROW` | `error` | N/A | `borrow_check` | 主：逃逸引用表达式；关：被借用局部变量声明处 | 返回指向局部变量的引用或引用活过被借用值作用域 |
| `E-RUST-LIFETIME` | `error` | N/A | `borrow_check` | 主：返回/赋值引用点；关：函数签名生命周期参数处 | 违反显式或省略生命周期出借约束 |
| `E-RUST-NON-EXHAUSTIVE-MATCH` | `error` | N/A | `type_check` | 主：`match` 被匹配表达式；关：枚举定义处 | `match` 未覆盖所有模式，消息精确列出遗漏的变体/模式 |
| `E-RUST-TRAIT-BOUND` | `error` | N/A | `type_check` | 主：泛型调用/类型实例点；关：Trait 约束定义处 | 类型未实现泛型函数/类型要求的 Trait 约束 |
| `E-RUST-TRAIT-MISSING-METHOD` | `error` | N/A | `type_check` | 主：`impl Trait for T` 块；关：Trait 方法定义处 | `impl` 缺失必填 Trait 方法、关联类型或方法签名不匹配 |
| `E-RUST-VISIBILITY` | `error` | N/A | `type_check` | 主：访问点；关：私有项定义处 | 跨模块访问非 `pub` 项或私有结构体字段 |
| `E-RUST-TRY-TYPE` | `error` | N/A | `type_check` | 主：`?` 运算符；关：外层函数返回类型签名 | 在不兼容返回类型中使用 `?` 或缺少对应错误转换 |
| `E-RUST-MISSING-RETURN` | `error` | N/A | `type_check` | 主：函数尾表达式/闭合 `}`；关：返回类型标注 | 非 `()` 函数存在未返回值控制流路径 |
| `E-RUST-CONST-DIV-ZERO` | `error` | N/A | `type_check` | 主：`/` 或 `%` | 编译期常量除零或取模 |
| `E-RUST-CONST-BOUNDS` | `error` | N/A | `type_check` | 主：下标表达式；关：数组类型声明 | 编译期定长数组常量越界索引 |
| `E-RUST-EXTERNAL-CRATE-UNSUPPORTED` | `error` | N/A | `import` | 主：`Cargo.toml` 依赖项或 `use` | 引用未本地化的外部 crates.io 依赖（离线红线） |
| `E-RUST-UNSUPPORTED` | `error` | N/A | `type_check` | 主：特性节点 | 命中显式排除边界（标注 `recognized_unsupported`） |
| `W-RUST-UNUSED-VAR` | `warning` | `error` | `type_check` | 主：变量绑定处 | 声明但从未读取的局部变量（`_` 前缀豁免） |
| `W-RUST-UNUSED-MUT` | `warning` | `error` | `type_check` | 主：`mut` 关键字 | 声明为 `mut` 但从未发生可变写入或可变借用 |
| `W-RUST-DEAD-CODE` | `warning` | `error` | `type_check` | 主：私有项名称 | 模块内从未调用的私有函数/私有结构体 |
| `W-RUST-UNREACHABLE` | `warning` | `error` | `type_check` | 主：死语句；关：前驱终止语句 | `return`/`panic!`/`break`/`continue` 之后不可达代码 |
| `W-RUST-UNREACHABLE-PATTERN` | `warning` | `error` | `type_check` | 主：冗余 `match` 分支模式；关：已覆盖该模式的先前分支 | 已被前面分支完全覆盖的 `match` 分支 |
| `W-RUST-UNUSED-IMPORT` | `warning` | `error` | `type_check` | 主：`use` 路径 | 导入但未使用的路径 |

## 4. 显式排除边界（`recognized_unsupported`）

- `unsafe` 裸宿主内存重解释（`unsafe { ... }` 裸指针解引用、`std::mem::transmute`、`union` 未校验字段访问、`extern "C"` FFI）；
- 过程宏（`proc-macro`：`#[proc_macro]`、`#[proc_macro_derive]` 自定义外部过程宏，注：内置 `#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]` 完整支持）；
- 高阶生命周期边界（HRTB：`for<'a> Fn(&'a T)`）与完整常量泛型表达式计算（注：定长数组 `[T; N]` 与整型常量参数基础支持）；
- `async`/`await`、OS 多线程并发（`std::thread`、`Arc`/`Mutex`/`RwLock` 真并发调度）及宿主 IO/网络/时钟（`std::fs`、`std::net`、`std::process`、`std::env`、`std::time`）。

## 5. Given-When-Then 核心场景

### RUST-01：`rustc` 级精准多标签 Move 后使用与借用冲突
- Given `let v = vec![1, 2, 3]; let w = v; let n = v.len();` 及 `&v` 与 `&mut v` 活性重叠用例
- When 执行 `utiny check --error-format human`
- Then 分别精确输出 `error[E-RUST-USE-AFTER-MOVE]`（标出 `let v` 非 `Copy`、`let w = v` 移动点与 `v.len()` 再次使用点，附 `help: clone the value...`）与 `error[E-RUST-BORROW-CONFLICT]`（标出首次借用、冲突借用与首次借用后续使用点）。

### RUST-02：`match` 非穷尽精确列出遗漏变体与 Trait 约束诊断
- Given `enum Expr { Lit(i32), Add(Box<Expr>, Box<Expr>), Neg(Box<Expr>) }` 的 `match` 遗漏 `Expr::Neg(_)`，以及某结构体未实现泛型函数要求的 `Summarize` Trait
- When 执行 `utiny check --error-format json`
- Then 输出符合 `diagnostic-json.schema.json` 的纯 NDJSON：`E-RUST-NON-EXHAUSTIVE-MATCH` 明确指出遗漏模式 `Expr::Neg(_)`，`E-RUST-TRAIT-BOUND` 指向调用点与约束声明。

### RUST-03：`Drop` 逆序 RAII + `Rc<RefCell<T>>` 运行期确定性借用检查
- Given (A) 两个带 `Drop` 打印的 `Guard` 与正常/`?` 早期退出路径；(B) 对同一 `Rc<RefCell<i32>>` 同时持有 `borrow()` 与 `borrow_mut()`
- When 在 `utiny-vm64-v2` 运行并与 `rustc --edition 2024` 对比
- Then (A) 严格按声明逆序输出 `drop` 日志且与原生 `rustc` 逐字节一致；(B) 在运行期确定性返回绑定源范围的 `E-VM-REFCELL-BORROW`（零 Rust panic）。

### RUST-04：声明宏 `macro_rules!` + `Iterator` 适配器链 + 多模块 `Cargo.toml`
- Given 含 `Cargo.toml`、`src/lib.rs`、`src/ops.rs`、`src/main.rs` 的工程，使用自定义 `macro_rules! sum_all!`、`Vec`/`BTreeMap` 与 `.iter().filter(...).map(...).fold(...)`
- When 用原生 `rustc --edition 2024` / `cargo run` 与 `utiny build --root .` 分别编译运行
- Then stdout 与退出码逐字节一致，宏内类型错漏同时携带宏调用点 `primary` 与宏定义点 `related`。

### RUST-05：并行与跨进程 Early Cutoff 字节级等价
- Given 多模块 `rust2024/0.1` 工程
- When 对比 `--full --jobs 1`、`--jobs 4`、暖增量及仅修改私有实现后的构建
- Then `.utir` 摘要、`graph`、诊断与运行输出逐字节完全一致。

## 6. 五层规格与验收追溯

- **战略层**：通过 `LanguageFrontend` SPI 为 `UTinyCompiler` 引入核心工程级 Rust 2024 静态所有权/借用检查、代数枚举、泛型 Trait、声明宏与确定性 `core`/`std` 能力。
- **范围层**：Safe Rust 2024 核心语义、`rustc` 级所有权与借用诊断、虚拟 `core`/`std`；排除 `unsafe` 裸内存、外部 `proc-macro`、HRTB、`async`/多线程与宿主 IO。
- **结构层**：`Cargo.toml / project.json -> Rust Lexer -> macro_rules! Expander (w/ Span Map) -> Recovery Parser -> Module/Visibility Resolver -> Type/Trait/Exhaustiveness Checker -> CFG Borrow & Lifetime Checker -> Drop/TaggedEnum/Rc/RefCell IR v2 Lowerer -> verify_ir_v2 -> utiny-vm64-v2`。
- **框架层**：复用 `LanguageFrontend`、`DiagnosticBag`、`ADR-017`（`TaggedEnum`/`CleanupPush`/`TryPush`/`ThrowAt`/`Rc`/`RefCell`）、`v2/linker.rs`、`parallel.rs`、`cache.rs`。
- **表现层**：纯编译器 CLI（`short`/`human`/`json` 与 `--explain`）。
- **验收测试 ID**：`TEST-RUST-OWN-01`、`TEST-RUST-BORROW-01`、`TEST-RUST-ENUM-MATCH-01`、`TEST-RUST-TRAIT-DYN-01`、`TEST-RUST-DROP-RC-01`、`TEST-RUST-MACRO-01`、`TEST-RUST-STD-ITER-01`、`TEST-RUST-MOD-VIS-01`、`TEST-RUST-PARITY-01`、`TEST-RUST-REAL-GITHUB-01`。
