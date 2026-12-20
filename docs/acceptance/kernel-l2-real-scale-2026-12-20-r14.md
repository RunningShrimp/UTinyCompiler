# L2 真实规模验证报告（Linux 7.3.8 + TinyCore 17.1）· r14 · 2026-12-20

- 集成对象：`integrate/l2-fixes-r14` @ `62685c7`（r13 `f2a7420` + 21 个提交；线性、无合并提交）；验证分支 `verify/linux-7.3.8-tinycore-17.1` 由 `b79bd94`（r13 报告）前进到合并提交（本轮代码并入）再加本报告提交；本轮标签 `l2-r14`（本地，未推送）。
- 事实来源：卡证据目录 `fix/r14/c*`，集成门日志 `fix/i14/`，探针 `rp18/` 与 `rp17/`，编排者底稿 `fix/v08/`，以及第 8.8 节的证据文件。标注：**实测**＝编排者脚本量过；**推断**＝有旁证但未直接量；**UNKNOWN**＝没有可靠数据。
- 执行方式：内置子代理通道仍坏（报 `Model request failed`，原因 UNKNOWN）。本轮 17 个卡组（21 个提交）由编排者在同一 TDD 红绿 + 提交门禁路径上完成；集成、门禁、验收、探针与报告由编排者完成。
- 本轮对探针输入实施一处公开修正：`rp10-*.json` 探针清单原先缺少 clang `-O2` 内建的 `__OPTIMIZE__` 宏，导致内核头文件走 `#ifndef __OPTIMIZE__` 分支（`__compiletime_assert` 退化为 `((void)(0))`，`BUILD_BUG()` 变成空语句而误报 `E-CHECK-MISSING-RETURN`）。RP18 的 811 份清单统一补上 `"__OPTIMIZE__": "1"`（与内核 Kbuild 的 `clang -std=gnu11 -O2` 一致）；旧清单备份在 `orch-probe/manifests-rp10-noopt/`。RP17 用旧清单、RP18 用新清单，因此 RP17→RP18 的差异包含“编译器修复 + 这一项探针输入修正”，不是纯编译器对照；r13 在新清单上的对照基线未重跑（UNKNOWN）。

> **L2 门禁（链接产出可引导镜像）未达成。** r14 最终头 `62685c7` 调试二进制在 810 个 config-l3 C TU 上通过 **423** 个（r13 为 29，新增通过 394，回退 0）。r13 报告的最宽墙——128 位整数算术（131 首错 / 185 含）、`mm.h` 局部结构体 LVALUE（126 / 464）、`__builtin_frame_address` / `__builtin_return_address` / `__builtin_prefetch`（75/128、12+1/209、14/36）、`apic.h:253` 的 `BUG()` 非返回（28 / 42）、匿名成员 `u_flags`/`ubuf`（28/215、4/130）、`__init_begin`（含 369）、`__SCT__` 静态调用（45）、`pci.h:625` 局部未定长指示初始化（19/24）、`E-IR-SHAPE`（23/24）——均在本轮作为错误清零（RP18 量测见 3/4 节）。本轮还清掉 `include/linux/mman.h:156` 常量死分支除零（26 含）、`unwind_deferred.h:47` 指针符号（`-Wno-pointer-sign`）、`netdevice.h:5708` 匿名结构体位域存储、`WARN_ONCE` 的 `const` 数组变参尾实参、`BUILD_BUG()` 的 `noreturn` 控制流等墙。最终头门禁全绿（全量测试 300 目标 / 1974 通过 / 0 失败 / 4 忽略，行覆盖 82.49%）；验收 98 片段矩阵三个二进制各 98/98，807 行片段矩阵 FIXED 20 / BROKE 0；逐提交红态复核 18 个有测试提交全部 RED-ASSERT。当前最宽的剩余墙：`E-C11-SYNTAX`（首错 125 / 含 125）、`E-CHECK-UNINIT-READ`（68 / 116）、`E-PP-INCLUDE-NOT-FOUND`（41 / 41，宿主工具为主）、`E-C11-DECLARATION`（40 / 77）、`E-IR-TYPE`（30 / 30）、`E-TYPE-ASSIGN`（15 / 39）、`E-TYPE-QUALIFIER-DISCARD`（12 / 18）。L3、L4 未开始。

## 1. 环境基线表

| 项 | 值 | 来源 |
|---|---|---|
| 宿主 / Linux 环境 | 沿用 r13 报告（Windows 10.0.26300 x64、WSL2 Ubuntu 26.04.1、ext4 1007 GB、VHD 在 F: 机械盘） | 沿用 r13 报告 |
| 页缓存回收与 I/O | 沿用 `.wslconfig`（`autoMemoryReclaim=disabled`）；本轮集成链、验收、逐修复红态、EP4 与 RP18 全程串行；RP18 期间以 `fix/v08/CARGO-HALT` 阻止 cargo/rustc 并发 | 实测（脚本） |
| Rust / 本机 C | rustc 1.99.1（`RUSTUP_TOOLCHAIN=1.99.1`）；Ubuntu clang 21.1.8（经 `ccshim`） | 实测 |
| 构建环境变量 | 门禁/覆盖率 `CARGO_BUILD_JOBS=4`，构建 `6`；`CARGO_PROFILE_DEV_DEBUG=0`、`CARGO_PROFILE_TEST_DEBUG=0`、`CARGO_PROFILE_RELEASE_DEBUG=0`；`target-i04`（集成/门禁）、`target-cov14`（覆盖率）、`target-red`（红态复核，临时） | 实测 |
| 仓库 | 主检出 `F:\workSpace-self\UTinyCompiler`（`main` @ `9d0e22b`，未动）；ext4 克隆 `/home/admi/utiny-work/UTinyCompiler`；集成工作树 `wt/i03`；文档工作树 `wt/i04` | 实测 |
| 被测对象 | Linux 7.3.8（`orch-probe/kcopy`，Makefile `VERSION = 7 PATCHLEVEL = 3 SUBLEVEL = 8`）；config-l3；TinyCore 17.1 | 实测 / 沿用 |
| 内核构建口径 | `clang -std=gnu11 --target=x86_64-linux-gnu`，三个强制包含；**本轮 RP18 清单补 `__OPTIMIZE__=1` 以匹配 Kbuild `-O2`**（旧清单备份 `orch-probe/manifests-rp10-noopt/`） | 实测 |
| 本轮二进制（最终头 `62685c7`） | 调试 `ccccc09fd44c1af7`（53,894,464 字节，`bin/utiny-r14-dbg`，10:57:31）；发布 `45df73f39eb02f47`（25,180,704 字节，`bin/utiny-r14`，10:58:36） | 实测 |
| 第一个集成链头（已作废） | 首个链头 `6b9c7ca`（第 19 个提交）的第一次集成链在全量门禁失败（22 个测试失败，7 个目标）；随后以 `bb40c01` / `62685c7` 修复两处 r14 自身回归并在 `62685c7` 上重跑整条集成链、验收、红态复核与 RP18 | 实测（2.3） |

## 2. 编排台账

### 2.1 集成轮次（r2–r12 沿用 r13 报告第 2.1 节，未重测）

| 轮次 | 头提交 | 发布二进制（字节 / sha16） | 全量测试（目标/通过/失败/忽略） | 行覆盖 |
|---|---|---|---|---|
| r12 | `2ac7893` | 24880248 / `63b668571153ae70` | 280 / 1905 / 0 / 4 | 82.42% |
| r13 | `f2a7420` | 25037744 / `7fa114fd8a74227b` | 282 / 1929 / 0 / 4 | 82.44%（132,283 / 160,454） |
| r14 | `62685c7` | 25180704 / `45df73f39eb02f47` | **300 / 1974 / 0 / 4**（10:53:10 → 10:57:31，单次调用） | **82.49%**（133,548 / 161,893；AGENTS.md 原样的单次 `cargo llvm-cov`，1416 秒，插桩下同样 300 / 1974 / 0 / 4、`could-not-compile=0`；`fix/i14/lcov-r14.info`） |

