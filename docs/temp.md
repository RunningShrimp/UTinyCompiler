# **Agent-Native Compiler 产品功能清单（Product Feature List）**

如果决定从零重新开发一个编译器，我建议不要把它定位成一个传统编译器，也不要仅仅把 MCP、LLM 或 Agent API 附加到现有编译器上。

建议将其定义为：

**Agent-Native Compiler：面向 AI Agent 和自主软件工程的下一代编译器平台。**

它既要具备完整编译器的基础能力，也要让 Agent 能够直接理解程序语义、控制编译过程、获取修改反馈、执行验证，并获得可追溯的验证证据。

下面按照正式产品规划的方式整理，覆盖产品模块、功能点、优先级和版本规划。

## **一、产品定位与设计目标**

# **Agent-Native Compiler**

产品方向

**为 AI Agent 提供编译、语义理解、程序分析、代码修改验证和安全执行能力的编译器基础设施。**

核心产品目标：

1. 完整编译：具备从源代码到可执行产物的完整编译链。
2. 语义理解：让 Agent 获得编译器内部的真实程序语义。
3. 高效反馈：支持增量编译和实时诊断。
4. 自主验证：支持代码修改后的编译、静态分析和测试验证。
5. 安全执行：限制编译、构建和程序执行过程中的权限与副作用。
6. 开放集成：支持不同 Agent Harness、MCP、CLI、SDK 和 IDE。

我建议采用以下产品原则：

| 原则                 | 具体要求                   |
| ------------------ | ---------------------- |
| Compiler First     | 首先是一套真正可用的编译器          |
| Agent Native       | 从底层设计机器可读接口和 Agent 工作流 |
| Semantic First     | 程序语义是核心数据资产            |
| Incremental First  | 所有分析与编译尽可能增量化          |
| Verification First | 编译成功不等于修改正确            |
| Local First        | 优先支持本地运行和本地数据          |
| Extensible         | 支持语言、平台、分析器和工具扩展       |

\*\*范围假设：\*\*这里按照从零研发编译器本身来设计，即包括语言定义、编译前端、IR、代码生成和运行时，而不只是开发一个现有编译器的 Agent 接入层。具体源语言和目标平台暂时保持可配置。

# **二、产品功能总览**

建议将产品划分为 14 个一级功能模块。

## **产品功能架构**

**01. Agent Integration Platform**

MCP · CLI · SDK · JSON-RPC · LSP · Agent Harness API

**02**

**语言与类型系统**

Language & Type System

**03**

**编译前端**

Compiler Frontend

**04**

**中间表示系统**

IR & Semantic Model

**05**

**代码生成与优化**

Backend & Optimizer

**06**

**语义分析引擎**

Semantic Engine

**07**

**数据流分析引擎**

Data Flow Engine

**08**

**增量编译引擎**

Incremental Engine

**09**

**诊断与修复**

Diagnostics & Repair

**10**

**Agent 上下文引擎**

Agent Context Engine

**11**

**验证与测试**

Verification Engine

**12**

**安全与能力系统**

Security & Effects

**13**

**构建与包管理**

Build & Package

**14**

**运行时与调试**

Runtime & Debugger

**15**

**可观测性与治理**

Observability & Governance

下面逐项展开，功能优先级采用：

-

  P0

  &#x20;第一版必须具备，构成最小可用编译器。


-

  P1

  &#x20;核心增强，形成差异化竞争力。


-

  P2

  &#x20;长期创新和高级能力。



# **三、详细产品功能列表**

## **01. Agent Integration Platform（Agent 集成平台）**

这是产品与 Agent Harness 交互的统一入口。

| 功能 ID   | 功能名称                 | 功能描述                     | 优先级 |
| ------- | -------------------- | ------------------------ | --- |
| AIP-001 | CLI 接口               | 提供统一命令行操作入口              | P0  |
| AIP-002 | JSON 输出协议            | 编译、诊断、分析结果支持 JSON        | P0  |
| AIP-003 | JSON-RPC Server      | 提供长连接及双向调用能力             | P1  |
| AIP-004 | MCP Server           | 将编译器能力暴露给 Agent          | P0  |
| AIP-005 | Agent SDK            | 提供 Rust、TypeScript 等 SDK | P1  |
| AIP-006 | LSP Server           | 支持 IDE 代码智能交互            | P1  |
| AIP-007 | Capability Discovery | 动态发现编译器支持的能力             | P0  |
| AIP-008 | API Versioning       | 接口版本及兼容性管理               | P0  |
| AIP-009 | Tool Schema          | 提供工具输入输出 Schema          | P0  |
| AIP-010 | Agent Session        | 支持独立 Agent 编译会话          | P1  |
| AIP-011 | Async Task           | 支持长时间编译和分析任务             | P1  |
| AIP-012 | Task Cancellation    | 支持任务取消、超时控制              | P1  |
| AIP-013 | Event Streaming      | 实时推送编译和分析进度              | P1  |
| AIP-014 | Harness Adapter      | 适配不同 Agent Harness       | P1  |
| AIP-015 | Multi-Agent Access   | 支持多个 Agent 并发调用          | P2  |

