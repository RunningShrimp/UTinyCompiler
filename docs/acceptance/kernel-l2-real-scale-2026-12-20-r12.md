# L2 真实规模验证报告（Linux 7.3.8 + TinyCore 17.1）· r12 · 2026-12-20

- 集成对象：`integrate/l2-fixes-r12` @ `2ac7893`（r11 `a1f4ab8` + 17 个提交：卡 `w9m4` / `w12a` / `w12b` / `w12c` 的 15 个 cherry-pick，加编排者的 2 个回归修正 `a9e8c22` / `2ac7893`；没有合并提交）；验证分支 `verify/linux-7.3.8-tinycore-17.1` 由 `bd802af`（r11 报告）前进到合并提交（本轮代码并入）再加本报告提交；本轮标签 `l2-r12`（本地，未推送）。
- 事实来源：各卡证据目录 `fix/w9m4`、`fix/w12a`、`fix/w12b`、`fix/w12c`，集成门日志 `fix/i12/`，探针 `rp16/` 与 `rp15/`，编排者底稿 `fix/v08/`，以及第 8.8 节的证据文件。标注：**实测**＝编排者脚本量过；**卡自报并经编排者复核**＝提交说明里的数字，编排者用逐修复红态复核与全量套件独立核对过；**推断**＝有旁证但未直接量；**UNKNOWN**＝没有可靠数据。
- 执行方式：内置子代理通道仍坏（报 `Model request failed`，原因 UNKNOWN）；前几轮使用的工人根会话本轮先后停止工作。本轮四张卡（W9M-4 / W12-A / W12-B / W12-C）的 15 个提交在 16:26–21:00 间完成（W12-A 切片 A 来自先前的工人卡；其余由编排者按同一 TDD 红绿 + 提交门禁路径补齐），集成、门禁、验收、探针与报告由编排者完成。

> **L2 门禁（链接产出可引导镜像）未达成。** r12 调试二进制在 810 个 config-l3 C TU 上通过 28 个（r11 为 25，新增 3，回退 0）。r11 的墙 `__builtin_object_size`、`__builtin_strlen`、`__func__`、`&extern` 接口对象族、R6（`READ_ONCE` 函数指针）、R13（`sections.h:159`）作为错误已清零，变参调用（W12-A）落地，r11 遗留的 38 个"只有变参调用错误"的 TU 中 3 个直接通过、35 个前移到下一层真实错误。当前最宽的墙是变参函数定义（`__builtin_va_start` 含 525 个 TU、首错 189）、R11 局部结构体数组成员（462）、`__init_begin`（367）、匿名成员（u_flags 212、ubuf 130）、`__builtin_return_address`（207）、128 位整数（185）、`bpfptr.h` 匿名成员（177）、`__builtin_frame_address`（126）。集成过程抓到并修掉两处本轮引入的回归（链接器占位类型兼容、三元运算符限定符合并），并发现一处 W9M-1 暴露的既有假阳性诊断（`p->field = <const T *数组>` 被判 `E-TYPE-QUALIFIER-DISCARD`，26 个 TU、其中 5 个以它为首错，未修，见 4.5）。最终头门禁全绿。验收矩阵 780 片段 FIXED 15、BROKE 1（经 clang 实测为修正）；目标文件通道 28 个通过 check 的 TU 里产出 5 个 `.o`（EP2）。L3、L4 未开始。

## 1. 环境基线表

| 项 | 值 | 来源 |
|---|---|---|
| 宿主 | Windows 10.0.26300 x64，31.6 GB 内存（本轮早先实测空闲 14 GB）；WSL 3.0.5.0，内核 6.18.58.1-microsoft-standard-WSL2 | 实测 |
| Linux 环境 | WSL2 发行版 `Ubuntu` 26.04.1，用户 `admi`；ext4 根 1007 GB，01:13 用 192 GB 剩 765 GB | 实测 |
| 虚拟磁盘位置（更正） | Ubuntu 的 ext4 VHD 是 `F:\WSL\ext4.vhdx`（459.8 GB），落在 F: 的 ST2000DM005 SATA 机械盘（disk 0，1.9 TB，本轮空闲 1.3 TB）；**不在 C:**（r10/r11 报告沿用的记录有误） | 实测（本轮磁盘诊断） |
| Windows 盘 | F: 1.9 TB（30% 用，剩 1.3 TB）；D: 201 GB（97% 用，01:13 剩 6.3 GB，承载 `pagefile.sys`，与 F: 同块机械盘）；C: NVMe 752.6 GB（本轮早先实测剩 464.7 GB） | 实测 |
| 页缓存回收与磁盘 I/O | 本轮发现 WSL `MemoryReclaim` 周期触发 `drop_caches: 3`（10 小时 41 次），叠加 VHD 位于机械盘：空闲 fsync 60–100 ms、负载下 1.5–5 s，冷读约 7–40 MB/s。写入 `C:\Users\Administrator\.wslconfig`（`[wsl2] autoMemoryReclaim=disabled`）并 `wsl --shutdown`（22:24:49 重启）后，drop_caches 频率降到 4 小时 5 次（22:32、22:43、23:44、01:10、02:33；`.wslconfig` 是否真正生效无法确认，见 8.10），页缓存稳定在 14–15 GB；重 I/O 任务改为严格串行（验收与覆盖率并行曾使覆盖率 16 分钟只完成 11/280 个目标） | 实测 |
| Rust 工具链 | rustc 1.99.1（`RUSTUP_TOOLCHAIN=1.99.1`） | 实测（门日志） |
| 本机 C 编译器 | Ubuntu clang 21.1.8（经 `ccshim` 让 `cc` 指向它） | 实测 |
| 构建环境变量 | `CARGO_BUILD_JOBS=4`（门禁）/`6`（构建）、`CARGO_PROFILE_DEV_DEBUG=0`、`CARGO_PROFILE_TEST_DEBUG=0`、`CARGO_PROFILE_RELEASE_DEBUG=0`，每棵树单独 `CARGO_TARGET_DIR` | 沿用 r10 报告 |
| 仓库 | 主检出 `F:\workSpace-self\UTinyCompiler`（`main` @ `9d0e22b`，未动）；ext4 克隆 `/home/admi/utiny-work/UTinyCompiler`；验证分支见 8.7 | 实测 |
| 被测对象 | Linux 7.3.8 源码（探针用的是 `orch-probe/kcopy` 下的副本，Makefile 为 `VERSION = 7 PATCHLEVEL = 3 SUBLEVEL = 8`）；config-l3 配置沿用 r9 报告；TinyCore 17.1 | 实测 / 沿用 |
| 内核构建口径 | `clang -std=gnu11 --target=x86_64-linux-gnu`，三个强制包含，都在探针清单的 `forced_includes` 里 | 沿用 r9 报告 |
| 本轮二进制（最终头 `2ac7893`） | 调试 `ae0300c9fa2da45a`（53,390,104 字节，`bin/utiny-r12-dbg`，01:21:45）；发布 `63b668571153ae70`（24,880,248 字节，`bin/utiny-r12`，01:22:58） | 实测 |
| 中间二进制（已作废） | fmt 修正前的 `c58337a`：调试 `7666649966dc0530`（53,389,296 字节）、发布 `67cc0a8f7c69b61b`（24,880,168 字节）；回归修正前的 `a9e8c22`：调试 `42a3de22971fbc6b`、发布 `3afcc5109c7e0eac`。其上的 RP16/验收/覆盖率测量已被最终头上的复测取代（2.3 第 5–7 条） | 实测 |

## 2. 编排台账

### 2.1 集成轮次（r2–r7 沿用 r8 报告第 2.1 节，未重测）

| 轮次 | 头提交 | 发布二进制（字节 / sha16） | 全量测试（目标/通过/失败/忽略） | 行覆盖 |
|---|---|---|---|---|
| r8 | `2cd3f65` | 24502912 / `c0a99f530c65e43d` | 243 / 1675 / 0 / 4 | 82.18% |
| r9 | `39e44f0` | 24645360 / `4684ad43a6d06399` | 252 / 1760 / 0 / 4 | 82.28% |
| r10 | `3a57d52` | 24653760 / `b13c36985356df59` | 258 / 1784 / 0 / 4 | 82.32% |
| r11 | `a1f4ab8` | 24686400 / `157bf836679e65eb` | 268 / 1831 / 0 / 4 | 82.39% |
| r12 | `2ac7893` | 24880248 / `63b668571153ae70` | 280 / 1905 / 0 / 4（01:16:48 → 01:21:45，单次调用） | **82.42%**（131,788 / 159,900；AGENTS.md 原样的单次 `cargo llvm-cov`，385 秒，插桩下同样 280 / 1905 / 0 / 4、`could-not-compile=0`；`fix/i12/lcov-r12.info`） |