### 2.2 本轮修复卡台账（2026-12-20，21 个提交）

| 卡 | 集成提交 | 内容 | 红态（提交说明/复核） |
|---|---|---|---|
| 1 | `76a8267` | 语句表达式/三元/逻辑分支前的悬空操作数溢出到槽位；`can_branch` 拆到 `expr_branch_fn.rs`；cell 声明与初始化列表分支元素临时槽（消除 23 个 RP17 `E-IR-SHAPE` TU） | `c_ir_shape_stmt_expr_spill` 0/5 |
| 1b | `c67f268` | `__builtin_mem*` 调用按 TU 最终签名定型（chacha `E-IR-TYPE`） | `c_builtin_mem_decl_order` 0/1 |
| 2 | `86ae746` | 指定初始化器支持匿名结构体/联合体成员与链式路径（`.extent[0]`、`.family.v6.saddr` 等）；InitTree 拆分 | `c_init_designators` 0/3 |
| 3 | `905f43e` | `__builtin_frame_address` / `__builtin_return_address` / `__builtin_prefetch`（IR/LIR/verify/VM 拒绝/c11-emit/llvm-ir 拒绝） | `c_builtin_addr` 0/5 |
| 4 | `cd026f0` | 128 位整数右值算术下降为 64 位对（加/减/乘/位运算/移位/比较/窄化转换；对象存储仍 `E-ABI-INT128-UNSUPPORTED`） | `c_int128_lowering` 1/3 |
| 4b | `19d15fa` | `void *` 排序比较按 `unsigned char *` 比较 | `c_void_ptr_compare` 0/1 |
| 4c | `c2a73d7` | 枚举下标/指针加减/数组下标的 `UnwrapNamed` 解包；`i + ptr` 操作数顺序修正 | `c_enum_ptr_index` 0/1 |
| 5 | `e3a89d5` | 局部结构体 `.` 成员访问基名标记为可取地址（进栈单元；`mm.h:1126` 墙） | `c_local_struct_member` 0/3 |
| 5b | `de3bd12` | 接口摘要规范化类型每个聚合只展开一次（修复 `compute_interface_digest` 在共享内核类型上的 14 GiB 分配失败/OOM） | 库单测 `canonical_type_budget_test` 红 589,822 字节 → 绿 ≤8192 字节 |
| 6 | `a2fcd35` | 局部声明在降级初始化器前先绑定（`LIST_HEAD(sync_list)` 的自引用初始化器） | `c_local_self_init` 0/2 |
| 7 | `2935b84` | 块作用域 `extern` 对象按 C11 兼容规则比较文件作用域类型（`extern char __init_begin[]`） | `c_block_extern_unsized_array` 0/2 |
| 8 | `2718144` | 文件作用域 `extern typeof(func) name;` 函数声明进入 extern imports/thunks（`DECLARE_STATIC_CALL` / `__SCT__`） | `c_extern_function_typeof` 0/2 |
| 9 | `2976dda` | `__builtin_unreachable()` 与 `noreturn` 函数调用终止控制流；GNU 属性提取 `noreturn`；常量 `if` 与 `do{}while(0)` 终止传播（`BUG()` / `BUILD_BUG()`） | `c_noreturn_unreachable` 0/4 |
| 10 | `101879a` | 常量条件三元与短路逻辑只降级选中分支；未选中分支只做类型探针并在 `const_dead` 下抑制静态除零/溢出诊断（`_calc_vm_trans`） | `c_const_ternary_dead_divzero` 1 通过/2 失败 → 3/3 |
| 11 | `5ccd905` | 语句表达式内非花括号控制体（if/循环/switch case）提升 `stmt_expr_depth`，防止分支块跨 Jump 泄漏栈值 | `c_stmt_expr_control_body` 0/2 |
| 12 | `21ea79a` | 同宽度仅符号位不同的整数指针隐式转换（`-Wno-pointer-sign`：`unsigned long*`→`long*` 等） | `c_pointer_sign_compat` 1/1 |
| 13 | `4d40edd` | 经匿名结构体/联合体成员路径的位域存储（`struct_group(..., priv_flags:32)`、`skb->slow_gro`） | `c_bitfield_anon_assign` 1/1 |
| 14 | `d587f7b` | 变参尾实参的 const 数组退化保留限定符（`WARN_ONCE(..., dev->name, ...)`） | `c_varargs_const_array` 0/1 |
| 15 | `6b9c7ca` | 块作用域未定长数组指示初始化长度取最大下标+1（`pci.h:625` `speed_conv[20..25]`） | `c_local_unsized_designated_array` 0/1 |
| 16 | `bb40c01` | 修正卡 15 回归：传给未定长计数的 token 切片裁剪到初始化器表达式（恢复 `char s[] = "..."` 与相邻字面量） | 由首轮全量门禁 22 个测试失败暴露（2.3） |
| 17 | `62685c7` | 修正卡 8 回归：函数类型 typedef 声明列表的每个声明子都写入 `sig_log`/`fn_signatures`（expat `prolog0, prolog1, ...`） | 由首轮全量门禁 `fixture_known_red_ratchet` 暴露（2.3） |

卡的每次提交都走编排者提交门禁（300 行棘轮、卫生、fmt、构建、定向测试、目标 clippy `-D warnings`）；证据在 `fix/r14/c*/`、`fix/v08/r14-*` 与 8.8 的汇总文件。

### 2.3 过程事件（如实）

1. **工人通道**：内置子代理通道仍报 `Model request failed`（原因 UNKNOWN）；所有卡由编排者直接按 TDD 红绿（先红态日志，再实现，再绿态 + 定向回归 + 构建/探针）与提交门禁完成。每个卡的提交说明（`r14c*-msg.txt` / `fix/r14/c*/red.txt` / `green*.txt` / `gate.out`）均保留。
2. **卡 5 暴露 `compute_interface_digest` 的规范化类型指数展开**：`fs_iomap_iter.o` 在卡 5 修复后首次通过前端，却在 `compute_interface_digest` 中因 `format_canonical_type` 每遇到一个聚合就 `visited.remove(&ty)`、共享内核类型（`iomap_iter` 两个 `iomap`、`inode`/`dentry` 指针图）被逐字段重复展开；有界地址空间下 118 秒 / 7.5 GiB 后 `memory allocation of 15032385536 bytes failed`（SIGABRT）。根因用 `RUST_BACKTRACE=full` 调用栈定位到 `format_canonical_type_inner` 递归；卡 5b 改为每个聚合 TypeId 在本顶层拼写中只展开一次（`visited` 不删除），单元测试红 589,822 字节 → 绿 ≤8,192 字节；`fs_iomap_iter.o` 恢复 35 秒 / 149 MiB / rc=0。
3. **两处 r14 自身回归在第一轮全量门禁被抓住**：首个链头 `6b9c7ca`（第 19 个提交）上，第一次 `i14chain` 的 step A 点名测试 25/25 通过，但单次全量门禁失败 22 个用例、7 个目标（`asm_cpp_macro_string_backslash` 1、`c_gnu_char_escape_e` 2、`c_native_string_data` 4、`c_string_concat_array_len` 3、`c_string_literal_escapes` 7、`cache_compiler_identity` 4、`fixture_known_red_ratchet` 1）。
   - 根因 A（卡 15）：`local_unsized_initializer_len` 把 `self.tokens[self.index + 1..]`（直到函数体末尾）交给 `count_unsized_array_items`；该函数对裸字符串字面量要求“整个切片都是 StringLit”，于是所有 `char s[] = "..."` / `"ab" "cde"` 退化为 `IncompleteArray` 并报 `E-TYPE-ASSIGN char* → char[]`。修复卡 16 `bb40c01`：按括号/花括号配对裁剪到初始化器结束（顶层 `;`/`,`），15 行改动；门禁 7 个回归目标全绿。
   - 根因 B（卡 8）：`if is_function_tentative_decl && pending_fn_decl.is_none()` 把整个注册块也条件化，函数类型 typedef 声明列表 `static PROLOG_HANDLER prolog0, prolog1, ...;` 中除第一个名字外都不进 `sig_log`/`fn_signatures`，expat `xmlrole.c` 出现 81 个新 `E-C11-DECLARATION unknown identifier`（fixture 错误数 4 → 85，ratchet 失败）。修复卡 17 `62685c7`：每个声明子都注册签名，仅 `pending_fn_decl` 保持 first-wins；expat fixture 错误数回到 4（baseline 5），`fixture_known_red_ratchet` 通过。
   - 修复后在同一最终头 `62685c7` 重跑整条集成链：step A 点名 32/32 目标通过；单次全量门禁 300 / 1974 / 0 / 4（261 秒，10:53:10 → 10:57:31）；clippy `-D warnings` rc=0（18.43 秒）；发布构建 rc=0（44.96 秒，`45df73f39eb02f47`，25,180,704 字节）；覆盖率单次规范命令 rc=0（1416 秒，插桩下 300 / 1974 / 0 / 4、`could-not-compile=0`，133,548 / 161,893 = 82.49%，函数 6,573 / 7,595 = 86.54%，1078 个 profraw）。首轮失败链的摘要保留在 `fix/v08/i14chain.*.old`。
