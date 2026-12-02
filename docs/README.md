# UTinyCompiler

UTinyCompiler 是一款可独立使用的本地编译器。首版同时支持 C0（C 的受限子集）和 Go0（Go 的受限子集）。程序员通过 CLI 检查和编译源码，生成 `.utir` 产物，再由 `utiny-vm32-v1` 运行。编译错误和运行故障均可在终端定位。

AI Agent 可以通过同一编译器的机器可读输出和 Rust 库接口获取语言能力、项目约束、结构化诊断、语义查询、增量反馈与快照验证证据。外部 Agent Harness 根据这些结果决定如何修改源码和验证任务。

首版先验证两种语言的独立编译和执行正确性，再验证每种语言的一条 Harness 集成闭环。2026-12-02，两道门均在本地通过，发布环境待验证事项见 [P0 验收报告](./acceptance/p0.md)。

- [CLI 快速入门](./quickstart.md)

## Workspace

仓库使用 Cargo workspace 管理编译器。根 package `utiny-compiler` 提供兼容 facade 和集成测试，核心职责拆分为以下成员：

- `utiny-core`：项目输入、快照、源码和诊断
- `utiny-ir`：共享类型化 IR、`.utir` 产物和虚拟机
- `utiny-frontends`：C0 与 Go0 前端
- `utiny-driver`：统一 Driver、请求和响应协议
- `utiny-cli`：`utiny` 命令行入口

构建、测试和静态检查从仓库根目录使用 workspace 命令执行。

- [产品目标](./design/00-product-vision.md)和[首版需求](./design/01-product-requirements.md)
- [C0 和 Go0 语法参考](./design/03a-syntax-reference.md)
- [编译与执行规格](./specs/SPEC-IR-001.md)和[技术计划](./plan.md)
- [类型系统扩展范围与能力矩阵](./design/10-type-system-extension.md)
- [类型语义、浮点、数组与结构体设计](./design/11-type-semantics.md)
- [类型诊断与复验样例](./design/type-diagnostic-examples.md)
- [类型系统扩展评审材料](./reviews/type-system-extension-review.md)
- [产品独立方案](./reviews/type-system-extension-product.md)和[架构独立方案](./reviews/type-system-extension-architecture.md)
- [类型系统扩展验收表](./acceptance/type-system-extension.md)
