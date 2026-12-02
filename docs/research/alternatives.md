<!-- SuperProject template v0.1.0 -->
# G1 替代方案证据矩阵

外部文档查阅日期为 2026-12-01。候选关系来自任务重叠和可比性，采用情况见[证据缺项](./unknowns.md)。

| ID | 候选 | 文档事实与来源 | 比较用途 |
|---|---|---|---|
| A1 | TinyCC | 支持 `tcc -run` 直接编译并运行 C 程序，提供 `libtcc` 接口。[TinyCC 手册](https://bellard.org/tcc/tcc-doc.html) | 编译器基线，比较 C0 小程序从源码到运行的本地路径；语言语义比较限于兼容样本。 |
| A2 | Go 工具链 | `go run` 编译运行 Go 程序，`go test` 测试包。[Go 命令文档](https://pkg.go.dev/cmd/go) | 编译器基线，比较 Go0 小程序的运行与测试入口，并作为计划内兼容样本的参考。 |
| A3 | TinyGo | 项目文档列出微控制器、WebAssembly 和命令行工具等目标场景。[TinyGo 项目文档](https://github.com/tinygo-org/tinygo) | 相邻方案，比较面向小型场景的 Go 工具链和目标选择。 |
| A4 | rustc JSON 诊断 | rustc 发布机器可读诊断，可包含范围、替换文本和建议适用性。[rustc JSON 文档](https://doc.rust-lang.org/rustc/json.html) | 设计参照，比较 Harness 消费诊断字段的方式。 |
| A5 | 人工阅读诊断、脚本编排全量运行或暂不处理 | 实际采用方式、频次和成本为 UNKNOWN，来源为轮 2 访谈。 | 访谈候选，记录现行过程和耗时后建立对照。 |

G1.5 可依据现有设计展开定位和实验计划。候选方案的实际采用、迁移成本、市场窗口和比较性能仍待验证。