4. **验收 `r14accept`（11:22:27 → 11:32:40，约 10 分 13 秒）**：98 片段期望返回码矩阵 r13 发布 / r14 发布 / r14 调试各 98/98（mismatch 均为 none）；18-TU 回归集 r13 与 r14 都是 17/17；`kernel/user` 两个二进制都是 rc=1、201 个错误（上限）、无 panic，首错从 r13 的 `mm.h:1126 E-C11-LVALUE` 前移到 r14 的 `kernel/user.c:40 E-TYPE-UNION-INIT union initializer may initialize only one member`；807 行片段矩阵（`r13` 发布 → `r14` 发布）保持通过 618、保持失败 169、**FIXED 20**、**BROKE 0**、其它变化 0。
5. **逐修复红态复核（`f2a7420..62685c7` 共 21 个提交）**：`verify-red.sh` 输出 `checked=18 red-assert=18 red-compile=0 not-red=0 invalid=0`、`checkout errors recorded: 0`（11:34:56 → 11:36:28）。3 个 NO-TEST-FILES：`de3bd12`（仅新增库内单测 `v2::module::canonical_type_budget_test`，红/绿见 `fix/r14/c5b/`）、`bb40c01` 与 `62685c7`（回归修复，红态由首轮全量门禁失败给出，见 2.3 第 3 条）。
6. **RP18 与探针清单修正**：见 8.2 与 2.4；RP18 结果文件首末 `11:37:12` → `12:27:17`，`rp-drive` 整轮 50 分 41 秒（`11:36:59` → `12:27:40`）。
7. **自检与 R8**：`bash scripts/self-check.sh` 输出 `PASS: self-check`（rc=0）；最终头单次全量日志内逐项核对 R8 四道门与 `fixture_known_red_ratchet` 全绿（8.3）。

### 2.4 对 r13 报告的勘误与输入修正

1. **探针清单 `__OPTIMIZE__` 修正**：r13 及之前的 `rp10-*.json` 缺少 `__OPTIMIZE__` 宏，内核头文件 `include/linux/compiler_types.h` 的 `__compiletime_assert` 因而走非优化分支（`((void)(condition))`），`include/linux/build_bug.h` 的 `BUILD_BUG()` 变成空语句，r12/r13 的 `E-CHECK-MISSING-RETURN` 墙里因此混入了 `rmap.h:295/307`、`swapops.h:346` 等真实内核 `-O2` 下不会缺少返回的函数（r13 报告 RP17 含计数 50/50/51）。RP18 统一在 811 份清单的 `defines` 中加 `"__OPTIMIZE__": "1"`（旧清单备份 `orch-probe/manifests-rp10-noopt/`）；修正后 `mm/mseal.o` 在 r14 上由旧清单的 `rmap.h:295 E-CHECK-MISSING-RETURN` 变为 rc=0（8.2）。因此 RP17→RP18 不是纯编译器对照，使用时须同时考虑该输入修正。
2. **r14 片段矩阵行数**：r13 报告记 782 行（780 + `pva1`/`pva2`）；r14 的 `snip-matrix.sh` 实测 807 行（总行数差异原因 UNKNOWN；本轮未删改片段清单，只按脚本实际输出报告 807）。
3. **`kernel/user` 首错变化**：r13→r14 的 18-TU 回归集里 `kernel/user` 首错从 `mm.h:1126` 前移到 `kernel/user.c:40 E-TYPE-UNION-INIT`；这是 r14 修掉 LVALUE 墙后显露的下一层错误，不是新增回退（错误数仍为 201 上限，无 panic；RP18 中该 TU 的状态见 4.2）。

## 3. 分级进度表

| 级别 | 状态 | 依据 |
|---|---|---|
| L0 环境探测与基线复现 | 完成 | 第 1 节环境表 |
| L1 单 TU 压力探测 | 完成 | K 系列缺口清单与最小复现 |
| L2 整树接入 | **部分** | 前端/中端：config-l3 的 810 个 C TU，r14 通过 **423** 个（RP18，freestanding 清单 + `__OPTIMIZE__=1`；387 失败，0 panic，0 超时）；目标文件通道：**5 / 423**（EP4）；**链接产出可引导镜像：未达成** |
| L3 可启动内核 | 未开始 | 被 L2 门禁阻断 |
| L4 用户态与桌面 | 未开始 | 同上 |

L2 门禁未达成的阻断（RP18 实测；"首错"＝该 TU 的第一条错误，`rp18/res/*.json`；"含"＝从 `rp18/diag/*.out` 全量诊断（每 TU 上限 1024 条）统计出现该错误的 TU 数；`fix/v08/rp18-walls.txt` / `rp18-cluster.txt` / `rp18-movement.txt`；**RP18 清单含 `__OPTIMIZE__=1`，与 RP17 的旧清单不同，见 2.4 第 1 条**）：

