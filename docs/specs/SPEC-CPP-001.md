<!-- SuperProject template v0.1.0 -->
# SPEC-CPP-001：ISO C++20/23（`cpp20/0.1`）核心标准级前端与虚拟 STL 规格

| 字段 | 值 |
|---|---|
| 需求 ID | P7-POLYGLOT-CPP（M0–M4） |
| 状态 | M0 已批准（2026-12-03） |
| 验收人 | 用户与首席多语言编译器架构师 |
| 来源 | 多语言高覆盖标准扩展需求（2026-12-03）、`ADR-017`、`SPEC-SPI-001`、`SPEC-CHECK-001`、`SPEC-MOD-001`、`SPEC-LINK-001` |
| 发布门 | Compiler Oracle + Diagnostics Quality Oracle + Incremental/Parallel Parity + Frontend SPI Contract |
| 技术约束 | Rust 2024（≥ 1.85）、纯编译器边界（零 Harness/Loop/Agent 协议）、只读复用 `c11/preproc`、经 `LanguageFrontend` SPI 零侵入接入、`utiny.ir.v2` + `utiny-vm64-v2`、零新增第三方 Rust crate、完全离线确定性 |

## 1. Profile 与目标绑定

- Profile 标识：`cpp20/0.1`（`language_family: "cpp"`，`ir_version: V2`，`target: "utiny-vm64-v2"`）。
- 源文件扩展名：`.cpp`、`.cc`、`.cxx`；头文件扩展名：`.hpp`、`.hh`、`.hxx`、`.h`。
- 离线发现入口：`project.json`、`compile_commands.json`（自动识别 C++ 翻译单元扩展名或 `-std=c++*`）或 `CMakeLists.txt`（离线静态解析 `include_directories`/`target_include_directories`/`target_compile_definitions`/`add_executable`/`add_library`，绝不调用宿主 `cmake` 子进程或联网拉取 `FetchContent`）。
- 入口契约：`EntrySignaturePolicy::I32Return`——按 ISO C++ 标准，`int main()` 落底隐式补全 `return 0;`。
- 预处理器常量：只读复用 `c11/preproc` 并扩展 C++ 头文件搜索与预定义宏 `__cplusplus = 202002L`、`__UTINY_CPP__ = 1`。

## 2. EARS 验收需求