### **核心功能要求**

Agent 不应该只能执行：

```
compiler build
```

还应该能够直接执行结构化任务：

```
compiler.project.inspect
compiler.symbol.resolve
compiler.semantic.query
compiler.dependency.trace
compiler.dataflow.query
compiler.compile.incremental
compiler.diagnostic.query
compiler.repair.plan
compiler.verification.run
```

统一的协议层必须支持任务 ID、代码快照 ID、请求追踪 ID 和结构化错误，避免 Agent 将不同任务的结果混淆。

## **02. Language & Type System（语言与类型系统）**

如果是从零开发，语言本身是非常重要的产品决策。

这里不是要求第一版设计一门功能极其复杂的新语言，而是需要有一个完整、可扩展、适合机器分析的语言规范。

| 功能 ID   | 功能名称                   | 功能描述       | 优先级 |
| ------- | ---------------------- | ---------- | --- |
| LAN-001 | Language Specification | 语言语法与语义规范  | P0  |
| LAN-002 | Primitive Types        | 基础数据类型     | P0  |
| LAN-003 | Composite Types        | 结构体、枚举、元组等 | P0  |
| LAN-004 | Function System        | 函数、参数、返回值  | P0  |
| LAN-005 | Module System          | 模块、命名空间    | P0  |
| LAN-006 | Generic System         | 泛型和参数化类型   | P1  |
| LAN-007 | Type Inference         | 类型推导       | P0  |
| LAN-008 | Type Constraints       | 类型约束       | P1  |
| LAN-009 | Trait / Interface      | 接口与多态机制    | P1  |
| LAN-010 | Ownership / Borrowing  | 所有权和借用检查   | P1  |
| LAN-011 | Lifetime System        | 生命周期管理     | P2  |
| LAN-012 | Refinement Types       | 精化类型       | P2  |
| LAN-013 | Effect Types           | 副作用类型      | P1  |
| LAN-014 | Contract Types         | 带有约束的类型    | P2  |
| LAN-015 | FFI                    | 外部语言互操作    | P1  |
| LAN-016 | Macro System           | 宏和代码生成能力   | P2  |

这里有一个需要重点考虑的方向：

**类型系统不仅应该保证代码类型正确，还应该尽可能表达代码行为约束。**

例如，未来可以让函数签名包含副作用：

```
fn read_user(id: UserId) -> Result<User, Error>
    effects [DatabaseRead]
```

这样 Agent 不需要仅靠阅读函数实现来推测这个函数是否访问数据库。

不过，建议先完成普通静态类型系统，再逐步引入 Effect System、Refinement Types 等能力。

## **03. Compiler Frontend（编译器前端）**

负责源代码的解析和初步语义处理。

| 功能 ID   | 功能名称                       | 功能描述     | 优先级 |
| ------- | -------------------------- | -------- | --- |
| FRT-001 | Lexer                      | 词法分析     | P0  |
| FRT-002 | Parser                     | 语法分析     | P0  |
| FRT-003 | AST Builder                | 构建抽象语法树  | P0  |
| FRT-004 | AST Visitor                | AST 遍历机制 | P0  |
| FRT-005 | AST Transformation         | AST 转换   | P0  |
| FRT-006 | Error Recovery             | 语法错误恢复   | P0  |
| FRT-007 | Source Mapping             | 源码位置映射   | P0  |
| FRT-008 | Symbol Declaration         | 符号声明     | P0  |
| FRT-009 | Name Resolution            | 名称解析     | P0  |
| FRT-010 | Type Checking              | 类型检查     | P0  |
| FRT-011 | Module Resolution          | 模块解析     | P0  |
| FRT-012 | Macro Expansion            | 宏展开      | P2  |
| FRT-013 | Source Format              | 源码格式化    | P1  |
| FRT-014 | Syntax Highlighting        | 语法高亮接口   | P1  |
| FRT-015 | Syntax Incremental Parsing | 增量语法解析   | P1  |

重点要求：