1. **`E-C11-SYNTAX`**：首错 **125** / 含 **125**。聚类：`include/linux/efi.h:1127`（7）、`include/linux/filter.h:1846`（4）、`include/linux/memory-tiers.h:111`（3）、`typeof(...)` 数组/指针访问（3）、`init/version-timestamp.c:11` 的 `_Generic` 控制表达式（2）、`include/uapi/linux/hdreg.h:58`（2）、`include/linux/crypto.h:484`（2）、`include/net/ipv6.h:1030`（2）等。未修。
2. **`E-CHECK-UNINIT-READ`**：首错 **68** / 含 **116**。聚类：`include/linux/dmaengine.h:1125` `spinlock_flags`（首错 4、含 11）、`arch/x86/boot/compressed/ident_map.c:99/151/193` 的 `next`（首错 2）、`drivers/base/core.c:1324` 的 `scoped_guard` 形状（1）等。未修。
3. **`E-PP-INCLUDE-NOT-FOUND`**：首错 **41** / 含 **41**，主要宿主工具（`rp18-cluster` host 桶 41 个含错 TU 中 `E-PP` 39、`E-UNSUPPORTED-FEATURE` 2；缺失 libc 头路径）。未修。
4. **`E-C11-DECLARATION`**：首错 **40** / 含 **77**。主要为 `unknown local _res`（`lib/kasprintf.c:25`、`fs/filesystems.c:276`、`block/bdev.c:523`、`block/blk-mq.c:4398` 等）、`bdi_list`、`failed_read_work`、`dquirks_list`、`serial8250_isa_config` 等静态/局部名，以及 `unknown identifier __UNIQUE_ID_x__448`、`fs_param_is_u32` 等。
5. **`E-IR-TYPE`**：首错 **30** / 含 **30**（RP17 为 0，本轮修掉前置墙后显露）。分类：10 个 `operand must have an integer TypeId`（`block/blk-flush.o` 等）、6 个 `FieldPtr output pointer target does not match field type`（`drivers/misc/mei/dma-ring.o` 等）、12 个 `operand has the wrong type: expected TypeId(8) actual TypeId(...)`（`arch/x86/boot/compressed/string.o`、`drivers/video/fbdev/core/cfbcopyarea.o` 等）、1 个 `value slot or signature cannot be unit`（`kernel/ksysfs.o`）、1 个其它。根因未定位（UNKNOWN）。
6. **`E-TYPE-ASSIGN`**：首错 **15** / 含 **39**。聚类：`arch/x86/include/asm/realmode.h:86`（`unsigned long`→`unsigned char[1]`，3）、`include/net/neighbour.h:603`（`unsigned char[32]`→`const ...`，2）、`include/uapi/linux/virtio_ring.h:201`（`struct vring_avail*`→…，2）、`arch/x86/boot/pm.c:69`（1）等。
7. **其余中等墙**：`E-TYPE-QUALIFIER-DISCARD` 首错 12 / 含 18；`E-TYPE-INCOMPLETE` 10 / 13；`E-TYPE-CONST-WRITE` 7 / 12；`E-LOCAL-SLOT-LIMIT` 5 / 6；`E-CHECK-ARRAY-BOUNDS` 5 / 7；`E-TYPE-BITFIELD` 首错 3 / 含 10（`block/ioctl.o` 的 `hdreg.h:38` named bit-field as a direct union member 等）；`E-CHECK-MISSING-RETURN` 2 / 4；`E-TYPE-UNION-INIT` 1 / 1（`kernel/user.c:40`）；`E-IR-SHAPE` 1 / 1（RP17 为 24）；`E-C11-GENERIC-NO-MATCH` 2 / 2；`E-TYPE-STRUCT-INIT` 2 / 2；`E-C11-STATIC-INIT` 2 / 2；`E-TYPE-ARRAY-LENGTH` 2 / 2；`E-TYPE-OPERATOR` 3 / 15；`E-C11-LVALUE` 3 / 15；`E-TYPE-UNKNOWN-FIELD` 1 / 22（RP17 为 65 首错 / 332 含）；`E-UNSUPPORTED-FEATURE` 2 / 2；单 TU 码 `E-IR-LOCAL`、`E-IR-CAST`、`E-IR-ENTRY`、`E-C11-UNDEFINED-FUNCTION`、`E-TYPE-INDEX` 各 1。

RP17→RP18 逐 TU 迁移（`rp18-movement.txt`）：29 个 RP17 通过 TU 全部保持通过（pass→pass 29），0 个回退；394 个 RP17 失败 TU 新通过（fail→PASS，全部在 `rp18-facts.txt` 列出）；其余 387 个仍失败，其中 281 个含错数减少、106 个不变、0 个变多。新通过主要来自旧首错墙清零：128 位整数（131 首错）、`mm.h` LVALUE、`frame_address`/`return_address`、`apic.h:253`、`E-IR-SHAPE`、`u_flags`/`ubuf`/`bpfptr.h:18`、`pci.h:625` 等；RP18 新首错 `E-IR-TYPE` 30 个多为旧 int128/LVALUE/unknown-field 首错 TU 前移后的下一层 IR 验证错误（如 `block/blk-lib.o`、`mm/list_lru.o`、`drivers/misc/mei/init.o`）。

RP17 → RP18 墙状态（"含"列 RP17 来自 r13 报告/`rp17-walls.txt`，RP18 来自 `rp18-walls.txt`）：

| r13 报告的墙 | RP17 含 | RP18 含 | 状态 |
|---|---|---|---|
| 128 位整数（`E-ABI-INT128-UNSUPPORTED`） | 185 | 0 | **已修**（卡 4；对象存储仍报该码，但 RP18 已无 TU 命中） |
| `mm.h` 局部结构体 LVALUE（`E-C11-LVALUE`） | 464 | 0 | **已修**（卡 5） |
| `__builtin_frame_address` / `__builtin_return_address` / `__builtin_prefetch` | 128 / 209 / 36 | 0 / 4 / 0 | frame/prefetch **已修**（卡 3）；return_address 仅余 4 个 TU |
| `__init_begin` 冲突 | 369 | 0 | **已修**（卡 7） |
| 匿名成员 `u_flags` / `ubuf` / `bpfptr.h:18` | 215 / 130 / 179 | 0 / 0 / 0 | **已修**（卡 2） |
| `apic.h:253` / `__SCT__` | 42 / 45 | 0 / 0 | **已修**（卡 9 / 卡 8） |
| `E-IR-SHAPE` | 24 | 1 | 卡 1 / 卡 11 / 卡 5b 后仅余 1 |
| `pci.h:625` 数组指示符越界（`E-TYPE-ARRAY-INIT`） | 24 | 0 | **已修**（卡 15/16） |
| `E-TYPE-QUALIFIER-DISCARD` | 26 | 18 | 卡 14 修 WARN_ONCE const 数组尾实参；剩余 18 含 / 12 首错 |
| `E-CHECK-DIV-ZERO`（mman.h:156） | 26 | 0 | **已修**（卡 10） |
| `E-TYPE-BITFIELD`（匿名路径位域存储） | 36 | 10 | 已修匿名路径存储（卡 13）；剩余 10 含（named bitfield union 等） |
| `E-CHECK-MISSING-RETURN` | 116 | 4 | apic BUG 已修（卡 9）；BUILD_BUG 由 `__OPTIMIZE__` 清单修正 + 卡 9 `noreturn` 支持；余 4 含 / 2 首错 |
| `E-TYPE-ASSIGN`（含指针符号） | 169 | 39 | 卡 12 接受 `-Wno-pointer-sign`；余 39 含 / 15 首错 |
| `E-C11-DECLARATION` / `E-TYPE-UNKNOWN-FIELD` | 425 / 332 | 77 / 22 | 大幅下降；剩余见 4.2 |

## 4. 缺口清单

### 4.1 r13 报告的缺口/墙在 r14 的状态

| 条目 | RP17 含 | RP18 含 | 状态 |
|---|---|---|---|
| N1 `__builtin_object_size` / N4 `__builtin_strlen` / N6 `__func__` | 0 / 0 / 0 | 0 / 0 / 0 | 保持清零（RP18 首错与聚类中均无） |
| N2 变参函数定义（r13 已修） | 0 | 0 | 保持清零（未出现 `va_list`/`E-ABI-VARARGS-UNSUPPORTED` 首错） |
| N3 `__init_begin` | 369 | 0 | **已修**（卡 7） |
| N5 匿名成员 `u_flags` / `ubuf` | 215 / 130 | 0 / 0 | **已修**（卡 2） |
| N7 `pci.h:625` | 24 | 0 | **已修**（卡 15/16） |
| R11 `mm.h` 局部结构体 LVALUE | 464 | 0 | **已修**（卡 5） |
| R15 `frame_address` / `return_address` / `prefetch` | 128 / 209 / 36 | 0 / 4 / 0 | 基本清零（return_address 余 4） |
| 128 位整数 | 185 | 0 | **已修**（卡 4） |
| 变参调用 / W9L 族遗留 | 0 / 0 | 0 / 2（`E-C11-GENERIC-NO-MATCH` 2） | 变参保持清零；`_Generic` 余 2 |

### 4.2 本轮量出的墙（RP18 全量诊断；"首错/含"为 TU 数）

