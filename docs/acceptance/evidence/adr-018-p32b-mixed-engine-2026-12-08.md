# ADR-018 P3.2b：混编模块编译引擎与 examples/abi-cpp-c

日期：2026-12-08
分支：refactor/driver-process-launcher
基线：HEAD 2b1c74c（P3.2a 已闭）
状态：实现+测试+示例+门禁已完成；文档与提交收尾中

## 为什么做

P3.2a 让工作区清单可以用 schema_version:2 表达逐模块 language_profile，但编译引擎仍是单前端：analyze.rs 的 ModularV2 分支只取入口 profile 的前端编译全部文件。于是混编工作区要么被静默按一个前端编译（C++ 模块被 C 前端拒绝，或反之），要么根本走不通。SPEC-ABI-001 的 BOUND-16 要求每个模块由自己的 language_profile 前端编译，且只有 ModularV2 模式能混编；P3.2 的三个混编工程（C++ + C、C + Go、Rust + C）因此全部阻塞。本阶段先落地引擎与 C++ + C 可运行示例。

## 勘察结论

- 12 个 profile 的 compilation_mode：c11/0.2 为 WholeProjectV2；c11/0.3、c23/0.4、cpp20/0.1、minilang/0.1 为 ModularV2 + PerFile/PerModule；go0、go1/0.1、go1/0.2、go1/0.3、go1.27/0.4、rust2024 全部 WholeProject（V1/V2）。
- 既有 compile_modular_v2_parallel 的 PerFile 分支遍历 ws.snapshot.files，如果直接把整工作区快照按 profile 复跑，每个前端都会看到所有文件（C 前端会拒绝 .cpp，C++ 前端会拒绝 .c）。因此必须按 modules[].files 过滤出子快照。
- modular 链接层 link_modules_v2_bag 不要求模块 profile 一致，ProgramIrV2::exports 由 symbol_map 过滤 is_hidden，因此引擎只需保证「按模块前端编译 + 合并模块集合」，链接与 ABI wrapper 继续复用 P3.1r/P3.1l 的既有路径。
- minilang 非 main 函数的 canonical name 是 module::fn，不满足 ABI-SYM-01 的 C 标识符文法，导出恒为 is_hidden，因此没有 C ABI 导出面；混编 C+minilang 链接会 Undefined symbols。这不是引擎缺陷，记录为边界。
- CLI 在 Session::new 之前解析清单，此前只注册 C/Go 内置 profile，所以 cpp20/0.1、minilang/0.1、rust2024/0.1 的工程会在命令入口就报 E-PROJECT-UNKNOWN-PROFILE。

## 实现

1. 新增 crates/utiny-driver/src/parallel/mixed.rs（194 行）：
   - is_mixed_workspace(ws, entry_profile)：任一模块 language_profile 非空且不等于入口 profile。
   - compile_mixed_modular_v2_parallel(...)：按解析 profile 分组（空 profile 继承入口），逐组 registry.get + 校验 compilation_mode()==ModularV2；未知 profile 报 E-PROJECT-UNKNOWN-PROFILE，非模块化报 E-ABI-MIXED-UNSUPPORTED（stage module_load、anchor mixed:{profile}、消息含 ABI-BOUND-16 与排序后的模块 id 列表）；每组用按 modules[].files 过滤的子快照调用 compile_modular_v2_parallel；合并 modules/diagnostics 后按 module_id 排序，保证 --jobs 确定性。
   - mixed_stdlib_archives(...)：入口与各模块 profile 的 stdlib 归档并集，按 (name, archive_digest) 去重。
