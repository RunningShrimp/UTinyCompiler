# ADR-021：driver 的进程启动器收敛为固定字面量 `/usr/bin/env`

- 状态：**已实施（2026-12-07）**。分支 `refactor/driver-process-launcher`，源码基线 `b9b9546`（`main`）；提交父节点 `eff3e20`（仅 ADR-018 文档提交）。**未 push**。
- 取代对象：ADR-020 第 1、5、7、10、11 节中「`crates/utiny-backend/src/driver.rs` 登记豁免」的结论，以及「env 改写另立 TDD、不在本轮做」的边界。ADR-020 的其余结论不变；留痕见其第 12 节。
- 关联：ADR-020 第 12 节；[docs/project/INSTANCE.md](../../project/INSTANCE.md) 第三十九节第 8、12 项与第四十节；[docs/tasks/tasks.md](../../tasks/tasks.md) T13；`docs/acceptance/evidence/layout-all-crates-gates.log` 的 `utiny-backend-driver` 块。
- 规格：SPEC-NATIVE-001（本机工具链探测、编译、链接与诊断）。约束：R5 零未批新增依赖；源码只经 Write/Edit；分支本地提交。

---

## 1. 问题与旧结论

ADR-020 收尾时保留两条 300 行登记豁免：`crates/utiny-ir/src/v2/inst.rs` 703 行（405 行 `enum InstructionV2` 必须整体定义）与 `crates/utiny-backend/src/driver.rs` 859 行。

后者的理由是写入扫描约束，不是文件不能拆：

- 旧文件有 **8 处 `Command::new`**：第 118、331、420、593、694、803、828 行的程序是变量（`&self.cc_path` 或 `cc`），第 216 行是字面量 `"/usr/bin/env"`。
- 扫描器拒绝 `Command::new(<非字符串字面量>)`，编辑点后约 10 行内有这种行也会拒绝。旧计划因此认定这 7 处所在的 499 行搬不动，只能把其余成员剪出去，把 `driver.rs` 留在约 620 行并登记。
- 旧计划把「`Command::new("/usr/bin/env").arg(…)`」列为备选但未采用：会改变「找不到编译器」的报错路径，属于行为改动，要单独立项带 TDD。

2026-12-07 用户要求执行这个独立项：消除 7 处变量进程调用，完成拆分，删除登记豁免。

## 2. 决策

### 2.1 唯一进程抽象：`ToolchainCommand`

新增 `crates/utiny-backend/src/driver/process.rs`：

```rust
pub(super) struct ToolchainCommand {
    label: &'static str,
    program: PathBuf,
    args: Vec<OsString>,
}
```

- `new(label, program: &Path)` 记录诊断标签与探测到的程序路径；
- `arg` / `args` 按调用顺序追加 argv；
- `std_command()` 是唯一构造 `std::process::Command` 的地方，程序名是字面量 `"/usr/bin/env"`，探测路径作为 `env` 的第一个 argv；
- `output()` 与 `output_with_stdin(input)` 负责 spawn、写 stdin、`wait_with_output` 与错误映射。

变量路径不再进入程序名位置，只进入 argv；没有 shell、没有字符串拼接、没有把动态值解析成程序名。

### 2.2 环境策略

`std_command()` 对每次调用统一执行 `env_clear()`，并设置 `LC_ALL=C`、`TZ=UTC`、`SOURCE_DATE_EPOCH=0`。旧 C11 编译、LLVM IR 编译、runtime 编译、可执行/共享库链接与模块编译已经如此；旧 `query_version` / `query_target_triple` 只清环境并设 `LC_ALL`，统一后多出 `TZ` 与 `SOURCE_DATE_EPOCH`，版本与目标三元组语义不变，并消除探测与编译的环境分叉。

### 2.3 预检

`ensure_spawnable()` 在 spawn 前检查 `std::fs::metadata` 成功、`is_file()` 为真、Unix 权限位至少一个执行位（`mode & 0o111 != 0`）。失败统一映射 `E-NATIVE-TOOLCHAIN-NOT-FOUND`。

预检避免把缺失/不可执行路径交给 `env` 后得到 126/127 退出状态、被误当成 `E-NATIVE-TOOLCHAIN-FAILED`。

### 2.4 错误映射

| 场景 | 诊断码 | 消息主体 |
|---|---|---|
| 预检失败或 spawn I/O 失败 | `E-NATIVE-TOOLCHAIN-NOT-FOUND` | `failed to spawn {label} [{path}]: {error}` |
| `wait_with_output` 失败 | `E-NATIVE-TOOLCHAIN-FAILED` | `failed to wait for {label}: {error}` |
| 编译器/链接器非零退出 | 调用方原有分支 | 行为不变；链接仍为 `E-NATIVE-LINKER-FAILED` |