| ID | 位置 | 内核代码 | 首错 / 含 | 备注 |
|---|---|---|---|---|
| Q1 | `efi.h:1127`、`filter.h:1846` 等 | `E-C11-SYNTAX` | 125 / 125 | 最宽；未侦察 |
| Q2 | `dmaengine.h:1125`、`ident_map.c:99`、`core.c:1324` | `E-CHECK-UNINIT-READ` | 68 / 116 | `scoped_guard`、`spinlock_flags`、`next` 等 |
| Q3 | host tools 目录 | `E-PP-INCLUDE-NOT-FOUND` / `E-UNSUPPORTED-FEATURE` | 41 / 41；2 / 2 | host 桶 41 个含错 TU（39+2）；未修 |
| Q4 | `lib/kasprintf.c:25`、`fs/filesystems.c:276` 等 | `E-C11-DECLARATION` unknown local / unknown identifier | 40 / 77 | `_res`、`bdi_list`、`__UNIQUE_ID_x__448` 等 |
| Q5 | IR verify 位置 None | `E-IR-TYPE` | 30 / 30 | 10 integer TypeId、6 FieldPtr、12 wrong type(8→…), 1 unit, 1 other |
| Q6 | `realmode.h:86`、`neighbour.h:603`、`virtio_ring.h:201` | `E-TYPE-ASSIGN` | 15 / 39 | 其余见 `rp18-walls.txt` |
| Q7 | 多处 | `E-TYPE-QUALIFIER-DISCARD` / `E-TYPE-BITFIELD` / `E-TYPE-INCOMPLETE` / `E-TYPE-CONST-WRITE` | 12/18；3/10；10/13；7/12 | 未修 |
| Q8 | `kernel/user.c:40` | `E-TYPE-UNION-INIT` | 1 / 1 | 嵌套匿名联合体初始化假阳性/新显露 |
| Q9 | 其余小簇 | `E-LOCAL-SLOT-LIMIT` 5/6、`E-CHECK-ARRAY-BOUNDS` 5/7、`E-CHECK-MISSING-RETURN` 2/4、`E-IR-SHAPE` 1/1、`E-IR-LOCAL`/`E-IR-CAST`/`E-IR-ENTRY` 各 1 等 | — | 未侦察 |

### 4.3 r14 引入并已修的回归/缺陷

1. **卡 15 的字符串字面量未定长数组回归（`bb40c01`）**：见 2.3 第 3 条；首轮全量门禁 22 个测试失败，修复后回归目标全部通过（`c_string_literal_escapes` 12 通过、`c_native_string_data` 13 通过）。
2. **卡 8 的函数 typedef 多声明子回归（`62685c7`）**：见 2.3 第 3 条；expat 错误数 85 → 4（baseline 5）。
3. **卡 5b（`de3bd12`）**：接口摘要规范化类型指数展开（14 GiB 分配失败）已修；`fs_iomap_iter.o` 由 118 秒/7.5 GiB/SIGABRT 变为 35 秒/149 MiB/rc=0。
4. **RP18 回归**：`pass->fail = 0`；`fail->fail` 中 `more other = 0`、`fewer = 281`、`same = 106`。两处回归修复后无 TU 回退。

### 4.4 验收矩阵（最终头 `62685c7`，无 BROKE）

- 807 行片段矩阵（`utiny-r13` 发布 → `utiny-r14` 发布）：保持通过 618、保持失败 169、**FIXED 20**（`an1`、`an2`、`an3`、`an4`、`i128dbg`、`i128dbg2`、`s8b`、`s8d`、`s8e`、`sp1`、`sp2`、`sp7`、`sp9`、`vl1`、`w9s_18`、`w9t_03`、`w9t_14`、`w9t_20`、`ww50`、`ww51`）、**BROKE 0**、其它变化 0。
- 98 片段期望返回码矩阵：`utiny-r13` 对照 98/98、`utiny-r14` 98/98、`utiny-r14-dbg` 98/98，mismatch 均为 none。
- 18-TU 回归集：`utiny-r13` 与 `utiny-r14` 都是 17/17；`kernel/user` 两二进制 rc=1、201 错误、无 panic；首错由 r13 `mm.h:1126` 前移到 r14 `kernel/user.c:40 E-TYPE-UNION-INIT`。
- r14 上仍红的 clang 干净片段（`w9-redlist-r14.txt`）：6 个（r13 为 10 个，`w9t_03`/`w9t_14`/`w9t_20`/`w9s_18` 已通过；清单共 21 个）：`w9t_01`、`w9s_07`、`w9s_08`、`w9s_21`、`w9m_11`、`w9_39`。源码与首错见 `kernel-l2-r14-snippets.txt`。

### 4.5 其他缺口与已知问题

1. **`E-TYPE-UNION-INIT` 假阳性/新显露墙**：`kernel/user.c:40` 的嵌套匿名联合体初始化 `.uid_map = { { .extent[0] = {...}, .nr_extents = 1 } }` 报 `union initializer may initialize only one member`；r13 时被 `mm.h:1126` LVALUE 挡住，r14 后成为该 TU 首错（RP18 含 1）。未修。
2. **剩余 `E-CHECK-UNINIT-READ`**：`drivers/base/core.c:1324` 的 `scoped_guard(mutex, ...)` 形状（`for (...; !done; ...)` 循环体只执行一次但静态分析视为可能零次）报 `val` 可能未初始化；`include/linux/dmaengine.h:1125` 的 `spinlock_flags`（11 含）等同族；未修（RP18 含 116 / 首错 68）。
3. **探针清单输入修正未做 RP17 重基线**：见 2.4 第 1 条；r13 二进制在 `__OPTIMIZE__=1` 新清单上的通过数 UNKNOWN；RP18 的 423 通过中编译器修复与清单修正各自贡献的精确拆分未测（UNKNOWN）。
4. **内建 VM / llvm-ir 边界**：内置 VM 对 `FrameAddr`/`ReturnAddr` 报 `E-UNSUPPORTED-FEATURE`；llvm-ir 后端拒绝三者（`E-NATIVE-UNSUPPORTED-INST`）；c11-emit 渲染 GCC 内建。
5. **代码通道墙（EP4）**：见 8.9；LIR 拒绝聚合返回值（`i_uid_into_vfsuid` 161、`BORROWED_FD` 87、`class_jump_label_lock_constructor` 14、`class_irq_constructor` 2、`reciprocal_value` 1）、位域结构体字段（115）、闭包/间接调用（18 + extern thunk 1）、4 个 `E-IR-LOCAL`、1 个动态文件作用域初始化式、14 个下游 clang 拒绝；`c11-emit` 不支持位域结构体字段（卡 13 测试因此只 check）、间接调用/闭包、聚合返回值定义、可变文件作用域全局单元等沿用 r13 边界。
6. **用户裁决未实现项**（沿用 r13）：asm goto 的 LIR/c11-emit 渲染、`--emit obj` 无入口规格条目、16 位 realmode 目标、宿主工具 libc 头文件路径、寄存器钉扎不被任何 codegen 遵守。
7. **已知差异**（沿用 r12/r13，本轮未重测）：`(struct point){1,2}.y` 语法错误；数组成员初始化花括号省略；数组/指针混合运算的若干形状；数组到 `_Bool`/整数隐式转换；`typeof((T){...})` 数组长度补全；`typeof` 二元合成混合类型一律给 `int`。
8. **偶发竞态**（沿用 r12）：`cache_compiler_identity` / `native_testkit::utiny_bin` 并发构建 `utiny` 的 `ETXTBSY`；本轮未复现。

## 5. 修复提交列表

`f2a7420..integrate/l2-fixes-r14` 共 **21** 个提交（90 个文件、+4155 / −564 行；清单见证据 `kernel-l2-r14-commits.txt`）；`Cargo.toml` / `Cargo.lock` 相对 r13 无变化（diff 0 行），无新增第三方依赖。逐提交红态复核见 8.5：18 个有测试提交全部 RED-ASSERT，3 个 NO-TEST-FILES（1 个库单测、2 个回归修复）。

