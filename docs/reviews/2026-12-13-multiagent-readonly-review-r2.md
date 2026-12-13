# UTinyCompiler 多代理批判性审查 · 第二轮（只读，2026-12-13）

> **性质**：只读审查记录，供逐条裁决，不是补丁。编排者与 8 个只读子代理没有修改 `crates/`、`tests/`、`scripts/`、`.github/`、`.claude/`、`Cargo.toml`、`Cargo.lock` 与任何既有 `docs/` 文件；构建、测试、探针全部在 `/tmp` 下的导出副本里完成。本文件是本轮对仓库的唯一写入，按 2026-12-12 裁决 17 **不单独提交**（R7 在当前锚点上仍是红的）。
> **锚点**（三个，另有两个上一轮构建作对照）：
> - `4d83b22`：`main` 的 HEAD，2026-12-13 05:44:47 提交，未推送（领先 `origin/main` 343 个提交）。
> - `r2 快照`：05:53:45–05:54:02 抓取的工作区 = `4d83b22` + 当时的 1 个在途修改 + 22 个删除。
> - `r2b 快照`：06:50:58 抓取 = `4d83b22` + 4 个未提交修改 + 22 个未提交删除。07:05、07:18 与 10:03 三次终检：实况的 2515 个受管文件与 r2b 快照逐字节一致，HEAD 未动（10:03 多出的唯一文件是本报告）。**下文凡写「实况」均指 r2b。**
> - 对照：`39856cc`（上一轮的 HEAD）与上一轮快照（`39856cc` + 当时的未提交改动）。
> **行号口径**：代码行号取自 `4d83b22`；四个未提交文件的行号取自 r2b 快照；`docs/` 行号取自实况。探针源码只在 `/tmp/utiny-review-20261213/` 下（附录 B），**仓库内没有副本**。
> **证据约定**：「已实跑」表示本轮真实执行并保留了输出；「编排者」表示编排者本人复跑，只写分片名的没有第二方复跑。「来源」标签三种：`4d83b22 提交`（`39856cc` 上没有）、`未提交改动引入`（`4d83b22` 上没有）、`HEAD 既有`（`39856cc` 上已经有）。没有证据的一律写 `UNKNOWN`。

## 0 结论摘要

1. **提交把一棵绿树变成了红树。** `39856cc` 上全量测试 0 失败；`4d83b22` 上 `cargo test --locked --workspace --all-targets --no-fail-fast` exit 101，1048 通过 / 8 失败 / 1 忽略，正式的覆盖率命令 exit 101 且不出报告。提交说明写的是 “all green; R7 self-check PASS”；`scripts/self-check.sh` 确实 PASS，因为它只跑两个测试二进制（R2-09）。
2. **本轮新增 8 个 P0（静默算错或崩溃），其中 3 个是这次提交带进来的，其余 5 个是上一轮漏审的既有问题。** 新带进来：C++ 文件作用域变量与 `static` 局部变量从硬拒绝变成静默错值（R2-02）、`<type_traits>` 编译期求值出错（R2-03）、`const` 成员重载的决胜选反（R2-07）。上一轮漏审：C 文件作用域可变全局变量（R2-01）、Go `fmt` 与 Rust `{:?}` 打印 `<value>`（R2-04）、Go native 产物对子切片 `append` 崩溃（R2-05）、有同名函数模板时非模板重载胜出（R2-06）、`printf("%llu")` 按有符号打印（R2-08）。连同上一轮未修的 4 个 P0，**当前共 12 个 P0 未关闭**。
3. **上一轮 71 条发现：已修复 0 条。** 部分修复 2 条（F-11、F-34），不复现 1 条（F-49，建议撤销），状态漂移 3 条（F-05、F-06、F-29），其余 65 条仍在。F-01（已校验 IR 在 VM 里 panic）和 F-03（常量强制转换不收窄）是带着 P0 提交进来的。
4. **22 项裁决里只有 3 项记录型的兑现了。** 14 项没有执行，3 项被反向执行（裁决 4：红树提交；裁决 6：`inst.rs` 上限 728 → 733；裁决 21：没有删除 `<filesystem>` 注册，反而新增了 `<experimental/filesystem>`），裁决 17 的前置条件不成立；与裁决 8 相关的 22 个未提交删除已由裁决 23 裁定为恢复（尚未执行）。
5. **未提交的 4 个文件改动不是空操作。** 它把 8 个普通 C++ 类程序的产物 IR 改了（成员访问从 `project_field` 变成 `field_ptr` + `LoadPtrAt`），新增的可执行行在测试里零覆盖，5 个匿名聚合测试仍然红（R2-22）。这同时是 F-04 的一个具体实例：`snapshot_id` 相同，不同编译器构建给出的产物不同。
6. **对「让 agent 自主定位、修复、迭代」这个目标，本轮有两类直接冲击。** 一类是静默错值（第 2 点）——编译成功、零诊断、结果是错的。另一类是诊断位置不可信：c-expat 夹具上 5 条 error 的主位置全部落在相邻的合法语句上，比真实出错位置早 30–46 字节（R2-12）；另有二十多个探针的错误停在 IR 层，`"spans":[]`（R2-32）。
7. **9 项取舍已由用户在对话框里全部裁决（裁决 23–31），选的都是编排者建议的第一项。** 裁决记录与派生动作见第 5 节；派生动作一条都没有执行。

## 1 覆盖范围

### 1.1 锚点与时间线

| 时间 | 事件 |
|---|---|
| 上一轮 | HEAD `39856cc`；全量测试 155 个二进制、0 失败 |
| 12-13 05:44:47 | 提交 `4d83b22`（相对 `39856cc`：181 个文件，+7898 / −1020）。`39856cc` → `4d83b22` 没有改 `Cargo.toml`、`Cargo.lock` 与各 crate 清单（R5 合规） |
| 05:53:45–05:54:02 | 抓取 r2 快照（1 个在途修改：`lower/lower_stmt/aggregate.rs`） |
| 05:58–06:03 | `4d83b22` 门禁链；06:05 起 r2 快照门禁链 |
| 06:04:07、06:05:06 | 审查进行中，工作区又有 3 个文件被改（`check_expr/field_of.rs`、`check_expr/member_on.rs`、`lower/lower_virtual_call.rs`），`aggregate.rs` 再改 |
| 06:50:58 | 抓取 r2b 快照；06:51–07:05 门禁链与三版差分 |
| 07:05:51、07:18:08 | 两次终检：实况与 r2b 快照一致，HEAD 未动 |
| 09:54 | 报告初稿（回填裁决之前）在仓库外副本上通过两个文档门禁：`llms_txt_sync` 5 通过，`schema_self_check` 4 通过 |
| 10:03 | 对话框答复并回填裁决 23–31 之后的第三次终检：实况与 r2b 快照一致，只多出本报告，HEAD 未动 |

r2 快照相对上一轮快照：改 44 个、重命名或移动 22 个、新增 9 个（清单 `delta-since-r1.txt`）；r2b 快照在此之上多了 4 个文件的未提交修改。C 前端、cpreproc、driver、cli、lir、backend、Go/Python/Rust 前端自上一轮逐字节未变，所以这三个语言的复核以探针重跑为主。

### 1.2 门禁实跑

每份锚点用各自的 `CARGO_TARGET_DIR`，全部在仓库外副本里运行；日志在 `/tmp/utiny-review-20261213/{head,wt,wt2}-*.log`。

| 命令 | `39856cc`（上一轮） | 上一轮快照（上一轮） | `4d83b22` | r2 快照 05:54 | r2b 快照 06:50（实况） |
|---|---|---|---|---|---|
| `cargo build --locked --workspace` | exit 0 | exit 0 | exit 0 | exit 0 | exit 0 |
| `cargo test --locked --workspace --all-targets --no-fail-fast` | 155 个测试二进制，1004 / 0 / 1 | 163 个，1047 / 8 / 1 | **exit 101**：164 个（161 ok + 3 失败），1048 / 8 / 1 | 同 `4d83b22` | **exit 101**：164 个，1048 / 8 / 1 |
| `cargo fmt --all -- --check` | exit 0 | exit 0 | exit 0 | **exit 1**（`lower/lower_stmt/aggregate.rs:89`） | exit 0 |
| `cargo clippy --locked --workspace --all-targets -- -D warnings` | exit 0 | exit 101 | exit 0 | exit 0 | exit 0 |
| `bash scripts/self-check.sh` | PASS | PASS | PASS | PASS | PASS |
| `cargo llvm-cov --locked --all-features --workspace --lcov --output-path lcov.info --fail-under-lines 80` | 81.54%，exit 0 | exit 101，无报告 | **exit 101，无报告** | exit 101，无报告 | **exit 101，无报告** |
| 参考：同上，另加 `--skip` 跳过 8 个失败测试（**不是门禁结果**） | — | 81.23% | 81.40%（118459/145530） | 81.39%（118459/145550） | 81.37%（118453/145567） |

（测试三列依次为：通过 / 失败 / 忽略。`39856cc` 的 81.54% 是上一轮的记录值，本轮没有重算，口径可能与本轮不同。）

- **8 个失败测试（三份锚点相同）**：`tests/cpp_anon_agg.rs` 5 个（`anon_aggregate_trailing_declarator`、`reference_member_aggregate_init`、`named_struct_ref_member_method`、`named_aggregate_trailing_declarator`、`anon_aggregate_operator_call`）；`tests/m1_scalars.rs` 2 个（`test_m1_c11_control_flow_operators_casts_and_diagnostics`、`test_m1_go1_const_iota_multireturn_loops_and_diagnostics`）；`tests/v03_m4_virtual_stdlib.rs` 1 个（`test_v03_m4_c11_extended_stdlib_and_host_exclusion`）。忽略 1 个：`lir_p2_1b_slice::test_lir_p2_1b_04_cpp20_vector_lowers`。
- 自检脚本在含 8 个失败测试的三份树上都 PASS：`scripts/self-check.sh:29` 只跑 `--test schema_self_check`，`:33` 只跑 `--test llms_txt_sync`。
- 实况的四个未提交文件逐文件覆盖率（参考值，对 `4d83b22`）：`check_expr/field_of.rs` 可执行行 139 → 143、命中不变；`check_expr/member_on.rs` 243 → 247、命中 210 → 214；`lower/lower_stmt/aggregate.rs` 182 → 200、命中不变（新增 18 行零命中）；`lower/lower_virtual_call.rs` 236 → 247、命中 **193 → 183**。
- 编排者自己的一个计数错误已更正：先前口头报出的 81.10% / 81.09% 是正则把 `BRDA:` 记录当成行、把以 0 结尾的命中次数当成未命中造成的；上表是按 `^DA:` 记录重算并用 `grep -c` 交叉核对过的值。

### 1.3 分片与预算

子代理预算 8 个，用满 8 个；没有分片失败或超时。范围不重叠，P0 与 P1 全部有第二方复跑（复核代理，或编排者，或两者）。

| 分片 | 范围 | 规模 | 交付 |
|---|---|---|---|
| repo | 门禁、提交说明、测试与文档一致性、22 项裁决执行状态 | 14 个探针 | 已交 |
| cstd | C 标准库、cpreproc、仓库自带的 C 夹具 | 约 60 个探针 | 已交 |
| cppA | C++ 语义：声明、constexpr、模板、诊断位置 | 约 120 次探针，三套二进制 | 已交 |
| bl | 黑盒 CLI、VM 预算、工具链失败路径、性能数字 | 60 次以上探针，四套二进制 | 已交 |
| poly | Go / Python / Rust 三语言一致性 | 约 60 条命令 | 已交 |
| cppB | C++ 语义：重载、全局变量、聚合初始化、未提交改动 | 40 个探针目录，约 120 次 CLI | 已交 |
| parity | 增量、并行、模块缓存 | 约 700 条命令 | 已交 |
| verify | 对 39 条候选 P0/P1 与分片间分歧做独立复核 | 39 条 | 已交：成立 29、部分成立 8、不成立 2 |

### 1.4 三版差分

把三个新二进制（`4d83b22`、r2 快照、r2b 快照）在每个既有探针目录上各跑一遍，每版用自己独立的 `--cache-dir`（模块缓存不按编译器构建区分，见 F-04）。

- **`check` 模式：456 个探针 × 3 版。** `4d83b22` 与 r2 快照在全部 456 个上输出逐字节相同。r2b 对 `4d83b22` 有 6 个不同：`cppA/probes/ref_member_init`、`cppB/probes/{ra1,ra4,ra7,ra9,ra10}`，仍然 exit 1、IR 阶段、无位置，只是错误文本从 `IntOpAt requires an integer TypeId` 变成 `operand has the wrong type: expected TypeId(6) actual TypeId(15)`。
- **`build` 后 `run --artifact`：464 个探针 × 3 版。** 有实质差别的 10 个：2 个是 panic 文本里的线程号噪声（`bl/probes/{d08_complex,m1c}`）；**8 个普通类程序的 `artifact_digest` 变了而 `snapshot_id` 与运行结果不变**（`cppA/probes/misc/{anon_member_union, ctor_only, explicit_inst, friend_decl_only, local_named_class, op_member, ret_struct_fn}`、`cppB/probes/agg1`）。IR 差异（`agg1`、`op_member`）：`project_field{ty:15, field_idx}` 变成 `field_ptr{ptr_ty:16, field_idx, out_ptr_ty:17}` 加 `LoadPtrAt{ptr_ty:17}`。`4d83b22` 与 r2 快照两次独立构建的产物逐字节相同，所以差异来自 06:04–06:05 的源码改动。
- 除上述之外，三个二进制在全部探针上的退出码与输出一致；33 个栈溢出探针的差异同样只是线程号。