- AST 节点有稳定的节点标识。
- 每个节点能够追溯到源代码位置。
- 语法错误尽可能恢复，不因一个错误丢弃整个文件。
- 支持 AST 查询和结构化序列化。
- 支持 AST 与 HIR 之间的映射。

## **04. IR & Semantic Model（中间表示系统）**

这是整个编译器非常重要的核心模块。

建议采用多层 IR，而不是试图使用一种 IR 同时服务编译优化、代码生成和 Agent 理解。

| 功能 ID  | 功能名称              | 功能描述             | 优先级 |
| ------ | ----------------- | ---------------- | --- |
| IR-001 | AST               | 源代码语法表示          | P0  |
| IR-002 | HIR               | 高级语义中间表示         | P0  |
| IR-003 | MIR               | 规范化控制和计算表示       | P1  |
| IR-004 | CFG               | 控制流图             | P1  |
| IR-005 | SSA               | 静态单赋值表示          | P1  |
| IR-006 | Typed IR          | 携带类型信息的 IR       | P1  |
| IR-007 | Call Graph        | 函数调用关系图          | P1  |
| IR-008 | Data Flow IR      | 数据流中间表示          | P1  |
| IR-009 | Effect IR         | 副作用表示            | P2  |
| IR-010 | Contract IR       | 契约约束表示           | P2  |
| IR-011 | Agent Semantic IR | 面向 Agent 的统一语义表示 | P1  |
| IR-012 | IR Serialization  | IR 序列化和反序列化      | P1  |
| IR-013 | IR Versioning     | IR 版本兼容管理        | P1  |
| IR-014 | Source Mapping    | IR 到源代码映射        | P0  |
| IR-015 | IR Diff           | IR 结构差异分析        | P2  |

建议重点建设 Agent Semantic IR。

其目标不是替代传统 IR，而是统一描述：

```
Symbol
  ├── Type
  ├── Declaration
  ├── Definition
  ├── References
  ├── Callers
  ├── Callees
  ├── Control Dependencies
  ├── Data Dependencies
  ├── Read / Write
  ├── Effects
  ├── Contracts
  └── Source Location
```

后续的语义查询、Agent Context、影响分析以及修改验证，都可以建立在这个统一模型之上。

## **05. Backend & Optimizer（代码生成与优化）**

这部分保证它是一套真正完整的编译器，而不是只做代码分析的工具。

| 功能 ID   | 功能名称                  | 功能描述            | 优先级 |
| ------- | --------------------- | --------------- | --- |
| BCK-001 | IR Lowering           | 高层 IR 到低层 IR 转换 | P0  |
| BCK-002 | Target Architecture   | 目标架构管理          | P0  |
| BCK-003 | Code Generation       | 机器码或目标代码生成      | P0  |
| BCK-004 | Object File           | 目标文件生成          | P0  |
| BCK-005 | Linker Integration    | 链接器集成           | P0  |
| BCK-006 | Debug Information     | 调试信息生成          | P1  |
| BCK-007 | Optimization Pass     | 编译优化 Pass 管理    | P1  |
| BCK-008 | Constant Folding      | 常量折叠            | P1  |
| BCK-009 | Dead Code Elimination | 死代码消除           | P1  |
| BCK-010 | Function Inlining     | 函数内联            | P2  |
| BCK-011 | Register Allocation   | 寄存器分配           | P2  |
| BCK-012 | Optimization Report   | 优化过程报告          | P1  |
| BCK-013 | Cross Compilation     | 跨平台编译           | P2  |
| BCK-014 | Reproducible Output   | 可复现编译产物         | P1  |

建议将后端与前端解耦，形成统一 Backend Interface。

例如，第一版可以选择复用成熟后端实现机器码生成，待编译器前端和语义引擎稳定后，再决定是否自研优化后端。

## **06. Semantic Engine（语义分析引擎）**

这是区别传统编译器的重要模块。

传统编译器会在类型检查、符号解析等阶段计算大量语义信息，但这些信息不一定会以长期可查询的方式对外提供。

新编译器应该把它们设计成独立的语义服务。