| 提交 | 内容 | 测试目标（红态失败/总数） |
|---|---|---|
| `76a8267` | 卡 1：分支初始化器操作数溢出；`can_branch` 抽离；cell/列表分支元素临时槽 | `c_ir_shape_stmt_expr_spill` (5/5) |
| `c67f268` | 卡 1b：`__builtin_mem*` 按最终签名定型 | `c_builtin_mem_decl_order` (1/1) |
| `86ae746` | 卡 2：匿名成员/链式指定初始化器；InitTree | `c_init_designators` (3/3) |
| `905f43e` | 卡 3：`__builtin_frame_address`/`return_address`/`prefetch` | `c_builtin_addr` (5/5) |
| `cd026f0` | 卡 4：128 位右值算术 64 位对下降 | `c_int128_lowering` (3/4) |
| `19d15fa` | 卡 4b：`void *` 排序比较 | `c_void_ptr_compare` (1/1) |
| `c2a73d7` | 卡 4c：枚举下标解包与 `i+ptr` 顺序 | `c_enum_ptr_index` (1/1) |
| `e3a89d5` | 卡 5：局部结构体 `.` 成员基名进栈单元 | `c_local_struct_member` (3/3) |
| `de3bd12` | 卡 5b：规范化类型每个聚合只展开一次 | 库单测 1 失败（NO-TEST-FILES） |
| `a2fcd35` | 卡 6：局部声明先绑定再降级初始化器 | `c_local_self_init` (2/2) |
| `2935b84` | 卡 7：块作用域 extern 对象按 C11 兼容比较 | `c_block_extern_unsized_array` (2/2) |
| `2718144` | 卡 8：`extern typeof(func)` 函数声明入 extern imports | `c_extern_function_typeof` (2/2) |
| `2976dda` | 卡 9：`noreturn` / `__builtin_unreachable` 控制流终止 | `c_noreturn_unreachable` (4/4) |
| `101879a` | 卡 10：常量条件死分支不求值/不诊断 | `c_const_ternary_dead_divzero` (2/3) |
| `5ccd905` | 卡 11：语句表达式内控制体不再泄漏栈值 | `c_stmt_expr_control_body` (2/2) |
| `21ea79a` | 卡 12：同宽指针符号兼容（`-Wno-pointer-sign`） | `c_pointer_sign_compat` (1/2) |
| `4d40edd` | 卡 13：匿名成员路径位域存储 | `c_bitfield_anon_assign` (1/2) |
| `d587f7b` | 卡 14：变参尾实参 const 数组退化保留限定符 | `c_varargs_const_array` (1/1) |
| `6b9c7ca` | 卡 15：局部未定长数组按最大指示下标定长 | `c_local_unsized_designated_array` (1/1) |
| `bb40c01` | 卡 16：裁剪局部未定长计数切片（修卡 15 回归） | 首轮全量门禁 7 个目标失败（NO-TEST-FILES） |
| `62685c7` | 卡 17：函数 typedef 多声明子全部注册（修卡 8 回归） | 首轮全量门禁 `fixture_known_red_ratchet` 失败（NO-TEST-FILES） |

## 6. 性能与体积对照表

| 轮次 | 发布二进制（字节） | 全量测试 | 行覆盖 |
|---|---|---|---|
| r11 | 24686400 | 268 / 1831 / 0 / 4 | 82.39% |
| r12 | 24880248 | 280 / 1905 / 0 / 4 | 82.42% |
| r13 | 25037744 | 282 / 1929 / 0 / 4 | 82.44% |
| r14 | 25180704 | 300 / 1974 / 0 / 4 | 82.49% |

| 性能项 | 数值 | 来源 |
|---|---|---|
| RP18 整轮墙钟（最终头 debug `ccccc09f`，6 个 worker） | 50 分 41 秒（11:36:59 → 12:27:40；结果文件首末 11:37:12 → 12:27:17） | 实测 |
| RP18 单 TU 耗时（debug，全部 810 个 TU） | 中位数 22.30 秒，p90 38.30 秒，p99 48.20 秒，最大 57.2 秒（`kernel/fork.o`）；合计 17,859 秒（平均 22.05 秒） | 实测 |
| RP17 整轮墙钟（r13 debug，对照，旧清单） | 57 分钟（中位数 24.70 秒，p90 45.20 秒，p99 61.20 秒，最大 72.8 秒） | 沿用 r13 报告 |
| r14 构建 + fmt + 点名测试（最终头） | 约 16 秒（10:52:54 → 10:53:10：debug 构建、fmt rc=0、点名 32/32） | 实测 |
| r14 全量测试（单次调用） | 261 秒（10:53:10 → 10:57:31，300 个目标） | 实测 |
| r14 clippy（全部目标）+ 发布构建 | 65 秒（10:57:31 → 10:58:36；clippy 18.43 秒、release 44.96 秒） | 实测 |
| r14 覆盖率（单次命令，清空 `target-cov14`） | 1416 秒（10:58:36 → 11:22:19；冷建插桩目标 + 300 目标测试；插桩下 300 / 1974 / 0 / 4，`could-not-compile=0`，行 82.49%，函数 86.54%，1078 profraw） | 实测 |
| 验收（98 片段 × 3 个二进制、18-TU 回归集、807 片段矩阵） | 约 10 分 13 秒（11:22:27 → 11:32:40） | 实测 |
| 逐修复红态复核（21 个提交，18 个有测试）+ self-check/R8 + redlist | 约 2 分 30 秒（11:33:27 → 11:36:28；红态复核 11:34:56 → 11:36:28，18 RED-ASSERT） | 实测 |
| EP4 目标文件通道探针（423 个通过 check 的 TU，4 并发） | 9 分 29 秒（12:28:47 → 12:38:16） | 实测 |
| r14 卡红/绿与提交门禁 | 各卡日志在 `fix/r14/c*/`（门禁均在 1 分钟内完成） | 实测 |
| r13 覆盖率（对照） | 524 秒（暖页缓存；首头 1154 秒，差异原因 UNKNOWN） | 沿用 r13 报告 |

## 7. 结论

验证到 L2（部分）。

- r14（`62685c7`）门禁实测：全量测试 300 目标 / 1974 通过 / 0 失败 / 4 忽略；行覆盖 82.49%（133,548 / 161,893，门槛 80%），函数覆盖 86.54%；clippy 与发布构建 rc=0；`cargo fmt --all -- --check` rc=0；`self-check` PASS；R8 四道门通过（8.3）。
- 前端/中端整树探针（RP18，freestanding 清单 + `__OPTIMIZE__=1`，810 个 config-l3 C TU，调试二进制 `ccccc09fd44c1af7`）：通过 **423**、失败 **387**、0 panic、0 超时；对比 RP17（旧清单，29 通过）fail→pass 394、pass→pass 29、pass→fail 0、fail→fail 387（fewer 281 / same 106 / more 0）。r13 最宽的墙（128 位整数 131/185、mm.h LVALUE 126/464、frame/return/prefetch 75/128 + 12+1/209 + 14/36、u_flags/ubuf 28/215 + 4/130、apic.h:253 + __SCT__ 28/42 + 45、E-IR-SHAPE 23/24、pci.h:625 19/24、__init_begin 含 369）已作为错误清零；RP18 当前最宽的墙是 `E-C11-SYNTAX`（125/125）、`E-CHECK-UNINIT-READ`（68/116）、`E-PP-INCLUDE-NOT-FOUND`（41/41）、`E-C11-DECLARATION`（40/77）、`E-IR-TYPE`（30/30）、`E-TYPE-ASSIGN`（15/39）、`E-TYPE-QUALIFIER-DISCARD`（12/18）。
- 本轮修复两处 r14 自身回归（卡 15 的局部字面量数组切片回归 `bb40c01`、卡 8 的函数 typedef 多声明子回归 `62685c7`）；首轮全量门禁失败后在同一最终头重跑整条链、验收、逐提交红态复核与 RP18。
- 验收：98 片段期望返回码矩阵三个二进制各 98/98；18-TU 回归集 r13 与 r14 都是 17/17；807 片段矩阵 FIXED 20 / BROKE 0 / 其它变化 0。
- 目标文件通道（EP4）：423 个通过 check 的 TU 中 **5** 个产出 `.o`（与 EP3 相同的 5 个）；其余 418 个主要卡在聚合返回值（161 `i_uid_into_vfsuid`、87 `BORROWED_FD`、14+2 构造函数、1 `reciprocal_value`）、位域结构体字段（115）、闭包/间接调用（18+1）、下游 clang 拒绝（14）、`E-IR-LOCAL`（4）、动态文件作用域初始化式（1）。
- **L2 门禁（链接产出可引导镜像）未达成**：RP18 仍有 387 个失败 TU，最宽墙为 `E-C11-SYNTAX`（125）、`E-CHECK-UNINIT-READ`（68）、`E-PP-INCLUDE-NOT-FOUND`（41）、`E-C11-DECLARATION`（40）、`E-IR-TYPE`（30）等。L3 可启动内核、L4 用户态与桌面未开始。