### 1.5 浅覆盖与未覆盖

- **未覆盖**：Miri（`--miri`）与 Miri 的 10 类 UB trap 分类；容器门禁三件套；wasm32 链接；`crates/utiny-ir/src/v2/linker` 运行期链接诊断；性能基准（只记录了两个分片量到的数字，没有做对照基准）；`--explore-concurrency`（只在一个探针上跑过）；`docs/archive/` 只抽查；`.github/workflows/` 只读了定义，没有触发 CI。
- **浅覆盖**：`tools/utiny-mcp/` 已从磁盘消失（未提交删除），无法审查；Go / Python / Rust 前端只做了探针级复核；三方差分（Miri / VM / native 对跑）未评估。
- 探针是手写的最小程序加仓库自带夹具（c-expat、c-lz4、c-xxhash、cjson、cpp-fmt、cpp-nlohmann、go-gods、go-uuid、rust-serde、rust-anyhow 等），**不是随机或语料生成的**。

### 1.6 未实跑

`--miri`、容器门禁、wasm32 链接、LLVM 覆盖率的逐 crate 门禁、`--jobs` 大于 32 对结果正确性的影响。

## 2 本轮新发现

共 53 条：P0 8、P1 14、P2 19、P3 12。每条给出位置、规则依据、可复现的探针与验证方式；探针路径相对 `/tmp/utiny-review-20261213/sb/`。

### 2.1 P0（阻断）

| ID | 维度 | 严重度 | 位置 | 证据 | 影响 | 修复方向 | 验证方式 | 复核 |
|---|---|---|---|---|---|---|---|---|
| R2-01 | 鲁棒性 | **P0** | `crates/utiny-frontend-c/src/c11/body/lower_impl_fn.rs:104-164` | **HEAD 既有**，上一轮漏审（只测了 `static` 局部）。违反 C11 6.2.4p1、6.2.2p2。已实跑（cstd 发现，编排者四版复跑）：探针 `orch/probes/glob/`，`build` 后 `run --artifact`，括号内是 `cc -std=c11`——`g_static_counter` 得 **200**（7）、`g_plain_global` **15**（45）、跨文件 `extern` **15**（45）、`g_array_global` **2**（40）；只读表 20（20，正确）；`check`、`build`、`--target native --emit exe` 全部 exit 0 零诊断；`return &g;` 四版都被拒 `E-ABI-LIFETIME-ESCAPE: public export "addr" returns a pointer to stack storage`。实现是在每个函数入口 `StackAllocAt` 并重放初始化器，注释自述只服务 `static const` 查找表；提交说明里的 “global static segment materialization” 在 `crates/` 内检索不到对应实现 | 文件作用域的可变状态在函数之间不共享：真实 C 库里的计数器、缓存、状态机静默算错；取全局地址被当成栈逃逸误拒 | 裁决 27 已定：先止损后实现（与 F-02、R2-02 合并处置） | 同一组探针应得 7 / 45 / 45 / 40；native IR 出现全局存储单元；`&g` 应通过 | 复核 A5 部分成立；编排者四版复跑 |
| R2-02 | 鲁棒性 | **P0** | `crates/utiny-frontend-cpp/src/lower/lower_globals.rs:14-40`、`lower/lower_function.rs:55` | 已实跑（cppB 发现，复核 A6）。探针 `cppB/probes/gw1`：`int g=0; int counter=0; void setg(){g=42;counter=counter+1;} int main(){setg();setg();return g+counter;}` → VM **0**、native **0**，`clang++` 44。来源分三块：gw1 在 `39856cc` 与上一轮快照上是 `E-IR-SHAPE` 拒绝，`4d83b22` 起静默得 0 → **`4d83b22` 提交**；`static int c` 局部（`sl1`，三次调用后取值）四版都得 **1**（`clang++` 3）、`cg1`/`cg2` 四版都得 **0**（`clang++` 42）→ **HEAD 既有**。反向的好消息一条：`gw2` 从被拒变成正确值 5 | 与 R2-01 相同：C++ 程序里的全局状态与 `static` 局部变量静默算错；本次提交把其中一类从「响亮拒绝」变成了「静默错值」 | 同 R2-01（裁决 27） | `cppB/probes/{gw1,gw2,sl1,cg1,cg2}` 的运行结果应与 `clang++` 一致 | 复核 A6 部分成立 |
| R2-03 | 鲁棒性 | **P0** | `crates/utiny-stdlib/resources/cpp20_headers/type_traits.h:20-38` | **`4d83b22` 提交**（`39856cc` 与上一轮快照对这些程序是 `build` exit 1 的拒绝）。已实跑（cstd 发现，编排者与复核 A7 各自复现）：探针 `orch/probes/tt/`，括号内是 `clang++ -std=c++20`——`std::is_unsigned<int>::value ? 1 : 0` 得 **1**（0）；`std::conditional<false,int,double>::type` 的 `sizeof` 得 **4**（8）；`std::make_unsigned<char>::type` 的 `sizeof` 得 **8**（1）；`std::is_unsigned<short>` 得 **1**（0）；`static_assert(std::is_unsigned<int>::value == false, "int is signed")` 被拒 `E-CPP-CONSTEXPR: static_assert failed: int is signed`。响亮拒绝的两例：`std::enable_if<false,int>::type`、`std::remove_reference<int&>::type` 都报无位置的 `E-IR-TYPE`（`clang++` 通过） | 类型特征给出错误答案：依赖 `is_unsigned`、`conditional`、`make_unsigned` 的泛型代码在编译期被引到错误的分支上，零诊断 | 裁决 27 已定：先止损后实现；实现上先让这四个 trait 响亮拒绝 | 同探针的四个值应为 0 / 8 / 1 / 0；`static_assert` 应通过 | 复核 A7 成立；编排者复现 |
| R2-04 | 鲁棒性 | **P0** | `crates/utiny-stdlib/src/go1_stdlib/go_std_utf8.rs:121-147`；`crates/utiny-frontend-rust/src/lower/display_value_of.rs:53`、`lower/build_format_string.rs:139,264` | **HEAD 既有**（四版一致），上一轮漏审。已实跑（poly 发现，复核 A8）：探针 `poly/probes/go-fmt`，`fmt.Println` 打印 int8、int16、float32、切片、map、struct、指针 → utiny 输出 `<value> <value> 65 <value> 2.5`，`go run` 输出 `7 700 65 1.5 2.5`；Rust 的 `println!("{:?}", r)` 输出 `r <value>`，`rustc` 输出 `r Err("bad")`。VM 与 native 一致，exit 0 零诊断 | 打印是 agent 与人调试程序的主要手段：值被替换成占位符，零诊断，调试结论会建立在假输出上 | 裁决 27 已定：先止损后实现；之后实现各类型的格式化 | 同探针输出应与 `go run`、`rustc` 逐字一致 | 复核 A8 成立 |
| R2-05 | 鲁棒性 | **P0** | `UNKNOWN`（Go native 产物的切片与 `append` 实现；lldb 只定位到 libc 的 `free`） | **HEAD 既有**（四版一致），上一轮漏审。已实跑（poly 发现，复核 A9）：探针 `poly/probes/go-app2`：`t := s[1:2]; t = append(t, 99)`。VM 上四版都正确；`build --target native --emit exe` 四版都 exit 0，运行产物 SIGABRT（退出码 134），`malloc: pointer being freed was not allocated`，发生在第二次 `fmt.Println`；崩溃的源码行 `UNKNOWN` | 编译成功、产物必崩；VM 作为 Oracle 给不出预警（VM 上结果正确） | 定位 native 的 `append` 实现（是否错释放子切片的基址）；补 native 与 VM 的对跑用例 | 同探针的 native 产物应 exit 0 且输出与 VM 相同 | 复核 A9 成立 |
| R2-06 | 鲁棒性 | **P0** | `crates/utiny-frontend-cpp/src/check_expr/call.rs:271-274` | **HEAD 既有**（四版一致）。已实跑（cppB 发现，复核 A10 部分成立）：探针 `cppB/probes/ov3`：`template<typename T> T f(T a){return 1;} int f(long a){return 2;}`，调用 `f(1)` → **2**，`clang++` **1**（精确匹配的模板应胜出）。VM 与 native 同 | 重载决议选错函数，静默返回另一个函数的结果 | 修正排序：非模板只在转换序列同样好时才优先；补 [over.match.best] 的排序用例 | 同探针应得 1 | 复核 A10 部分成立 |
| R2-07 | 鲁棒性 | **P0** | `crates/utiny-frontend-cpp/src/check_expr/overload_helpers.rs:17-29` | **`4d83b22` 提交**（`39856cc` 与上一轮快照上是 `E-CPP-OVERLOAD-AMBIGUOUS` 拒绝）。已实跑（cppB 发现，复核 A10 部分成立）：探针 `cppB/probes/tb1`、`tb2`：`const` 对象调用同名的成员函数 → **10**（`clang++` 22，应选 `const` 版本）；prvalue 调用 → **20**（`clang++` 11，应选非 `const` 版本） | 与 R2-06 同类，且决胜方向两头都错 | 修正 receiver 的限定符决胜；补用例 | 同探针应得 22 / 11 | 复核 A10 部分成立 |
| R2-08 | 鲁棒性 | **P0** | `UNKNOWN`（字面量或 VM 与 native 共用的 lowering，未定位） | **HEAD 既有**（`39856cc` 与实况一致），上一轮漏审。已实跑（cstd 发现，编排者四形态复跑）：探针 `orch/probes/pf/c_llu_literal`、`d_llu_var`：`printf("%llu\n", 10995180969879677517ULL)` → VM 与 native 都打印 **`-7451563103829874099`**，`cc` 打印 `10995180969879677517`；exit 0 零诊断。输出值 = 真值 − 2^64，即 `%llu` 被按有符号 64 位渲染（编排者由两个输出相减得到的推断）。对照 `printf("%lu\n", 4294967296UL)` 正确 | 无符号 64 位的大值（哈希、位集、长度）打印成负数，零诊断 | 定位并修正 `%llu` 的符号判定；补 `%llu`/`%lld`/`%llx` 的边界用例 | 同探针输出应与 `cc` 一致 | 编排者四版复跑；cstd 另一字面量的同形探针 |

### 2.2 P1（必修）