| 功能 ID   | 功能名称                   | 功能描述       | 优先级 |
| ------- | ---------------------- | ---------- | --- |
| SEM-001 | Symbol Query           | 符号查询       | P0  |
| SEM-002 | Definition Lookup      | 定义查询       | P0  |
| SEM-003 | Reference Lookup       | 引用查询       | P0  |
| SEM-004 | Type Query             | 类型查询       | P0  |
| SEM-005 | Type Inference Trace   | 类型推导过程查询   | P1  |
| SEM-006 | Module Graph           | 模块关系图      | P1  |
| SEM-007 | Dependency Graph       | 依赖关系图      | P1  |
| SEM-008 | Call Graph Query       | 函数调用关系查询   | P1  |
| SEM-009 | Caller / Callee Query  | 调用方和被调用方查询 | P1  |
| SEM-010 | Scope Query            | 作用域查询      | P1  |
| SEM-011 | Interface Query        | 接口和实现查询    | P1  |
| SEM-012 | Dead Code Analysis     | 死代码分析      | P1  |
| SEM-013 | Unused Symbol Analysis | 未使用符号分析    | P1  |
| SEM-014 | Semantic Diff          | 修改前后语义差异   | P1  |
| SEM-015 | Cross Module Analysis  | 跨模块分析      | P2  |

语义查询应该支持不同粒度：

- Project：项目级。
- Module：模块级。
- Symbol：符号级。
- Function：函数级。
- Expression：表达式级。
- Source Range：代码范围级。

## **07. Data Flow Engine（数据流分析引擎）**

我建议将它独立为一级产品模块，而不是藏在 Semantic Engine 里面。

这也是产品长期形成技术壁垒的重点。

| 功能 ID   | 功能名称                     | 功能描述            | 优先级 |
| ------- | ------------------------ | --------------- | --- |
| DFE-001 | CFG Construction         | 控制流图构建          | P1  |
| DFE-002 | SSA Construction         | SSA 构建          | P1  |
| DFE-003 | Definition-Use Chain     | 定义和使用关系         | P1  |
| DFE-004 | Reaching Definitions     | 到达定义分析          | P1  |
| DFE-005 | Live Variable Analysis   | 活跃变量分析          | P1  |
| DFE-006 | Constant Propagation     | 常量传播            | P1  |
| DFE-007 | Data Dependency          | 数据依赖分析          | P1  |
| DFE-008 | Field Lineage            | 字段级数据血缘         | P1  |
| DFE-009 | Taint Analysis           | 污点分析            | P1  |
| DFE-010 | Interprocedural Analysis | 跨函数数据流分析        | P1  |
| DFE-011 | Cross Module Data Flow   | 跨模块数据流分析        | P1  |
| DFE-012 | Path Sensitive Analysis  | 路径敏感分析          | P2  |
| DFE-013 | Alias Analysis           | 别名分析            | P2  |
| DFE-014 | Memory Data Flow         | 内存数据流分析         | P2  |
| DFE-015 | Data Flow Query          | 面向 Agent 的数据流查询 | P1  |
| DFE-016 | Data Flow Visualization  | 数据流可视化          | P1  |
| DFE-017 | Incremental Data Flow    | 增量数据流更新         | P2  |

典型查询示例：

```
query:
  Where does User.email come from?

result:
  HTTP Request
    → Controller.email
    → UserDTO.email
    → User.email
    → Database.users.email
```

还应当支持反向查询：

```
Who can modify Database.users.email?
```

这类能力对于 Agent 修改代码、排查问题和执行安全分析都有很高的价值。

## **08. Incremental Engine（增量编译引擎）**

Agent 通常会多次连续修改代码，因此必须把增量处理作为底层基础设施设计。

| 功能 ID   | 功能名称                          | 功能描述     | 优先级 |
| ------- | ----------------------------- | -------- | --- |
| INC-001 | File Change Detection         | 文件变化检测   | P0  |
| INC-002 | Incremental Parsing           | 增量解析     | P1  |
| INC-003 | Incremental Type Checking     | 增量类型检查   | P1  |
| INC-004 | Incremental Semantic Analysis | 增量语义分析   | P1  |
| INC-005 | Incremental IR                | 增量 IR 更新 | P1  |
| INC-006 | Dependency Invalidation       | 依赖缓存失效   | P1  |
| INC-007 | Dependency Rebuild            | 受影响依赖重建  | P1  |
| INC-008 | Query Cache                   | 查询缓存     | P1  |
| INC-009 | Compile Cache                 | 编译缓存     | P0  |
| INC-010 | Snapshot Management           | 代码快照管理   | P1  |
| INC-011 | ChangeSet                     | 变更集合管理   | P1  |
| INC-012 | Incremental Diff              | 增量变更对比   | P1  |
| INC-013 | Cancellation                  | 增量任务取消   | P1  |
| INC-014 | Watch Mode                    | 文件监听模式   | P1  |

这一模块的关键不是简单地做到文件变化后重新编译，而是建立：

