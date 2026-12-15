# CLI 快速入门

UTinyCompiler 将 C0 和 Go0 源码编译为 `.utir`，并用内置的 `utiny-vm32-v1` 虚拟机执行产物。以下命令从仓库根目录运行，需要 Rust 1.85 或更新版本。示例将产物和缓存写入 `target/quickstart`。

```bash
cargo build --locked --workspace
mkdir -p target/quickstart
```

## 编译并运行 C0

[程序](./examples/c0/main.c0)的 `main` 返回整数 `6`。[项目清单](./examples/c0/project.json)选择 `c0-safe/0.1`。

```bash
target/debug/utiny --cache-dir target/quickstart/cache check --manifest docs/examples/c0/project.json
target/debug/utiny --cache-dir target/quickstart/cache build --manifest docs/examples/c0/project.json --out target/quickstart/c0.utir
target/debug/utiny run --artifact target/quickstart/c0.utir
```

`run` 输出 `language_result: 6`，CLI 退出码为 `0`。

## 编译并运行 Go0

[程序](./examples/go0/main.go0)在 `main` 结束时正常退出。[项目清单](./examples/go0/project.json)选择 `go0/0.1`。

```bash
target/debug/utiny --cache-dir target/quickstart/cache check --manifest docs/examples/go0/project.json
target/debug/utiny --cache-dir target/quickstart/cache build --manifest docs/examples/go0/project.json --out target/quickstart/go0.utir
target/debug/utiny run --artifact target/quickstart/go0.utir
```

`run` 输出 `language_result: unit`，CLI 退出码为 `0`。两个项目的 `files` 列表均以各自清单所在目录为基准。可用类型、声明和控制结构见[C0 和 Go0 语法参考](./architecture/03a-syntax-reference.md)。

## 查看诊断

源码出错时，`check` 会以非零退出码结束，并在标准错误中显示诊断代码、源文件和可用的字节范围。`build` 成功时会输出快照 ID 和产物摘要，失败时不会发布本次产物。

Agent 可以请求可解析的检查结果。JSON 包含状态、快照和结构化诊断。

```bash
target/debug/utiny --format json --cache-dir target/quickstart/cache check --manifest docs/examples/c0/project.json
```

## 容器内一键复现全部门禁（离线）

不想配本机工具链（Rust 1.85 / clang / wasm-ld / cargo-llvm-cov）时，用固定镜像在容器里跑与 CI 完全一致的门禁链（构建、全量测试、fmt、clippy、行覆盖率 ≥80%、self-check）。首次构建镜像后即可离线复用；`lcov.info` 保留在宿主仓库根目录。

```bash
bash scripts/verify-in-container.sh
```

需要 podman（或 docker）。工具链细节见 `Dockerfile.verify`；门禁链定义见 `scripts/verify-container.sh`（`verify-in-container.sh` 为其契约入口薄包装）。