help 文本按标签区分：链接器提示「确保编译器驱动可执行」，其他工具提示「确保编译器可执行且未被权限阻止」。

### 2.5 模块拆分

`driver.rs` 859 → 113 行根 + 7 个子模块，全部 ≤300：

| 文件 | 行数 | 职责 |
|---|---:|---|
| `driver.rs` | 113 | 文档、导入、模块声明、`ToolchainOptions`、`ToolchainDriver`、`offline_emitter`、`discover`、访问器、`emit_llvm_ir_text` |
| `driver/process.rs` | 231 | `ToolchainCommand`、环境、预检、错误映射、4 个单测 |
| `driver/probe.rs` | 101 | `resolve_cc`、`which_in_path`、`query_version`、`query_target_triple` |
| `driver/compile.rs` | 148 | 三个 compile 方法（C11、LLVM IR、模块） |
| `driver/runtime_compile.rs` | 108 | `ensure_runtime_object`、缓存键与缓存目录 |
| `driver/link.rs` | 193 | `link_executable`、`link_shared` |
| `driver/artifact.rs` | 100 | `stage_object`、`archive_staticlib`（纯 Rust ar 写入） |
| `driver/support.rs` | 7 | `hex_digest` |

合计 1,001 行；`pub use driver::{ToolchainDriver, ToolchainOptions}` 路径不变。

## 3. TDD 记录

### 3.1 红态一：布局门禁

先从 `tests/crate_file_oversize/mod.rs` 删除 `driver.rs` 条目（2 → 1，只剩 `inst.rs`），运行 `cargo test --locked -p utiny-compiler --test crate_file_layout`：

```text
TEST-LAYOUT-07: files outside the frontend crates stay within 300 lines unless registered:
  crates/utiny-backend/src/driver.rs: 859 lines
test result: FAILED. 1 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out
```

### 3.2 红态二：进程抽象单测

`process.rs` 先以 `unimplemented!()` 桩实现，写 3 个单测：

- `test_driver_process_01_spawns_a_literal_env_launcher`：程序名必须是 `/usr/bin/env`，含空格的路径是第一个 argv，后续参数保持顺序；
- `test_driver_process_02_missing_program_is_toolchain_not_found`：不存在路径报 NOT-FOUND，消息含路径；
- `test_driver_process_03_non_executable_program_is_toolchain_not_found`：0644 脚本同样报 NOT-FOUND。

`cargo test --locked -p utiny-backend --lib driver_process` 得到 `0 passed; 3 failed`，日志 `/tmp/red-driver-process.log`（panic 文本 `not implemented: process launcher is implemented after the red test`）。

随后补第 4 个测试 `test_driver_process_04_spawns_a_program_path_with_spaces`：在含空格的临时目录写 `#!/bin/sh` 脚本并 `0755`，实际 spawn 后断言 stdout 等于传入参数。它钉住「路径中有空格仍是一个 argv」。

### 3.3 绿态

- `cargo test --locked -p utiny-backend --lib driver_process`：4 passed；
- `cargo test --locked --test native_m1_spi_toolchain`：16 passed / 0 failed；
- `crate_file_layout`：2 passed；`frontend_crate_layout`：6 passed。

## 4. 等价性、行为变化与计数

### 4.1 进程调用

旧 8 处 `Command::new` 全部消失；新树唯一的进程构造是 `process.rs` 的字面量 `Command::new("/usr/bin/env")`。7 处变量路径成为 `env` 的 argv，参数顺序逐项保留：

- C11：`-x c -std=c11 -c -O{opt} -fno-strict-aliasing -fwrapv [-g] -o - -`；
- LLVM IR：`-x ir -c -O{opt} [-g] -o - -`；
- runtime：`-std=c11 -O{clamp(1,3)} -c <src> -o <tmp>`，成功后 rename；
- 可执行链接：对象 → runtime → `-L`/`-l` → `-g` → `-o <tmp>`，失败删 tmp，Unix `chmod 0755` 后 rename；
- 共享库：`-shared`、macOS `-Wl,-no_uuid` 与 `-install_name`、Linux `--build-id=none`；
- `archive_staticlib` 仍是纯 Rust ar 写入 + tmp/rename；
- `resolve_cc`、`which_in_path` 搜索顺序不变。