```
File Change
    ↓
Dependency Invalidation
    ↓
Affected Nodes
    ↓
Incremental Recalculation
    ↓
Updated Semantic Graph
    ↓
Updated Diagnostics
```

## **09. Diagnostics & Repair（诊断与修复）**

为 Agent 提供明确的错误定位、根因分析和修复依据。

| 功能 ID   | 功能名称                   | 功能描述      | 优先级 |
| ------- | ---------------------- | --------- | --- |
| DGR-001 | Structured Diagnostics | 结构化诊断     | P0  |
| DGR-002 | Error Classification   | 错误分类      | P0  |
| DGR-003 | Source Location        | 精确错误位置    | P0  |
| DGR-004 | Related Diagnostics    | 相关错误关联    | P1  |
| DGR-005 | Root Cause Analysis    | 根因分析      | P1  |
| DGR-006 | Diagnostic History     | 错误历史      | P1  |
| DGR-007 | Diagnostic Diff        | 错误变化对比    | P1  |
| DGR-008 | Fix Suggestions        | 修复建议      | P1  |
| DGR-009 | AST Fix                | AST 级修复操作 | P1  |
| DGR-010 | Text Edit Plan         | 文本修改计划    | P0  |
| DGR-011 | Repair Plan            | 结构化修复计划   | P1  |
| DGR-012 | Preconditions Check    | 修复前置条件验证  | P1  |
| DGR-013 | Conflict Detection     | 修复冲突检测    | P1  |
| DGR-014 | Repair Validation      | 修复结果验证    | P1  |
| DGR-015 | Safe Auto Fix          | 安全自动修复    | P2  |

需要将修复方案与真正的代码写操作分开。

编译器负责生成修复计划和校验依据，是否执行由 Agent Harness 的权限策略决定。

## **10. Agent Context Engine（Agent 上下文引擎）**

这是编译器与传统代码分析产品之间的另一个重要差别。

Agent 的上下文窗口有限，不能每次读取整个项目，因此编译器应该能够提供按任务组织的语义上下文。

| 功能 ID   | 功能名称                  | 功能描述       | 优先级 |
| ------- | --------------------- | ---------- | --- |
| ACT-001 | Project Context       | 项目级上下文     | P0  |
| ACT-002 | Module Context        | 模块上下文      | P0  |
| ACT-003 | Symbol Context        | 符号上下文      | P0  |
| ACT-004 | Function Context      | 函数上下文      | P0  |
| ACT-005 | Dependency Context    | 依赖上下文      | P1  |
| ACT-006 | Call Chain Context    | 调用链上下文     | P1  |
| ACT-007 | Data Flow Context     | 数据流上下文     | P1  |
| ACT-008 | Type Context          | 类型上下文      | P1  |
| ACT-009 | Change Context        | 变更上下文      | P1  |
| ACT-010 | Impact Context        | 修改影响上下文    | P1  |
| ACT-011 | Context Ranking       | 相关性排序      | P1  |
| ACT-012 | Token Budget          | Token 预算管理 | P1  |
| ACT-013 | Context Compression   | 上下文压缩      | P2  |
| ACT-014 | Context Diff          | 上下文增量更新    | P1  |
| ACT-015 | Evidence Reference    | 上下文来源定位    | P1  |
| ACT-016 | Task-oriented Context | 按任务提供上下文   | P2  |

例如：

```
Task:
  Refactor UserService

Context Budget:
  5000 Tokens

Compiler Output:
  1. UserService definition
  2. Public API
  3. Direct dependencies
  4. Callers and callees
  5. Relevant data flows
  6. Related type constraints
  7. Existing contracts
  8. Affected test cases
```

重要的是，上下文输出要能追溯到具体源码和语义节点，不能只返回 LLM 自己推断的摘要。

## **11. Verification Engine（验证与测试引擎）**

我认为这是 Agent-Native Compiler 最值得投入的模块之一。

编译成功只能证明某个编译阶段通过了，不能证明 Agent 的修改正确。