## 8. 验证报告

**8.1 r14 集成验收（编排者实测，最终头 `62685c7`，2026-12-20 10:52 – 11:32）**

- 集成：`integrate/l2-fixes-r14` @ `62685c7`（工作树 `wt/i03`；r13 `f2a7420` + 21 个提交，线性无合并）；卫生：Cargo diff 0 行、新增 allow/ignore 0、冲突标记 0、改动 crate 文件超 300 行 0（`fix/v08/i14chain.out`）；`cargo fmt --all -- --check` rc=0；点名 32 个目标全部通过。
- 全量测试单次调用（`--no-fail-fast`，`fix/i14/fulltest.log`，10:53:10 → 10:57:31）：300 个目标，1974 通过，0 失败，4 忽略。
- clippy（全部目标，`-D warnings`）rc=0（18.43 秒）；发布构建 rc=0（44.96 秒），`bin/utiny-r14` sha16 `45df73f39eb02f47`、25,180,704 字节；调试二进制 `bin/utiny-r14-dbg` sha16 `ccccc09fd44c1af7`、53,894,464 字节（10:57:31 刷新）。
- 验收 `r14accept`（11:22:27 → 11:32:40）：98 片段期望返回码矩阵 r13 发布 / r14 发布 / r14 调试 各 98/98；18-TU 回归集 r13 与 r14 都是 17/17；`kernel/user` 两个二进制都是 rc=1、201 错误、无 panic（首错从 `mm.h:1126` 前移到 `kernel/user.c:40`）；807 片段矩阵 FIXED 20 / BROKE 0 / 其它变化 0。
- r14 上仍红的 clang 干净片段 6 个（4.4，`fix/v08/w9-redlist-r14.txt`）。
- 最终头的门禁链日志是 `fix/v08/i14chain.out`；首轮失败链日志保留在 `fix/v08/i14chain.*.old`。

**8.2 内核探针 RP18（最终头 debug `ccccc09fd44c1af7`，810 个 TU，`stdlib=false` + `__OPTIMIZE__=1`，11:36:59 → 12:27:40）**

- 结果：**423 通过 / 387 失败 / 0 panic / 0 超时**；通过按桶 boot 25、image 392、vdso 4、host 2；失败按桶 image 338、host 41、boot 6、vdso 2。
- 对比 RP17（r13，旧清单）：pass→pass 29、fail→PASS 394、pass→FAIL 0、fail→fail 387；fail→fail 中 other 错误减少 281、不变 106、变多 0；`only asm goto/varargs` TU 为 0。逐 TU 明细见 `rp18-facts.txt` / `rp18-movement.txt`。
- 首错分布（全部 387 失败 TU，`rp18-movement.txt`）：`E-C11-SYNTAX` 125、`E-CHECK-UNINIT-READ` 68、`E-PP-INCLUDE-NOT-FOUND` 41、`E-C11-DECLARATION` 40、`E-IR-TYPE` 30、`E-TYPE-ASSIGN` 15、`E-TYPE-QUALIFIER-DISCARD` 12、`E-TYPE-INCOMPLETE` 10、`E-TYPE-CONST-WRITE` 7、`E-LOCAL-SLOT-LIMIT` 5、`E-CHECK-ARRAY-BOUNDS` 5、`E-TYPE-BITFIELD` 3、`E-TYPE-OPERATOR` 3、`E-C11-LVALUE` 3，其余 10 个码共 18 个 TU（`E-TYPE-STRUCT-INIT` 2、`E-C11-STATIC-INIT` 2、`E-UNSUPPORTED-FEATURE` 2、`E-CHECK-MISSING-RETURN` 2、`E-TYPE-ARRAY-LENGTH` 2、`E-C11-GENERIC-NO-MATCH` 2、`E-IR-LOCAL`/`E-C11-UNDEFINED-FUNCTION`/`E-TYPE-INDEX`/`E-TYPE-UNKNOWN-FIELD`/`E-IR-CAST`/`E-IR-SHAPE`/`E-IR-ENTRY`/`E-TYPE-UNION-INIT` 各 1）。
- 首错聚类（image+boot；完整聚类 `fix/v08/rp18-cluster.txt`）：`E-IR-TYPE` 的 12+10+6、`efi.h:1127` 7、`filter.h:1846` 4、`dmaengine.h:1125` 4、`memory-tiers.h:111` 3、`realmode.h:86` 3、`crypto.h:484` 2、`hdreg.h:58` 2、`ipv6.h:1030` 2、`ident_map.c:99` 2、`neighbour.h:603` 2、`virtio_ring.h:201` 2 等；单 TU 簇见 cluster 文件/`rp18-movement.txt`。
- 只剩 asm goto / 变参错误的 TU：**0**。
- 耗时：整轮 50 分 41 秒；结果文件首末 11:37:12 → 12:27:17；单 TU 合计 17,859 秒、平均 22.05 秒、中位数 22.30 秒、p90 38.30 秒、p99 48.20 秒、最大 57.2 秒（`kernel/fork.o`）；慢 TU 前 5：`kernel/fork.o` 57.2 秒、`kernel/sched/core.o` 57.0、`init/main.o` 53.9、`kernel/sched/build_utility.o` 52.2、`kernel/sched/fair.o` 51.5。
- 说明：RP18 使用 `__OPTIMIZE__=1` 清单（`rp-drive` 运行前已备份旧清单）；与 RP17 的差异含输入修正（2.4 第 1 条）。

**8.3 自检与 R8 四道门（`fix/v08/selfcheck-r14.log` / `gates-r14.txt` / `evidence-r14.txt`）**

- `bash scripts/self-check.sh` 输出 `PASS: self-check`（rc=0；`schema_self_check` 4 通过、`llms_txt_sync` 5 通过）。
- 在最终头 `62685c7` 的全量测试单次调用日志里逐个核对：Compiler Oracle（`compiler_oracle` 33 通过）、Diagnostics Quality Oracle（`rustc_diagnostics_parity` 7 通过）、Incremental/Parallel Parity（`incremental_parity` 5 通过、`v03_m5_parallel_incremental` 4 通过）、Frontend SPI Contract（`frontend_spi_contract` 4 通过），以及 `compiler_cli` 14、`pure_compiler_cli_contract` 3、`ir_vm` 23、`fixture_known_red_ratchet` 2，全部 0 失败。

**8.4 覆盖率门禁（AGENTS.md 原样单次命令，10:58:36 → 11:22:19，1416 秒，目标目录先清空）**

- rc=0；插桩下 300 个目标、1974 通过、0 失败、4 忽略，与未插桩全量门禁一致（`could-not-compile=0`）；行覆盖 133,548 / 161,893 = **82.49%**（门槛 80%），函数覆盖 6,573 / 7,595 = 86.54%，1078 个 profraw（`fix/i14/lcov-r14.info`）。
- 按 crate 的行覆盖见 `kernel-l2-r14-coverage.txt`（从 lcov 汇总；门槛是工作区整体）。

**8.5 逐修复红态复核（`fix/v08/red-recheck-r14.txt`，最终头 `62685c7`）**