### 2.2 本轮修复卡台账（2026-12-19 16:26 – 21:00）

| 卡（分支） | 提交（卡分支） | 内容 | 集成提交 |
|---|---|---|---|
| `w9m4`（`fix/w9m4-ternary-pointer-type`） | `fa82111` | W9M-4a：条件运算符两个指针分支的结果类型按 clang 定型（修 W9L-E2 回归；`__is_constexpr`） | `4fd8a56` |
| | `a43cafd` | W9M-4b：`*` 只对函数类型基类型折叠；`typeof` 区分函数类型与函数指针对象（R6） | `3d0d1c7` |
| `w12a`（`fix/w12a-varargs-calls`） | `edc531d` | W12-A 切片 A：IR v2 变参调用指令（`CallDirectVariadic` / `CallExternVariadic` / `CallIndirectVariadic`） | `c070743` |
| | `4b767de` | W12-A2：变参调用下降、缺省实参提升、变参函数指针与函数声明；聚合体尾实参在下降前拒绝（ABI-CC-07） | `3e2d89d` |
| | `0bb6193` | docs(specs)：同步 SPEC-ABI-001 / SPEC-STD-001 的变参调用条款（用户裁决 2026-12-19） | `157338c` |
| `w12b`（`fix/w12b-builtin-object-size`） | `f3f71fe` | W12-B：函数体内 `__builtin_object_size` 的保守对象大小折叠 | `726e708` |
| `w12c`（`fix/w12c-builtin-strlen-func-name`） | `f3a1f17` | W12-C1：函数体里非字面量实参的 `__builtin_strlen` 下降成对 `strlen` 的调用 | `ca155bb` |
| | `e9549aa` | W12-C2：函数体里的预定义标识符 `__func__` 与 GNU `__FUNCTION__` | `0b4491b` |
| | `afbc3c3` | W12-C2 修正：文件作用域初始化器里的 `__func__` 保持拒绝 | `ba91122` |
| | `401391d` | W12-C3：c11-emit 把 `strlen` 交给无条件包含的 `<string.h>`，不再自写冲突原型 | `63a59e0` |
| 集成回归修正（`integrate/l2-fixes-r12`） | `a9e8c22` | 链接器把不完整记录占位类型视为不透明指针目标（W9M-3 回归修正） | 同哈希 |
| | `2ac7893` | 条件运算符 `void *` 胜出时合并两支指针的限定符（W9M-4a 回归修正；先提交为 `c58337a`，fmt 修正后 amend） | 同哈希 |

四张卡的提交都走编排者的提交门禁（300 行棘轮、卫生、fmt、构建、定向测试、这些目标上的 clippy `-D warnings`），门输出在各卡的 `gate-*.out` / `red-*.txt` / `green-*.txt`。

### 2.3 过程事件（如实）

1. **工人通道**：内置子代理通道仍报 `Model request failed`（原因 UNKNOWN）；前几轮使用的工人根会话本轮先后停止工作。W9M-1/2/3（wave 11，16:26–16:43）与 W12-A 切片 A（`edc531d`，18:10）来自失效前的工人卡；其余提交由编排者在本机接管完成，走与卡相同的 TDD 红绿与提交门禁。W12-A2 是单卡内最大的一笔改动（IR 指令、verify、LIR、VM、c11-emit、下降、测试与规格同步）。
2. **验收矩阵的 BROKE 1 是修正不是回归**：`w9e_e2`（`__is_constexpr` 用非常量操作数做 `_Static_assert` 条件）在 r11 上假通过（rc=0），r12 拒绝（rc=1）；clang 21.1.8 `-std=gnu11 -fsyntax-only` 实测 rc=1（`static assertion failed`）。r11 的 `__is_constexpr` 回归修复（W9M-4a，`4fd8a56`）使合法的 `w9e_e1` 从 1 → 0，同时把不合法的 `w9e_e2` 从假通过改为拒绝。
3. **集成首轮门禁抓到 r12 引入的回归（21:01:37 → 21:07）**：`targets=280 passed=1903 failed=2`，两个失败目标各 1 条失败——`v06_c11_c23_standards::test_oss_c11_real_world_regressions`（`E-LINK-SIGNATURE-MISMATCH`：W9M-3 的 `__incomplete__` 占位类型与完整记录在链接器 `type_compat` 里不兼容）与 `cache_compiler_identity`（并行 `cargo build` 的 ETXTBSY 偶发竞态，重跑通过）。前者 21:09 修复为 `a9e8c22`（`is_opaque_target`：空字段、size 0 的结构/联合占位视为不透明指针目标），21:09:47 复跑门禁绿（280 / 1905 / 0 / 4；21:15:14 完成，调试二进制 `42a3de22`，发布二进制 21:16:28 得 `3afcc510`）。
4. **环境事故（21:16 – 23:44）**：集成第二轮的门禁与 clippy/发布在 21:15–21:16 通过后，覆盖率任务在 16 分钟内只完成 11/280 个目标（r11 全程 391 秒），并行的验收（21:24）里 r11 二进制 3 个片段因 120 秒超时（rc=124）误判 mismatch（22:04 串行重跑正常）。诊断：Ubuntu VHD 位于 F: 机械盘（不在 C:），WSL `MemoryReclaim` 每数分钟 `drop_caches: 3` 清空页缓存（10 小时 41 次）。写入 `.wslconfig`（`autoMemoryReclaim=disabled`）并 `wsl --shutdown` 重启（22:24:49）；重 I/O 任务改为严格串行。重启后同一覆盖率命令在 `a9e8c22` 上 22:25–22:50 用 1495 秒（期间仍有 2 次 drop_caches），23:44 之后页缓存稳定在 14–15 GB，后续运行（覆盖 385 秒、RP16 49 分钟）恢复正常。
5. **RP16 首轮暴露 r12 引入的第二处回归（22:51–23:42，二进制 `42a3de22`，`a9e8c22`）**：205 个 TU 的首错是 `E-TYPE-QUALIFIER-DISCARD cpumask.h:1200`（内核 `to_cpumask` 形状 `const void *cv = 1 ? cp : (void *)4;`），r11 为 0。根因（读码确认）：W9M-4a 的 `ternary_pointer_result_ty` 在 `void *` 胜出时取 `void *` 分支自己的限定符，丢了对象指针一侧的限定符（C11 6.5.15p6 "appropriately qualified version of void"）。修复：两支 pointee 限定符取并集（`union_qualifiers`），新增 `f_qualifier_union` 用例；红态 3 通过 / 2 失败 → 绿态 5 通过 / 0 失败。首轮 `rp16/` 归档为 `rp16-precheck/`，门禁链重跑（`i12chain3` 23:54:18 → 00:05:27），RP16 二轮（00:16:41 → 01:06:09，二进制 `76666499`）。
6. **fmt 修正（01:13 发现，01:16 amend）**：第二轮最终头 `c58337a` 上重跑 `cargo fmt --all -- --check` 返回 1——`ternary_pointer_result_ty` 为压进 300 行棘轮使用了 rustfmt 不接受的两行模式写法（`cargo fmt` 会把两行模式展开为 8 行、文件 301 行，超棘轮 1 行）。把该函数改写为 rustfmt 稳定、284 行的等价实现（闭包取 pointee 目标与限定符，`Box::new(C11Type::Void)`，删去只此一处使用的 `pointee_is_void`），`cargo fmt --all -- --check` rc=0，`cargo clippy -D warnings` rc=0，并 amend 为 `2ac7893`（父提交仍 `a9e8c22`，仍 17 个提交）。这是流程疏漏：第二轮链条在 amend（`c906c5f` → `c58337a`）后只跑了门禁/覆盖率/验收/探针，没有重跑 fmt；修正后全部重跑。
7. **最终头 `2ac7893` 上的全套复测**：门禁链 `r12chain4`（01:16:44 → 01:29:34：fmt rc=0、全量门禁 280/1905/0/4、调试/发布二进制刷新 `ae0300c9fa2da45a` / `63b668571153ae70`、clippy rc=0、覆盖率 385 秒 rc=0）、验收 `r12accept4`（01:29:42 → 01:39:37）、RP16 三轮 `r12probe3`（01:39:53 → 02:29:26，810/810）、逐修复红态复核、self-check 与 R8、EP2、片段清单、杂项探针。报告与证据中的全部数字均为最终头上的实测。
8. **探针结果目录的归档**：r12 期间产生过三次 RP16 目录——首轮预检（`a9e8c22` 二进制 `42a3de22`）归档为 `rp16-precheck/`；fmt 修正前的 `c58337a`（二进制 `76666499`）归档为 `rp16-pre2/`；`rp16/` 是最终头 `2ac7893`（`ae0300c9fa2da45a`）的结果。