| 功能 ID   | 功能名称                      | 功能描述     | 优先级 |
| ------- | ------------------------- | -------- | --- |
| VER-001 | Syntax Verification       | 语法验证     | P0  |
| VER-002 | Type Verification         | 类型验证     | P0  |
| VER-003 | Module Verification       | 模块验证     | P0  |
| VER-004 | Full Build Verification   | 全量编译验证   | P0  |
| VER-005 | Static Analysis           | 静态分析     | P1  |
| VER-006 | Contract Verification     | 契约验证     | P2  |
| VER-007 | Effect Verification       | 副作用验证    | P2  |
| VER-008 | Dependency Verification   | 依赖验证     | P1  |
| VER-009 | Test Selection            | 受影响测试选择  | P1  |
| VER-010 | Test Execution            | 测试执行     | P1  |
| VER-011 | Regression Analysis       | 回归分析     | P1  |
| VER-012 | Coverage Analysis         | 覆盖率分析    | P1  |
| VER-013 | Verification Evidence     | 验证证据生成   | P1  |
| VER-014 | Before / After Comparison | 修改前后结果比较 | P1  |
| VER-015 | Verification Report       | 验证报告     | P1  |
| VER-016 | Verification Policy       | 验收策略管理   | P2  |

特别建议设计一个 Verification Evidence 数据结构：

```
{
  "snapshot_id": "snapshot_002",
  "checks": [
    {
      "name": "type_check",
      "status": "passed"
    },
    {
      "name": "unit_test",
      "status": "passed",
      "passed": 125,
      "failed": 0
    },
    {
      "name": "contract_check",
      "status": "not_run"
    }
  ],
  "overall_status": "partially_verified"
}
```

注意：未运行的验证不能当作通过，部分验证成功也不能直接标记成完全成功。

## **12. Security & Effects（安全与副作用系统）**

编译器不仅要关注程序是否正确，还要关注程序允许做什么。

| 功能 ID   | 功能名称                       | 功能描述     | 优先级 |
| ------- | -------------------------- | -------- | --- |
| SEC-001 | Capability Model           | 能力权限模型   | P1  |
| SEC-002 | Effect Declaration         | 函数副作用声明  | P2  |
| SEC-003 | Effect Analysis            | 副作用分析    | P2  |
| SEC-004 | Permission Verification    | 权限约束验证   | P1  |
| SEC-005 | Taint Analysis             | 敏感数据传播分析 | P1  |
| SEC-006 | Unsafe Operation Detection | 危险操作检测   | P1  |
| SEC-007 | Compile Sandbox            | 编译过程隔离   | P1  |
| SEC-008 | Build Sandbox              | 构建过程隔离   | P1  |
| SEC-009 | Runtime Sandbox            | 程序运行隔离   | P2  |
| SEC-010 | Network Policy             | 网络权限策略   | P1  |
| SEC-011 | Filesystem Policy          | 文件系统权限策略 | P1  |
| SEC-012 | Process Execution Policy   | 进程执行策略   | P1  |
| SEC-013 | Secret Detection           | 敏感信息检测   | P1  |
| SEC-014 | Supply Chain Verification  | 依赖供应链验证  | P2  |
| SEC-015 | Security Audit Log         | 安全审计日志   | P1  |

这里必须区分编译器静态检查和真正的执行隔离。

例如，编译器可以检测某个函数具有网络访问能力，但只有运行时 Sandbox 和操作系统权限控制，才能真正限制网络访问。

## **13. Build & Package（构建与包管理）**

| 功能 ID   | 功能名称                   | 功能描述       | 优先级 |
| ------- | ---------------------- | ---------- | --- |
| BLD-001 | Project Configuration  | 项目配置       | P0  |
| BLD-002 | Build Configuration    | 构建配置       | P0  |
| BLD-003 | Dependency Management  | 依赖管理       | P0  |
| BLD-004 | Package Registry       | 包仓库        | P2  |
| BLD-005 | Lockfile               | 依赖锁定文件     | P0  |
| BLD-006 | Build Graph            | 构建依赖图      | P1  |
| BLD-007 | Parallel Build         | 并行构建       | P1  |
| BLD-008 | Build Cache            | 构建缓存       | P0  |
| BLD-009 | Remote Cache           | 远程缓存       | P2  |
| BLD-010 | Build Profiles         | 开发、测试、发布配置 | P0  |
| BLD-011 | Cross Platform Build   | 跨平台构建      | P2  |
| BLD-012 | Reproducible Build     | 可复现构建      | P1  |
| BLD-013 | Artifact Management    | 构建产物管理     | P1  |
| BLD-014 | Build Provenance       | 构建来源追踪     | P1  |
| BLD-015 | Build Script Isolation | 构建脚本隔离     | P1  |

## **14. Runtime & Debugger（运行时与调试系统）**