- `verify-red.sh f2a7420 integrate/l2-fixes-r14`：`checked=18 red-assert=18 red-compile=0 not-red=0 invalid=0`，`checkout errors recorded: 0`（11:34:56 → 11:36:28）。
- 18 个有测试文件提交的父提交红态逐条见证据 `kernel-l2-r14-red-recheck.txt`（均 RED-ASSERT；`c_int128_lowering` 1 通过/3 失败、`c_const_ternary_dead_divzero` 1/2、`c_pointer_sign_compat` 1/2、`c_bitfield_anon_assign` 1/2 等）。
- 3 个 NO-TEST-FILES：`de3bd12` 只增库内单测 `v2::module::canonical_type_budget_test`（红：1 失败，589,822 字节；绿：≤8,192 字节）；`bb40c01`、`62685c7` 为回归修复无新测试文件（红态由首轮全量门禁失败给出：22 个测试失败/7 个目标，以及 c-expat 85 > baseline 5）。

**8.6 用户裁决记录**

r13 报告 8.6 的条目沿用；本轮新增 0 条。已裁决未实现项见 4.5 第 6 条。

**8.7 分支与仓库状态**

`verify/linux-7.3.8-tinycore-17.1` 由 `b79bd94`（r13 报告）前进到合并提交 `978b476`（`integrate/l2-fixes-r14` @ `62685c7` 并入验证分支）再加本报告提交；标签 `l2-r14`（annotated）打在报告提交上，`l2-r13` 是它的祖先。没有 push；`main` 仍是 `9d0e22b`；F: 主检出只接收分支引用与标签。

**8.8 证据清单（仓库内 `docs/acceptance/evidence/`，均为小体积文本）**

| 文件 | 内容 |
|---|---|
| `kernel-l2-r14-fulltest-summary.txt` | 全量测试单次调用的全部 `Running` / `test result` 行 + 汇总 |
| `kernel-l2-r14-commits.txt` | r13..r14 提交清单（21 条）与改动量 |
| `kernel-l2-r14-acceptance.txt` | 98 片段矩阵、18-TU 回归集、807 片段矩阵（`r14accept.out` + `accept-r14-summary.txt`） |
| `kernel-l2-r14-rp18-summary.txt` | RP18 汇总、清单 `__OPTIMIZE__=1` 修正说明、聚类（对 RP17）、逐 TU 迁移、耗时 |
| `kernel-l2-r14-selfcheck.txt` | 自检、R8 四道门、二进制身份 |
| `kernel-l2-r14-coverage.txt` | 规范单次覆盖率运行 + 按 crate |
| `kernel-l2-r14-red-recheck.txt` | 逐修复红态复核（18 RED-ASSERT）+ 库单测/回归修复红态说明 |
| `kernel-l2-r14-snippets.txt` | r14 上仍红的 clang 干净片段 |
| `kernel-l2-r14-walls.txt` | RP17 → RP18 全量诊断含计数与 by_code/首错分布 |
| `kernel-l2-r14-emit-probe.txt` | EP4 目标文件通道探针 |
| `kernel-l2-r14-card.txt` | r14 21 个提交与各卡红/绿/门禁摘要 |
| `kernel-l2-r14-movement.txt` | RP17 → RP18 迁移细节：首错去向、pass/fail 迁移、首错码分布 |

仓库外证据位置：集成门 `fix/i14/{build,named,fulltest,clippy,release,coverage-canonical}.log`、`fix/i14/lcov-r14.info`、`fix/v08/i14chain.out`；首轮失败链 `fix/v08/i14chain.*.old`；卡 `fix/r14/c*`（红/绿/门禁/汇总）；探针目录 `/home/admi/utiny-work/rp18/`（`res/*.json`、`diag/*.out`）、`/home/admi/utiny-work/rp17/`（对照）、旧清单 `orch-probe/manifests-rp10-noopt/`；聚类 `fix/v08/rp18-cluster.txt`、`fix/v08/rp18-facts.txt`、`fix/v08/rp18-walls.txt`、`fix/v08/rp18-movement.txt`、`fix/v08/r18probe.out`；验收 `fix/v08/r14accept.out`、`fix/v08/accept-r14-summary.txt`；EP4 `fix/v08/emit14.out`、`fix/v08/r14-emit.jsonl`；片段清单 `fix/v08/w9-redlist-r14.txt`；红态 `fix/v08/red-recheck-r14.txt`；编排脚本 `D:\Temp\utiny-orch\*.sh`。

**8.9 EP4：目标文件通道（最终头发布二进制 `45df73f39eb02f47`）**

- 做法：对 RP18 里通过 `check` 的 423 个 TU，逐个执行 `utiny build --emit obj --target native --target-triple x86_64-unknown-linux-gnu --backend c11-emit --cc-arg -O0 --safety-checks off`（无入口语义沿用用户追认）；耗时 9 分 29 秒（12:28:47 → 12:38:16）。
- 结果：**产出目标文件 5 / 423**：`arch/x86/kernel/cpu/capflags.o`（34,464 字节）、`arch/x86/lib/misc.o`（6,800）、`drivers/tty/vt/consolemap_deftbl.o`（1,680）、`scripts/mod/empty.o`（664）、`tools/objtool/libsubcmd/subcmd-config.o`（1,440）；与 EP1/EP2/EP3 的 5 个相同、字节数一致。
- 失败 418 个，按原因：`E-LIR-UNSUPPORTED-TYPE` 265 个聚合返回值（161 `call to i_uid_into_vfsuid returns an aggregate value`、87 `function BORROWED_FD returns an aggregate value`、14 `class_jump_label_lock_constructor`、2 `class_irq_constructor`、1 `reciprocal_value`）；115 个位域结构体字段；18 个闭包/间接调用（`E-NATIVE-UNSUPPORTED-INST`）；14 个下游 clang 拒绝生成的 C（`E-NATIVE-TOOLCHAIN-FAILED`）；4 个 `E-IR-LOCAL local slot is not declared`；1 个动态文件作用域初始化式（`E-LIR-UNSUPPORTED-INST`）；1 个函数指针常量指向模块外 extern thunk（`E-NATIVE-UNSUPPORTED-INST`）。
- 结论：L2 的“链接”门前，前端/中端墙之后还有 LIR / c11-emit 的墙；本轮只量不修，立项见 4.5 第 5 条。

**8.10 UNKNOWN 与保留意见汇总**

- 内置子代理通道故障的原因 UNKNOWN；TinyCore 根文件系统落盘路径 UNKNOWN；r2–r7 的全量测试目标数与覆盖率沿用 r8 报告的 UNKNOWN。
- `.wslconfig` 的 `autoMemoryReclaim=disabled` 是否被 WSL 3.5.0 真正采用 UNKNOWN（沿用 r13）。
- 覆盖率单次命令本轮 1416 秒（r13 最终头 524 秒、首头 1154 秒；差异原因 UNKNOWN，与页缓存/冷目标及 I/O 压力有关但未逐项测量）。
- RP18 与 RP17 的输入清单不同（RP18 增加 `__OPTIMIZE__=1`，2.4 第 1 条），r13 在新清单上的通过数为 UNKNOWN；RP17→RP18 的部分差异来自此修正，二者贡献的精确拆分未测。
- `E-IR-TYPE` 30 个首错的根因未定位（UNKNOWN）；`E-TYPE-UNION-INIT`（`kernel/user.c:40`）、`E-CHECK-UNINIT-READ`（`scoped_guard`/`spinlock_flags`）、其余 `E-TYPE-QUALIFIER-DISCARD` 等未读码修。
- r14 片段矩阵行数 807 与 r13 报告 782 的差异原因 UNKNOWN（2.4 第 2 条）。
- RP18 的 `rp18/diag/*.out` 每 TU 上限 1024 条错误、`rp18/res/*.json` 的 `other` 上限 60 条；"含"计数来自全量诊断，首错分布来自 `res/*.json`。