### 2.4 对 r11 报告的勘误

1. **38 个"只剩 asm goto / 变参错误"的 TU 实际只有变参调用错误**。r11 报告第 3 节第 14 条（及 8.2）写"只剩 asm goto / 变参错误的 TU：38 个（image 35、boot 2、vdso 1）"。对 `rp15/res` 的 `by_code` 实测：38 个 TU 的诊断码全部只有 `E-ABI-VARARGS-UNSUPPORTED`（38/38），带 `E-C11-ASM-GOTO` 的为 0 个（证据 `kernel-l2-r12-erratum.txt`）。r12 支持变参调用之后：3 个通过（`arch/x86/boot/cpu.o`、`arch/x86/boot/video.o`、`kernel/sys_ni.o`），35 个落到下一层真实错误（24 个 `E-IR-SHAPE`、10 个 `E-ABI-INT128-UNSUPPORTED`、1 个 `E-C11-SYNTAX`），RP16 里"只剩 asm goto/变参错误"的 TU 为 0。RP15→RP16 的 36 个 `MORE other` TU 正是这 35 个加 1 个同时带 `E-TYPE-ASSIGN` 的 TU，不是回退（0 个 pass→fail）。
2. **虚拟磁盘位置**。r11 报告第 1 节沿用的"Windows C: / D: 盘"与"ext4 根"记录未注明 VHD 位置；本轮实测在 `F:\WSL\ext4.vhdx`（F: 机械盘）。更正见第 1 节。
3. **r11 报告 8.10 的保留意见已过期**：W9M-4a 已在 r12 落地（`4fd8a56`）并再加限定符修复（`2ac7893`）；第十一波 W9M-1/2/3 与第十二波 W12-A/B/C 均已并入 r12。
4. **r11 报告的"含"计数口径**：r11 报告第 3 节与第 4 节的"含"数（如 `__builtin_object_size` 565、变参定义 527、R9 `runqueues` 667）与 r12 本报告用 `r12-walls.sh` 从 `rp15/diag` 全量诊断重算的数（562、525、664）相差 1–3 个 TU；本报告第 3、4 节的 RP15 列一律按同法重算，以便与 RP16 逐项对比。差异源于 r11 当时的统计脚本口径，未逐条核对。
5. **r11 报告 4.3 的修法描述**：当时写"两处共用一个'两个指针分支的结果类型'函数，按 clang 实测的顺序调用"。落地时（`4fd8a56` / `2ac7893`）该函数就在 `expr_static_ty_fn.rs`，被 `lower_logical.rs` 与 `static_ternary_ty` 共用。W9M-4a 的最终顺序是：两支都算术 → 典型算术转换；类型相等 → 保留；一支空指针常量 → 另一支；否则一支 `void *` → `void *` 且限定符合并；其余无类型。与 clang 21.1.8 实测一致。

## 3. 分级进度表

| 级别 | 状态 | 依据 |
|---|---|---|
| L0 环境探测与基线复现 | 完成 | 第 1 节环境表 |
| L1 单 TU 压力探测 | 完成 | K 系列缺口清单与最小复现 |
| L2 整树接入 | **部分** | 前端/中端：config-l3 的 810 个 C TU，r11 通过 25 个（RP15），r12 通过 28 个（RP16，freestanding 清单，0 panic / 0 超时）；目标文件通道：28 个通过 check 的 TU 里产出 5 个 `.o`（EP2）；**链接产出可引导镜像：未达成** |
| L3 可启动内核 | 未开始 | 被 L2 门禁阻断 |
| L4 用户态与桌面 | 未开始 | 同上 |

L2 门禁未达成的阻断（RP16 实测；"首错"＝该 TU 的第一条非 asm goto/变参错误，image+boot 共 735 个 TU；"含"＝从 `rp16/diag/*.out` 全量诊断（每 TU 上限 1024 条）统计出现该错误的 TU 数；括号内为 RP15 同法重算的数，见 `rp16-walls.txt`）：

1. **变参函数定义**：`__builtin_va_start` / `__builtin_va_end` 未声明与 `use of uninitialized local variable args`（`fs.h:2414/2418`），首错 **189**（含 **525**；RP15 525）。变参调用已支持（W12-A），定义与 `va_list` 内置（VA-1 D 片）未实现。已裁决支持。
2. **R11 局部结构体数组成员**（`mm.h:1126…1272` `E-C11-LVALUE`，`cannot take address of non-addressable local dst / to_and / to_test / to_set / to_clear`）：含 **462**（RP15 462）；首错 0。主缺口未修（W9M-1 只修了它暴露出的两条侧缺口：内存路径赋值的指针转换、数组在条件语境退化）。
3. **`mm.h:4169` `conflicting types for '__init_begin'`**：含 **367**（RP15 367）；首错 0。真实位置 UNKNOWN。
4. **匿名成员被报为不存在的字段**：`irq_work.h:32` `struct __call_single_node has no field u_flags` 首错 14、含 **212**（RP15 212）；`uio.h:376` `struct iov_iter has no field ubuf` 含 **130**（RP15 130）。未侦察。
5. **`__builtin_return_address` / `__builtin_frame_address`**：`return_address`（`ftrace.h:1177`、`sockptr.h:122/136`、`perf_event.h:1602`）含 **207**（RP15 204），首错 1；`frame_address`（`stacktrace.h:96`、`perf_event.h:1602`）含 **126**（RP15 126），首错 **75**。需要 IR 支持（R15 未变）。
6. **128 位整数运算**（`E-ABI-INT128-UNSUPPORTED`，`math64.h:52` 等）：首错 **97**（image+boot；全部 98），含 **185**（RP15 0）。需要 IR/后端支持；r11 时被前面的墙挡住。
7. **`bpfptr.h:18` `struct __anon_struct_* has no field kernel`**：含 **177**（RP15 177），首错 **31**（RP15 首错 0）。未侦察。
8. **`__builtin_prefetch` 未声明**（`blk-mq.h:801`）：首错 14，含 36（RP15 首错 0）。未侦察。
9. **`E-IR-SHAPE`**（`operand stack does not match the instructions or terminator`，位置 None）：首错 **23**（image+boot；全部 24），含 24（RP15 0）。全部来自原 varargs-only TU 继续前进（`arch/x86/lib/cmdline.o`、`insn.o`、`vdso64/vgetcpu.o` 等），W12-A 之后新暴露。需侦察。
10. **`E-TYPE-QUALIFIER-DISCARD` 假阳性**（`implicit conversion discards 'const' qualifier from pointer target`，`p->field = <array of const T *>` 形状）：首错 **5**（RP15 1），含 **26**（RP15 4；22 个为 r12 新暴露）。W9M-1 的内存路径赋值转换检查触发了既有的数组退化类型模型缺陷（4.5 第 1 条）。未修。
11. **`apic.h:253` `E-CHECK-MISSING-RETURN`**（`static inline u32 native_apic_msr_read(u32 reg) { BUG(); }`，`BUG()` 不返回）：首错 **28**，含 40（RP15 40）。另有 `apic.h` 一组 `unknown local __SCT__apic_call_*` 与 `called object is not a function`（各 38–39 个 TU，含 43 个 TU 有 `__SCT__`，首错 1）。未侦察。
12. **`pci.h:625` 数组指示符越界**（`array designator index 20 out of bounds for length 6`）：首错 18（RP15 16），含 24（RP15 24）。未侦察。
13. **小聚类**（均未侦察）：`efi.h:1127`（首错 7，含 8）、`node.h:53`（5）、`filter.h:1846`（4）、`dmaengine.h:1125` `spinlock_flags` 未初始化（4）、`memory-tiers.h:111`（3）、`ptrace`（2）、`hdreg.h:58`、`ipv6.h:1030`、`sha3.h:119`、`realmode.h:86`（各 2）。
14. **接入项**：宿主工具 41 个 TU（39 个缺 libc 头文件路径，2 个 `E-UNSUPPORTED-FEATURE`）与 vdso 6 个 TU（r11 为 5）。