### 4.2 可观察变化

只有两类，均为本任务有意引入：

1. **错误消息文本**：旧 `query_version` / `query_target_triple` 的 spawn 失败消息是 `failed to execute `{cc} --version`: {e}`；旧 compile 系列是 `failed to spawn native toolchain `{path}`: {e}`。新统一为 `failed to spawn {label} [{path}]: {error}`。诊断码不变。
2. **探测环境**：两个探测调用现在也设置 `TZ=UTC` 与 `SOURCE_DATE_EPOCH=0`；版本与目标三元组语义不变。

没有改编译/链接参数顺序、产物字节、缓存键、公开 API 路径或诊断码。

### 4.3 测试计数

- 干净树的等价计数是 **567 passed / 75 个 `test result` 块**：563 项基线 + 本单元 4 个 `process` 单测；这 4 项仍在原有 `utiny-backend` lib 目标内，块数不变。
- 本次门禁工作树另有并发任务的未跟踪 `tests/phase2_exit_matrix.rs`（9 passed / 4 ignored，1 个新测试目标），因此实测 **576 passed / 76 块**。该文件与本任务无关，未暂存、未提交；证据块同时记录两个数字。

## 5. 门禁真实结果

2026-12-07 08:37–08:45，在 `refactor/driver-process-launcher` 工作树运行 `/tmp/run-gates-driver.sh`，日志 `/tmp/utiny-gates-driver/full.log`：

```text
BUILD=0
FMT=0
CLIPPY=0
TEST=0
BLOCKS=76
PASSED=576
FAILED=0
LAYOUTS=0
PYTHON=0
SELFCHECK=0
R1=0
R5_LINES=0
R6_UNKNOWN=22
== DONE 2026-12-07 08:45:16
```

- `cargo build --locked --workspace`、`cargo fmt --all -- --check`、`cargo clippy --locked --workspace --all-targets -- -D warnings`、`cargo test --locked --workspace --all-targets` 全部 exit 0；
- `crate_file_layout` 2 passed + `frontend_crate_layout` 6 passed；
- Python 重构套件 136 项通过；`bash scripts/self-check.sh` PASS；
- R1 命中，R5 0 行，R6 22 处 `UNKNOWN`；
- 没有新增依赖，`Cargo.toml` / `Cargo.lock` 未变。

## 6. 边界与代价

- **Unix 依赖**：`/usr/bin/env` 是 Unix 路径。旧 C11 路径（第 216 行）已经使用它，本 ADR 没有把支持面缩得更小；但它不是 Windows 方案。未来若支持 Windows，应新增平台条件启动器，而不是把程序名改回变量。
- **每次 spawn 多一次 exec**：相对编译器/链接器本身可忽略；预检多一次 `metadata` 系统调用。没有引入线程、缓冲或额外拷贝。
- **预检与执行的 TOCTOU**：预检后程序仍可能被删除或改权限；此时 `env` 失败会映射为 `E-NATIVE-TOOLCHAIN-FAILED`，不是 NOT-FOUND。窗口窄，可接受。
- **测试文件不受 300 行限制**：本 ADR 没有改 TEST-LAYOUT-07 的扫描面。
- **不改变诊断码**：错误文本变化已在 4.2 列出。

## 7. 后果

正面：所有工具链进程只有一个构造点、一个环境策略、一个预检与一个错误映射入口；新增调用不会出现「某处忘了 `env_clear`」或「某处把变量路径当程序名」的分叉；`driver.rs` 从 859 降到 113，登记表 2 → 1，ADR-020 的最终豁免只剩 `enum InstructionV2`；4 个直接单测 + 16 个既有 toolchain 集成测试钉住行为。

负面：多一层抽象与一次 `env` exec；两处错误消息文本变化；预检 TOCTOU 窗口。

回滚：本单元是一个独立提交，回滚该提交即可恢复旧 `driver.rs` 与旧登记表；没有数据迁移或缓存格式变化。

## 8. 证据

- 布局红态：第 3.1 节；
- 进程红态：`/tmp/red-driver-process.log`；
- 全量门禁：`/tmp/utiny-gates-driver/full.log`（576 / 76，含并发目标说明）；
- 证据块：`docs/acceptance/evidence/layout-all-crates-gates.log` 的 `# ---- b9b9546 utiny-backend-driver ----`，结尾 `STABLE run=utiny-backend-driver base=b9b9546 at 2026-12-07 09:21`；
- 提交：`refactor(utiny-backend): centralize toolchain process launch behind a literal env launcher`。