| ID | 维度 | 严重度 | 位置 | 证据 | 影响 | 修复方向 | 验证方式 | 复核 |
|---|---|---|---|---|---|---|---|---|
| R2-09 | 演进遗留与技术债 | **P1** | 提交 `4d83b22`；`scripts/self-check.sh:29-35` | **`4d83b22` 提交**。违反 AGENTS.md R7、裁决 4、裁决 17。已实跑：见 1.2——全量测试 exit 101（1048 / 8 / 1），正式覆盖率命令 exit 101 无报告；提交说明写 “tests: 12 new integration bins … all green; R7 self-check PASS”；该提交未推送 | 历史里多了一个 R7 为红的基线；以它为起点的后续提交都会带着 8 个红测 | 裁决 24（向前修）、29（出勘误）已定 | `cargo test --locked --workspace --all-targets` 0 失败；覆盖率命令出报告 | 复核 B7 成立 |
| R2-10 | 鲁棒性 | **P1** | `crates/utiny-frontend-c/src/c11/body/lower_expr/literal.rs:39-45`、`c11/body/emit_implicit_pointer_convert.rs:128-136` | **HEAD 既有**（四版一致），上一轮漏审。违反 C11 6.5.16.1p1。已实跑（bl 发现，编排者四版复跑，复核 B9）：探针 `orch/probes/bl01`：`char *s = "hello";` → `main.c:2:15: error[E-TYPE-QUALIFIER-DISCARD]: implicit conversion discards 'const' qualifier from pointer target`，exit 1；`cc -std=c11 -Wall` exit 0。次级标注写 “variable declared here”，指向的却是变量 `s` 自己 | C 代码里最常见的字符串写法被拒；真实 C 库大面积不可编译 | 裁决 28 已定：按 C11 接受 | 同探针 `check` exit 0 | 复核 B9 成立；编排者四版复跑 |
| R2-11 | 鲁棒性 | **P1** | `crates/utiny-frontend-c/src/c11/body/lower_assignment.rs:35-43`、`:95-97`（对照 `:148`）；`c11/body/emit_implicit_pointer_convert.rs:10-146` | **HEAD 既有**（四版一致），上一轮漏审。违反 C11 6.3.2.3p3、6.5.16.1p1。已实跑（编排者，复核 B10）：探针 `orch/probes/nullptr/U1..U15`、`verify/probes/b10/`：`pp[0] = 0;` → `main.c:1:26: error[E-TYPE-ASSIGN]: incompatible types: cannot convert int to const char*`；`arr[0] = 0`、`pp[i] = 0`、`names[n] = 0`（`main.c:8:3`）同；而 `p = 0;`、`s.value = 0;`、`p = NULL;` 都接受。`cc` 全部 exit 0。这是 c-expat 夹具第 5 条 error 的根因：真实语句是 `xmlparse.c:3550:3` 的 `appAtts[attIndex] = 0;`，对 `xmlparse.c:3527-3550` 的等形探针做 19 个单点变异，只有删掉这一句错误才消失 | 「数组元素不是指针」的规则用错了地方；同一常量在标量上合法、在数组元素上非法，诊断无法自救 | `Expr::Index` 分支补「整型常量 0 → 指针」的空指针常量判定 | 同探针 `check` exit 0；c-expat 的 `E-TYPE-ASSIGN` 消失 | 复核 B10 成立；编排者实跑 |
| R2-12 | AI 友好 | **P1** | 根因 `UNKNOWN` | **HEAD 既有**（`39856cc` 上同一夹具报的是 2 条预处理层错误，无法对照位置）。已实跑（编排者，复核 C6）：r2 快照二进制，cwd 为夹具 `acceptance/lang-fixtures/c-expat`，`utiny check --manifest project.json --cache-dir <临时目录> --error-format json`，exit 1，5 error + 59 warning（默认上限 64 条截断）。**5 条 error 的主位置全部落在相邻的合法语句上**：`E-TYPE-ASSIGN` 报 `src/xmlparse.c:3546:16-37`（字节 124710，文本是合法赋值 `appAtts[attIndex++] = da->value;`），真实语句 `appAtts[attIndex] = 0;` 在 `3550:3`（字节 124756），早 46 字节；四条 `E-C11-CALL-TYPE: unsupported variadic fprintf argument count`——报 `943:14-944:29`（35286），真实 `fprintf(` 在 `944:5`（35332），早 46；报 `7847:28-7850:35`（272629），真实 `7848:3`（272659），早 30；报 `7866:14-7869:33`（273383），真实 `7868:3`（273413），早 30；报 `7977:14-22`（277143），真实 `7980:3`（277189），早 46。每个 span 的 `text` 与 `byte_start`/`byte_end` 彼此自洽，即错的是 span 起点。warning 同样错位：`W-C11-SWITCH-DEFAULT` 报 `src/siphash.h:232:20`，`switch (left) {` 在 234:3；宏相关次级 span 报 `src/internal.h:123:3-124:47`，文本却是 `#else`。手写的小探针位置全部精确（`orch/probes/pos/P1..P7`） | agent 按报错位置去改，会改到合法代码上；与用户本轮确认的「让 agent 自主定位、修复、迭代」直接冲突 | 先定位 span 在哪一步被改写；在定位不了的最小条件下，宁可不给位置也不要给错位位置 | c-expat 五条 error 的主位置落在 `944:5`、`3550:3`、`7848:3`、`7868:3`、`7980:3` | 复核 C6 成立；复核代理做了 2 次行区间缩减都得到正确位置，最小触发条件 `UNKNOWN` |
| R2-13 | 鲁棒性 | **P1** | `crates/utiny-frontend-go/src/go1/body/parse_named_statement.rs:46-51`、`go1/compile_with_cache_bag_inner_fn/declarations.rs:183-199` | **HEAD 既有**（编排者在 `39856cc` 上复现）。已实跑（poly 与编排者分别发现，复核 B16）：探针 `orch/probes/polyglob2`、`poly/probes/{go-pkgvar,go-init3}`：函数里给包级变量赋值 → `main.go:6:9: error[E-GO1-SYNTAX]: expected ";"`（位置在赋值运算符上）；`counter++`、`counter += 1`、`counter = counter + 1` 同；包级数组写入 `a[i] = v` → `main.go:6:2: error[E-GO1-BIND]: unknown local "a"`。`go run` 输出 `counter 1`、`main 7`。对照：局部变量的同样写法正常 | 合法 Go 被拒，且诊断是误导性的语法错误 | 支持包级变量的赋值；不支持时按「不支持的特性」报错并给位置 | 同探针 `check` exit 0，运行结果与 `go run` 一致 | 复核 B16 成立；编排者实跑 |
| R2-14 | 鲁棒性 | **P1** | `crates/utiny-frontend-python/src/parser/parse_mul.rs:69-118`（poly 分片给的锚点；其余语言的锚点 `UNKNOWN`） | **HEAD 既有**（`39856cc` 与 r2 快照都复现）。已实跑（poly 发现，复核 B4）：探针 `poly/probes/gen2/`：Python 链式调用 1000 层、Go 链 2000 层、Rust 链 1000 层、Python 嵌套 `[` 2000 层、Rust 块嵌套 2000 层 → 退出码 134，`has overflowed its stack`。F-08 的护栏对这五种形状不生效 | 病态输入让编译器崩溃；agent 生成的深嵌套代码会直接打断编译回路 | 让深度护栏覆盖这五种语法形状（统一在解析入口计数） | 同探针应得到带位置的深度超限诊断 | 复核 B4 成立 |
| R2-15 | 鲁棒性 | **P1** | `crates/utiny-frontend-cpreproc/src/expand_text.rs`（重扫描循环里没有预算检查）、`process_file.rs:255`（只在整行结束后查预算） | 相对 `39856cc` 未对比。已实跑（cstd 发现，复核 B17，各跑一次）：探针 `cstd/probes/r5n24`：`#define A0 B B` 逐层翻倍 24 层，写在一行里 → `/usr/bin/timeout 30 utiny check …` exit 124，30 秒无输出。上一轮 2.7 节「宏预算等病态输入均有界」不成立 | 单行宏展开可以让编译器无限挂起，没有任何诊断 | 在重扫描循环内按展开后的 token 数计预算 | 同探针应在 1 秒内返回 `E-PP-*` 预算超限 | 复核 B17 成立 |
| R2-16 | 高性能 | **P1** | 入口在 `crates/utiny-frontend-go/src/go1/body/` 的整数字面量折叠路径；热点行 `UNKNOWN` | **HEAD 既有**。已实跑（poly 发现，编排者在 `39856cc`、`4d83b22`、实况三版上复跑）：探针 `poly/probes/go-big100k`（10 万位整数字面量，源文件 100044 字节）→ `check` 耗时 **26 / 28 / 27 秒**，最后报 `error[E-GO1-BIND]: undeclared identifier "x"` 并把整行十万个数字回显出来；编排者另造百万位字面量（1000044 字节）→ `timeout 75` **exit 124、无输出**（`39856cc` 与实况） | 一个超长字面量就能让编译器挂住；错误诊断误导（把「常量溢出」报成「未声明」）并回显整行 | 字面量解析改为线性（按位数截断或直接判溢出）；诊断只回显头部 | 同探针应在 1 秒内返回带位置的常量溢出诊断 | 编排者三版复跑；百万位一档编排者两版复跑 |
| R2-17 | 鲁棒性 | **P1** | `crates/utiny-frontend-cpp/src/check_expr/resolve_overload.rs:90-98`、`:111-125` | **HEAD 既有**（四版一致）。已实跑（cppB 发现，复核 B11）：探针 `cppB/probes/{ov1,ov2}`：ov1 → `E-CPP-OVERLOAD-AMBIGUOUS`，ov2 → `E-CPP-DELETED-FN`，exit 1；`clang++ -std=c++20 -fsyntax-only` 都通过 | 合法程序被拒；原因是投机解析流只抑制了 `OVERLOAD-NO-MATCH`，另两种错误无条件入袋 | 投机流里这三种结果都只在候选流胜出后才入袋 | 同探针 `check` exit 0 | 复核 B11 成立 |
| R2-18 | 鲁棒性 | **P1** | `crates/utiny-frontend-cpp/src/check_expr/ck_fill_defaults.rs:9-29`、`check_expr/member_on.rs:241-245`；根因 `check/base_init_plan.rs:203-273` | **HEAD 既有**（四版一致）。已实跑（cppB 发现，复核 B12 更正了阶段）：探针 `cppB/probes/{df1,df2,df4}` → `E-IR-TYPE`，**在 `check` 阶段就被拒**（分片报告写的「`check` 放行、`build` 才拒」不成立）；df3、df5 `check` exit 0 | 使用成员默认实参的合法程序被拒，且错误没有源位置 | 修默认实参的填充；错误至少带调用点位置 | 同探针 `check` exit 0 | 复核 B12：事实成立，阶段表述更正 |
| R2-19 | 鲁棒性 | **P1** | `crates/utiny-frontend-cpp/src/check/check_globals_init.rs`、`lower/lower_globals.rs:31-38` | **HEAD 既有**（错误码有漂移：`39856cc` 与上一轮快照报 `E-IR-SHAPE`）。已实跑（cppB 发现，复核 B13 部分成立）：探针 `cppB/probes/{ga1,gv1,agg7}`：`int arr[3]={1,2,3};` → `error[E-IR-TYPE]`，ga1 的 JSON 是 `"spans":[]` | 最常见的全局数组初始化在 C++ 里不可用 | `lower_globals.rs` 补多元素初始化 | 同探针 `check` exit 0 | 复核 B13 部分成立 |
| R2-20 | 鲁棒性 | **P1** | `crates/utiny-frontend-cpp/src/lower/lower_stmt/vars.rs:61-88` | **HEAD 既有**（四版一致）。已实跑（cppB 发现，复核 B14）：探针 `cppB/probes/{agg2,agg3,agg4,ra11}`：`struct P{int x;int y;}; P p{1,2};` → `error[E-IR-SHAPE]: operand stack does not match the instructions or terminator`（悬空的 `LoadLocal`），`clang++` 通过。这是 `tests/cpp_anon_agg.rs` 5 个红测的直接根因（`agg6` `clang++` 也拒绝，不计） | 多字段结构体的聚合初始化整体不可用；红测的直接根因 | 修 `vars.rs` 的聚合初始化发射；先让这 5 个测试转绿 | `cargo test --locked --workspace --test cpp_anon_agg` 5 个通过 | 复核 B14 成立 |
| R2-21 | 鲁棒性 | **P1** | `crates/utiny-frontend-cpp/src/sema/collect_item.rs:187-224` | **HEAD 既有**。已实跑（cppA 发现，编排者在实况与 `39856cc` 上复跑）：探针 `orch/probes/x/cxx`：`constexpr int N = 5; constexpr int M = N * 2 + 1; int main() { return M; }` → 实况 `check` exit 1 `error[E-IR-TYPE]: operand has the wrong type: expected TypeId(6) actual TypeId(15)`；`39856cc` 报 `E-IR-SHAPE`；`clang++ -std=c++20 -fsyntax-only` exit 0（分片报告写的是「`check` 无诊断、`build` 失败」，实况是 `check` 阶段即拒） | 依赖另一个 constexpr 变量的 constexpr 变量不可用，错误无位置 | 修 `collect_item.rs` 的 constexpr 求值顺序 | 同探针 `check` exit 0，运行返回 11 | 编排者复跑 |
| R2-22 | 演进遗留与技术债 | **P1** | `crates/utiny-frontend-cpp/src/check_expr/field_of.rs`、`check_expr/member_on.rs`、`lower/lower_stmt/aggregate.rs:85-106`、`lower/lower_virtual_call.rs`（四个未提交文件，修改时间 06:04:07 / 06:04:07 / 06:04:07 / 06:05:06） | **未提交改动引入**。违反 AGENTS.md R2（没有红转绿的测试输出）。已实跑（cppB 发现 05:54 快照上的形态，复核 B15；实况差分为编排者）：见 1.4——实况对 `4d83b22` 改变了 8 个普通类程序的产物 IR（成员访问从 `project_field` 变成 `field_ptr` + `LoadPtrAt`），`snapshot_id` 不变；6 个引用成员探针仍然被拒，只是错误文本变了。四个文件新增可执行行 37 行，只有 `member_on.rs` 的 4 行被测试命中，其余零覆盖；`lower_virtual_call.rs` 的命中行从 193 降到 183。`tests/cpp_anon_agg.rs` 5 个仍红。05:54 快照上 `cargo fmt` exit 1，实况已恢复 | 未经测试的 lowering 变更改变了普通程序的产物；R2 要求的红态与绿态证据都不存在 | 裁决 26 已定：留作在途，转绿后再提交 | 提交前 `cargo test --locked --workspace --all-targets` 0 失败，并有引用成员用例的红态、绿态输出 | 复核 B15 成立（仅 05:54 快照）；实况差分为编排者实跑 |

### 2.3 P2（应修）