r11 报告的墙在 r12 的状态（"含"列：RP15 → RP16，同法从 `diag/*.out` 全量诊断统计，`rp16-walls.txt`）：

| r11 的墙 | RP15 含 | RP16 含 | 状态 |
|---|---|---|---|
| `__builtin_object_size` 未声明 | 562 | 0 | 已修（W12-B，`726e708`） |
| `__builtin_strlen` 未声明（`seq_file.h:129` 等） | 354 | 0 | 已修（W12-C1/C3，`ca155bb`/`63a59e0`） |
| `__func__` 未声明 | 66 | 0 | 已修（W12-C2，`0b4491b`/`ba91122`） |
| R9 `&extern` 接口对象族：`runqueues` / `nop_mnt_idmap` / `init_pid_ns` / `init_user_ns` / `fs_bio_set` | 664 / 519 / 318 / 274 / 52 | 0 / 0 / 0 / 0 / 0 | 已修（W9M-3，`924d39b`/`4977b8a`） |
| R13 `sections.h`（`extern char _sdata[]` 转整数） | 416 | 0 | 已修（W9M-2，`f38d1a9`） |
| R6 `rcupdate.h`（`READ_ONCE` 作用于函数指针成员） | 660 | 0 | 已修（W9M-4b，`3d0d1c7`） |
| 首错 `E-TYPE-QUALIFIER-DISCARD`（`cpumask.h:1200` 形状，RP16 首轮 205 个 TU） | 0 | 0（首轮 205） | 已修（`2ac7893`）：RP16 三轮 `cpumask.h:1200` 0 命中 |
| N2 变参函数定义（`__builtin_va_start` 等） | 525 | 525（首错 189） | 变参调用已支持（W12-A）；定义未实现 |
| R15 `return_address` / `frame_address` | 204 / 126 | 207 / 126 | 未修 |
| R11 `mm.h` LVALUE | 462 | 462 | 未修 |
| N3 `__init_begin` | 367 | 367 | 未修 |
| N5 `u_flags` / `ubuf` | 212 / 130 | 212 / 130 | 未修 |
| N7 `pci.h:625`（首错） | 24（首错 16） | 24（首错 18） | 未修 |
| 匿名成员 `bpfptr.h:18`（首错） | 177（首错 0） | 177（首错 31） | 未修（首错上升是因为前面的墙已消失） |
| `E-TYPE-QUALIFIER-DISCARD`（`implicit conversion discards`，4.5 第 1 条） | 4（首错 1） | 26（首错 5） | **新增假阳性**（W9M-1 暴露既有缺陷） |

## 4. 缺口清单

### 4.1 r11 报告的 15 条缺口/墙在 r12 的状态

| 条目 | RP15 含 | RP16 含 | 状态（RP16 实测） |
|---|---|---|---|
| N1 `__builtin_object_size`（`uaccess.h`、`ucopysize.h`） | 562 | 0 | 已修：W12-B（`726e708`）保守折叠函数体内对象大小 |
| N2 变参函数定义（`fs.h:2414`） | 525 | 525（首错 189） | 部分：变参调用与函数指针已支持（W12-A，`c070743`/`3e2d89d`）；定义、`va_start`/`va_end`/`va_arg` 未实现（VA-1 D 片） |
| N3 `__init_begin` 类型冲突（`mm.h:4169`） | 367 | 367 | 未修；真实位置 UNKNOWN |
| N4 `__builtin_strlen` 未声明（`seq_file.h:129`） | 354 | 0 | 已修：W12-C1（非字面量实参下降成 `strlen` 调用，`ca155bb`）、W12-C3（c11-emit 交给 `<string.h>`，`63a59e0`） |
| N5 匿名成员 `u_flags` / `ubuf` | 212 / 130 | 212 / 130 | 未修 |
| N6 `__func__` 未声明 | 66 | 0 | 已修：W12-C2（`0b4491b` / `ba91122`） |
| N7 `pci.h:625` 数组指示符越界 | 24 | 24 | 未修 |
| R6 `READ_ONCE` 函数指针成员（`rcupdate.h`） | 660 | 0 | 已修：W9M-4b（`3d0d1c7`） |
| R9 `&extern` 接口对象族 | 664 / 519 / 318 / 274 / 52 | 0 | 已修：W9M-3（`924d39b` 不完整记录可取地址、`4977b8a` 文件作用域初始化式引用） |
| R10 文件作用域初始化式引用 extern 接口对象 | — | 0 | 已修：随 W9M-3（`4977b8a`）清零（标识符族在 RP16 全量诊断里 0 个 TU） |
| R11 `mm.h` 局部结构体数组成员 | 462 | 462 | 未修（W9M-1 只修侧缺口；主缺口仍在） |
| R13 `sections.h:159` `extern char[]` 转整数 | 416 | 0 | 已修：W9M-2（`f38d1a9`） |
| R15 `frame_address` / `return_address` | 126 / 204 | 126 / 207 | 未修；需 IR 支持 |
| 变参调用（`E-ABI-VARARGS-UNSUPPORTED`，含 only-varargs 38 个 TU） | 715（38 个只剩它） | 0 | 已修：W12-A（`c070743`/`3e2d89d`）；见 2.4 第 1 条 |
| W9L 族遗留（`_Generic` / 三元 / `typeof`） | 0 | 0 | r11 已清；`E-C11-GENERIC-NO-MATCH` 与 `E-C11-STATIC-ASSERT` 在 RP15、RP16 均为 0（`__is_constexpr` 回归未波及内核 TU） |

### 4.2 本轮新量出的墙（RP16 全量诊断；"首错/含"为 TU 数）

| ID | 位置 | 内核代码 | 首错 / 含 | 备注 |
|---|---|---|---|---|
| M1 | `fs.h:2414/2418` | 变参函数定义体内的 `__builtin_va_start` / `__builtin_va_end` / `va_list args` | 189 / 525 | 与 N2 同一件事；VA-1 D 片 |
| M2 | `math64.h:52` 等 | 128 位整数运算（`E-ABI-INT128-UNSUPPORTED`） | 98 / 185 | 需要 IR/后端支持 |
| M3 | `bpfptr.h:18` | `struct __anon_struct_* has no field kernel` | 31 / 177 | 匿名结构体成员名；未侦察 |
| M4 | `blk-mq.h:801` | `__builtin_prefetch(...)` 未声明 | 14 / 36 | 内建未声明；未侦察 |
| M5 | 位置 None | `E-IR-SHAPE`：`operand stack does not match the instructions or terminator` | 23 / 24 | 全部来自原 varargs-only TU 继续前进；W12-A 暴露；未侦察 |
| M6 | `apic.h:398…448` | `unknown local __SCT__apic_call_*` + `called object is not a function or function pointer` | 1 / 43（各 38–39） | `static_call` 的 `__SCT__` 桩对象族；未侦察 |
| M7 | `mm.h:1126…1272` | `E-C11-LVALUE`（同 R11 主缺口） | 0 / 462 | 见 4.1 |
| M8 | 多处（`x86_pmu.attr_update = …` 等） | `E-TYPE-QUALIFIER-DISCARD` 假阳性：`p->field = <array of const T *>` 或把这种数组传给 `const T **` 形参 | 5 / 26 | 既有缺陷（r11 的 4 个 TU 已在参数/局部初始化路径上中招）；W9M-1 把转换检查扩到内存路径赋值后新增 22 个 TU；5 个 TU 以它为首错（`pt.o`、`cacheinfo.o`、`cpu.o`、`serio.o`、`pci-sysfs.o`）。未修 |