2. crates/utiny-driver/src/parallel.rs 暴露 mixed 模块。
3. crates/utiny-driver/src/analyze.rs 的 ModularV2 分支按 is_mixed_workspace 分派到混编路径，stdlib_libs 同步改用并集。
4. crates/utiny-driver/src/diagnostics/abi.rs 新增 E-ABI-MIXED-UNSUPPORTED ExplainRule（project_config/module_load），维持 --explain 100% 覆盖。
5. crates/utiny-cli/src/main.rs 在解析清单前执行 utiny_driver::RegisteredFrontends::builtin()，修复 CLI 无法加载 cpp20/minilang/rust 工程清单的既有限制。
6. 新增 examples/abi-cpp-c：project.json（schema_version 2、abi utiny.abi.v1、入口 app c11/0.3、模块 plugin cpp20/0.1）、include/api.h、src/main.c（断言 cpp_twice(21)==42）、src/impl.cpp（匿名 namespace twice + extern "C" cpp_twice）、README.md（VM 与 native 命令）。
7. 新增 tests/abi_mixed_cpp_c.rs（274 行，4 项）：
   - 01 C 入口 + C++ extern "C" native 构建并运行退出 0。
   - 02 C11 入口 + C23 模块的 constexpr 用例（C11 前端拒绝 constexpr），证明逐模块前端分派。
   - 03 Go 模块混编报 E-ABI-MIXED-UNSUPPORTED（message 含 ABI-BOUND-16、go1/0.3、svc；stage module_load）。
   - 04 --jobs 1/4 的 .ll 字节相等，且含 define i32 @cpp_twice(、@cpp_twice.utiny_internal、call i32 @cpp_twice.utiny_internal。

## 红态与绿态

红态：临时把 analyze.rs 的 mixed 判定改成 false && parallel::is_mixed_workspace(...)，模拟引擎仍单前端。
结果：0 passed / 4 failed（/tmp/utiny-p32b-red.log；01 native 链接失败、02 无法证明分派、03 未拒绝、04 缺 wrapper）。

恢复后：4 passed / 0 failed，RC=0（/tmp/utiny-p32b-green.log）。

## 示例实跑

- target/debug/utiny check --root examples/abi-cpp-c：CHECK=0，snapshot_id sha256:948ce0d1bc11285cef96f093d8f70c98b9daf7d1d3f7f1722739378ebee9302f。
- build --out /tmp/abi-cpp-c.utir：BUILDART=0，artifact_digest sha256:d29e26032a2735b4ddebdd8ba4be1e326354d2b5e02847919e1ee702473fe912。
- run --artifact /tmp/abi-cpp-c.utir：language_result: 0，RUN=0（正确用法是 --artifact，不是位置参数）。
- build --target native --target-triple aarch64-apple-darwin --emit exe --out /tmp/abi-cpp-c.bin：成功，运行退出 0（即使 manifest target 为 utiny-vm64-v2）。

## 门禁

- cargo fmt --all -- --check：0（/tmp/utiny-p32b-fmt2.log）。
- cargo clippy --locked --workspace --all-targets -- -D warnings：0（/tmp/utiny-p32b-clippy2.log）。
- crate_file_layout 2 passed + frontend_crate_layout 6 passed：0（/tmp/utiny-p32b-layout2.log）。
- 布局：mixed.rs 194、analyze.rs 240、parallel.rs 19、main.rs 42、diagnostics/abi.rs 181、tests/abi_mixed_cpp_c.rs 274，均 ≤300。
- 全量：115 结果块 / 742 passed / 0 failed / 1 ignored，RC=0（/tmp/utiny-p32b-full.log；基线 P3.2a 为 114 块 / 738 passed，新增 tests/abi_mixed_cpp_c.rs 的 4 项）。

## 边界（未覆盖项）

- Go 与 Rust 前端仍只有 WholeProject/WholeProjectV2，C+Go 与 Rust+C 两个混编工程继续 TODO（ABI-BOUND-16 直接拒绝，不允许静默单前端）。
- minilang 无 C ABI 导出面（canonical name module::fn 不满足 ABI-SYM-01），因此不能作为 C ABI 提供方；模块间 IR 链接不受影响。
- 混编 stdlib 当前只取入口+模块 profile 的归档并集；若未来两个模块需要同一库的不同版本，去重键需要升级（当前 (name, archive_digest) 已能发现不同内容但会保留两份同名归档，链接层尚未处理同名冲突）。
- c11/0.2 是 WholeProjectV2，仍不能出现在 schema v2 混编模块里。

## 旧口径作废留痕

1. 作废「混编清单可加载，但编译引擎仍由入口 profile 的单一前端编译全部文件」。原因：本阶段 analyze.rs 按模块 profile 分组分派，非 ModularV2 直接报 E-ABI-MIXED-UNSUPPORTED。
2. 作废「CLI 只识别 C/Go profile，cpp20 等清单无法从命令行使用」。原因：main.rs 在解析清单前注册全部内置 frontends。
3. 作废「minilang 模块可作 C ABI 提供方」。原因：其 canonical name 不满足 ABI-SYM-01，导出恒为 hidden，无 wrapper。

## DAG 位置

ADR-018 Phase 3（utiny.abi.v1）的 P3.2b：在 P3.2a（清单 schema v2）之后打通混编编译引擎，BOUND-16 从规格文本落成可运行路径；C++ + C 工程完成，C + Go / Rust + C 等待前端模块化能力。

实现提交：1794289