| ID | 维度 | 严重度 | 位置 | 证据 | 影响 | 修复方向 | 验证方式 | 复核 |
|---|---|---|---|---|---|---|---|---|
| R2-23 | 演进遗留与技术债 | P2 | `git log -1 --format=%B 4d83b22`；对照 `docs/acceptance/evidence/c-expat-rescan-and-nseries-2026-12-12.md:84`、`docs/acceptance/evidence/repair-task-list-final-inventory-2026-12-12.md:4` | **`4d83b22` 提交**。违反 AGENTS.md R6、R7。已实跑（repo、cstd 发现，复核 C11、C7）：(a) 说明写 “c-expat / c-lz4 / c-xxhash all zero diagnostics”——实跑 c-expat exit 1（5 error + 59 warning），c-lz4 exit 1（2 × `E-IR-AGGREGATE-SIZE: fixed array exceeds 64 KiB`，`src/lz4hc.h:207:24`、`:224`），c-xxhash exit 0 但带 14 条 `W-UNUSED-INCLUDE`。(b) 说明写 “cpp-fmt and cpp-nlohmann both zero (897->0 today)”——cpp-fmt 在默认上限下显示 64 条，`--max-errors 1024` 下是 **546** error（`E-CPP-TEMPLATE-INST` 288、`E-CPP-BIND` 212、`E-CPP-CONSTEXPR` 16、`E-CPP-OVERLOAD-NO-MATCH` 12、`E-CPP-NULL-DEREF` 8、`E-CPP-REDEF` 6）；cpp-nlohmann 夹具目录没有 `project.json` 与 `main.cpp`，`check` exit 2 `E-MANIFEST-READ`（补上清单与两行驱动后 298 error，其中 `E-CPP-SYNTAX` 253 条落在虚拟头 `:1:1`）；证据文档 `:84` 自己记的是 cpp-fmt 仍剩 1024 条语义车道诊断，“897” 在仓库里检索不到出处。(c) 说明写 “12 new integration bins”——新增的测试二进制是 9 个（12 = 9 新增 + 3 修改）。(d) “all green” 见 R2-09。(e) `repair-task-list-final-inventory-2026-12-12.md:4` 写 `SUITE_EXIT=0，159/159`，证据在仓库外 | 提交说明与证据文档给出的基线不可信，后续工作会以「夹具已零诊断」为前提 | 裁决 29 已定：出日期化勘误文件 | 夹具诊断数与提交说明一致 | 复核 C11 成立、C7 部分成立 |
| R2-24 | 可维护性 | P2 | `tests/cpp_friend_function.rs:96-132` | **`4d83b22` 提交**（新文件）。违反 AGENTS.md R2。已实跑（repo、cppA 发现，复核 C9）：这一段测试没有 `TEST-*` ID；`let _ = code;` 丢弃了退出码；唯一的断言是 `!text.contains("add_compare")`；注释引用 “N-30” 而 `docs/` 里检索不到。把同一段内嵌源码做成 CLI 探针 → `check` exit 1 `error[E-IR-TYPE]: operand has the wrong type: expected TypeId(15) actual TypeId(6)`——**被测程序不可编译而测试是绿的** | 绿色测试没有覆盖任何行为 | 断言改成「编译通过 + 运行结果正确」，补 TEST ID | 被测程序被拒时 `cargo test --locked --workspace --test cpp_friend_function` 应失败 | 复核 C9 成立 |
| R2-25 | 演进遗留与技术债 | P2 | `docs/acceptance/evidence/*.md`；`docs/acceptance/evidence/` 下没有 2026-12-13 的文件 | **HEAD 既有**（长期做法，不是这次提交带来的）。违反 AGENTS.md R2、R6。已实跑（编排者）：`docs/acceptance/evidence/` 的 169 份文档里有 93 份引用 `/tmp/` 路径，共 550 行；本轮的红态、绿态输出没有落成 evidence 文件（分片报告的「10 处以上」偏少） | 证据文档引用的路径重启后可能失效，`R2` 要求的红绿输出无法事后复核 | 证据文档里保留输出的原文摘要而不只是路径；当轮证据落成带日期的文件（新增的那部分属于「待补证」，不是代码债） | `docs/acceptance/evidence/` 里有 2026-12-13 的红绿记录 | 编排者计数；repo 分片 |
| R2-26 | 鲁棒性 | P2 | `crates/utiny-stdlib/resources/cpp20_headers/cstdio.h:5-14`、`cstddef.h:16-21` | **`4d83b22` 提交**。已实跑（cstd；编排者复现了前两条消息）：`std::fprintf(stderr, "hi\n")` → `E-LINK-UNRESOLVED-SYMBOL "_ZN3std7fprintfEP8_IO_FILEPKc"`；`free(p)` → `E-LINK-SIGNATURE-MISMATCH "free": imports (ptr(c i8))->() but libcpp20.builtins defines (ptr(unit))->()`；`std::offsetof` 未声明 | 新增的声明没有一条能用，且报的是链接层的错误，agent 无从修起 | 让声明的签名与内建库一致；`cstddef.h` 补 `offsetof` | 三个程序 `check` exit 0 | 编排者复现两条；其余分片实跑 |
| R2-27 | 鲁棒性 | P2 | `UNKNOWN`（C 前端 `offsetof` 第二个实参的解析） | 相对 `39856cc` 未对比。已实跑（cstd）：`offsetof(struct N, s.c)` → `error[E-C11-SYNTAX]: expected symbol )`（C11 7.19p3 允许成员设计符含 `.` 与 `[]`） | 合法 C 被拒 | 支持成员设计符 | 同探针 `check` exit 0 | 未复核（cstd 分片） |
| R2-28 | 鲁棒性 | P2 | `UNKNOWN`（native 发射的 LLVM IR 类型） | 相对 `39856cc` 未对比。已实跑（cstd）：夹具 `acceptance/lang-fixtures/c-xxhash` 的 `src/xxhash.c` 加自写 `main.c` → VM `build`/`run` 正确（XXH32 与 `cc` 同值）；native → `E-NATIVE-TOOLCHAIN-FAILED … '%v11' defined with type '[192 x i8]' but expected 'ptr'` | 同一程序 VM 可运行、native 编不过 | 修发射出的类型 | native `build` exit 0，运行结果与 VM 相同 | 未复核（cstd 分片） |
| R2-29 | 鲁棒性 | P2 | `crates/utiny-frontend-cpp/src/parser/parse_item_inner.rs:48-51` | 相对 `39856cc` 未对比。已实跑（cppA）：`namespace alias = real;` 被静默丢弃，使用处报 `E-CPP-BIND: use of undeclared qualified name 'alias::val'` | 合法 C++ 被拒，错误指向使用处而不是别名声明 | 解析并登记命名空间别名 | 同探针 `check` exit 0 | 未复核（cppA 分片） |
| R2-30 | 鲁棒性 | P2 | `crates/utiny-frontend-cpp/src/parser/parse_class_decl.rs:254-257` | 相对 `39856cc` 未对比。已实跑（cppA）：类内的 `using B::g;` 被吞掉，调用处报 `E-CPP-OVERLOAD-NO-MATCH` | 同上 | 解析 `using` 声明并登记 | 同探针 `check` exit 0 | 未复核（cppA 分片） |
| R2-31 | 鲁棒性 | P2 | `crates/utiny-frontend-cpp/src/sema/collect_item.rs:109` | **`4d83b22` 提交**。已实跑（cppA 发现，复核 B18）：`enum class Scoped { S = 4 }; int main(){ return S; }`——`39856cc` 与上一轮快照 `check` exit 1 `error[E-CPP-BIND]: use of undeclared identifier 'S'`（正确），`4d83b22` 与 r2 快照 `check` exit 0 | 接受非法程序的回归（有作用域枚举的枚举符泄漏到外围作用域） | 恢复作用域判定；补用例 | 同探针 `check` exit 1 | 复核 B18 成立 |
| R2-32 | AI 友好 | P2 | `crates/utiny-ir/src/v2/verify/helpers.rs:174-184` | **HEAD 既有**（F-12 同族）。已实跑（cppA、cppB 发现；多个探针佐证）：`pop_expect` 的消息现在带 expected/actual 的 TypeId（F-34 的部分修复），但 `E-IR-TYPE`、`E-IR-SHAPE`、`E-IR-TYPE-DEPTH` 都不带源位置（JSON 里 `"spans":[]`、`"stage":"project_input"`），help 文本是 “rebuild the program with a matching IR v2 compiler”，指向一个并不存在的工具链问题。本轮停在这一形态上的探针 20 多个：F-06 的 5 个用例、`cppA/probes/ref_member_init`、R2-18、R2-19、R2-20、R2-21、F-07 的合法嵌套形等 | 前端 lowering 的缺陷最终以「IR 校验失败」的面目出现，agent 拿不到源位置，也不知道该改哪 | IR 校验失败时带回产生该值的源位置（lowering 时给指令挂 span）；help 改成「这是编译器内部错误，请报告」 | F-06 的 5 个用例的错误带源位置 | 复核 B2、B13 间接成立；其余编排者实跑 |
| R2-33 | 可读性 | P2 | `crates/utiny-frontend-cpp/src/sema/collect_item.rs:131-142` | **`4d83b22` 提交**。已实跑（cppA）：按类名 `FMT_COMPILE_STRING` 特判，`:141-142` 是空的 then 分支；`docs/` 里检索不到这条特判的依据 | 针对单个库的硬编码进了编译器前端 | 删除特判，或写成带规格依据的通用规则 | 同探针行为不变且 `docs/` 有记录 | 未复核（cppA 分片） |
| R2-34 | 鲁棒性 | P2 | `UNKNOWN`（C 前端整型强制转换的操作数检查） | **HEAD 既有**。已实跑（bl 发现；编排者在 `39856cc` 与实况上复跑）：`(unsigned long)arr`（`arr` 是 `int[4]`）→ `main.c:4:23: error[E-TYPE-ASSIGN]: incompatible types: cannot convert int[4] to unsigned long`；`cc -std=c11 -Wall -Wextra` exit 0、零警告 | 合法 C 被拒（数组到指针的转换在强制转换的操作数里没有发生） | 强制转换的操作数先做数组到指针的退化 | 同探针 `check` exit 0 | 编排者两版复跑 |
| R2-35 | 鲁棒性 | P2 | `crates/utiny-frontend-c/src/c11/body/lower_stdio_call_fn.rs:17-39`（`printf`）、`:41-71`（`fprintf`） | **HEAD 既有**。已实跑（bl 发现；编排者在 `39856cc` 与实况上复跑）：探针 `orch/probes/pf/a_two_ints`、`b_llx_lu`：`printf("%d %d\n", 1, 2)`、`printf("%llx %lu\n", 0xdeadbeefcafeULL, 4294967296UL)` → `main.c:4:5: error[E-C11-CALL-TYPE]: unsupported variadic printf argument count`，VM `build` 与 native `build` 都 exit 1；`cc` 打印 `1 2`、`deadbeefcafe 4294967296`。白名单的形态：`printf` 与 `fprintf` 只接受「格式串 + 至多 1 个变参」，`sprintf` 接受 0、1、3 个变参（`:73-95`）。c-expat 5 条 error 里的 4 条就是它 | 两个以上变参的 `printf`/`fprintf` 不可用，真实 C 库普遍这么写 | 按格式串支持任意个数的变参 | 同探针 exit 0 且输出与 `cc` 一致 | 编排者两版复跑 |
| R2-36 | 鲁棒性 | P2 | `crates/utiny-ir/src/v2/vm/limits.rs:25` | 已实跑（bl）：VM 步数预算默认 1,000,000，CLI `--max-steps` 上限 10,000,000；100 万次迭代的循环在顶格预算下仍报 `E-VM-BUDGET`（每次迭代 ≥ 10 步） | 百万次迭代量级的程序在 VM 上跑不完 | 提高上限；`E-VM-BUDGET` 的 help 里写明 `--max-steps` 与预算的关系 | 同探针在默认或顶格预算下跑完 | 未复核（bl 分片） |
| R2-37 | 鲁棒性 | P2 | `crates/utiny-frontend-go/src/go1/body/skip_failed_expr_tail.rs:203-205` | 相对 `39856cc` 未对比。已实跑（poly）：函数体内的 `const ( x = iota; y )` 不被解析 | 合法 Go 被拒 | 支持函数体内的分组常量 | 同探针 `check` exit 0 | 未复核（poly 分片） |
| R2-38 | 鲁棒性 | P2 | `UNKNOWN`（Python 检查器；分片给的 `checker/check_expr.rs` 没有行号） | 相对 `39856cc` 未对比。已实跑（poly）：`"%d-%s" % (7, "x")` → `check` 零诊断，运行期 `E-VM-DYN-TYPE: expected numeric operand` | 程序在编译期被放行、运行期才失败，诊断不指向格式化表达式 | 检查期识别 `%` 格式化 | 同探针 `check` exit 0 且运行结果与 python3 一致 | 未复核（poly 分片） |
| R2-39 | 鲁棒性 | P2 | `crates/utiny-frontend-cpp/src/lower/lower_store.rs:255-257` | 已实跑（cppB）：`Pointer→int` 以 `CastMode::PtrToPtr` 发射 → `error[E-IR-Cast]`；本轮新加的 `IntToPtr` 分支使最后一个分支成了死代码（未提交改动触及的文件，问题既有） | 合法 C++（指针转整数）被拒 | 按 `CastMode::PtrToInt` 发射 | 同探针 `check` exit 0 | 未复核（cppB 分片） |
| R2-40 | 鲁棒性 | P2 | `crates/utiny-frontend-cpp/src/parser/max_parse_depth.rs:4`（上限 96）、`sema/instantiate_class_or_alias_template.rs:69`（上限 64） | **HEAD 既有**。已实跑（cppA 发现；编排者复跑类嵌套形）：`struct S0 { struct S1 { … int x; … } };` 嵌套 1e4 层 → exit 134 栈溢出（`39856cc` 与实况一致）；`clang++ -std=c++20 -fsyntax-only` 在同一输入上也崩溃（退出码 1，`Illegal instruction: 4`），所以不按「参考工具链通过」计。模板实参 `A<A<…>>` 1e4 层 → exit 124、1e5 层 → exit 134（分片实跑，未复核） | 病态输入让编译器崩溃；参考工具链同样崩溃，定 P2 | 解析与实例化共用一个深度计数并在入口拒绝 | 同探针返回带位置的深度超限诊断 | 类嵌套形编排者两版复跑 |
| R2-41 | 鲁棒性 | P2 | `UNKNOWN`（`E-IR-AGGREGATE-SIZE` 的检查点）；夹具位置 `acceptance/lang-fixtures/c-lz4/src/lz4hc.h:207:24`、`:224` | 已实跑（cstd，复核 C7）：c-lz4 `check` exit 1，2 × `E-IR-AGGREGATE-SIZE: fixed array exceeds 64 KiB`；VM 与 native 都被拒；`SOURCE.md` 记录 `cc` 可编译 | 压缩与哈希库常用的大查找表放不进 64 KiB | 裁决 31 已定：提高上限，超限时给带位置的诊断与 help | c-lz4 `check` exit 0 | 复核 C7 成立 |