### 4.3 r12 引入并已修的两处回归

1. **`a9e8c22`（W9M-3 回归修正）**：W9M-3 为 `extern struct …` 的不完整记录体引入占位类型（`TypeKind::Struct/Union { fields: [], size: 0, nominal "__incomplete__" }`），链接器 `type_compat` 把占位与完整记录判为签名不一致（`E-LINK-SIGNATURE-MISMATCH`，集成首轮门禁 `v06_c11_c23_standards::test_oss_c11_real_world_regressions` 失败：12 通过 / 1 失败）。修复：`is_opaque_target` 把空字段、size 0 的结构/联合占位视为不透明指针目标，与另一侧的记录类型兼容。独立红绿：父提交 `type_compat.rs` 12 通过 / 1 失败 → HEAD 13 通过 / 0 失败。
2. **`2ac7893`（W9M-4a 回归修正）**：`ternary_pointer_result_ty` 在 `void *` 胜出时丢弃了对象指针一侧的 pointee 限定符，`const void *cv = 1 ? cp : (void *)4;`（`to_cpumask` 形状）被判 `E-TYPE-QUALIFIER-DISCARD`，RP16 首轮 205 个 TU 首错（含 232）。修复：`union_qualifiers` 合并两支 pointee 限定符；红态 3 通过 / 2 失败，绿态 5 通过 / 0 失败；RP16 三轮 `cpumask.h:1200` 0 命中、首错 0。
3. **说明**：两处都是本轮改动自己引入、由 r12 自己的门禁/探针抓到并在 r12 内修掉；RP16（`rp15 -> rp16`）`pass->fail` 为 0。

### 4.4 验收矩阵的 BROKE 1（不是回归）

- 780 片段矩阵（`utiny-r11` 发布 → `utiny-r12` 发布）：保持通过 583、保持失败 181、**FIXED 15**（`c10`、`c8`、`fq04`、`h2h`、`j10`、`js29`、`r6`、`va_01`、`va_02`、`va_02c`、`va_05`、`w9e_e1`、`w9q_03`、`w9s_20`、`ww20`）、**BROKE 1**、其它变化 0。
- BROKE 1 为 `w9e_e2`（非恒定操作数的 `__is_constexpr`）：clang 21.1.8 rc=1，`utiny-r11` rc=0（假通过，r11 的 bug），`utiny-r12` 发布 / 调试 rc=1。r12 与 clang 一致，是修正。
- 98 片段期望返回码矩阵：`utiny-r11` 对照 98/98、`utiny-r12` 98/98、`utiny-r12-dbg` 98/98，mismatch 均为 none。
- 18-TU 回归集（RP5 的 17 个通过 TU + `kernel/user`）：`utiny-r11` 与 `utiny-r12` 都是 17/17；`kernel/user` 两个二进制都是 rc=1、201 个错误（采集上限）、无 panic；r11 首错 `sections.h:159`（R13），r12 首错前移到 `fs.h:2414`（`__builtin_va_start`，即 M1/N2）。

### 4.5 其他缺口与已知问题

1. **`E-TYPE-QUALIFIER-DISCARD` 假阳性（r12 在 22 个内核 TU 上新暴露；4.2 M8）**：`static const struct T *arr[]` 这类"元素为指向 const 的指针"的数组，在退化并与 `const struct T **` 比较/转换时被 utiny 判为丢弃 const（clang 21.1.8 rc=0）。最小复现（`kernel-l2-r12-qualifier-fp.txt`）：q1 `p->attr_groups = groups;`（内存路径赋值）r11 rc=0、r12 rc=1；q2 `g(groups)`（实参）与 q3 `const struct T **p = groups;`（局部初始化）r11、r12 都 rc=1——说明这是既有的数组退化类型模型缺陷，W9M-1 把内存路径赋值纳入转换检查后多暴露了 22 个内核 TU（26 个含、5 个首错：`pt.o`、`cacheinfo.o`、`cpu.o`、`serio.o`、`pci-sysfs.o`）。其中 5 个 TU 的诊断位置落在无关行（`netdevice.h:5737` 的 `case` 行），位置不可信。未修，下一轮候选。
2. **变参的剩余工作**：`va_list` / `__builtin_va_start` / `__builtin_va_end` / `__builtin_va_arg` 的解析与下降（VA-1 D 片，见 `fix/va1/PLAN.md`）；c11-emit 的变参函数原型与定义渲染（VA-1 切片 C）；内置 VM 对带尾实参的变参调用报 `E-UNSUPPORTED-FEATURE`（VM 仅作 Oracle）。
3. **asm goto**：LIR 与 c11-emit 渲染（AG-3，`fix/ag1/PLAN.md`）；SPEC-STD-001 的 asm goto 条款修订。
4. **c11-emit / LIR 目标文件通道的墙（EP2 实测）**：间接调用 / 函数值 16 个 TU、函数指针常量指向模块外 extern thunk 1 个、生成的 C 被 clang 拒绝 5 个（`compressed/cpuflags.o` 与 `boot/cpuflags.o` 的内联汇编约束、`boot/string.o` 的 `memcmp` 声明冲突、`lib/bcd.o` 与 `lib/math/int_pow.o` 的 `missing terminating '"'` 字符串字面量转义）、动态文件作用域初始化式 1 个（`lib/ctype.o`）。只量未修，需立项。
5. **已知偶发竞态**：`cache_compiler_identity` 测试与 `native_testkit::utiny_bin` 并发 `cargo build -p utiny-cli --bin utiny` 时，spawn 正在被链接的二进制会偶发 `ETXTBSY`（集成首轮门禁出现 1 次，其后 8 次全量门禁未复现）。未修。
6. **新量到的 clang-vs-utiny 不一致（r12 调试二进制 `ae0300c9fa2da45a` 实测，证据 `kernel-l2-r12-misc-gaps.txt`）**：
   - 函数值赋给"指向函数指针的指针"（`rcu_callback_t **bad = designator;`）：clang `-Wall -Werror` rc=1（`incompatible pointer types`），r12 rc=0 且无任何诊断（静默接受）。
   - `void *` 参与乘法只在常量表达式语境漏诊：函数体内 `p * 2`、`2 * p`、`p * q`、`p *= 2`、`p / 2`、`int x = (void *)0 * 2` 都正确报 `E-TYPE-PTR-ARITH`；但 `_Static_assert((void *)0 * 2 == 0, "x")`、`int a[(void *)0 * 2 == 0 ? 1 : -1]`、`sizeof(*(8 ? (void *)(p * 2) : (int *)8))` 被接受（rc=0，clang rc=1）。
   - `_Static_assert(g() == 1, "x")`（条件整体是未声明函数的调用，不在 `sizeof` 内）：r12 报 `E-TYPE-ARRAY-LENGTH: expected integer constant, found g`，而 clang 报未声明调用；`sizeof(g())`（含文件作用域、函数体与 `_Static_assert` 内）都已正确报 `E-C11-DECLARATION: unknown identifier g in sizeof`。
7. **已知差异（未变）**：`(struct point){1,2}.y` 语法错误；数组成员的初始化式不支持花括号省略；`p ? p : b`、`p == b`、`p + b`（数组与指针混用）clang 接受、utiny 拒绝且不带位置；数组 → `_Bool` / 整数的隐式转换；`typeof((T){…})` 的数组长度不随初始化式补全；`typeof` 定型器的二元合成对混合类型一律给 `int`。
8. **用户裁决的未实现项**：`sizeof(未声明函数调用)` → `E-C11-DECLARATION` 已实现（`sizeof(g())` 三种语境实测均报该码）；变参调用已实现（W12-A）；变参定义、asm goto、`--emit obj` 无入口规格条目、16 位 realmode 目标、宿主工具清单的 libc 头文件路径、寄存器钉扎不被任何 codegen 遵守——均未实现。

### 4.6 仍红的 clang 干净片段

r12 上仍被拒绝的 clang 干净片段 **11** 个（r11 为 12 个，`w9s_20` 已通过）：`w9t_01`（`struct folio*` → `struct list_head*`）、`w9t_03`（`E-IR-SHAPE`）、`w9t_14` / `w9t_20`（`extern __typeof__(f) alias;`）、`w9s_07` / `w9s_08`（`(const char (*)[32])p` 抽象声明符）、`w9s_15`（`__builtin_va_arg`）、`w9s_18`（数组成员作实参，同 R11）、`w9s_21`（经匿名结构的位域）、`w9m_11`（匿名 union 里的标量成员）、`w9_39`（局部槽位上限 1024）。源码与首错见 `kernel-l2-r12-snippets.txt`。