- **AC-CPP-01（多 TU 分离编译、预处理器复用与离线发现）**：WHEN 用户提供多文件 C++ 工程（含 `.hpp`/`.hh`/`.h` 与 `.cpp`/`.cc`/`.cxx`、`CMakeLists.txt` 或 `compile_commands.json`），THEN `cpp20/0.1` 前端 SHALL 按 `UnitGranularity::PerFile` 并行编译各翻译单元为经校验 `.utmod`，通过确定性名称修饰（Itanium 风格确定性符号键）支持跨 TU 重载函数、类静态/非静态成员与模板实例化链接，并向 `utiny graph` 发射 `includes` 与 `links_stdlib` 边。
- **AC-CPP-02（命名空间、引用与移动语义）**：WHEN 源码使用嵌套/匿名 `namespace`、`using namespace`、`using` 类型别名、左值引用 `T&`、`const T&`、右值引用 `T&&` 与 `std::move`、`auto` 推导、结构化绑定 `auto [a, b] = ...`、范围 `for (auto& x : c)`、`nullptr` 与 `enum class`，THEN 前端 SHALL 精确区分值类别（lvalue / xvalue / prvalue），正确绑定引用并选择移动构造/移动赋值重载。
- **AC-CPP-03（类访问控制、特殊成员函数与确定性 RAII 析构链）**：WHEN 源码定义 `class`/`struct`（含 `public`/`protected`/`private` 访问控制、默认/带参构造函数与成员初始化列表、拷贝构造、移动构造、拷贝/移动赋值运算符、析构函数 `~T()` 与 `= default`/`= delete`），THEN 前端 SHALL 静态强制访问权限（违规报 `E-CPP-ACCESS-DENIED`），在所有块退出、`break`/`continue`、早期 `return` 与异常栈展开路径上通过 `ADR-017` `CleanupPush` 严格按**构造逆序**执行局部对象与成员析构函数。
- **AC-CPP-04（继承与虚函数动态派发）**：WHEN 源码定义单继承/接口多继承类层次、`virtual` 成员函数、纯虚函数 `= 0`、虚析构函数、`override` 与 `final`，THEN 前端 SHALL 为多态类生成确定性静态虚表（复用 `ITableDef` 或静态函数指针表），通过基类指针/引用动态派发至实际派生实现；`override` 未匹配任何基类虚函数时报 `E-CPP-OVERRIDE-MISMATCH`，覆写 `final` 函数或继承 `final` 类时报 `E-CPP-FINAL-OVERRIDE`，直接实例化含纯虚函数的抽象类时报 `E-CPP-ABSTRACT-INST`。
- **AC-CPP-05（函数重载决议与运算符重载）**：WHEN 调用重载函数或使用重载运算符（`+`/`-`/`*`/`/`/`==`/`!=`/`<`/`<=`/`>`/`>=`/`[]`/`()`/`->`/`*`/`++`/`--`/`<<`/`>>`/`=`），THEN 前端 SHALL 按标准精确匹配 → 提升转换 → 标准转换 → 用户定义转换优先级排序候选；若多个候选并列最优则报 `E-CPP-OVERLOAD-AMBIGUOUS` 并清晰列出所有冲突候选签名；若无可行候选则报 `E-CPP-OVERLOAD-NO-MATCH` 并逐一指出每个候选的不匹配参数与原因。
- **AC-CPP-06（函数模板、类模板与模板偏特化单态化）**：WHEN 源码定义函数模板（含实参推导）、类模板、全特化与**类模板偏特化**（含非类型整型模板参数与默认模板实参）、以及基础 `constexpr`/`if constexpr`/lambda 表达式（值捕获 `[=]`、引用捕获 `[&]`、显式捕获 `[x, &y]`、泛型参数 `auto`），THEN 前端 SHALL 执行确定性单态化，模板递归实例化深度上限锁定为 `64`（超限确定性报 `E-CPP-TEMPLATE-DEPTH`，绝不栈溢出）；实例化失败时报 `E-CPP-TEMPLATE-INST`，清晰分离模板定义点与实例化调用栈（拒绝冗长内部噪声）。
- **AC-CPP-07（结构化异常栈展开与 RAII 强保证）**：WHEN C++ 程序执行 `try { ... } catch (const T& e) { ... } catch (...) { ... }`、`throw expr;` 与重抛 `throw;`，THEN 前端 SHALL 降级至 `ADR-017` `TryPush`/`ThrowAt`/`RethrowAt`/`CleanupPush`，确保异常传播跨越任意层作用域与函数调用帧时**按严格逆序触发所有已构造局部对象的析构函数**，并按继承层次匹配 `catch` 派生/基类引用；析构过程中再次抛出未捕获异常确定性触发 `E-VM-DOUBLE-THROW`。
- **AC-CPP-08（确定性虚拟核心 STL）**：WHEN C++ 代码 `#include <...>` 引入下列核心标准头文件，THEN 前端 SHALL 离线提供确定性虚拟核心 STL 实现（零宿主系统调用/时钟/网络/非确定性哈希种子）：
  - `<vector>`：`std::vector<T>`（`push_back`/`emplace_back`/`pop_back`/`size`/`empty`/`capacity`/`reserve`/`resize`/`clear`/`front`/`back`/`at`/`operator[]`/`begin`/`end`/`data`/`insert`/`erase`、拷贝/移动/析构 RAII）；
  - `<string>`：`std::string` 与 `<string_view>` 基础视图（`size`/`length`/`empty`/`push_back`/`append`/`substr`/`find`/`rfind`/`compare`/`c_str`/`operator+`/`operator==`/`<`/`std::to_string`/`std::stoi`/`std::stod`）；
  - `<array>`：`std::array<T, N>`（定长值语义容器、`size`/`at`/`operator[]`/`fill`/`begin`/`end`）；
  - `<map>` 与 `<unordered_map>`：`std::map<K, V>`（确定性按键升序）与 `std::unordered_map<K, V>`（底层采用确定性有序映射实现，保证跨运行迭代顺序字节级一致；支持 `operator[]`/`at`/`insert`/`emplace`/`find`/`contains`/`count`/`erase`/`size`/`empty`）；
  - `<memory>`：`std::unique_ptr<T>`（独占所有权、`std::make_unique`、`get`/`release`/`reset`/`operator*`/`operator->`/RAII 自动析构释放）与 `std::shared_ptr<T>`（基于 `ADR-017` `TypeKind::Rc` 确定性引用计数、`std::make_shared`/`use_count`/`get`/`reset`/`operator*`/`operator->`）；
  - `<algorithm>`：`std::sort`/`std::stable_sort`/`std::min`/`std::max`/`std::clamp`/`std::find`/`std::find_if`/`std::count`/`std::count_if`/`std::reverse`/`std::copy`/`std::fill`/`std::transform`/`std::accumulate`（及 `<numeric>`）/`std::lower_bound`/`std::upper_bound`/`std::binary_search`/`std::swap`；
  - `<utility>`：`std::move`/`std::forward`/`std::pair<A, B>`/`std::make_pair`/`std::swap`/`std::exchange`；
  - `<optional>`：`std::optional<T>` 与 `std::nullopt`（基于 `ADR-017` `TypeKind::TaggedEnum`、`has_value`/`value`/`value_or`/`operator*`/`operator->`）；
  - `<cmath>`：转发至确定性 `StdlibBuiltinOp`（`std::sqrt`/`floor`/`ceil`/`fabs`/`abs`/`pow`/`fmod`/`sin`/`cos`/`tan`/`atan2`/`log`/`exp`/`round`/`trunc`/`isnan`/`isinf`）；
  - `<iostream>` 与 `<sstream>`：`std::cout`/`std::cerr`/`std::endl`/`std::ostringstream`（完全写入 VM 确定性输出/字符串缓冲）；
  - `<stdexcept>`（`std::exception`/`runtime_error`/`logic_error`/`invalid_argument`/`out_of_range`/`length_error`）与 C 兼容头 `<cstdint>`/`<cstddef>`/`<cassert>`/`<cstring>`/`<cstdlib>`/`<cstdio>`/`<climits>`/`<cctype>`/`<limits>`/`<initializer_list>`。