### 2.4 P3（建议）

| ID | 维度 | 严重度 | 位置 | 证据 | 影响 | 修复方向 | 验证方式 | 复核 |
|---|---|---|---|---|---|---|---|---|
| R2-42 | 可读性 | P3 | `tests/cpp_anon_agg.rs:1-19`；`tests/lir_p2_1b_slice.rs:187-191`；`crates/utiny-frontend-cpp/src/lower/lower_globals.rs:11-13`；`crates/utiny-backend/src/c11/emit.rs`（文件头注）；`tests/crate_file_oversize/mod.rs:17-25` | 已实跑（cppA、cppB、bl、repo）：头注宣称覆盖三种匿名聚合能力而 5 个用例全红；`#[ignore]` 的理由已过期（= F-56）；注释称与 C11 车道同构，实际 C++ 在每个函数入口全量物化全部全局变量；头注写 “runs exactly like the utiny VM”，实际对 `_Complex` 报 `E-LIR-UNSUPPORTED-INST`；豁免理由写 “Cap 716→728”，常量是 733 | 注释与代码脱节 | 改注释 | — | 四个分片 |
| R2-43 | 演进遗留与技术债 | P3 | `acceptance/lang-fixtures/README.md`（go-gods、go-uuid 两行） | 已实跑（poly）：README 写 16 / 16，实测 64 / 17 | 夹具说明的数字过期 | 改 README | — | 未复核（poly 分片） |
| R2-44 | 鲁棒性 | P3 | `UNKNOWN` | 已实跑（cstd）：VLA 的声明与访问通过，但 `sizeof(vla)` 报 incomplete type；宏 `__STDC_NO_VLA__` 未定义 | VLA 支持不完整 | 补 `sizeof`；按是否支持定义 `__STDC_NO_VLA__` | — | 未复核（cstd 分片） |
| R2-45 | 鲁棒性 | P3 | `UNKNOWN`（cpreproc 的 `#if` 求值） | 已实跑（cstd）：`#if 0 && 1/0` 报除零；`cc` 短路通过（C11 6.10.1p4） | 被屏蔽的代码里的表达式仍被求值 | 短路求值 | — | 未复核（cstd 分片） |
| R2-46 | 鲁棒性 | P3 | `crates/utiny-frontend-cpp/src/sema/emit_error_with_related.rs:227-263` | 已实跑（cppA）：前向声明的 constexpr 函数、定义在后，合法程序被拒 | 合法 C++ 被拒 | 延迟到定义可见时再求值 | — | 未复核（cppA 分片） |
| R2-47 | 高性能 | P3 | `crates/utiny-frontend-c/src/c11/body/lower_expr/literal.rs:48-54` | 已实跑（bl）：字符串字面量按出现点分配、不合并；`(s1 == s2) ? 1 : 0` 得 15，`cc` 得 16（未规定行为，不算违反） | 字面量多的程序多占内存 | 合并相同的字符串字面量 | — | 未复核（bl 分片） |
| R2-48 | 鲁棒性 | P3 | `UNKNOWN` | 已实跑（poly）：Rust 内联格式实参 `println!("m {a}")` 被拒且提示方向相反；`wrapping_add`、`checked_add` 没有 | Rust 常用写法不可用 | 补内联格式实参与这两个方法 | — | 未复核（poly 分片） |
| R2-49 | 高性能 | P3 | `crates/utiny-frontend-c/src/adapters/c11_v2_frontend.rs:69-115`、`crates/utiny-driver/src/parallel/unit.rs:78-102` | 已实跑（parity，r2 快照二进制，3 次取中位）：c-expat 暖增量 `check` 1.34 秒，`--full --jobs 1` 0.84 秒；暖增量 `build` 2.45 秒，`--full --jobs 1` 1.26 秒；`--jobs 8` 0.70 秒 | 增量路径比全量还慢（在这个夹具上） | 找出暖路径多做的功 | — | parity 分片；两个分片的暖 `build` 数字不一致（1.66 对 2.45 秒），原因 `UNKNOWN` |
| R2-50 | 演进遗留与技术债 | P3 | `crates/utiny-driver/src/cache/trim_disk_fn.rs:7,22`、`cache/body_access.rs:245-247` | 代码证据，**未实跑**（parity）：v1 词法缓存的淘汰用常量 64 MiB，`--cache-max-bytes` 只管 v3 | 用户给的缓存上限对一部分缓存不生效 | 让 v1 也读 `--cache-max-bytes` | 构造超过 64 MiB 的 v1 缓存场景 | 未实跑（parity 分片） |
| R2-51 | 演进遗留与技术债 | P3 | `crates/utiny-driver/src/parallel/package_interfaces.rs:51-53` | 代码证据，**未实跑**（parity）：WholeProjectV2 且 `package_interfaces` 为空时，v3 缓存配额从不执行 | 缓存可能无限增长 | 空表时也执行配额 | — | 未实跑（parity 分片） |
| R2-52 | 可维护性 | P3 | `UNKNOWN` | 测试缺口（cppA）：函数模板的非类型默认实参链 `template<int N, int M = N*2>` 没有用例 | — | 补用例 | — | 未复核（cppA 分片） |
| R2-53 | 鲁棒性 | P3 | `UNKNOWN`（fall-through 标记的识别表）；`utiny explain W-C11-SWITCH-FALLTHROUGH` 的规则文本 | 已实跑（编排者，实况二进制；探针 `orch/probes/fall`、`fallmark/a..f`）：`/* fallthrough */`、`// fallthrough`、`/*FALLTHROUGH*/` 被识别；`/* fall through */` 与 `/* FALLTHRU */` 不被识别（clang、gcc 的 `-Wimplicit-fallthrough` 都识别）；c-expat 的 `W-C11-SWITCH-FALLTHROUGH` 报在 `src/siphash.h:237:6`、`240:6`、`243:6`，都落在 `/* fall through */` 注释行上；`__attribute__((fallthrough));` → `error[E-C11-DECLARATION]: function __attribute__ is not declared at this point`，exit 1 | 常见写法被误报；标准属性被硬拒 | 补全标记表；识别 fallthrough 属性 | 同探针零误报 | 编排者实跑 |

### 2.5 八维度汇总

| 维度 | 条数 | 条目 |
|---|---|---|
| 可扩展性 | 0 | 本轮无新发现；上一轮 F-42、F-46 仍在 |
| 可维护性 | 2 | R2-24、R2-52 |
| 可读性 | 2 | R2-33、R2-42 |
| 鲁棒性 | 37 | P0 全部 8 条；P1 的 R2-10、R2-11、R2-13、R2-14、R2-15、R2-17、R2-18、R2-19、R2-20、R2-21；P2 的 R2-26 至 R2-31、R2-34 至 R2-41；P3 的 R2-44、R2-45、R2-46、R2-48、R2-53 |
| 高性能 | 3 | R2-16（P1）、R2-47、R2-49 |
| 可观测性 | 0 | 本轮无新发现；上一轮 F-19、F-22、F-64 仍在 |
| AI 友好 | 2 | R2-12、R2-32 |
| 演进遗留与技术债 | 7 | R2-09、R2-22、R2-23、R2-25、R2-43、R2-50、R2-51 |

### 2.6 清理类清单（只列不删）

只有第 1 项是经复核确证的「无用项」，其余属于重复或可疑代码，登记待批。

1. `DiagnosticBag::truncate`：`crates/utiny-core/src/diagnostic_bag.rs:136-140`，全仓零调用（复核 C8 成立）。删掉，或接入 R2-17 的投机流，需要裁决。
2. `crates/utiny-frontend-cpp/src/sema/eval_const_block.rs:224`：重复的 `collect_ops_rec` 调用。
3. 本轮新增的三处重复代码块：`sema/eval_const_block.rs:223-224`；`sema/resolve_named_type.rs:36-55` 对 `:67-79`；`sema/eval_const_inner.rs:60-75` 对 `sema/eval_const_vt.rs:22-37`。
4. `crates/utiny-frontend-cpp/src/check_expr/field_of.rs:279-320` 与 `check_expr/instantiate_generic_lambda.rs:451-491` 约 25 行重复（行号取自 `4d83b22`，实况可能已漂移）。
5. `crates/utiny-frontend-cpp/src/check_expr/to_string_type.rs:85-97`：重载排序循环的第三份拷贝。
6. `crates/utiny-frontend-cpp/src/check_expr/overload_helpers.rs:16`：残缺的文档注释。
7. `crates/utiny-frontend-cpp/src/check/stmt.rs:203`：`retain` 会删掉任何以 `::x` 结尾的全局符号名（分片报告为 `:200-203`，编排者核对到语句在 `:203`）；这更像缺陷而不是清理项，未构造复现。
8. 上一轮登记、本轮仍在的：F-32（80 个测试文件各自复制 `struct TempProject`）、F-53、F-57、F-60。
9. `scripts/refactor/`（裁决 19：归档）仍在；实况树里还有被忽略的 `scripts/__pycache__`。
10. 夹具缺清单（**待补证，不是代码债**）：`acceptance/lang-fixtures/{go-gods,go-uuid,rust-serde,cpp-nlohmann}` 没有 `project.json`，cpp-nlohmann 还缺 `main.cpp`。

## 3 上一轮发现的逐条状态

对照 `docs/reviews/2026-12-12-multiagent-readonly-review.md` 的 71 条。**已修复 0、部分修复 2（F-11、F-34）、不复现 1（F-49）、漂移 3（F-05、F-06、F-29）、仍在 65。** 一条定级变化：F-71 由 P3 升 P2；另建议 F-50 由 P2 升 P1。三条是编排者对上一轮表述的更正：F-36、F-52、F-56。

### 3.1 71 条