| 功能 ID   | 功能名称                  | 功能描述    | 优先级 |
| ------- | --------------------- | ------- | --- |
| RUN-001 | Runtime Library       | 基础运行时库  | P0  |
| RUN-002 | Memory Management     | 内存管理机制  | P0  |
| RUN-003 | Exception Handling    | 异常处理机制  | P0  |
| RUN-004 | Threading             | 线程支持    | P1  |
| RUN-005 | Async Runtime         | 异步执行支持  | P2  |
| RUN-006 | Debug Information     | 调试信息    | P1  |
| RUN-007 | Breakpoint            | 断点调试    | P1  |
| RUN-008 | Variable Inspection   | 变量检查    | P1  |
| RUN-009 | Stack Trace           | 堆栈追踪    | P1  |
| RUN-010 | Runtime Trace         | 运行时执行追踪 | P1  |
| RUN-011 | Memory Profiling      | 内存分析    | P2  |
| RUN-012 | Performance Profiling | 性能分析    | P2  |

## **15. Observability & Governance（可观测性与治理）**

| 功能 ID   | 功能名称                  | 功能描述         | 优先级 |
| ------- | --------------------- | ------------ | --- |
| OBS-001 | Compile Trace         | 编译过程追踪       | P0  |
| OBS-002 | Task Trace            | Agent 任务追踪   | P1  |
| OBS-003 | Diagnostic History    | 诊断历史         | P1  |
| OBS-004 | Semantic Change Log   | 语义变更日志       | P1  |
| OBS-005 | Performance Metrics   | 性能指标         | P0  |
| OBS-006 | Resource Metrics      | CPU、内存等资源指标  | P0  |
| OBS-007 | Provenance Tracking   | 产物来源追踪       | P1  |
| OBS-008 | Audit Log             | 操作审计         | P1  |
| OBS-009 | Compiler Event Log    | 编译事件日志       | P1  |
| OBS-010 | Agent Usage Analytics | Agent 能力使用分析 | P2  |
| OBS-011 | Explainability Report | 编译分析过程解释报告   | P2  |
| OBS-012 | Failure Reproduction  | 失败现场复现       | P1  |

# **四、版本规划：不要一次性实现全部功能**

上面的功能列表是完整产品蓝图，不是第一版开发任务清单。

我建议采用 5 个阶段逐步推进。

## **产品路线图**

1. **V0.1 — Compiler Foundation**

   基础版本

   建立完整的最小编译链。
   - 语言规范、Lexer、Parser、AST
   - 类型检查、符号解析
   - HIR、基础 IR
   - 代码生成、链接
   - CLI、JSON Diagnostics
   - 项目构建和依赖管理

   **交付结果：可以编译并运行真实程序。**
2. **V0.2 — Agent Integration**

   建立 Agent 原生交互接口。
   - MCP Server
   - JSON-RPC
   - Agent SDK
   - Capability Discovery
   - Semantic Query API
   - Project / Module / Symbol Context
   - 稳定的 Source Mapping 和 Snapshot

   **交付结果：Agent 可以理解项目并调用编译器。**
3. **V0.3 — Semantic Intelligence**

   建立程序语义分析能力。
   - CFG、SSA
   - Call Graph
   - Data Flow Engine
   - Dependency Graph
   - Impact Analysis
   - Field Lineage
   - Taint Analysis
   - Incremental Analysis

   **交付结果：Agent 可以理解代码之间的结构、调用和数据关系。**
4. **V0.4 — Autonomous Verification**

   建立 Agent 修改代码后的验证闭环。
   - Structured Repair Plan
   - AST Fix
   - Diagnostic Diff
   - Incremental Compile
   - Test Selection
   - Contract Verification
   - Verification Evidence
   - Build Provenance

   **交付结果：Agent 能够基于编译器反馈修复和验证代码。**
5. **V1.0 — Secure Agent Compiler**

   建立安全和多 Agent 协作机制。
   - Effect System
   - Capability System
   - Compile / Build Sandbox
   - Runtime Sandbox
   - Multi-Agent Workspace
   - Parallel Compilation
   - Resource Governance
   - Reproducible Build

   **交付结果：成为可供自主软件工程 Agent 使用的可信编译基础设施。**

# **五、必须定义的产品验收指标**

不能只按照功能数量验收。编译器真正的竞争力还要看编译正确性、分析精度和 Agent 使用效率。

建议设置以下指标：