- **AC-CPP-09（`rustc` 级严格静态检查）**：WHEN 执行 `utiny check` / `utiny build`，THEN 前端 SHALL 拦截重定义、重载歧义、`override` 错配、`const`/`constexpr` 违规、返回局部引用或栈指针逃逸、明显空指针解引用、常量越界/除零、缺返回路径、未初始化成员，并发射 `W-CPP-USE-AFTER-MOVE`、隐式窄化、有符号/无符号比较、未使用局部/形参、不可达代码与 `switch` 缺 `default`/fallthrough 警告（`--deny-warnings` 全部升格为 `error`），100% 覆盖 `--explain`。
- **AC-CPP-10（并行与增量字节级等价）**：WHEN 多 TU `cpp20/0.1` 项目以 `--jobs 1/2/4/8`、冷全量 `--full` 与跨进程暖增量（Early Cutoff）编译运行，THEN `.utir` 摘要、`graph` 输出、`short`/`human`/`json` 诊断与 VM 运行输出 SHALL 逐字节一致。

## 3. 严格静态检查错误与警告码表（100% 接入 `--explain`）

| 诊断码 | 默认级别 | `--deny-warnings` | 阶段 | 主范围 / 关联范围 | 触发条件 |
|---|---|---|---|---|---|
| `E-CPP-SYNTAX` | `error` | N/A | `parse` | 主：出错记号 | C++20 语法错误（支持按 `;`/`}`/声明边界有界恢复） |
| `E-CPP-BIND` | `error` | N/A | `type_check` | 主：未声明符号；关：相似候选声明（编辑距离 ≤ 2） | 未声明标识符/类型/成员，附拼写纠错 `help:` |
| `E-CPP-REDEF` | `error` | N/A | `type_check` | 主：重复定义点；关：首次定义点 | 同一作用域重复定义符号、类或相同签名函数 |
| `E-CPP-OVERLOAD-AMBIGUOUS` | `error` | N/A | `type_check` | 主：调用点；关：全部并列候选声明处 | 多个重载候选同为最优，无法唯一定位 |
| `E-CPP-OVERLOAD-NO-MATCH` | `error` | N/A | `type_check` | 主：调用点；关：各候选签名处（列明不匹配参数与原因） | 无重载候选可匹配给定实参列表 |
| `E-CPP-ACCESS-DENIED` | `error` | N/A | `type_check` | 主：成员访问点；关：`private`/`protected` 声明处 | 外部代码访问 `private`/`protected` 成员 |
| `E-CPP-OVERRIDE-MISMATCH` | `error` | N/A | `type_check` | 主：标注 `override` 的方法；关：基类同名候选签名 | 标记 `override` 但未精确覆写任何基类虚函数 |
| `E-CPP-FINAL-OVERRIDE` | `error` | N/A | `type_check` | 主：派生声明；关：基类 `final` 声明 | 覆写 `final` 虚函数或继承 `final` 类 |
| `E-CPP-ABSTRACT-INST` | `error` | N/A | `type_check` | 主：对象构造点；关：未实现纯虚函数声明 | 实例化包含未覆写纯虚函数的抽象类 |
| `E-CPP-TEMPLATE-INST` | `error` | N/A | `type_check` | 主：模板内部错误点；关：模板实例化调用栈（顶层→内层） | 模板实例化期间类型/成员/表达式检查失败 |
| `E-CPP-TEMPLATE-DEPTH` | `error` | N/A | `type_check` | 主：触发超限实例化点 | 模板递归实例化深度超过上限 `64` |
| `E-CPP-CONSTEXPR` | `error` | N/A | `type_check` | 主：`constexpr` 表达式/声明 | `constexpr` 上下文出现非编译期常量求值 |
| `E-CPP-CONST-WRITE` | `error` | N/A | `type_check` | 主：写/调用点；关：`const` 声明处 | 修改 `const` 对象或在 `const` 对象上调用非 `const` 成员函数 |
| `E-CPP-ESCAPING-REF` | `error` | N/A | `type_check` | 主：`return` 表达式；关：局部变量声明处 | 返回局部变量的引用 `T&` 或栈地址 `&local` |
| `E-CPP-NULL-DEREF` | `error` | N/A | `type_check` | 主：解引用点；关：`nullptr` 声明/赋值处 | 静态捕获明显 `nullptr` 解引用或 `->` 访问 |
| `E-CPP-ARRAY-BOUNDS` | `error` | N/A | `type_check` | 主：下标表达式；关：数组/`std::array` 声明处 | 静态捕获常量越界访问 |
| `E-CPP-DIV-ZERO` | `error` | N/A | `type_check` | 主：`/` 或 `%` 运算符 | 静态捕获常量除零/取模 |
| `E-CPP-MISSING-RETURN` | `error` | N/A | `type_check` | 主：函数闭合 `}`；关：返回类型签名 | 非 `void` 函数（`main` 除外）存在未返回值路径 |
| `E-CPP-UNINIT-MEMBER` | `error` | N/A | `type_check` | 主：未初始化引用/const 成员或读未初始化局部；关：成员/局部声明处 | 引用/`const` 成员未初始化或读取明确未初始化局部变量 |
| `E-CPP-DELETED-FN` | `error` | N/A | `type_check` | 主：调用/拷贝点；关：`= delete` 声明处 | 调用已删除函数（如拷贝 `std::unique_ptr`） |
| `E-CPP-UNSUPPORTED` | `error` | N/A | `type_check` | 主：特性位置 | 命中显式排除边界（标注 `recognized_unsupported`） |
| `W-CPP-USE-AFTER-MOVE` | `warning` | `error` | `type_check` | 主：移动后再次使用点；关：`std::move(...)` 发生点 | 对已 `std::move` 掏空且未重新赋值的局部变量执行读取/成员调用 |
| `W-CPP-IMPLICIT-NARROWING` | `warning` | `error` | `type_check` | 主：窄化表达式；关：目标类型声明 | 宽整型→窄整型或浮点→整型隐式窄化（显式 `static_cast` 豁免） |
| `W-CPP-SIGN-COMPARE` | `warning` | `error` | `type_check` | 主：比较运算符 | 有符号与无符号整型直接比较（非负字面量豁免） |
| `W-CPP-UNUSED-LOCAL` | `warning` | `error` | `type_check` | 主：局部变量声明 | 未读取局部变量（`(void)x;`、`[[maybe_unused]]` 与 `_` 前缀豁免） |
| `W-CPP-UNUSED-PARAM` | `warning` | `error` | `type_check` | 主：形参声明 | 未使用形参（匿名形参、`[[maybe_unused]]`、`(void)p;` 豁免） |
| `W-CPP-UNREACHABLE` | `warning` | `error` | `type_check` | 主：死语句；关：前驱终止语句 | `return`/`throw`/`break`/`continue` 之后不可达语句 |
| `W-CPP-SWITCH-DEFAULT` | `warning` | `error` | `type_check` | 主：`switch` 关键字 | `switch` 缺少 `default:`（完整枚举覆盖豁免） |
| `W-CPP-SWITCH-FALLTHROUGH` | `warning` | `error` | `type_check` | 主：下一 `case`；关：上一分支末句 | 非空 `case` 缺少终止且无 `[[fallthrough]]` / `/* fallthrough */` |