| ID | 上一轮定级 → 本轮状态 | 新锚点上的证据 | 复核方 |
|---|---|---|---|
| F-01 | P0 → 仍在，**已随 `4d83b22` 提交** | 探针 `orch/probes/f01`（`float _Complex` 与 `double _Complex` 互转）：五版 `build` 都 exit 0、`.utir` 摘要相同 `07ab981b6e66…`；`39856cc` `run` exit 0 `language_result: 0`（与 `cc` 一致）；上一轮快照、`4d83b22`、r2 快照、实况都 `run` exit 101 `cast_helpers.rs:169:14: entered unreachable code: verified cast combination`。`bl/probes/m1c` 同形（`39856cc` 得 121）；`tests/m1_scalars.rs` 2 个测试仍红 | 编排者五版复跑；复核 A1；bl |
| F-02 | P0 → 仍在 | 探针 `orch/probes/f02`：四版 `run` 都 `language_result: 1`（`cc` 3）。同根因扩大到文件作用域（R2-01）与 C++（R2-02） | 编排者；复核 A2；cstd |
| F-03 | P0 → 仍在，**已随 `4d83b22` 提交** | 探针 `orch/probes/f03`：`39856cc` 是 `E-TYPE-ARRAY-LENGTH` 拒绝；上一轮快照起 `check` exit 0（只剩 `main.c:5:9: warning[W-CONST-CONDITION]`），`run` 得 999（应为 44） | 编排者；复核 A3；cstd |
| F-04 | P0 → 仍在，**有新事实** | 探针 `orch/probes/f04x`，编排者在实况 + `39856cc` 上再复现一次：实况冷 `check` exit 0 写出 `.utmod`；`39856cc` 暖 `check` **exit 0**；`39856cc` `--full` exit 1（2 × `E-TYPE-ARRAY-LENGTH`）。编排者解析了 `.utmod`：信封 `utiny.mod.v1` 的顶层字段只有 `format`、`abi_id`、`abi_version`、`abi_digest`、`payload_digest`、`module`，**没有编译器身份字段**（文件内检索不到 “build”“compiler”“UTINY”；一个分片报告的 `compiler_build_id: "dev"` 在文件里不存在）。`UTINY_BUILD_ID` 全仓只在 `crates/utiny-driver/src/outcomes.rs:17` 出现。裁决 2（构建身份入键）未执行。本轮有了「两版都接受、IR 不同」的实例：R2-22 的 8 个探针 | 编排者；复核 A4；parity |
| F-05 | P1 → **漂移**（方向相反） | 探针 `orch/probes/f05a`（只 `#include <unistd.h>`）：`39856cc` `check` exit 1 `E-UNSUPPORTED-FEATURE`，上一轮快照起 `check` exit 0。`f05b`（调用 `getpid()`）：`check` exit 1 `main.c:8:1: error[E-LINK-UNRESOLVED-SYMBOL]: unresolved external symbol "getpid"`，而 `build --target native --emit exe` **exit 0 且产物可运行**（VM `build` exit 1）。`tests/v03_m4_virtual_stdlib.rs` 1 个测试仍红。上一轮的 UNKNOWN（native 能否链接）已解：能。裁决 3 未执行 | 编排者；复核 B1；cstd |
| F-06 | P1 → **漂移**，已随 `4d83b22` 提交 | 5 个测试仍红；失败形态从带位置的 `E-CPP-BIND` 变成无位置的 `E-IR-SHAPE` / `E-IR-TYPE`（见 1.2 的失败清单）；clippy 的 unused import 已消失。直接根因见 R2-20 | 全量测试实跑；cppA；cppB；复核 B2 |
| F-07 | P1 → 仍在，证据加强 | 探针 `orch/probes/f07`：截断形 n ≤ 400 → `main.c:N:9: error[E-C11-SYNTAX]: expected symbol ;`，n ≥ 450 → exit 134。**合法形**（`clang -std=c11 -fsyntax-only` n=800 通过）n ≤ 820 → `error[E-IR-TYPE-DEPTH]: type nesting depth exceeds maximum limit of 64`，无位置；n ≥ 830 → exit 134。两个新二进制一致 | 编排者；复核 B3 |
| F-08 | P1 → 仍在 | `poly/probes/deep/py`、`deep/rs` exit 134；`deep/go` `E-GO1-SYNTAX`。护栏不覆盖的新形状见 R2-14 | poly；复核 B4 |
| F-09 | P1 → 仍在 | `llms-full.txt`、`llms.txt` 两轮逐字节相同（sha256 `29447243…`、`2307abb7…`）。探针 `orch/probes/f09`（`llms-full.txt:183` 的清单原文）→ exit 2 `error[E-MANIFEST-DECODE]: unknown field \`profile\`` | 编排者；repo；复核 B5 |
| F-10 | P1 → 仍在 | 探针 `orch/probes/f10`：VM 目标下 `build --emit exe`、`--emit obj`、`--emit llvm-ir`、`--backend llvm-ir`、`--backend c11-emit` 全部 exit 0，写出的文件与不带选项的产物逐字节相同（JSON IR）；`--target native --emit c11` 才是硬拒绝 `E-NATIVE-EMIT-UNSUPPORTED` | 编排者；复核 B6（字节数未复测） |
| F-11 | P2 → **部分修复** | `crates/utiny-ir/src/v2/inst.rs` 733 行，等于测试表上限（`tests/crate_file_oversize/mod.rs:17`）；`docs/INSTANCE.md:62` 仍写「703 行 … 只可变短」。T12 拆分未执行（裁决 6 反向） | parity；repo；复核 C10 |
| F-12 | P2 → 仍在 | 探针 `cstd/probes/f12`、`f12rev`：`2 + a` → `E-IR-TYPE`，无位置 | cstd |
| F-13 | P2 → 仍在，计数漂移 | cpp-fmt 在 `--max-errors 1024` 下 546 error（上一轮 1006）；cpp-nlohmann 夹具缺清单，默认不可测（R2-23） | cstd；cppA；复核 C7 |
| F-14 | P2 → 仍在 | anyhow 的 `compile_error!` → `E-RUST-SYNTAX`；serde 64 条 `E-RUST-SYNTAX`；`crates/utiny-frontend-rust/src/macro_expand/max_macro_depth.rs:109-131` 白名单 21 项 | poly |
| F-15 | P2 → 仍在 | `poly/probes/f15-py2` | poly |
| F-16 | P2 → 仍在 | `cstd/probes/f16` | cstd |
| F-17 | P2 → 仍在 | `bl` 复跑：`run` 报 `E-VM-DANGLING-PTR`，span 写 `main.c:112..117` 而程序只有 11 行。裁决 10 未执行 | bl |
| F-18 | P2 → 仍在 | `docs/quickstart.md` 未变 | repo |
| F-19 | P2 → 仍在 | `query symbols --naem` 仍被静默忽略 | repo |
| F-20 | P2 → 仍在 | `cstd/probes/f20`；编排者复跑 F-04 探针时又见一例：profile 是 `c11/0.3`，`E-TYPE-ARRAY-LENGTH` 的 help 写 “check the C11 source against c11/0.2 rules” | cstd；编排者 |
| F-21 | P2 → 仍在 | `check --help` 仍列 `--profile`、`--target`、`--target-triple`。裁决 9 未执行 | repo |
| F-22 | P2 → 仍在 | `llms-full.txt` 未变 | repo |
| F-23 | P2 → 仍在 | 探针 `orch/probes/f23`（编排者）：Go `conut()` → `E-GO1-BIND unknown function "conut"`，`add("a",1)` → `E-CHECK-CONST-OVERFLOW`；C `conut()` → `E-C11-DECLARATION`；Python 实参个数与未定义名。`expected`、`actual` 多为 null，`suggestion` 全为 null | 编排者 |
| F-24 | P2 → 仍在 | `docs/constitution.md:57` 的 C8.5 未修订。裁决 7 未执行 | repo |
| F-25 | P2 → 仍在 | SPEC-ABI-001 的状态未改 | repo |
| F-26 | P2 → 仍在，更过期 | `docs/INSTANCE.md:24` 仍写「现行分支 `refactor/driver-process-launcher`；全量门禁基线 143 结果块 / 892 passed / 0 failed / 1 ignored（2026-12-09 实测）」；实况是 `main`、164 个测试二进制、1048 通过 / 8 失败 | 编排者 |
| F-27 | P2 → 仍在 | `docs/INSTANCE.md` 仍 72 行， INSTANCE 的 M3 / SP1 校验仍失败 | 编排者 |
| F-28 | P2 → 仍在 | posttool 钩子的豁免表未改。裁决 13 未执行 | repo |
| F-29 | P2 → **漂移** | 代码未变；pretool 的保护范围未扩大；报告里举的示例路径 `tools/utiny-mcp/Cargo.toml` 随未提交删除从磁盘消失。裁决 18 未执行 | repo |
| F-30 | P2 → 仍在 | wasm32 门缺 wasm-ld | repo |
| F-31 | P2 → 仍在 | R8 缺第四道门的命令 | repo |
| F-32 | P2 → 仍在 | `struct TempProject` 在 80 个测试文件里各有一份；`tests/cpp_anon_agg.rs:27-59` 自带 45 行 | cppB |
| F-33 | P2 → 仍在 | 上一轮点名的 5 个测试文件已随 `4d83b22` 提交，仍无 `TEST-*` ID；新增的 `tests/cpp_friend_function.rs` 同样没有（R2-24） | repo |
| F-34 | P2 → **部分修复** | `crates/utiny-ir/src/v2/verify/helpers.rs:174-184` 的 `pop_expect` 消息现在带 expected/actual 的 TypeId；`StrToPtr`、`IntToPtr` 在 tests 里仍零覆盖；`"spans":[]` 未变 | cppB；parity |
| F-35 | P2 → 仍在 | F-01 仍是 `unreachable` 被触发的实例 | bl |
| F-36 | P2 → 仍在（更正） | Rust 的重复 `fn` 仍被静默接受（`crates/utiny-frontend-rust/src/sema/register_uses.rs:261` 的 `scope.fns.insert` 覆盖）。**更正**：上一轮把 Python 的重复 `def` 并列成缺陷是错的——Python 里重复定义是合法语义，utiny 取后者，与 python3 一致（编排者核对：VM `2`，python3 `2`） | poly；复核 C4 |
| F-37 | P2 → 仍在 | `poly/probes/f37-go` | poly |
| F-38 | P2 → 仍在 | `poly/probes/f38-pymisc` | poly |
| F-39 | P2 → 仍在 | 第 1 种形态复跑仍在；第 2 种形态本轮未复跑，`UNKNOWN` | poly |
| F-40 | P2 → 仍在 | 实跑：`build` 失败后，旧的 4198 字节产物原样留在 `--out`。裁决 11 未执行 | parity |
| F-41 | P2 → 仍在 | 实跑：`--cc ./sleepy-cc.sh` → 外层 `timeout 30` 杀掉，exit 124，编译器自己没有给出任何诊断 | bl |
| F-42 | P2 → 仍在 | 新增一门语言要改的位置仍是 14 处 | repo |
| F-43 | P2 → 仍在 | C 前端仍未接入公共护栏 | cstd |
| F-44 | P2 → 仍在，**裁决 21 被反向执行** | `<filesystem>` 注册仍在 `crates/utiny-stdlib/src/cpp20_stdlib/virtual_cpp20_headers_fn.rs:178-179`；`:183-184` 新增了 `<experimental/filesystem>` | 编排者 |
| F-45 | P2 → 仍在 | `cstd/probes/f45`、`f45b` | cstd |
| F-46 | P2 → 仍在 | driver 的语言表未迁入前端。裁决 12 未执行 | parity |
| F-47 | P2 → 仍在 | `cstd/probes/f47` | cstd |
| F-48 | P2 → 仍在 | `struct __attribute__((packed)) S { … }` → `error[E-TYPE-STRUCT-FIELD]: incomplete or recursive struct __attribute__`（`crates/utiny-frontend-c/src/c11/parse_declaration_attribute_fn.rs:26-27`）。裁决 14 未执行 | repo |
| F-49 | P2 → **不复现，建议撤销** | 编排者在 `39856cc` 与实况上各跑四种形态（`check --definitely-not-a-flag`、`--error-format json check --definitely-not-a-flag`、清单不存在及其 JSON 形态）：全部 exit 2、stdout 为空、文本都在 stderr，与 `llms-full.txt:142-144` 一致。上一轮「`E-CLI-USAGE` 走 stdout」的说法在 `39856cc` 二进制上不能复现 | 编排者；复核 C1 不成立 |
| F-50 | P2 → 仍在，**建议升 P1** | `scripts/self-check.sh:29` 只跑 `--test schema_self_check`，`:33` 只跑 `--test llms_txt_sync`；三份含 8 个失败测试的树上 self-check 都 PASS，提交说明据此写 “R7 self-check PASS”（= R2-09 的一部分）。裁决 13 未执行 | repo；复核 B8 |
| F-51 | P3 → 仍在 | `(int)1e30`：普通 `run` exit 1 `E-VM-FLOAT-TO-INT`；加 `--explore-concurrency --explore-max-schedules 8` 后 exit 0 且 `explored=1 completed=1` | bl |
| F-52 | P3 → 仍在（影响改写） | `crates/utiny-ir/src/v2/vm/limits.rs:3` 默认预算 16 MiB；`v2/memory/lifecycle.rs` 是严格大于才拒绝。按 1 字节分配算，2^24 个恰好用满预算、再多的会被预算拒绝，所以 24 位 `alloc_id` 的回绕在现有预算下**构造不出来**。保留为设计上的脆弱点，建议并入 F-17 的处置 | bl；复核 C3 |
| F-53 | P3 → 仍在 | `crates/utiny-frontend-python/src/checker/check_project_fn.rs:233-234` 的双调用逐字还在 | poly；cppB |
| F-54 | P3 → 仍在 | 机制锚点 `crates/utiny-frontend-rust/src/compile_rust_unit_fn.rs:129-132`：`has_errors` 早退，`borrowck_all()` 不执行 | poly |
| F-55 | P3 → 仍在，计数漂移 | `E-GO1-PACKAGE` 77 → 64 条；误导性文案在 `crates/utiny-frontend-go/src/go1/packages/import_spec.rs:139` | poly |
| F-56 | P3 → 仍在（更正） | 用户定义的析构在 VM 里可以执行且语义正确（`cppB` 的 `dtor4` 与 `clang++` 一致）；`dtor1`、`dtor2` 的差异来自每个函数入口重建全局变量（R2-02）。裁决 22 未落地 | cppB；复核 C5 |
| F-57 | P3 → 仍在 | 6 处硬编码原位 | bl |
| F-58 | P3 → 仍在 | 实跑：把侧表 `__ut_alloc_c0` 的 `class_id` 从 0 改成 5，`run --artifact` 仍 exit 0，`artifact_digest` 不变 | parity |
| F-59 | P3 → 仍在 | Python 只覆盖 `compile_project`，panic 路径潜伏 | poly |
| F-60 | P3 → 仍在 | driver 里 13 处 minilang 字面量 | poly |
| F-61 | P3 → 仍在 | py3 的新模块 | poly |
| F-62 | P3 → 仍在 | `llms-full.txt:110` 仍写 “3 target triples” | 编排者 |
| F-63 | P3 → 仍在 | query 的用法文本 | repo |
| F-64 | P3 → 仍在 | short 格式里的 `N-DIAG-TRUNCATED` | repo |
| F-65 | P3 → 仍在 | `docs/INSTANCE.md` 仍是 5 节；`docs/tasks.md` 14 处、`docs/research/unknowns.md` 4 处引用已不存在的节号 | 编排者 |
| F-66 | P3 → 仍在 | `docs/tools-compat.md:9` 的死链 | 编排者 |
| F-67 | P3 → 仍在 | 两份 DEPRECATED 规格仍在活跃目录。裁决 20 未执行 | repo |
| F-68 | P3 → 仍在 | `Cargo.toml:53` 的版本仍是 0.1.0，`utiny --version` 输出 `utiny 0.1.0` | repo |
| F-69 | P3 → 仍在 | `check` 的 `--help` 块 | repo |
| F-70 | P3 → 仍在 | `_Pragma` 的注释与测试 | cstd |
| F-71 | P3 → **P2，坐实，已随 `4d83b22` 提交** | 探针 `verify/probes/c2/f71`：清单里列着 `broken.c`（`int broken( { this is not C`），它只被 `#if 0` 里的 `#include "broken.c"` 引用。`39856cc` `check` exit 1 `error[E-C11-SYNTAX]`（与 `cc` 逐文件的结果一致：`main.c` 0、`broken.c` 1）；`4d83b22` 与实况 `check` **exit 0、零诊断**——清单里的文件被静默跳过。锚点 `crates/utiny-frontend-c/src/adapters/c11_unit_inlining_fn.rs:38-63`（逐行识别 `#include "x.c"`，不看条件编译） | cstd；复核 C2；编排者 |

### 3.2 22 项裁决的执行状态