| 指标类别     | 核心指标                     | 验收要求          |
| -------- | ------------------------ | ------------- |
| 编译正确性    | 编译结果正确性                  | 通过语言规范及差分测试   |
| 兼容性      | 语言特性覆盖率                  | 按语言规范逐项验收     |
| 编译性能     | 冷启动编译耗时                  | 建立基准并持续优化     |
| 增量性能     | 修改后重新分析耗时                | 相对全量分析有明确性能优势 |
| 语义质量     | 符号解析准确率                  | 与测试基准结果对比     |
| 数据流质量    | 数据流分析准确率                 | 精确率、召回率分别衡量   |
| 诊断质量     | 错误定位准确率                  | 能定位到真实错误位置    |
| Agent 集成 | 工具调用成功率                  | 对协议测试集进行验证    |
| 上下文质量    | Context Token Efficiency | 相同预算下提高有效信息密度 |
| 验证质量     | 结果可追溯率                   | 验证结果关联具体代码快照  |
| 安全性      | 权限违规测试                   | 未授权操作必须被拒绝    |
| 稳定性      | 增量与全量结果一致性               | 相同输入下分析结果一致   |

其中有一个指标值得特别关注：

**Incremental Analysis Correctness。**

增量分析不仅要快，还必须与对应代码快照的全量分析结果一致。不能因为使用了缓存，就让 Agent 得到过期的类型、调用关系或数据流。

# **六、第一版不建议做的功能**

如果真的从零开发，我不建议第一版就实现所有高级能力。

| 功能                    | 建议       | 原因                  |
| --------------------- | -------- | ------------------- |
| 多语言编译                 | 暂缓       | 前端和语义差异很大           |
| 自研完整机器码后端             | 暂缓       | 投入大，容易分散精力          |
| 完整 SMT 证明系统           | 暂缓       | 研发成本和复杂度高           |
| 完整 Effect Type System | 分阶段      | 先实现副作用分析，再扩展语言类型系统  |
| 自主代码修改                | 不放在编译器核心 | 应由 Harness 管理写权限    |
| 内置 LLM 推理引擎           | 不需要      | 编译器负责确定性程序分析        |
| 完整 IDE                | 不需要      | 通过 LSP 和 SDK 对接 IDE |

特别是最后两项：

**编译器不应该自己变成 Agent，也不应该试图替代 IDE。**

编译器应该提供高可信度的程序语义、编译能力和验证能力，Agent 负责推理和任务执行。

# **七、建议重点关注的技术架构边界**

从工程实现角度，我建议采用以下边界：

| 层次                  | 核心职责                | 是否依赖 LLM |
| ------------------- | ------------------- | -------- |
| Compiler Core       | 解析、类型检查、IR、代码生成     | 否        |
| Semantic Engine     | 符号、类型、调用图、数据流       | 否        |
| Incremental Engine  | 缓存、依赖失效、增量计算        | 否        |
| Context Engine      | 上下文组织和 Token Budget | 否        |
| Diagnostic Engine   | 错误诊断和修复候选           | 否        |
| Verification Engine | 编译、静态分析、测试、证据       | 否        |
| Agent Protocol      | MCP、SDK、JSON-RPC    | 否        |
| Agent Harness       | 任务规划、代码修改和决策        | 可以       |

在实现上，可以考虑：

- **Rust**：编译器内核、语义分析、增量引擎、协议服务。
- **LLVM / Cranelift**：前期复用成熟代码生成后端，根据语言和目标平台选择。
- **自研 IR**：HIR、MIR、Agent Semantic IR。
- **本地语义索引**：存储符号、依赖和分析结果，区分持久化索引与内存中的权威编译状态。
- **MCP / JSON-RPC**：向 Agent 提供统一能力接口。

考虑到你此前希望采用 Rust 和本地优先的基础设施路线，我建议优先把 Rust Compiler Core、Semantic IR 和 Data Flow Engine 作为三个核心技术资产。

# **八、最终建议：产品最重要的竞争力是什么？**

我认为这个产品真正值得建立壁垒的，不是 Lexer、Parser、代码生成这些传统编译器功能。

而是下面五个能力：

## **五大核心竞争力**

**1. Semantic Intelligence**

理解程序结构、类型、依赖和业务数据关系。

**2. Data Flow Intelligence**

准确追踪变量、字段、状态和数据传播路径。

**3. Incremental Intelligence**

快速感知变化，仅计算真正受到影响的部分。

**4. Verification Intelligence**

对代码变更进行验证，提供可复现的结果和证据。

**5. Agent-Native Interface**

让任意 Agent Harness 都能发现、调用和组合编译器能力。

我的核心建议是：**按照完整编译器来设计产品，按照 Agent 基础设施来设计差异化能力。**

下一步最值得做的是把这 15 个一级模块进一步拆成正式的《Agent-Native Compiler 产品 PRD》，为每个功能定义用户场景、输入输出、业务规则、交互协议、技术模块、依赖关系和验收标准，再进入详细架构设计。