## 4. 显式排除边界（`recognized_unsupported`）

- 极端 SFINAE（如复杂 `enable_if` 表达式替换回溯失败嵌套）、完整 C++20 `requires`/`concept` 约束偏序 subsumption 边缘；
- 复杂多虚继承菱形虚基类表（`virtual public Base` 共享子对象布局，注：非虚单继承与纯虚接口多继承完整支持）；
- C++20 协程（`co_await`/`co_yield`/`co_return`）与 C++20 Modules（`export module`）；
- 内联汇编（`asm`/`__asm__`）、`reinterpret_cast` 伪造宿主指针地址、宿主 ABI/syscall；
- 宿主非确定性标准库：`<thread>`、`<mutex>`、`<atomic>` 跨线程内存序、`<fstream>`、`<filesystem>`、`<chrono>` 墙钟、`<random>` `random_device`、POSIX/Win32 头文件。

## 5. Given-When-Then 核心场景

### CPP-01：RAII 异常栈逆序析构正例
- Given 构造 `Guard g1("a"); Guard g2("b");` 后抛出自定义 `MyError("boom")` 并在外层 `catch (const MyError& e)` 捕获打印
- When 分别用 `clang++ -std=c++20` 与 `utiny` 编译运行
- Then 两者均按严格构造逆序打印 `~Guard(b)`、`~Guard(a)`、捕获消息 `boom`，退出码与 stdout 逐字节一致。