## 5. 修复提交列表

`a1f4ab8..integrate/l2-fixes-r12` 共 **17** 个提交（清单与改动量见证据 `kernel-l2-r12-commits.txt`，109 个文件、+5906 / −508 行）；Cargo.toml / Cargo.lock 相对 r11 无变化（diff 0 行），无新增第三方依赖。

| 提交 | 内容 | 测试目标（用例数） | 红态复核：放到父提交上失败/总数 |
|---|---|---|---|
| `96c7278` | W9M-1 内存路径上的简单赋值按值路径做转换 | `c_mem_store_conversions`（5） | 4 / 5 |
| `f725e96` | W9M-1 条件位置上的数组先退化为指针 | `c_array_condition_decay`（4） | 3 / 4 |
| `f38d1a9` | W9M-2 数组操作数的显式转换先退化成指针 | `c_array_explicit_cast`（5） | 5 / 5 |
| `924d39b` | W9M-3 不完整记录体的 extern 对象可取地址，对象产物只留引用 | `c_opaque_extern_address`（9） | 6 / 9 |
| `4977b8a` | W9M-3 文件作用域初始化式可引用 extern 接口对象 | `c_static_init_extern_ref`（7） | 6 / 7 |
| `4fd8a56` | W9M-4a 条件运算符两个指针分支的结果类型按 clang 定型（修 W9L-E2 回归） | `c_ternary_pointer_result_type`（5） | 4 / 5 |
| `3d0d1c7` | W9M-4b `*` 只对函数类型基类型折叠；`typeof` 区分函数类型与函数指针对象（R6） | `c_pointer_to_function_pointer`（3） | 3 / 3 |
| `c070743` | W12-A 切片 A：IR v2 变参调用指令（ABI-CC-07） | `ir_varargs_signature`（7） | 7 / 7 |
| `3e2d89d` | W12-A2 变参调用下降、缺省实参提升与变参函数指针（ABI-CC-07） | `abi_cc07_varargs` + `c_freestanding_libcalls` + `c_varargs_calls`（20） | 10 / 20 |
| `157338c` | docs(specs)：同步 ABI-CC-07 变参调用支持 | — | 不适用（纯规格文档） |
| `726e708` | W12-B 函数体内 `__builtin_object_size` 的保守对象大小折叠 | `c_builtin_object_size`（9） | 8 / 9 |
| `ca155bb` | W12-C1 函数体里非字面量实参的 `__builtin_strlen` 下降成对 `strlen` 的调用 | `c_builtin_strlen`（5） | 4 / 5 |
| `0b4491b` | W12-C2 函数体里的预定义标识符 `__func__` 与 GNU `__FUNCTION__` | `c_predefined_func_name`（5） | 4 / 5 |
| `ba91122` | W12-C2 修正：文件作用域初始化器里的 `__func__` 保持拒绝 | `c_predefined_func_name`（6） | 1 / 6 |
| `63a59e0` | W12-C3 c11-emit 把 `strlen` 交给 `<string.h>`，不再自写冲突原型 | `c_builtin_strlen`（6） | 1 / 6 |
| `a9e8c22` | 链接器把不完整记录占位类型视为不透明指针目标（W9M-3 回归修正） | 无新测试文件（既有 `v06_c11_c23_standards`） | 独立红绿：父提交（`a9e8c22^` 的 `type_compat.rs`）12 通过 / 1 失败 → HEAD 13 通过 / 0 失败 |
| `2ac7893` | 条件运算符 `void *` 胜出时合并两支指针的限定符（W9M-4a 回归修正；原 `c58337a`，fmt 修正后 amend） | `c_ternary_pointer_result_type`（5） | 2 / 5 |

红态复核（8.5）：15 个带测试文件的提交全部 RED-ASSERT（`could-not-compile=0`）；`157338c`（纯规格文档）与 `a9e8c22`（无新测试文件，用既有测试做独立红绿）不适用自动复核；`2ac7893` 的红态用其测试文件放到父提交 `a9e8c22` 上仍是 3 通过 / 2 失败。

## 6. 性能与体积对照表

| 轮次 | 发布二进制（字节） | 全量测试 | 行覆盖 |
|---|---|---|---|
| r8 | 24502912 | 243 / 1675 / 0 / 4 | 82.18% |
| r9 | 24645360 | 252 / 1760 / 0 / 4 | 82.28% |
| r10 | 24653760 | 258 / 1784 / 0 / 4 | 82.32% |
| r11 | 24686400 | 268 / 1831 / 0 / 4 | 82.39% |
| r12 | 24880248 | 280 / 1905 / 0 / 4 | 82.42% |

| 性能项 | 数值 | 来源 |
|---|---|---|
| RP16 整轮墙钟（最终头 debug `ae0300c9`，6 个 worker） | 49 分 33 秒（01:39:53 → 02:29:26，810 个 TU） | 实测 |
| 单 TU 耗时（debug，全部 810 个 TU） | 中位数 22.40 秒，p90 38.40 秒，p99 50.70 秒，最大 60.1 秒（`kernel/sched/core.o`）；合计 17,687 秒（平均 21.84 秒） | 实测 |
| r12 卫生 + fmt（最终头） | 4 秒（01:16:44 → 01:16:48，fmt rc=0） | 实测 |
| r12 全量测试（单次调用） | 297 秒（01:16:48 → 01:21:45，280 个目标；随后调试二进制刷新 01:21:45） | 实测 |
| r12 clippy（全部目标）+ 发布构建 | 73 秒（01:21:45 → 01:22:58；clippy 编译 26 秒、release 46 秒） | 实测 |
| r12 覆盖率（单次命令） | 385 秒（01:22:59 → 01:29:34，目标目录先清空；页缓存已热；`a9e8c22` 上页缓存冷时同一命令 1495 秒） | 实测 |
| 验收（98 片段 × 3 个二进制、18-TU 回归集、780 片段矩阵） | 约 10 分钟（01:29:42 → 01:39:37） | 实测 |
| 逐修复红态复核（17 个提交）+ self-check + R8 | 59 秒（02:29:28 → 02:30:27：verify-red 58 秒，随后 self-check 与 R8 核对） | 实测 |
| EP2 目标文件通道探针（28 个 TU） | 7 秒 | 实测 |
| RP16 二轮（作废的 `c58337a`，对照） | 49 分 28 秒（00:16:41 → 01:06:09，中位数 22.0 秒） | 实测 |
| RP15 整轮墙钟（r11 debug，对照） | 49 分钟（15:33:41 → 16:23:01，中位数 22.0 秒） | 实测（r11 报告） |

## 7. 结论

验证到 L2（部分）。