| # | 裁决（2026-12-12） | 执行状态 | 依据 |
|---|---|---|---|
| 1 | F-04 定为 P0 | 记录型，已兑现 | F-04 仍是 P0 |
| 2 | F-04 的修法：构建身份入键 | **未执行** | `.utmod` 信封没有编译器身份字段；`UTINY_BUILD_ID` 全仓只有一处 |
| 3 | POSIX 头：保留声明头，调用点报 `E-UNSUPPORTED-FEATURE` | **未执行** | 调用 `getpid()` 仍是 `E-LINK-UNRESOLVED-SYMBOL`，而 native 实际能链接（F-05） |
| 4 | 修完再整树提交（F-01、F-03、匿名聚合、R7 全绿后提交） | **反向执行** | `4d83b22` 在 F-01、F-03 仍在、5 个匿名聚合测试红、8 个测试失败的状态下提交。裁决 24 已定：向前修 |
| 5 | C 的 `static` 局部变量：先止损再实现 | **未执行** | F-02 仍在；同根因的范围比上一轮知道的大（R2-01、R2-02） |
| 6 | 执行 T12 拆分 `inst.rs`，登记值降到实际值 | **反向执行** | 上限 728 → 729 → 733；`docs/INSTANCE.md:62` 仍写 703 |
| 7 | 修订宪法 C8.5；INSTANCE Gate 表补 T22 记录 | **未执行** | F-24、F-25 |
| 8 | `tools/utiny-mcp` 写明边界，留在仓库 | **未执行**，且工作区里有 7 个未提交删除 | 裁决 23：恢复（尚未执行） |
| 9 | `check` 的三个幻影选项按 help 接线（先补规格依据） | **未执行** | `check --help` 仍列 `--profile`、`--target`、`--target-triple` |
| 10 | IntToPtr 保留代次编码 | **未执行** | F-17 仍在 |
| 11 | 构建失败时明确提示旧产物 | **未执行** | F-40 仍在 |
| 12 | driver 的语言表迁入前端 | **未执行** | F-46 |
| 13 | hooks 与 self-check 定为门禁 | **未执行** | self-check 在三份红树上 PASS（F-50） |
| 14 | 影响布局的属性报不支持 | **未执行** | F-48 |
| 15 | F-12 定为 P2 | 记录型，已兑现 | — |
| 16 | F-13 定为 P2 | 记录型，已兑现 | — |
| 17 | 审查报告等 R7 全绿再提交 | **前置条件不成立** | 上一轮报告已随 `4d83b22` 入库（逐字节一致），而该提交的 R7 是红的；本文件继续不提交，等裁决 24 的转绿完成 |
| 18 | hooks 补 CI 等价门 | **未执行** | F-29 |
| 19 | `scripts/refactor/` 归档 | **未执行** | 实况树里仍有 `scripts/refactor/` |
| 20 | 两份 DEPRECATED 规格移入 `deprecated/` | **未执行** | F-67 |
| 21 | 删除 `<filesystem>` 的注册 | **反向执行** | 注册仍在，并新增了 `<experimental/filesystem>` |
| 22 | F-56：立项实现 C++ RAII 析构 | **未执行** | 没有对应的任务记录；`#[ignore]` 仍在 |

另有两条与规则有关的核对结果：

- **R5 合规**：`39856cc` → `4d83b22` 没有改 `Cargo.toml`、`Cargo.lock` 与各 crate 的清单。
- **R1 缺口**：`docs/INSTANCE.md` 的 Gate 审批表里没有覆盖 FIX-01..11 的批准记录，而提交说明以它们为标题。

## 4 漂移项

两轮之间变化了的事实，本身不算发现。

| 项 | 上一轮 | 本轮 | 关联 |
|---|---|---|---|
| HEAD | `39856cc` | `4d83b22`（未推送，领先 `origin/main` 343 个提交） | — |
| 全量测试 | 155 个测试二进制，0 失败 | 164 个，8 失败 | R2-09 |
| 正式覆盖率命令 | exit 0，81.54% | exit 101，不出报告 | R2-09 |
| 工作区 | 94 个修改 + 57 个未跟踪文件 | 4 个修改 + 22 个删除 | R2-22、裁决 23 |
| `examples/`、`tools/` 目录 | 存在 | 磁盘上不存在（未提交删除） | 裁决 23：恢复（尚未执行） |
| 文档对被删路径的引用 | — | `docs/specs/SPEC-ABI-001-utiny-abi-v1.md` 12 处（`:7`、`:350`、`:445`、`:450`、`:491`、`:493`、`:516`、`:519`、`:552`、`:554`、`:581`、`:738`）；`docs/acceptance/enterprise-acceptance-plan-2026-12-11.md:101`（EAC-FUN-03 用 `--root examples/abi-c-go`）；`docs/specs/README.md:26`；`docs/tasks.md:258-261`；`docs/design/post-adr-018-ai-optimization-dag.md:68,91,199,204`。CI、tests、scripts、llms、AGENTS、CLAUDE、宪法、INSTANCE 对这 22 个路径零引用；`tests/abi_mixed_*` 自建临时工作区，不读 `examples/` | 裁决 23：恢复（尚未执行） |
| cpp-fmt 的 error 数 | 1006 | 546（`--max-errors 1024` 下） | R2-23 |
| Go 的 `E-GO1-PACKAGE` 条数 | 77 | 64 | F-55 |
| 机器可读文档 | — | `llms.txt`、`llms-full.txt` 两轮逐字节未变；提交说明里的 friend 函数、offsetof、stdalign、静态变量等新能力在其中没有对应条目（repo 分片） | F-09、F-62 |
| 发现状态 | — | F-05、F-06、F-29 漂移；F-49 不复现；F-71 坐实并升 P2 | 第 3 节 |
| 编排者对上一轮表述的更正 | — | F-36（Python 的重复 `def` 不是缺陷）、F-52（现有预算下构造不出来）、F-56（用户析构可以执行） | 第 3 节 |
| 审查锚点 | — | 工作区在 06:04–06:05 又变了 4 个文件，于是增加第三个锚点 | 1.1、R2-22 |

## 5 待裁决项与裁决记录

9 项取舍编排者不能代为决定，2026-12-13 通过对话框分三批提出（23–26、27–30、31），**9 项全部收到回答**，没有「待裁决」项。裁决编号接上一轮的 1–22。5.1 保留提问时的选项；5.2 是裁决记录；5.3 是由裁决推出、尚未执行的动作。

### 5.1 事项、选项与后果

每项的第一个选项是编排者的建议。

| # | 事项 | 关联 | 选项与后果 |
|---|---|---|---|
| 23 | 工作区里 22 个未提交删除：`tools/utiny-mcp/`（7 个文件）、`examples/abi-c-go`、`abi-cpp-c`、`abi-rust-c`（共 15 个文件）。提交说明写它们 “not from this session, left in working tree” | 裁决 8、F-29、SPEC-ABI-001、路线图 P2-2 | **(a) 恢复**：与裁决 8（「写明边界，留在仓库」）、SPEC-ABI-001 的 12 处引用、路线图 P2-2 一致；工作区只剩 4 个在途文件。**(b) 接受删除并入库**：同时修订 SPEC-ABI-001、验收计划 EAC-FUN-03、`docs/specs/README.md:26`、`docs/tasks.md`、post-adr-018 DAG，并改写裁决 8；混编 ABI 的可运行示例消失，路线图 P2-2「已修复」失去依据。**(c) 暂不处理**：保持未提交；每个新快照都带着 22 个删除，R7 之前必须再裁决 |
| 24 | 红树提交 `4d83b22`（未推送）与裁决 4、17 相悖；INSTANCE 的 Gate 表没有覆盖 FIX-01..11 的批准记录 | R2-09、裁决 4、17 | **(a) 向前修**：不回退；后续提交把 8 个红测修绿，并出一份提交说明勘误；在 INSTANCE 补 FIX-01..11 的批准记录。代价最小，且不丢已入库的工作。**(b) 推送前回退**：把该提交拆回工作区，按裁决 4 重新提交；+7898 行的改动重走一遍，本轮以它为锚点的证据作废。**(c) 保留并登记偏离**：提交不动，在 INSTANCE 记录「偏离裁决 4、17」；历史里留下一个 R7 为红的基线 |
| 25 | 裁决 6、21 被反向执行：`inst.rs` 上限 728 → 733；新增了 `<experimental/filesystem>` 注册 | F-11、F-44 | **(a) 重申原裁决**：做 T12 拆分，上限回落到登记值；删除两个 `<*filesystem>` 注册。**(b) 只修订裁决 6**：接受 `inst.rs` 现状，把 `docs/INSTANCE.md:62` 的登记值改成实际值；裁决 21 照原样执行；`inst.rs` 继续占用 300 行红线的唯一豁免。**(c) 两项都修订**：接受 733，并保留 `<filesystem>` 类注册 |
| 26 | 未提交的 4 个文件：改变了 8 个普通类程序的产物 IR，新增可执行行 37 行里 33 行零覆盖，5 个匿名聚合测试仍红 | R2-22 | **(a) 留作在途，红转绿后再提交**：补引用成员用例的红态、绿态输出与全量测试通过后再入库。**(b) 回退到 `4d83b22`**：丢弃这四个文件的修改，连同 06:04–06:05 的 lowering 改动（成员访问改走取地址再加载）。**(c) 原样提交** |
| 27 | 静默错值一族怎么推进：C/C++ 的文件作用域变量与 `static` 局部变量、`<type_traits>`、Go `fmt` 与 Rust `{:?}` 的 `<value>`、重载选择、`%llu` | R2-01 至 R2-08、F-02、裁决 5 | **(a) 先止损再实现**：全部先改成带源位置的 `E-UNSUPPORTED-FEATURE` 硬拒绝，再逐项实现。与裁决 5 一致；真实 C 库会从「静默算错」变成「被拒」。**(b) 只对 C/C++ 的可变状态止损**：全局与静态变量先拒绝；`<type_traits>`、格式化、重载、`%llu` 直接修；这几类错值在修好之前继续存在。**(c) 直接实现，不加止损**：修复期间继续静默算错 |
| 28 | `char *s = "hello";` 被拒 | R2-10 | **(a) 按 C11 接受**：实现 6.5.16.1p1 的限定符丢弃转换，不发警告（C11 没有规定要警告）。**(b) 接受并发 `W-*-CONST-DISCARD`**：C++23 起这种写法非法，警告给迁移留信号。**(c) 维持拒绝并写入规格**：登记为 `c11/0.3` 的已知限制；真实 C 代码会大面积被拒 |
| 29 | 与实跑不符的记录：提交说明里的 “all green”、“zero diagnostics”、“897->0”，证据文档里的 “159/159” | R2-09、R2-23 | **(a) 出一份日期化的勘误文件**：逐条更正，不改写原提交。**(b) 只记录在本审查里**：不另出勘误；读提交说明的人仍会拿到错误基线。**(c) 改写原证据文档** |
| 30 | 仓库自带的 c-expat、c-lz4 夹具要不要进门禁 | R2-12、R2-23、R2-35、R2-41 | **(a) 登记为「已知红」并入门禁**：把两个夹具当前的 error 数写成基线，门禁只拦「变多」；多一步、约 2 秒。**(b) 只作参考，不入门禁**：回归不会被发现（本轮的位置错位是手工跑出来的）。**(c) 修到零诊断之后再入门禁** |
| 31 | 64 KiB 的聚合大小上限（c-lz4 的 `src/lz4hc.h:207:24`、`:224` 被拒，VM 与 native 一致） | R2-41 | **(a) 提高上限，超限时给带位置的诊断与 help**：先在规格里定出数值。**(b) 维持上限**：只补 help 与规格登记；c-lz4 这类库继续不可用。**(c) 不处理** |

### 5.2 裁决记录

来源：用户 2026-12-13 在对话框里对三批共 9 个问题（23–26、27–30、31）的回答。9 项全部收到回答，没有「待裁决」项；9 项选的都是第一个选项。本表只登记裁决。裁决派生的动作（5.3）**一条都没有执行**，仓库里除本文件外没有任何改动。

| # | 事项 | 关联 | 裁决（用户，2026-12-13） | 未选方案与后果 |
|---|---|---|---|---|
| 23 | 工作区里 22 个未提交删除 | 裁决 8、F-29、SPEC-ABI-001、路线图 P2-2 | **恢复**。`tools/utiny-mcp/` 与三个 `examples/abi-*` 回到工作区，状态回到裁决 8 的「写明边界，留在仓库」 | 未选：接受删除并入库（要同步改 SPEC-ABI-001、EAC-FUN-03、`docs/specs/README.md:26`、`docs/tasks.md`、post-adr-018 DAG 与裁决 8）；暂不处理 |
| 24 | 红树提交 `4d83b22` | R2-09、裁决 4、17 | **向前修**。不回退；后续提交把 8 个红测修绿，出一份提交说明勘误，在 INSTANCE 补 FIX-01..11 的批准记录 | 未选：推送前回退（+7898 行重走，本轮证据作废）；保留并登记偏离 |
| 25 | 裁决 6、21 被反向执行 | F-11、F-44 | **重申原裁决**。做 T12 拆分，`inst.rs` 上限回落到登记值；删除两个 `<*filesystem>` 注册 | 未选：只修订裁决 6；两项都修订 |
| 26 | 未提交的 4 个文件 | R2-22 | **留作在途，转绿后再提交** | 未选：回退到 `4d83b22`；原样提交 |
| 27 | 静默错值一族 | R2-01 至 R2-08、F-02、裁决 5 | **先止损再实现**。先改成带源位置的 `E-UNSUPPORTED-FEATURE` 硬拒绝，再逐项实现 | 未选：只对 C/C++ 可变状态止损；直接实现，不加止损 |
| 28 | `char *s = "hello";` 被拒 | R2-10 | **按 C11 接受**，不发警告 | 未选：接受并发 `W-*-CONST-DISCARD`；维持拒绝并写入规格 |
| 29 | 与实跑不符的记录 | R2-09、R2-23 | **出一份日期化的勘误文件**，逐条更正，不改写原提交 | 未选：只记录在本审查；改写原证据文档 |
| 30 | c-expat、c-lz4 夹具门禁 | R2-12、R2-23、R2-35、R2-41 | **登记为「已知红」并入门禁**。以当前 error 数为基线，门禁只拦「变多」 | 未选：只作参考；修到零诊断之后再入 |
| 31 | 64 KiB 聚合大小上限 | R2-41 | **提高上限**。先在规格里定数值，超限时给带位置的诊断与 help | 未选：维持上限，只补 help 与登记；不处理 |