### CPP-02：模板偏特化 + 虚函数多态 + `shared_ptr`/`unique_ptr` 多文件链接
- Given 头文件定义类模板 `Box<T>` 与指针偏特化 `Box<T*>`、多态基类 `Shape` 与派生类 `Circle`/`Rect`（`override`/`final`），实现分布在独立 `.cpp` 中
- When 用 `utiny build --jobs 4` 编译链接并运行
- Then 分离编译的 `.utmod` 确定性链接通过，动态派发与偏特化结果与 `clang++ -std=c++20` 逐字节一致。

### CPP-03：重载歧义与模板实例化清晰回溯栈反例
- Given 存在二义性重载调用 `pick(0)`（候选 `pick(long)` 与 `pick(double)`）及失败模板实例化 `wrap<BadType>()`
- When 执行 `utiny check --error-format human`
- Then 单次输出 `E-CPP-OVERLOAD-AMBIGUOUS`（列出全部两个候选签名）与 `E-CPP-TEMPLATE-INST`（清晰展示模板定义点与实例化调用栈），不含内部修饰符号噪声。

### CPP-04：移动后使用警告 `W-CPP-USE-AFTER-MOVE` 与 `--deny-warnings`
- Given `std::string a = "hi"; std::string b = std::move(a); auto n = a.size();`
- When 执行 `utiny check` 与 `utiny check --deny-warnings`
- Then 默认输出 `warning[W-CPP-USE-AFTER-MOVE]`（主范围 `a.size()`，关联 `std::move(a)`）退出码 0；开启 `--deny-warnings` 后升格为 `error` 退出码 1 且不产出 `.utir`。

### CPP-05：并行与跨进程 Early Cutoff 字节级等价
- Given 多 `.cpp`/`.hpp` 工程
- When 对比 `--full --jobs 1`、`--jobs 4`、暖增量及仅改动单 `.cpp` 私有实现后的增量构建
- Then `.utir` 摘要、`graph`、诊断与运行输出逐字节一致，未改动 `.cpp` 命中磁盘缓存。

## 6. 五层规格与验收追溯

- **战略层**：通过 `LanguageFrontend` SPI 为 `UTinyCompiler` 引入核心工程级 ISO C++20/23 编译、模板单态化、RAII 异常栈展开与虚拟 STL 能力。
- **范围层**：C++20 核心面向对象/泛型/RAII/异常/虚拟 STL 与 `rustc` 级诊断；排除极端 SFINAE、虚基类菱形布局、C++20 协程/Modules、内联汇编与宿主多线程/IO。
- **结构层**：`CMakeLists.txt / compile_commands.json -> c11/preproc (只读复用) -> Cpp20 Lexer/Parser -> Name/Overload/Template/Access/Lifetime Checker -> VTable & Cleanup/Exception IR v2 Lowerer -> .utmod + Virtual STL .utlib -> Linker -> verify_ir_v2 -> utiny-vm64-v2`。
- **框架层**：复用 `LanguageFrontend`、`c11/preproc`、`ADR-017`（`CleanupPush`/`TryPush`/`ThrowAt`/`TaggedEnum`/`Rc`）、`v2/linker.rs`、`parallel.rs`、`cache.rs`。
- **表现层**：纯编译器 CLI（`short`/`human`/`json` 与 `--explain`）。
- **验收测试 ID**：`TEST-CPP-RAII-01`、`TEST-CPP-MOVE-01`、`TEST-CPP-VIRTUAL-01`、`TEST-CPP-OVERLOAD-01`、`TEST-CPP-TEMPLATE-01`、`TEST-CPP-EXCEPT-01`、`TEST-CPP-STL-01`、`TEST-CPP-CHECK-01`、`TEST-CPP-PARITY-01`、`TEST-CPP-REAL-GITHUB-01`。