- r12（`2ac7893`）门禁实测：全量测试 280 目标 / 1905 通过 / 0 失败 / 4 忽略；行覆盖 82.42%（131,788 / 159,900，门槛 80%），函数覆盖 86.43%；clippy 与发布构建 rc=0；`cargo fmt --all -- --check` rc=0；`self-check` PASS；R8 四道门通过（8.3）。
- 前端/中端整树探针（RP16，freestanding 清单，810 个 config-l3 C TU，调试二进制 `ae0300c9fa2da45a`）：通过 28、失败 782、0 panic、0 超时；对比 RP15（r11）25 → 28，新增通过 3（`arch/x86/boot/cpu.o`、`arch/x86/boot/video.o`、`kernel/sys_ni.o`），回退 0；其它错误减少 672 个、不变 74 个、变多 36 个（全是原 varargs-only TU 继续前进，见 2.4 第 1 条）。r11 报告的 N1（`__builtin_object_size` 562→0）、N4（`__builtin_strlen` 354→0）、N6（`__func__` 66→0）、R6（660→0）、R9/R10（`&extern` 接口对象族→0）、R13（416→0）作为错误已清零；N2 变参定义仍为 525（首错 189），变参调用本身已支持。
- 本轮集成两次抓到并修掉 r12 自己引入的回归（`a9e8c22` 链接器占位类型、`2ac7893` 三元限定符合并），并在最终头上发现并修正了一处 fmt 门禁疏漏（`c58337a` → `2ac7893`）；最终头的门禁链、验收、探针、覆盖率、红态复核全部在 `2ac7893` 上重跑。另发现一处 W9M-1 暴露的既有假阳性诊断（`E-TYPE-QUALIFIER-DISCARD`，26 个 TU 含、5 个首错，不改变通过数，未修）。
- 验收：98 片段期望返回码矩阵三个二进制各 98/98；18-TU 回归集 r11 与 r12 都是 17/17；780 片段矩阵 FIXED 15 / BROKE 1（`w9e_e2` 经 clang 21.1.8 实测 rc=1 确认为修正）/ 其它变化 0。
- 目标文件通道（EP2）：28 个通过 `check` 的 TU 里 5 个产出 `.o`（与 EP1 相同的 5 个、字节数一致：`capflags.o` 34,464、`misc.o` 6,800、`consolemap_deftbl.o` 1,680、`subcmd-config.o` 1,440、`empty.o` 664）；其余 23 个卡在 c11-emit / LIR：16 间接调用与函数值、1 extern thunk、5 生成的 C 被 clang 拒绝、1 动态文件作用域初始化式。
- **L2 门禁（链接产出可引导镜像）未达成**：当前最宽的墙是变参函数定义（含 525、首错 189）、R11 `mm.h` LVALUE（462）、`__init_begin`（367）、`u_flags`/`ubuf` 匿名成员（212/130）、`__builtin_return_address`（207）、128 位整数（185）、`bpfptr.h` 匿名成员（177）、`__builtin_frame_address`（126）、`__builtin_prefetch`（36）、`apic.h` `__SCT__`（43），以及前三轮新暴露的 `E-TYPE-QUALIFIER-DISCARD` 假阳性（26 含 / 5 首错）与 `E-IR-SHAPE`（24 含 / 23 首错）。
- L3 可启动内核、L4 用户态与桌面未开始。

## 8. 验证报告

**8.1 r12 集成验收（编排者实测，最终头 `2ac7893`，2026-12-20 01:16 – 01:39）**

- 集成：`integrate/l2-fixes-r12` @ `2ac7893`（工作树 `wt/i03`；r11 `a1f4ab8` + 15 个 cherry-pick + 2 个回归修正，线性 17 个提交、无合并提交）；卫生：Cargo diff 0 行、新增 allow/ignore 0、冲突标记 0、改动的 crate 文件超 300 行 0（`fix/i12/hygiene-fmt.log`）；`cargo fmt --all -- --check` rc=0；点名测试 32 个目标在链首轮（15 个 cherry-pick 上，`fix/i12/named.log`）全部通过，最终头上由全量门禁覆盖。
- 全量测试单次调用（`--no-fail-fast`，`fix/i12/fulltest.log`，01:16:48 → 01:21:45）：280 个目标，1905 通过，0 失败，4 忽略。
- clippy（全部目标，`-D warnings`）rc=0（26 秒）；发布构建 rc=0（46 秒），`bin/utiny-r12` sha16 `63b668571153ae70`、24,880,248 字节；调试二进制 `bin/utiny-r12-dbg` sha16 `ae0300c9fa2da45a`、53,390,104 字节。
- 验收 `r12accept4`（01:29:42 → 01:39:37）：98 片段期望返回码矩阵 r11 发布 / r12 发布 / r12 调试 各 98/98；18-TU 回归集 r11 与 r12 都是 17/17；`kernel/user` r11 与 r12 都是 rc=1、201 错误、无 panic（首错从 `sections.h:159` 前移到 `fs.h:2414`）；780 片段矩阵 FIXED 15 / BROKE 1（`w9e_e2`）/ 其它变化 0。
- r12 上仍红的 clang 干净片段 11 个（4.6，`fix/v08/w9-redlist-r12.txt`）。
- 最终头的门禁链日志是 `fix/v08/r12chain4.out`；此前的 `i12chain3`（`c58337a`）与 `r12accept3` 已作废。

**8.2 内核探针 RP16（最终头 debug `ae0300c9fa2da45a`，810 个 TU，`stdlib=false`，01:39:53 → 02:29:26）**

- 结果：**28 通过 / 782 失败 / 0 panic / 0 超时**；按桶 boot 18、image 8、host 2。
- 对比 RP15（r11）同 810 个 TU：`pass->pass` 25、`fail->PASS` 3（`arch/x86/boot/cpu.o`、`arch/x86/boot/video.o`、`kernel/sys_ni.o`）、`pass->FAIL` 0、`fail->fail fewer other` 672、`same count` 74、`MORE other` 36。
- 首错分布（其它错误的 TU 共 782 个）：`E-C11-DECLARATION` 295、`E-C11-SYNTAX` 128、`E-ABI-INT128-UNSUPPORTED` 98、`E-TYPE-UNKNOWN-FIELD` 47、`E-TYPE-ASSIGN` 46、`E-PP-INCLUDE-NOT-FOUND` 41、`E-CHECK-MISSING-RETURN` 29、`E-IR-SHAPE` 24、`E-CHECK-UNINIT-READ` 20、`E-TYPE-ARRAY-INIT` 18、`E-TYPE-INCOMPLETE` 9、`E-TYPE-QUALIFIER-DISCARD` 5、`E-TYPE-CONST-WRITE` 5，其余 10 个码共 13 个 TU。
- 只剩 asm goto / 变参错误的 TU：**0**（RP15 为 38，全为变参调用错误，见 2.4 第 1 条）。
- 首错聚类与横跨数百个 TU 的墙见第 3 节与 `kernel-l2-r12-rp16-summary.txt`；完整聚类在 `fix/v08/rp16-cluster.txt`（只列前 40 个簇，含 5 个 `E-TYPE-QUALIFIER-DISCARD` 首错的单 TU 簇被截断，见 4.5 第 1 条）。首错位置沿用 utiny 的报告位置，定位根因以宏展开字段与 clang 干净的最小片段为准。

**8.3 自检与 R8 四道门（`fix/v08/selfcheck-r12.log` / `gates-r12.txt` / `evidence-r12.txt`）**

- `bash scripts/self-check.sh` 输出 `PASS: self-check`（rc=0；`schema_self_check` 4 通过、`llms_txt_sync` 5 通过）。
- 在最终头 `2ac7893` 的全量测试单次调用日志里逐个核对：Compiler Oracle（`compiler_oracle` 33 通过）、Diagnostics Quality Oracle（`rustc_diagnostics_parity` 7 通过）、Incremental/Parallel Parity（`incremental_parity` 5 通过、`v03_m5_parallel_incremental` 4 通过）、Frontend SPI Contract（`frontend_spi_contract` 4 通过），以及 `compiler_cli` 14、`pure_compiler_cli_contract` 3、`ir_vm` 23、`fixture_known_red_ratchet` 2，全部 0 失败。

**8.4 覆盖率门禁（AGENTS.md 原样单次命令，01:22:59 → 01:29:34，385 秒，目标目录先清空）**

- rc=0；插桩下 280 个目标、1905 通过、0 失败、4 忽略，与未插桩全量门禁一致（`could-not-compile=0`）；行覆盖 131,788 / 159,900 = **82.42%**（门槛 80%），函数覆盖 6,471 / 7,487 = 86.43%，1058 个 profraw（`fix/i12/lcov-r12.info`）。
- 按 crate 的行覆盖见 `kernel-l2-r12-coverage.txt`（从 lcov 汇总；门槛是工作区整体）。

**8.5 逐修复红态复核（`fix/v08/red-recheck-r12.txt`，最终头 `2ac7893`）**

r11..r12 的 17 个提交：15 个改编译器且带测试文件的提交全部 RED-ASSERT（数字见第 5 节），`could-not-compile=0`，`checkout errors recorded: 0`；`157338c`（纯规格文档）不适用；`a9e8c22` 无新测试文件，用既有 `v06_c11_c23_standards` 做独立红绿（父提交的 `type_compat.rs`：12 通过 / 1 失败；HEAD：13 通过 / 0 失败，`fix/v08/a9e8c22-redgreen.txt`）。

**8.6 用户裁决记录**