### 5.3 派生后续动作

由 5.2 推出，**一条都没有执行，也没有实跑**：本轮是只读审查，下面每一条都要改代码、测试或既有文档，需要另行立项。序号是建议的执行顺序，依据是表后的依赖关系。

| 序 | 动作 | 来自 | 完成判据 |
|---|---|---|---|
| 1 | 恢复 22 个被删文件（`git restore -- tools/utiny-mcp examples/abi-c-go examples/abi-cpp-c examples/abi-rust-c`）。动手前确认同一工作区里没有别的代理正在移动这几个目录 | 裁决 23 | `git status --short` 里没有 ` D` 行 |
| 2 | 把 4 个在途文件补到可提交：引用成员用例的红态与绿态输出；修聚合初始化的发射，让 `tests/cpp_anon_agg.rs` 的 5 个红测转绿；给新增的 33 行零覆盖可执行行补测试；产物 IR 变了，重验增量、并行与 `--full --jobs 1` 的字节级等价（R4） | 裁决 26、R2-20、R2-22 | `cargo test --locked --workspace --test cpp_anon_agg`、`--test incremental_parity`、`--test v03_m5_parallel_incremental` 全部通过 |
| 3 | 修剩下的 3 个红测：`tests/m1_scalars.rs` 2 个、`tests/v03_m4_virtual_stdlib.rs` 1 个 | 裁决 24、R2-09 | `cargo test --locked --workspace --all-targets` 0 失败；覆盖率命令 exit 0 并出报告 |
| 4 | 出一份日期化的勘误文件，逐条更正 R2-23 列出的记录：`all green` 实为 1048 / 8 / 1；三个 C 夹具 `zero diagnostics` 实为 c-expat 5 error、c-lz4 2 error；`897->0` 实为 cpp-fmt 546 error；`12 new integration bins` 实为新增 9 个；证据文档的 `159/159` | 裁决 24、29 | 勘误文件每条带原句、实测值与复现命令；原提交与原证据文档没有被改写 |
| 5 | 在 `docs/INSTANCE.md` 补 FIX-01..11 的 Gate 批准记录 | 裁决 24、R1 | `grep -Eq '^. G5[.]5 .* 已确认 ' docs/INSTANCE.md` |
| 6 | 做 T12 拆分，`inst.rs` 回到登记上限；删除两个 `<*filesystem>` 注册 | 裁决 25 | `docs/INSTANCE.md:62` 的登记值与实际行数一致，此后只减不增 |
| 7 | 止损 R2-01 至 R2-08 与 F-02：逐个改成带源位置的 `E-UNSUPPORTED-FEATURE`，按 R2 先写会失败的测试 | 裁决 27 | 八组探针从「exit 0 加错值」变成「exit 1 加带位置的拒绝」，VM 与 native 一致 |
| 8 | 把 c-expat、c-lz4 登记为「已知红」并入门禁，基线取止损之后的完整 error 数 | 裁决 30 | 基线见下表；error 数不变时门禁通过，变多时失败 |
| 9 | 实现 6.5.16.1p1 的限定符丢弃转换 | 裁决 28、R2-10 | 探针 `orch/probes/bl01` 的 `check` exit 0 |
| 10 | 提高聚合大小上限：规格先定数值，再实现带位置的诊断与 help | 裁决 31、R2-41 | c-lz4 的 2 条 `E-IR-AGGREGATE-SIZE` 消失，第 8 步的基线随之下调 |
| 11 | 逐项实现 R2-01 至 R2-08，以及 F-01、F-03 等未关闭的 P0 | 裁决 27 | 各自发现行的「验证方式」列 |

**依赖关系。**

- 第 8 步必须排在第 7 步之后。止损会让用到这些特性的真实代码从「静默算错」变成「被拒」：c-expat 里至少有一处文件作用域的可变变量（`src/xmlparse.c:640` 的 `unsigned int g_bytesScanned = 0;`），R2-01 的止损落地后它的 error 数会变多。此后的修复（第 9、10 步，以及 R2-11、R2-35）只允许基线下调。
- R2-07 有现成的止损形态：`39856cc` 上的 `E-CPP-OVERLOAD-AMBIGUOUS` 拒绝（见 R2-07 行）。R2-05、R2-06 编排者没有找到现成的拒绝条件——R2-05 的崩溃点 `UNKNOWN`，R2-06 错的是排序规则本身。这两条怎么止损留给实现时定，编排者没有代为决定。
- 第 2、3 步完成之前，本文件继续不提交（裁决 17 的前置条件）。

**夹具基线（已实跑，2026-12-13）。** r2b 二进制，缓存目录在仓库外，`--max-errors 1024`：

| 夹具 | `check` 退出码 | error | warning | 耗时 |
|---|---|---|---|---|
| c-expat | 1 | 5（`E-C11-CALL-TYPE` 4、`E-TYPE-ASSIGN` 1） | 434 | 2.67 秒 |
| c-lz4 | 1 | 2（都是 `E-IR-AGGREGATE-SIZE`） | 4 | 0.23 秒 |

`--max-errors` 的取值范围是 1–1024（`E-CLI-USAGE` 的原话是 “--max-errors must be between 1 and 1024”）。默认上限 64 只截掉了 warning：默认配置下 c-expat 是 5 error + 59 warning + 1 note，约 2.1 秒，5 条 error 都在。所以基线只记 error 数时用默认配置就够；连 warning 一起记时要用 `--max-errors 1024`。两个夹具合计，默认配置约 2.4 秒，上限 1024 时约 2.9 秒。

## 6 与既有审查的关系

### 6.1 相对上一轮审查报告

| 关系 | 数量 | 条目 |
|---|---|---|
| 已修复 | 0 | — |
| 部分修复 | 2 | F-11、F-34 |
| 不复现（建议撤销） | 1 | F-49 |
| 漂移 | 3 | F-05、F-06、F-29 |
| 仍在 | 65 | 见 3.1 |
| 定级变化 | 2 | F-71 由 P3 升 P2；F-50 建议由 P2 升 P1 |
| 编排者更正 | 3 | F-36、F-52、F-56 |
| 本轮新增 | 53 | R2-01 至 R2-53 |

### 6.2 相对路线图

对照 `docs/reviews/ai-friendly-optimization-roadmap-2026-12-08.md:181-209`。

| 路线图条目 | 上一轮的关系 | 本轮的关系 | 依据 |
|---|---|---|---|
| P0-1 CI 门禁与平台矩阵 | 已落地，有缺口 | 不变 | F-30、F-31 仍在 |
| P0-2 INSTANCE 瘦身 | 部分落地 | **结论漂移** | INSTANCE 仍 72 行，但基线行更过期（`docs/INSTANCE.md:24` 写 143 块 / 892 通过，实况 164 块 / 1048 通过 / 8 失败）；豁免登记 703 对实际 733；Gate 表缺 FIX-01..11 的批准记录 |
| P0-3 settings.json 钩子 | 已落地，有缺口 | 不变 | 裁决 13、18 未执行；F-28 仍在；F-29 的示例路径随未提交删除消失 |
| P0-4 JSON 诊断契约 | 基本实现，有盲点 | 盲点减少一条 | F-49 撤销；F-64、F-22 仍在 |
| P1-1 llms.txt 与 info | 基本实现，有盲点 | 不变 | F-09、F-62 仍在；新能力零同步 |
| P1-2 query 与 json-compact | **结论漂移** | 不变 | F-24、裁决 7 未执行 |
| P1-3 依赖边界门、self-check、语义改名 | 已落地，有缺口 | **缺口坐实** | `tests/frontend_crate_layout.rs`、`scripts/self-check.sh`、`tests/schema_self_check.rs` 都在；self-check 在红树上 PASS（R2-09） |
| P1-4 容器与 `--miri` | 已落地，未实跑 | 未实跑 | 本轮同样没有跑 |
| P2-1 Phase2 三方差分 | 未评估 | 未评估 | 超出只读预算 |
| P2-2 C+Go、Rust+C 混编 | **已修复** | **结论漂移** | `examples/abi-c-go`、`examples/abi-rust-c` 在工作区被删（未提交）；`tests/abi_mixed_go_c.rs`、`tests/abi_mixed_rust_c.rs` 仍在且本轮全量测试通过 |
| P2-3 utiny-query 与 frontends/common | 已落地 | 不变 | F-43 仍在 |
| P3-1 薄壳 MCP | 已落地 | **结论漂移** | `tools/utiny-mcp/` 在工作区被删（未提交）；宪法边界仍未写明（裁决 8） |
| P3-2 Phase 5 | 未评估 | 未评估 | — |
| P3-3 度量评测 | 未评估 | 未评估 | — |

## 7 UNKNOWN 与未实跑

- R2-12（c-expat 报错位置错位）的根因与最小触发条件：复核代理做了两次行区间缩减都得到正确位置，没有收敛。
- R2-05（Go native 的 `append` 崩溃）的源码行与根因。
- R2-08（`%llu`）错在字面量解析还是 VM 与 native 共用的 lowering。
- R2-16（超长字面量）的热点行；R2-27、R2-28、R2-38、R2-41、R2-44、R2-45、R2-48、R2-52、R2-53 的代码行。
- F-04 在上一轮快照（`39856cc` + 未提交改动）上是否同样中毒：未测。
- F-10 的产物字节数：1909 字节是上一轮的数字，本轮没有复测。
- cstd 分片的位掩码探针与 clang 的精确对齐。
- 两个分片量到的暖 `build` 时间不一致（1.66 秒对 2.45 秒），原因未知。
- 22 个未提交删除是谁、在什么时候做的（提交说明只说不是当次会话）。
- `39856cc` 的 81.54% 与本轮的 81.40% 是否同一口径。
- 本轮**未实跑**：Miri、容器门禁、wasm32 链接、`--jobs` 大于 32、R2-50 与 R2-51 的场景、R2-12 之外夹具上的位置准确性（只在 c-expat 上量过）。

## 附录 A 复现命令

每个二进制用自己独立的 `--cache-dir`；`run` 只接受 `--artifact`；`--error-format json` 的 JSON 行在 stderr，stdout 只有 `snapshot_id:`。

```sh
B=/tmp/utiny-review-20261213/bin-wt2/utiny   # 实况（r2b）
H=/tmp/utiny-review-20261213/bin/utiny       # 4d83b22
O=/tmp/utiny-review-20261212/bin/utiny       # 39856cc

cd /tmp/utiny-review-20261213/sb/orch/probes/f01          # 换成任何一个探针目录
"$B" check --manifest project.json --cache-dir "$(mktemp -d)" --error-format json
"$B" build --manifest project.json --out /tmp/x.utir --cache-dir "$(mktemp -d)"
"$B" run --artifact /tmp/x.utir
"$B" build --manifest project.json --target native --emit exe --out /tmp/x.bin --cache-dir "$(mktemp -d)"
/usr/bin/cc -std=c11 -o /tmp/x.ref main.c && /tmp/x.ref    # 参照
```

F-04 的五步序列（同一个缓存目录）：

```sh
cd /tmp/utiny-review-20261213/orch/probes/f04x
C=$(mktemp -d)
"$B" check --manifest project.json --cache-dir "$C"   # 新编译器，冷，exit 0
"$O" check --manifest project.json --cache-dir "$C"   # 旧编译器，暖，exit 0（应当报错）
"$O" check --manifest project.json --cache-dir "$C" --full   # exit 1
```

门禁链在三个锚点上的日志：`/tmp/utiny-review-20261213/{head,wt,wt2}-{test,fmt,clippy,selfcheck,cov,cov-skip}.log`。

## 附录 B 仓库外证据位置

全部在 `/tmp` 下，**重启后可能消失**；仓库内没有副本。

- 锚点副本：`src/`（`4d83b22`）、`wt/`（r2 快照）、`wt2/`（r2b 快照）；二进制 `bin/`、`bin-wt/`、`bin-wt2/`。
- 覆盖率参考产物：`src/lcov-skip.info`、`wt/lcov-skip.info`、`wt2/lcov-skip.info`。
- 探针：`orch/probes/`（编排者）、`sb/orch/probes/`（编排者，含 c-expat 的 `expat-check.json`）、`sb/{repo,cstd,cppA,cppB,bl,poly,parity,verify}/probes/`（各分片与复核代理）。
- 分片报告：`reports/{cppB,parity,poly}.md`；其余分片的结论只保留在编排者笔记 `MERGE-NOTES.md` 里（复核任务书是 `BRIEF-VERIFY.md`）。
- 三版差分的原始结果：`diffprobe-run-results.json`（约 793 MB）。
- 两轮之间的文件差异清单：`delta-since-r1.txt`。