r11 报告 8.6 的条目沿用；本轮新增 0 条。已裁决且已实现：变参调用（W12-A）、`sizeof(未声明函数调用)` → `E-C11-DECLARATION`（`sizeof(g())` 在文件作用域、函数体与 `_Static_assert` 内实测均报该码；但 `_Static_assert(g() == 1)` 仍报 `E-TYPE-ARRAY-LENGTH`，见 4.5 第 6 条）。已裁决未实现：变参定义（VA-1 D 片）、asm goto（AG-3）、`--emit obj` 无入口规格条目、16 位 realmode 目标。

**8.7 分支与仓库状态**

`verify/linux-7.3.8-tinycore-17.1` 由 `bd802af`（r11 报告）前进到合并提交（`integrate/l2-fixes-r12` @ `2ac7893` 并入验证分支）再加本报告提交；标签 `l2-r12`（annotated）打在报告提交上，`l2-r11` 是它的祖先。没有 push；`main` 仍是 `9d0e22b`；F: 主检出只接收分支引用与标签。

**8.8 证据清单（仓库内 `docs/acceptance/evidence/`，均为小体积文本）**

| 文件 | 内容 |
|---|---|
| `kernel-l2-r12-fulltest-summary.txt` | 全量测试单次调用的全部 `Running` / `test result` 行 + 汇总 |
| `kernel-l2-r12-commits.txt` | r11..r12 提交清单（17 条）与改动量 |
| `kernel-l2-r12-acceptance.txt` | 98 片段矩阵、18-TU 回归集、全片段矩阵（`r12accept4.out` + `accept-r12-summary.txt`，含 BROKE 行与 clang 裁定） |
| `kernel-l2-r12-rp16-summary.txt` | RP16 汇总、聚类（对 RP15）、逐 TU 迁移、耗时 |
| `kernel-l2-r12-selfcheck.txt` | 自检、R8 四道门、二进制身份 |
| `kernel-l2-r12-coverage.txt` | 规范单次覆盖率运行 + 按 crate |
| `kernel-l2-r12-red-recheck.txt` | 逐修复红态复核 + `a9e8c22` 独立红绿 |
| `kernel-l2-r12-snippets.txt` | r12 上仍红的 clang 干净片段 |
| `kernel-l2-r12-regressions.txt` | 本轮两处回归修正的红绿记录 + `w9e_e2` clang 裁定 |
| `kernel-l2-r12-erratum.txt` | 对 r11 报告 38 个 asm-goto/varargs-only TU 的勘误（`rp15/res` 的 `by_code` 与 RP16 去向） |
| `kernel-l2-r12-emit-probe.txt` | EP2 目标文件通道探针 |
| `kernel-l2-r12-misc-gaps.txt` | 三处 clang-vs-utiny 不一致的重测（z01、常量语境 `void *` 乘法、`_Static_assert(g() == 1)`） |
| `kernel-l2-r12-qualifier-fp.txt` | `E-TYPE-QUALIFIER-DISCARD` 假阳性的计数、全量诊断墙表与最小复现 |

仓库外证据位置：集成门 `fix/i12/{build,named,fulltest,clippy,release,coverage-canonical}.log`、`fix/i12/lcov-r12.info`、`fix/i12/hygiene-fmt.log`、`fix/i12/green-qual2.log`、`fix/i12/red-qual.log`、`fix/v08/r12chain4.out`；卡 `fix/w9m4`、`fix/w12a`、`fix/w12b`、`fix/w12c`（红绿输出、`gate-*.out`、`commit-*.log`）；RP16 最终目录 `/home/admi/utiny-work/rp16/`（`res/*.json`、`diag/*.out`）、结果归档 `rp16-precheck/` 与 `rp16-pre2/`、聚类 `fix/v08/rp16-cluster.txt`、`fix/v08/rp16-facts.txt`、`fix/v08/rp16-walls.txt`、链输出 `fix/v08/r12probe3.out`；验收 `fix/v08/r12accept4.out`、`fix/v08/accept-r12-summary.txt`；EP2 `fix/v08/r12-emit.txt/.jsonl`；杂项探针 `fix/v08/r12-misc-probe.txt`、`fix/v08/r12-misc-probe2.txt`、`fix/v08/r12-qualdiscard.txt`、`fix/v08/r12-qualprobe.txt`；编排脚本 `D:\Temp\utiny-orch\*.sh`。

**8.9 EP2：目标文件通道（最终头发布二进制 `63b668571153ae70`）**

- 做法：对 RP16 里通过 `check` 的 28 个 TU，逐个执行 `utiny build --emit obj --target native --target-triple x86_64-unknown-linux-gnu --backend c11-emit --cc-arg -O0 --safety-checks off`（无入口，用户已追认该语义）。
- 结果：**产出目标文件 5 / 28**：`arch/x86/kernel/cpu/capflags.o`（34,464 字节）、`arch/x86/lib/misc.o`（6,800）、`drivers/tty/vt/consolemap_deftbl.o`（1,680）、`scripts/mod/empty.o`（664）、`tools/objtool/libsubcmd/subcmd-config.o`（1,440）。与 EP1 的 5 个相同、字节数一致。
- 失败 23 个，按原因：
  1. **16 个** `E-NATIVE-UNSUPPORTED-INST`：c11-emit 不能下降闭包或间接调用 / 函数值——`io_delay` 10 个 boot TU（`cmdline`、`cpu`、`edd`、`early_serial_console`、`cpucheck`、`tty`、`regs`、`memory`、`version`、`a20`）、`in_idx` 5 个（`video-bios` / `-mode` / `-vga` / `-vesa` / `video`）、`kernel/time/timecounter.o`（闭包）。
  2. **1 个** `E-NATIVE-UNSUPPORTED-INST`：函数指针常量指向模块外的 extern thunk（`kernel/sys_ni.o`，`ip_within_syscall_*`）。
  3. **5 个** `E-NATIVE-TOOLCHAIN-FAILED`：下游 clang 拒绝了生成的 C——`arch/x86/boot/compressed/cpuflags.c:2298` 与 `arch/x86/boot/cpuflags.c:2266`（内联汇编约束）、`arch/x86/boot/string.c`（`conflicting types for 'memcmp'`）、`lib/bcd.c:489` 与 `lib/math/int_pow.c:290`（`warning: missing terminating '"' character`，字符串字面量转义）。
  4. **1 个** `E-LIR-UNSUPPORTED-INST`：动态文件作用域全局初始化式（`lib/ctype.o`）。
- 结论：L2 的"链接"门前，前端/中端墙之后还有 c11-emit / LIR 的墙；本轮只量不修，立项见 4.5。

**8.10 UNKNOWN 与保留意见汇总**

- 内置子代理通道故障的原因 UNKNOWN；工人根会话本轮失效的原因 UNKNOWN（无法从本机会话侧观测）。
- TinyCore 根文件系统落盘路径 UNKNOWN；r2–r7 的全量测试目标数与覆盖率沿用 r8 报告的 UNKNOWN。
- `.wslconfig` 的 `autoMemoryReclaim=disabled` 是否被 WSL 3.0.5.0 真正采用 UNKNOWN：重启后 drop_caches 仍有 5 次（频率约为之前的 1/8），无法区分是配置生效但不完全还是负载变化所致。
- M3（`bpfptr.h:18` 匿名结构体成员）、M5（`E-IR-SHAPE` 23 个首错 TU）、M6（`__SCT__` 族）、N3（`__init_begin`）、N7（`pci.h:625`）的真实出错位置或根因 UNKNOWN；M8（`E-TYPE-QUALIFIER-DISCARD` 假阳性）的根因未读码定位（仅最小复现确认是数组退化类型模型缺陷，r11 已在参数/初始化路径中招）。
- M2（128 位整数）需要的 IR/后端设计未定；R15 的 IR 支持设计未定。
- 4.5 第 6 条的三个 clang-vs-utiny 不一致只做了最小探针，未读根因代码。
- RP16 三轮（`2ac7893`）与二轮（`c58337a`，行为等价但二进制布局不同）的通过集合与错误聚类一致是实测的，两次结果目录都保留（`rp16/`、`rp16-pre2/`），但未逐 TU 对比两次的每条诊断文本。
- 8.4 的覆盖率按 crate 明细本轮未在报告正文展开，见证据文件。