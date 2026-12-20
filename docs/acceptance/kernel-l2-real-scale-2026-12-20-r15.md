# L2 真实规模验证报告（Linux 7.3.8 + TinyCore 17.1）· r15 · 2026-12-20

- 集成对象：`integrate/l2-fixes-r15` @ `70c28fb`（r14 `62685c7` + 23 个提交；线性、无合并提交）；验证分支 `verify/linux-7.3.8-tinycore-17.1` 由 `302a35b`（r14 报告）前进到合并提交 `c5ce3f9`（本轮代码并入）再加本报告提交；本轮标签 `l2-r15`（本地，未推送）。
- 事实来源：卡证据目录 `fix/r15/c*`，集成门日志 `fix/i15/`，探针 `rp19/` 与 `rp18/`，编排者底稿 `fix/v08/`，以及第 8.8 节的证据文件。标注：**实测**＝编排者脚本量过；**推断**＝有旁证但未直接量；**UNKNOWN**＝没有可靠数据。
- 执行方式：子代理通道沿用 r14 的故障状态（本轮未再尝试）；23 个提交（卡 1–23）由编排者按同一 TDD 红绿 + 提交门禁路径完成；集成、门禁、验收、探针与报告由编排者完成。
- 本轮探针输入与 RP18 相同（freestanding 清单 + `__OPTIMIZE__=1`，`stdlib=false`），没有修改探针清单；因此 RP18→RP19 是同一输入下的编译器对照。本轮新发现清单与内核 Kbuild 仍有两处字符/宽字符模型差异（见 2.4 第 1 条，未在本轮修正）。

> **L2 门禁（链接产出可引导镜像）未达成。** r15 最终头 `70c28fb` 调试二进制在 810 个 config-l3 C TU 上通过 **601** 个（r14 RP18 为 423，新增通过 178，回退 0）。r14 报告的最宽墙本轮大幅下降或清零：`E-C11-SYNTAX` 125→68（含）、`E-CHECK-UNINIT-READ` 116→62 含 / 68→34 首错、`E-C11-DECLARATION` 77→34 含 / 40→12 首错、`E-IR-TYPE` 30→2、`E-TYPE-ASSIGN` 39→19 含 / 15→6 首错、`E-TYPE-QUALIFIER-DISCARD` 18→1、`E-TYPE-CONST-WRITE` 12→0、`E-TYPE-INCOMPLETE` 13→6、`E-LOCAL-SLOT-LIMIT` 6→3、`E-CHECK-ARRAY-BOUNDS` 7→1、`E-C11-GENERIC-NO-MATCH` 2→0；`E-PP-INCLUDE-NOT-FOUND` 41→41（宿主工具为主）保持。最终头门禁全绿（全量测试 323 目标 / 2009 通过 / 0 失败 / 4 忽略；行覆盖 82.50%；clippy/release/fmt rc=0）；验收 98 片段矩阵三个二进制各 98/98、18-TU 回归 17/17、807 片段矩阵 FIXED 3 / BROKE 1（`c8` 为 clang 判定的误接受纠正）/ 其它变化 0；逐提交红态复核 23/23 RED-ASSERT；RP19 pass→fail 0。当前最宽剩余墙：`E-C11-SYNTAX`（首错 68 / 含 68）、`E-PP-INCLUDE-NOT-FOUND`（41 / 41）、`E-CHECK-UNINIT-READ`（34 / 62）、`E-C11-DECLARATION`（12 / 34）、`E-TYPE-ASSIGN`（6 / 19）、`E-IR-SHAPE`（5 / 5）、`E-TYPE-OPERATOR`（4 / 11）、`E-CHECK-MISSING-RETURN`（4 / 4）。L3、L4 未开始。

## 1. 环境基线表

| 项 | 值 | 来源 |
|---|---|---|
| 宿主 / Linux 环境 | 沿用 r14 报告（Windows 10.0.26300 x64、WSL2 Ubuntu 26.04.1、ext4 1007 GB、VHD 在 F: 机械盘） | 沿用 r14 报告 |
| 页缓存回收与 I/O | 沿用 `.wslconfig`（`autoMemoryReclaim=disabled`）；本轮集成链、验收、逐修复红态、EP5 与 RP19 全程串行；RP19 期间以 `fix/v08/CARGO-HALT` 阻止 cargo/rustc 并发 | 实测（脚本） |
| Rust / 本机 C | rustc 1.99.1（`RUSTUP_TOOLCHAIN=1.99.1`）；Ubuntu clang 21.1.8（经 `ccshim`） | 实测 |
| 构建环境变量 | 门禁/覆盖率 `CARGO_BUILD_JOBS=4`，构建 `6`；`CARGO_PROFILE_DEV_DEBUG=0`、`CARGO_PROFILE_TEST_DEBUG=0`、`CARGO_PROFILE_RELEASE_DEBUG=0`；`target-i04`（集成/门禁）、`target-cov15`（覆盖率）、`target-red`（红态复核，临时） | 实测 |
| 仓库 | 主检出 `F:\workSpace-self\UTinyCompiler`（`main` @ `9d0e22b`，未动）；ext4 克隆 `/home/admi/utiny-work/UTinyCompiler`；集成工作树 `wt/i03`；文档工作树 `wt/i04` | 实测 |
| 被测对象 | Linux 7.3.8（`orch-probe/kcopy`，Makefile `VERSION = 7 PATCHLEVEL = 3 SUBLEVEL = 8`）；config-l3；TinyCore 17.1 | 实测 / 沿用 |
| 内核构建口径 | `clang -std=gnu11 --target=x86_64-linux-gnu`，三个强制包含；探针清单沿用 r14 的 `__OPTIMIZE__=1`；清单仍缺 Kbuild 的 `-fshort-wchar` 与 `-funsigned-char` 语义（2.4） | 实测 |
| 本轮二进制（最终头 `70c28fb`） | 调试 `700d140fbaf25e9a`（54,188,864 字节，`bin/utiny-r15-dbg`，19:03:21）；发布 `a520fde69d5fc3b5`（25,288,648 字节，`bin/utiny-r15`，19:04:06） | 实测 |

## 2. 编排台账

### 2.1 集成轮次（r2–r13 沿用 r14 报告第 2.1 节，未重测）

| 轮次 | 头提交 | 发布二进制（字节 / sha16） | 全量测试（目标/通过/失败/忽略） | 行覆盖 |
|---|---|---|---|---|
| r13 | `f2a7420` | 25037744 / `7fa114fd8a74227b` | 282 / 1929 / 0 / 4 | 82.44%（132,283 / 160,454） |
| r14 | `62685c7` | 25180704 / `45df73f39eb02f47` | 300 / 1974 / 0 / 4 | 82.49%（133,548 / 161,893） |
| r15 | `70c28fb` | 25288648 / `a520fde69d5fc3b5` | **323 / 2009 / 0 / 4**（18:54:22 → 19:03:21，单次调用） | **82.50%**（134,270 / 162,743；AGENTS.md 原样的单次 `cargo llvm-cov`，1275 秒，插桩下同样 323 / 2009 / 0 / 4、`could-not-compile=0`；`fix/i15/lcov-r15.info`） |

### 2.2 本轮修复卡台账（2026-12-20，23 个提交）

| 卡 | 集成提交 | 内容 | 红态（提交说明/复核） |
|---|---|---|---|
| 1 | `d4b50e7` | 文件作用域全局单元在降级初始化器之前绑定（自引用 `LIST_HEAD` / `DECLARE_WORK` 等） | `c_global_self_init` 0/2 |
| 2 | `a3c0e7f` | `for` 后置表达式在循环体之后降级，合并 `continue` 路径的初始化快照 | `c_uninit_for_post` 1/2（通过 1 / 失败 1） |
| 3 | `f16f444` | GNU `__label__` 局部标签与块作用域、asm goto 标签 | `c_gnu_local_label` 0/3 |
| 4 | `f304924` | 前向 `goto` 的初始化状态在标签处合并 | `c_goto_init` 0/2 |
| 5 | `f4190c3` | 记录完成标志替代空字段判断（空 struct / 仅匿名联合体 struct） | `c_incomplete_record` 2/3（失败 1） |
| 6 | `1444d24` | GNU aligned 包装类型在兼容性、退化与成员访问中等价处理 | `c_aligned_type_compat` 0/2 |
| 7 | `d9f5009` | 未定长 `extern T arr[]` 的常量下标不做数组越界检查 | `c_unsized_extern_bounds` 0/1 |
| 8 | `8295b31` | GNU `__alignof__(expr)` 表达式形式与 `typeof` 中 `_Alignof` 操作数 | `c_alignof_expr` 0/2 |
| 9 | `5a23dcc` | GNU 数组范围指示符 `[lo ... hi]`（含未定长数组长度计数） | `c_range_designator` 0/1 |
| 10 | `0760de3` | 下标/指针算术中 `_Bool` 提升为 `int` | `c_bool_index` 0/1 |
| 11 | `7aa7cba` | GNU `void * - void *` 先 `PtrToInt` 到 i64 再相减 | `c_void_ptr_diff` 0/1 |
| 12 | `3791827` | 文件作用域 `const T *` 的 `const` 放在被指对象而非变量（修假阳性 const-write；同时拒绝 `T *const` 写入，见 4.4 c8） | `c_pointer_target_quals` 0/1 |
| 13 | `0a6ede6` | `typeof` 二元表达式数组退化与运算符结果类型（`ALIGN` 数组） | `c_typeof_binary_arrays` 0/1 |
| 14 | `6af3d4e` | `typeof` 调用参数中的 GNU 内建结果类型（object_size/return_address/mem*/expect 等） | `c_typeof_builtin_call_args` 0/1 |
| 15 | `e154f7d` | 常量假 `if` 死分支中忽略 init/break 快照（`scoped_guard`） | `c_const_if_dead_branch` 0/1 |
| 16 | `324b72a` | 宽字符串字面量 `L"..."` 解码与降级为 `wchar_t` 数组 | `c_wide_string_literal` 0/1 |
| 17 | `0517994` | `_Generic` 数组到指针退化保留局部限定符（`ATTRIBUTE_GROUPS`） | `c_generic_array_quals` 0/1 |
| 18 | `57531fa` | `typeof(__builtin_offsetof(...) + n)` 只消费 offsetof 调用 | `c_typeof_offsetof_expr` 0/1 |
| 19 | `4bbbd45` | 前向枚举在 IR 类型表中原位补全（FieldPtr 类型不一致聚类） | `c_enum_forward_funcptr` 0/1 |
| 20 | `8223dca` | 自引用联合体占位原位补全 + 链接器类型重映射支持自引用 union | `c_union_forward_fieldptr` 0/1 |
| 21 | `04d4225` | 合成 global-init 函数中折叠常量整数全局初始化表达式（槽位上限聚类） | `c_global_init_const_slots` 0/1（父提交复核 1 通过/1 失败） |
| 22 | `d7be141` | 标签合并的未初始化守卫：识别 `((void *)0)` 空指针常量、局部指针 guard 关联（`&&` 右侧）、地址转义局部在标签合并保留已初始化路径 | `c_uninit_label_guards` 0/2 |
| 23 | `70c28fb` | 短路/条件空指针守卫：`&&` 左侧与正/负 `if` 条件中的局部变量在受保护表达式/分支内已知 truthy，避免卡 22 的 NULL 识别带来的 E-CHECK-NULL-DEREF 假阳性 | `c_null_guard_short_circuit` 0/2 |

卡的每次提交都走编排者提交门禁（300 行棘轮、卫生、fmt、构建、定向测试、目标 clippy `-D warnings`）；证据在 `fix/r15/c*/`、`fix/v08/r15-*` 与 8.8 的汇总文件。

### 2.3 过程事件（如实）

1. **工人通道**：内置子代理通道沿用 r14 的 `Model request failed` 故障状态（本轮未再尝试，原因 UNKNOWN）；23 个卡全部由编排者直接按 TDD 红绿与提交门禁完成。
2. **卡 20 暴露链接器的自引用 union 递归**：仅把 union 占位原位补全后，自引用 union 变成 IR 类型表中的环；`__utiny_globals_init` 与模块构建通过后，链接器 `remap_type_id` 的 `TypeKind::Union` 分支没有像 `Struct` 那样先绑定 `memo`，在 `lib/rhashtable.o` 上无限递归（默认 8 MB 栈溢出、无限栈下 7 秒耗尽 8 GiB 地址空间）。卡 20 在链接器 `type_compat.rs` 抽出 `remap_union_type`（规范化 nominal digest、先绑定 memo、字段统一），重探针后 `lib/rhashtable.o` 通过。
3. **卡 21 的常量求值器**：cstate 的 `intel_cstates_match[]` 的 `GENMASK`/`VFM` 宏展开含 `sizeof(struct{ _Static_assert(...);})`、`__builtin_choose_expr` 与混合 `typeof` 转换；第一版折叠只处理字面量/算术，探针仍报 `E-LOCAL-SLOT-LIMIT`（行 615），补上 `SizeofType`/`AlignofType` 与同符号比较折叠后 `cstate.o` 通过，且保留 `E-CHECK-CONST-OVERFLOW`/`E-CHECK-DIV-ZERO` 诊断（测试覆盖）。
4. **两轮回归发现与修复（卡 22 / 卡 23，如实）**：在首个完整链头 `04d4225`（卡 1–21）上，全量门禁 321 / 2005 / 0 / 4 通过、覆盖率 82.49%（533 秒）；第一次 RP19（归档 `rp19-pre22/`）为 594 通过 / 216 失败，出现 2 个 `pass→FAIL`：`drivers/pci/vc.o`（`status_pos2`，在 `link && ...` 右侧读取）和 `mm/page_vma_mapped.o`（`ptl`，地址 `&ptl` 传给 map_pte 后在标签后使用），都是卡 4 前向 goto 标签合并更精确后的假阳性。卡 22 `d7be141` 修复（识别 `((void *)0)` 空指针常量、标签合并局部指针 guard 关联、地址转义局部保留已初始化路径；红 0/2、绿 2/2），并在 `d7be141` 上重跑集成链（322 / 2007 / 0 / 4，覆盖率 82.50%）与 RP19（归档 `rp19-pre23/`）。第二次 RP19 为 597 通过 / 213 失败，原 2 个回归已修复，但卡 22 的 NULL 宏识别新暴露 3 个 `E-CHECK-NULL-DEREF` 假阳性：`drivers/video/fbdev/core/modedb.o`（`best && best->refresh`）、`lib/radix-tree.o`（`if (node) node->count++`）、`mm/dmapool.o`（`if (last) last->next_block = block`）。卡 23 `70c28fb` 在 `&&` 左侧与正/负 `if` 条件中收集 truthy 局部并在受保护表达式/分支内放行这些局部作为非空（红 0/2、绿 2/2，6 个探针 TU 全部通过），之后在最终头 `70c28fb` 重跑整条链、验收、红态复核与 RP19。
5. **最终头集成链（`70c28fb`）**：全量测试单次调用 323 目标 / 2009 通过 / 0 失败 / 4 忽略（18:54:22 → 19:03:21，539 秒）；clippy `-D warnings` rc=0（25.24 秒）；release 构建 rc=0（18.43 秒，`bin/utiny-r15` sha16 `a520fde69d5fc3b5`、25,288,648 字节）；调试二进制 `bin/utiny-r15-dbg` sha16 `700d140fbaf25e9a`、54,188,864 字节（19:03:21 刷新）；规范覆盖率单次命令 rc=0（1275 秒，行 82.50%，函数 86.59%）。
6. **验收 `r15accept`（19:25:35 → 19:35:53，约 10 分 18 秒）**：98 片段期望返回码矩阵 r14 发布 / r15 发布 / r15 调试各 98/98（mismatch 均为 none）；18-TU 回归集 r14 与 r15 都是 17/17；`kernel/user` 两个二进制都是 rc=1、201 错误、无 panic，首错仍为 `kernel/user.c:40 E-TYPE-UNION-INIT`；807 行片段矩阵（`r14` 发布 → `r15` 发布）保持通过 637、保持失败 166、**FIXED 3**（`ao02`、`h2g`、`ww42`）、**BROKE 1**（`c8`，clang 判定为纠正 r14 的误接受，见 4.4）、其它变化 0。
7. **逐修复红态复核（`62685c7..70c28fb` 共 23 个提交）**：`verify-red.sh` 输出 `checked=23 red-assert=23 red-compile=0 not-red=0 invalid=0`、`checkout errors recorded: 0`（19:35:57 → 19:37:02，65 秒）；所有 23 个提交都有工作区内测试文件；`d7be141` 与 `70c28fb` 在各自父提交上均为 0 通过 / 2 失败。
8. **自检与 R8**：`bash scripts/self-check.sh` 输出 `PASS: self-check`（rc=0）；最终头单次全量日志内逐项核对 R8 四道门与 `fixture_known_red_ratchet` 全绿（8.3）。
9. **RP19（最终头 `70c28fb`）**：601 通过 / 209 失败 / 0 panic / 0 超时；pass→pass 423、fail→PASS 178、pass→FAIL 0；结果文件首末 19:37:14 → 20:30:23（53 分 09 秒；驱动 19:37:13 → 20:30:47，见 8.2）。三次 RP19 原始目录：`rp19-pre22/`（`04d4225`，594 通过）、`rp19-pre23/`（`d7be141`，597 通过）与最终 `rp19/`（`70c28fb`，601 通过）。

### 2.4 对 r14 报告的勘误与输入说明

1. **探针清单的字符模型差异（本轮新发现，未修正）**：`rp10-*.json` 清单由 clang 生成时缺少内核 Kbuild 的两项编译选项：`Makefile:607 KBUILD_CFLAGS += -fshort-wchar` 与 `Makefile:608 KBUILD_CFLAGS += -funsigned-char`。清单中 `__SIZEOF_WCHAR_T__=4`、`__WCHAR_TYPE__=int`、`__WCHAR_MAX__=2147483647`，且没有 `__CHAR_UNSIGNED__`；内核实际构建中 `wchar_t` 为 16 位（`-fshort-wchar`，`include/linux/nls.h:19 typedef u16 wchar_t`）、普通 `char` 为无符号（`-funsigned-char`）。本轮保持清单与 RP18 一致，以便 RP18→RP19 是同一输入下的编译器对照；该差异对 RP19 通过数的影响 **UNKNOWN**（未重测修正清单基线）。后续轮应把清单补齐为 `-fshort-wchar`/`-funsigned-char` 等价宏并重新基线。
2. **片段矩阵行数**：本轮 `snip-matrix.sh` 仍输出 807 行（与 r14 实测一致）。
3. **`c8` 片段变化**：`r14` 接受 `int * const p = &x; p = 0;`（rc=0），`r15` 报 `E-TYPE-CONST-WRITE`（rc=1）；clang 21.1.8 `-std=gnu11 -fsyntax-only snip/c8.c` 报 `cannot assign to variable 'p' with const-qualified type 'int *const'`（rc=1），因此这是卡 12 修正的既有误接受，不是回归（4.4）。

## 3. 分级进度表

| 级别 | 状态 | 依据 |
|---|---|---|
| L0 环境探测与基线复现 | 完成 | 第 1 节环境表 |
| L1 单 TU 压力探测 | 完成 | K 系列缺口清单与最小复现（沿用） |
| L2 整树接入 | **部分** | 前端/中端：config-l3 的 810 个 C TU，r15 通过 **601** 个（RP19，freestanding 清单 + `__OPTIMIZE__=1`，与 RP18 同输入；209 失败，0 panic，0 超时）；目标文件通道：**5 / 601**（EP5）；**链接产出可引导镜像：未达成** |
| L3 可启动内核 | 未开始 | 被 L2 门禁阻断 |
| L4 用户态与桌面 | 未开始 | 同上 |

L2 门禁未达成的阻断（RP19 实测；"首错"＝该 TU 的第一条非忽略错误，`rp19/res/*.json`；"含"＝从 `rp19/diag/*.out` 全量诊断（每 TU 上限 1024 条）统计出现该错误的 TU 数；`fix/v08/rp19-walls.txt` / `rp19-cluster.txt` / `rp19-movement.txt`）：

1. **`E-C11-SYNTAX`**：首错 **68** / 含 **68**。主要簇：`typeof(...)` 数组/指针访问（4，如 `drivers/tty/serial/8250/8250_pci.o`）、`include/linux/filter.h:1846`（4，如 `arch/x86/kernel/cpu/bugs.o`）、`include/uapi/linux/hdreg.h:58` 及 `hdreg.h:38` named bit-field union（2，`block/ioctl.o`）、`include/net/ipv6.h:1030`（2，`init/do_mounts.o`）、`typeof(...)` 嵌套过深（`8250_dwlib`/`8250_exar`/`8250_mxpcie`/`consolemap` 等 4）、`unsupported sizeof(expression)`（`kernel/sched/build_utility` 3 等）、`kernel/events/callchain.c:92`、`arch/x86/kernel/apic/apic.c:1062` 等；其余为单 TU 簇。`efi.h` 宽字符串、`memory-tiers.h:111` 范围指示符、局部标签等旧簇已清零。
2. **`E-PP-INCLUDE-NOT-FOUND`**：首错 **41** / 含 **41**，主要为宿主工具（`rp19` host 桶 41 个含错 TU 中 39 个 `E-PP` + 2 个 `E-UNSUPPORTED-FEATURE`，另 2 个 vdso 为 `E-PP`）；宿主工具缺 libc 头文件路径的问题沿用，未修。
3. **`E-CHECK-UNINIT-READ`**：首错 **34** / 含 **62**。最大簇为 `include/linux/dmaengine.h:1125` `spinlock_flags`（首错 6 / 含 12，例如 `drivers/tty/serial/8250/8250_core.o`）——同一条件 `if (!chan->device->device_prep_config_sg)` 两次出现、之间有函数调用，静态分析不关联跨调用条件；其余为单 TU 形状（如 `drivers/tty/serial/8250/8250_port.c:1276`、`drivers/pci/vc.c:166` 已于卡 22 修复，`arch/x86/boot/compressed/ident_map.c` 族已修）。
4. **`E-C11-DECLARATION`**：首错 **12** / 含 **34**。含 `unknown local _res`（含 8；如 `kernel/events/callchain.o`、`arch/x86/events/amd/core.o`、`arch/x86/events/intel/core.o` 等，均为 alloc_hooks 宏某类展开残留）、`__UNIQUE_ID_x__448`/`__UNIQUE_ID_x__405`/`__UNIQUE_ID_x__344`（`block/blk-settings.o`、`mm/mempool.o`、`drivers/pci/setup-bus.o`）、`unknown local serial8250_isa_config`、`i8042_platform_filter`、`init_task`，`fs_param_is_u32`/`fs_param_is_gid`，`duplicate declaration of pmu`/`hw_pressure`/`phys_base`/`y`，`__auto_type` 变量 `uevent` 等。
5. **`E-TYPE-ASSIGN`**：首错 **6** / 含 **19**。`realmode.h:86`、`neighbour.h:603`、`virtio_ring.h:201` 等旧首错簇已清零；余下 6 个首错与 13 个含错为分散形状（`E-TYPE-ASSIGN` 仍出现在旧首错之后的下一层错误中）。
6. **其余中等墙**：`E-IR-SHAPE` 首错 5 / 含 5（`fs/exec.o`、`fs/proc/proc_sysctl.o`、`lib/kobject_uevent.o`、`mm/vma.o`、`mm/vma_exec.o` 的 operand-stack 形状，属旧语法墙清除后显露）；`E-TYPE-OPERATOR` 4 / 11（多为 ternary 分支不兼容）；`E-CHECK-MISSING-RETURN` 4 / 4（`drivers/tty/tty_ldsem.o`、`fs/kernfs/mount.o`、`fs/open.o`、`mm/vmalloc.o`）；`E-TYPE-UNKNOWN-FIELD` 3 / 11（`kernel/pid.o`、`mm/init-mm.o`、`mm/sparse-vmemmap.o` 的 flexible array 成员）；`E-TYPE-BITFIELD` 3 / 10；`E-C11-STATIC-INIT` 3 / 10；`E-CHECK-NULL-DEREF` 3 / 4（`fs/super.o`、`mm/gup.o`、`mm/page_alloc.o`）；`E-C11-LVALUE` 3 / 15；`E-TYPE-STRUCT-INIT` 2 / 2、`E-IR-LOCAL` 2 / 2、`E-TYPE-ARRAY-LENGTH` 2 / 3、`E-TYPE-INCOMPLETE` 2 / 6、`E-LOCAL-SLOT-LIMIT` 2 / 3（`arch/x86/events/intel/uncore_snbep.o`、`kernel/ucount.o`）、`E-IR-TYPE` 2 / 2、`E-UNSUPPORTED-FEATURE` 2 / 2；其余单 TU 码 `E-TYPE-QUALIFIER-DISCARD`、`E-C11-UNDEFINED-FUNCTION`、`E-TYPE-INDEX`、`E-IR-CAST`、`E-IR-ENTRY`、`E-TYPE-UNION-INIT` 各 1。

RP18→RP19 逐 TU 迁移（`rp19-movement.txt`）：423 个 RP18 通过 TU 全部保持通过（pass→pass 423），pass→fail **0**；178 个 RP18 失败 TU 新通过（fail→PASS 178）；其余 209 个仍失败，其中含错数减少 55、不变 147、变多 7（变多的 7 个均为仍失败 TU 在清除前置墙后显露的下一层错误，不是通过状态回退；例：`mm/memory.o` 由 `memory-tiers.h:111` 前移到 `mm/memory.c:282 E-TYPE-OPERATOR`，`mm/slub.o`/`mm/page_alloc.o` 前移到 uninit 形状，`drivers/tty/serial/serial_core.o`/`kernel/printk/printk.o` 由 `E-TYPE-INCOMPLETE` 前移到语法错误）。只含 asm goto/变参错误的 TU 为 **0**。新通过主要来自 r15 的 23 个提交（清单见第 5 节）。

## 4. 缺口清单

### 4.1 r14 报告的缺口/墙在 r15 的状态

| 条目 | RP18 含 | RP19 含 | 状态 |
|---|---|---|---|
| `E-C11-SYNTAX` | 125 | 68 | 大幅下降（`efi.h` 宽字符串、`memory-tiers.h` 范围指示符、局部标签、typeof/`_Generic` 等旧簇清零）；剩余见 4.2 |
| `E-CHECK-UNINIT-READ` | 116 | 62 | 下降（`scoped_guard`、`for` 后置、goto、`ident_map.c` 等族清零）；`dmaengine.h:1125` 簇仍在（6 首错 / 12 含） |
| `E-PP-INCLUDE-NOT-FOUND` | 41 | 41 | 未变；宿主工具为主 |
| `E-C11-DECLARATION` | 77 | 34 | 下降；`unknown local _res` 24→8 含，自引用 `LIST_HEAD` 等全局名清零；剩余见 4.2 |
| `E-IR-TYPE` | 30 | 2 | 基本清零（`_Bool` 下标、void* 差、枚举/联合体 FieldPtr 等） |
| `E-TYPE-ASSIGN` | 39 | 19 | 下降；`realmode.h:86`、`neighbour.h:603`、`virtio_ring.h:201` 等首错簇清零 |
| `E-TYPE-QUALIFIER-DISCARD` | 18 | 1 | 基本清零（卡 12/17 等） |
| `E-TYPE-CONST-WRITE` | 12 | 0 | 清零（卡 12） |
| `E-TYPE-INCOMPLETE` | 13 | 6 | 下降（卡 5 空结构体/完成标志） |
| `E-LOCAL-SLOT-LIMIT` | 6 | 3 | 下降（卡 21 全局常量折叠；余 2 首错 / 3 含） |
| `E-CHECK-ARRAY-BOUNDS` | 7 | 1 | 基本清零（卡 7 未定长 extern 数组） |
| `E-C11-GENERIC-NO-MATCH` | 2 | 0 | 清零（卡 17） |
| `E-TYPE-BITFIELD` | 10 | 10 | 未变（named bit-field union 等） |
| `E-TYPE-UNKNOWN-FIELD` | 22 | 11 | 下降；余 flexible array 成员等 |
| `E-CHECK-MISSING-RETURN` | 4 | 4 | 未变（新显露的语法后下一层） |
| `E-IR-SHAPE` | 1 | 5 | 旧语法墙清除后显露 5 个 shape 形状 |
| `E-CHECK-NULL-DEREF` | 0 | 4（3 首错） | 卡 22 识别 `((void *)0)` 后显露；卡 23 修复 3 个 `&&`/`if` 守卫形状，余 3 首错见 4.2 |
| `kernel/user.c:40` | 1 | 1 | 未修（嵌套匿名联合体初始化） |

### 4.2 本轮量出的墙（RP19 全量诊断；"首错/含"为 TU 数）

| ID | 位置 | 内核代码 | 首错 / 含 | 备注 |
|---|---|---|---|---|
| Q1 | `typeof(...)` 数组访问、`filter.h:1846` 等 | `E-C11-SYNTAX` | 68 / 68 | 最宽；`8250_pci` 4、`filter.h` 4、`hdreg.h:58/38` 2、`ipv6.h:1030` 2、`typeof` 嵌套过深 4、`sizeof(expr)` 3、单 TU 簇其余 |
| Q2 | 宿主工具 / vdso | `E-PP-INCLUDE-NOT-FOUND` | 41 / 41 | host 39+vdso2，另 host 2 `E-UNSUPPORTED-FEATURE` |
| Q3 | `dmaengine.h:1125` 等 | `E-CHECK-UNINIT-READ` | 34 / 62 | `spinlock_flags` 6/12；其余为单 TU 形状 |
| Q4 | `callchain.c:92`、`intel/core.c`、`blk-settings.c:121` 等 | `E-C11-DECLARATION` | 12 / 34 | `_res` 残留含 8、`__UNIQUE_ID` 3、`serial8250_isa_config`、`fs_param_is_*`、`duplicate declaration` 等 |
| Q5 | `realmode` 之后分散形状 | `E-TYPE-ASSIGN` | 6 / 19 | 首错 6；多为旧首错清除后下一层 |
| Q6 | `fs/exec.o`、`mm/vma*.o` 等 | `E-IR-SHAPE` | 5 / 5 | operand-stack 5 |
| Q7 | `mm/memory.c:282` 等 | `E-TYPE-OPERATOR` | 4 / 11 | 多为 ternary 分支不兼容 |
| Q8 | `tty_ldsem.o`、`kernfs/mount.o`、`open.o`、`vmalloc.o` | `E-CHECK-MISSING-RETURN` | 4 / 4 | 新显露 |
| Q9 | `fs/super.o:851`、`mm/gup.c:1393`、`mm/page_alloc.c:3415` | `E-CHECK-NULL-DEREF` | 3 / 4 | 卡 22 识别 NULL 后显露；卡 23 已修 `&&`/`if` 守卫簇 |
| Q10 | `kernel/pid.o`、`mm/init-mm.o`、`mm/sparse-vmemmap.o` | `E-TYPE-UNKNOWN-FIELD` | 3 / 11 | flexible array 成员 `.numbers`/`.flexible_array`/`.ranges` |
| Q11 | `block/ioctl.o` 等 | `E-TYPE-BITFIELD` | 3 / 10 | named bit-field union 等 |
| Q12 | `arch/x86/kernel/alternative.o` 等 | `E-C11-STATIC-INIT` | 3 / 10 | static local 非常量初始化式 |
| Q13 | `arch/x86/events/intel/uncore_snbep.o`、`kernel/ucount.o` | `E-LOCAL-SLOT-LIMIT` | 2 / 3 | 卡 21 常量折叠后余 2 |
| Q14 | 其余小簇 | `E-TYPE-STRUCT-INIT` 2/2、`E-IR-LOCAL` 2/2、`E-TYPE-ARRAY-LENGTH` 2/3、`E-TYPE-INCOMPLETE` 2/6、`E-IR-TYPE` 2/2、`E-UNSUPPORTED-FEATURE` 2/2、`E-C11-LVALUE` 3/15；单 TU 码 `E-TYPE-QUALIFIER-DISCARD`、`E-C11-UNDEFINED-FUNCTION`、`E-TYPE-INDEX`、`E-IR-CAST`、`E-IR-ENTRY`、`E-TYPE-UNION-INIT` 各 1 | — | 见 `rp19-walls.txt` / `rp19-cluster.txt` |

### 4.3 本轮引入并已修的回归/缺陷

1. **卡 4 的两处 `pass→FAIL`（首轮 `04d4225`）**：`drivers/pci/vc.o`（`status_pos2` 在 `link && ...` 右侧）与 `mm/page_vma_mapped.o`（`ptl` 地址转义后读）因前向 goto 标签合并更精确而误报 `E-CHECK-UNINIT-READ`；卡 22 `d7be141` 修复（`((void *)0)` 识别、局部指针 guard 关联、地址转义局部保留初始化路径），红 0/2、绿 2/2。
2. **卡 22 暴露的三处 `pass→FAIL`（次轮 `d7be141`）**：空指针常量识别使 `mm/modedb.o`（`... && best && best->refresh`）、`lib/radix-tree.o`（`if (node) node->count++`）、`mm/dmapool.o`（`if (last) last->next_block = block`）报 `E-CHECK-NULL-DEREF` 假阳性；卡 23 `70c28fb` 在 `&&` 左侧与正/负 `if` 条件中传播 truthy 局部并在 uninit guard 与 null-deref 检查中放行，红 0/2、绿 2/2，6 个探针 TU 全部通过。
3. **最终 RP19 回退**：pass→fail **0**；fail→fail 中 `more other = 7` 均为仍失败 TU 清除前置墙后显露的下一层错误（`mm/memory.o`、`mm/slub.o`、`mm/page_alloc.o`、`serial_core.o`、`printk.o`、`mempool.o` 等），不是通过状态回退。
4. **卡 12 纠正 `c8` 误接受**：`int * const p = &x; p = 0;` 在 r14 被接受（rc=0），r15 报 `E-TYPE-CONST-WRITE`（rc=1），与 clang 21.1.8 一致（见 2.4 第 3 条）。

### 4.4 验收矩阵（最终头 `70c28fb`，无 status 回退；BROKE 1 为 clang 判定纠正）

- 807 行片段矩阵（`utiny-r14` 发布 → `utiny-r15` 发布）：保持通过 637、保持失败 166、**FIXED 3**（`ao02` `_Alignof(expr)`、`h2g` 未定长 extern 数组常量下标、`ww42` aligned 类型 `_Alignof`）、**BROKE 1**（`c8`，clang 21.1.8 `-fsyntax-only` 报 `cannot assign to variable 'p' with const-qualified type 'int *const'`，rc=1；r14 是误接受）、其它变化 0。
- 98 片段期望返回码矩阵：`utiny-r14` 对照 98/98、`utiny-r15` 98/98、`utiny-r15-dbg` 98/98，mismatch 均为 none。
- 18-TU 回归集：`utiny-r14` 与 `utiny-r15` 都是 17/17；`kernel/user` 两二进制 rc=1、201 错误、无 panic，首错同为 `kernel/user.c:40 E-TYPE-UNION-INIT`。
- r15 上仍红的 clang 干净片段与 r14 相同，仍为 6 个：`w9t_01`、`w9s_07`、`w9s_08`、`w9s_21`、`w9m_11`、`w9_39`（`fix/v08/w9-redlist-r15.txt`）。

### 4.5 其他缺口与已知问题

1. **`dmaengine.h:1125` `spinlock_flags` 假阳性簇**：`if (!chan->device->device_prep_config_sg)` 两次出现、中间有函数调用；静态分析没有跨函数调用的条件关联（6 首错 / 12 含）。卡 22/23 的局部指针 truthy 关联未覆盖成员条件。
2. **`E-C11-SYNTAX` 剩余 68**：`filter.h:1846`（4）、`typeof` 数组/指针访问（4）、`hdreg.h` named bit-field union（2 + `E-TYPE-BITFIELD`）、`ipv6.h:1030`（2）、`typeof` 嵌套深度（4）、`sizeof(expr)` 类型未知（3）等；未修。
3. **`E-C11-DECLARATION` 剩余 12 / 含 34**：`unknown local _res` 8 含（alloc_hooks 宏其它展开形状）、`__UNIQUE_ID` 3、`serial8250_isa_config`、`i8042_platform_filter`、`init_task`、`fs_param_is_*`、`duplicate declaration`、`__auto_type` `uevent` 等；未修。
4. **`E-IR-SHAPE` 5 与 `E-CHECK-MISSING-RETURN` 4 属新显露下一层墙**：`fs/exec.o`、`fs/proc/proc_sysctl.o`、`lib/kobject_uevent.o`、`mm/vma.o`、`mm/vma_exec.o`；未定位根因（UNKNOWN）。
5. **`E-CHECK-NULL-DEREF` 剩余 3 首错**：`fs/super.c:851`、`mm/gup.c:1393`、`mm/page_alloc.c:3415`，可能仍需其它条件/形状的 null-guard；未逐 TU 读码修。
6. **EP5 代码通道墙**：601 个通过 check 的 TU 中 5 个产出 `.o`；596 个失败：`E-LIR-UNSUPPORTED-TYPE` 551（聚合返回值 412：`i_uid_into_vfsuid` 234、`BORROWED_FD` 159、`class_jump_label_lock_constructor` 15、`class_irq_constructor` 2、`class_raw_spinlock_irqsave_constructor` 1、`reciprocal_value` 1；位域结构体字段 139）、`E-NATIVE-UNSUPPORTED-INST` 19（闭包/间接调用 18、模块外 extern thunk 函数指针常量 1）、`E-NATIVE-TOOLCHAIN-FAILED` 17、`E-IR-LOCAL` 9（local slot 未声明）。本轮只量不修，详见 8.9。
7. **探针清单字符模型差异**：见 2.4 第 1 条；`rp10-*.json` 缺 `-fshort-wchar`/`-funsigned-char` 语义，修正后的通过数 UNKNOWN；本轮保持与 RP18 同输入。
8. **用户裁决未实现项**（沿用 r13/r14）：asm goto 的 LIR/c11-emit 渲染、`--emit obj` 无入口规格条目、16 位 realmode 目标、宿主工具 libc 头文件路径、寄存器钉扎不被任何 codegen 遵守。
9. **已知差异**（沿用 r12–r14，本轮未重测）：`(struct point){1,2}.y` 语法错误；数组成员初始化花括号省略；数组/指针混合运算若干形状；数组到 `_Bool`/整数隐式转换；`typeof((T){...})` 数组长度补全；`typeof` 二元合成混合类型一律给 `int`；flexible array 成员指定初始化（`struct pid`/`mm_struct`/`dev_pagemap`）。
10. **偶发竞态**（沿用 r12）：`cache_compiler_identity` / `native_testkit::utiny_bin` 并发构建 `utiny` 的 `ETXTBSY`；本轮未复现。

## 5. 修复提交列表

`62685c7..integrate/l2-fixes-r15` 共 **23** 个提交（83 个文件、+2973 / −300 行；清单见证据 `kernel-l2-r15-commits.txt`）；`Cargo.toml` / `Cargo.lock` 相对 r14 无变化（diff 0 行），无新增第三方依赖。逐提交红态复核见 8.5：23 个有测试提交全部 RED-ASSERT。

| 提交 | 内容 | 测试目标（红态失败/总数） |
|---|---|---|
| `d4b50e7` | 卡 1：文件作用域全局先绑定再降级初始化器（自引用 `LIST_HEAD` 等） | `c_global_self_init` (2/2) |
| `a3c0e7f` | 卡 2：`for` 后置表达式在体后降级并合并 continue 快照 | `c_uninit_for_post` (1/2) |
| `f16f444` | 卡 3：GNU `__label__` 局部标签与块作用域 | `c_gnu_local_label` (3/3) |
| `f304924` | 卡 4：前向 goto 初始化状态在标签处合并 | `c_goto_init` (2/2) |
| `f4190c3` | 卡 5：记录完成标志替代空字段判断 | `c_incomplete_record` (1/3) |
| `1444d24` | 卡 6：GNU aligned 包装兼容性/退化/成员访问 | `c_aligned_type_compat` (2/2) |
| `d9f5009` | 卡 7：未定长 extern 数组常量下标跳过越界 | `c_unsized_extern_bounds` (1/1) |
| `8295b31` | 卡 8：`__alignof__(expr)` 与 typeof `_Alignof` 操作数 | `c_alignof_expr` (2/2) |
| `5a23dcc` | 卡 9：GNU 数组范围指示符 | `c_range_designator` (1/1) |
| `0760de3` | 卡 10：`_Bool` 下标提升为 int | `c_bool_index` (1/1) |
| `7aa7cba` | 卡 11：`void * - void *` 经 PtrToInt 相减 | `c_void_ptr_diff` (1/1) |
| `3791827` | 卡 12：文件作用域 `const T *` 限定位置 | `c_pointer_target_quals` (1/1) |
| `0a6ede6` | 卡 13：typeof 二元表达式数组退化与结果类型 | `c_typeof_binary_arrays` (1/1) |
| `6af3d4e` | 卡 14：typeof 调用参数 GNU 内建结果类型 | `c_typeof_builtin_call_args` (1/1) |
| `e154f7d` | 卡 15：常量假 if 死分支 init/break 快照 | `c_const_if_dead_branch` (1/1) |
| `324b72a` | 卡 16：宽字符串字面量 `L"..."` | `c_wide_string_literal` (1/1) |
| `0517994` | 卡 17：`_Generic` 数组退化保留限定符 | `c_generic_array_quals` (1/1) |
| `57531fa` | 卡 18：typeof offsetof 只消费调用 | `c_typeof_offsetof_expr` (1/1) |
| `4bbbd45` | 卡 19：前向枚举 IR 类型表原位补全 | `c_enum_forward_funcptr` (1/1) |
| `8223dca` | 卡 20：自引用 union 原位补全 + 链接器 union 重映射 | `c_union_forward_fieldptr` (1/1) |
| `04d4225` | 卡 21：常量整数全局初始化折叠 | `c_global_init_const_slots` (1/2 父提交复核；红态初录 1/1) |
| `d7be141` | 卡 22：标签合并的未初始化守卫（空指针常量、局部指针 guard、地址转义局部） | `c_uninit_label_guards` (2/2) |
| `70c28fb` | 卡 23：短路/条件空指针守卫 truthy 跟踪（`&&` 与正/负 `if` 分支） | `c_null_guard_short_circuit` (2/2) |

## 6. 性能与体积对照表

| 轮次 | 发布二进制（字节） | 全量测试 | 行覆盖 |
|---|---|---|---|
| r12 | 24880248 | 280 / 1905 / 0 / 4 | 82.42% |
| r13 | 25037744 | 282 / 1929 / 0 / 4 | 82.44% |
| r14 | 25180704 | 300 / 1974 / 0 / 4 | 82.49% |
| r15 | 25288648 | 323 / 2009 / 0 / 4 | 82.50%（134,270 / 162,743） |

| 性能项 | 数值 | 来源 |
|---|---|---|
| r15 构建 + fmt（最终头） | 约 20 秒（18:54:02 → 18:54:22：debug 构建 4.38 秒、fmt rc=0、卫生检查） | 实测 |
| r15 全量测试（单次调用） | 539 秒（18:54:22 → 19:03:21，323 个目标） | 实测 |
| r15 clippy（全部目标）+ 发布构建 | 45 秒（19:03:21 → 19:04:06；clippy 25.24 秒、release 18.43 秒） | 实测 |
| r15 覆盖率（单次命令，清空 `target-cov15`） | 1275 秒（19:04:06 → 19:25:35；插桩下 323 / 2009 / 0 / 4，`could-not-compile=0`，行 82.50%，函数 86.59%，1101 profraw） | 实测 |
| 验收（98 片段 × 3 个二进制、18-TU 回归集、807 片段矩阵） | 约 10 分 18 秒（19:25:35 → 19:35:53） | 实测 |
| 逐修复红态复核（23 个提交）+ self-check/R8 + redlist | 约 1 分 20 秒（19:35:53 → 19:37:13；红态复核 65 秒，23 RED-ASSERT） | 实测 |
| RP19 首轮（卡 21 头 `04d4225`，归档 `rp19-pre22/`） | 约 54 分钟；594 通过 / 216 失败，含 2 个 `pass→FAIL`（卡 4 回归，见 2.3 第 4 条） | 实测 |
| RP19 次轮（卡 22 头 `d7be141`，归档 `rp19-pre23/`） | 约 54 分钟；597 通过 / 213 失败，含 3 个 `pass→FAIL`（卡 22 NULL 识别暴露，卡 23 修复） | 实测 |
| RP19 整轮墙钟（最终头 debug `700d140fbaf25e9a`，6 个 worker） | 53 分 09 秒（结果文件 19:37:14 → 20:30:23；驱动 19:37:13 → 20:30:47） | 实测 |
| RP19 单 TU 耗时（debug，810 个 TU） | 中位数 24.30 秒，p90 39.80 秒，p99 50.10 秒，最大 62.1 秒（`kernel/fork.o`）；合计 18,948 秒（平均 23.39 秒） | 实测 |
| EP5 目标文件通道探针（601 个通过 check 的 TU，4 并发） | 约 14 分 46 秒（20:30:47 → 20:45:33） | 实测 |
| r14 覆盖率（对照） | 1416 秒（r14 报告 8.4） | 沿用 r14 报告 |

## 7. 结论

## 7. 结论

验证到 L2（部分）。

- r15（`70c28fb`）门禁实测：全量测试 323 目标 / 2009 通过 / 0 失败 / 4 忽略；行覆盖 82.50%（134,270 / 162,743，门槛 80%），函数覆盖 86.59%；clippy `-D warnings` 与发布构建 rc=0；`cargo fmt --all -- --check` rc=0；`self-check` PASS；R8 四道门通过（8.3）。
- 前端/中端整树探针（RP19，freestanding 清单 + `__OPTIMIZE__=1`，与 RP18 同输入，810 个 config-l3 C TU，最终调试二进制 `700d140fbaf25e9a`）：通过 **601**、失败 **209**、0 panic、0 超时；对比 RP18（423 通过）：pass→pass 423、fail→PASS **178**、pass→FAIL **0**、fail→fail 209（fewer 55 / same 147 / more 7，more 均为旧首错清除后显露的下一层错误）。r14 最宽的墙大幅下降或清零：`E-C11-SYNTAX` 125→68、`E-CHECK-UNINIT-READ` 116→62（首错 68→34）、`E-C11-DECLARATION` 77→34（首错 40→12）、`E-IR-TYPE` 30→2、`E-TYPE-ASSIGN` 39→19（首错 15→6）、`E-TYPE-QUALIFIER-DISCARD` 18→1、`E-TYPE-CONST-WRITE` 12→0、`E-TYPE-INCOMPLETE` 13→6、`E-LOCAL-SLOT-LIMIT` 6→3、`E-CHECK-ARRAY-BOUNDS` 7→1、`E-C11-GENERIC-NO-MATCH` 2→0；`E-PP-INCLUDE-NOT-FOUND` 41→41（宿主工具为主）保持。当前最宽墙：`E-C11-SYNTAX`（首错 68 / 含 68）、`E-PP-INCLUDE-NOT-FOUND`（41 / 41）、`E-CHECK-UNINIT-READ`（34 / 62）、`E-C11-DECLARATION`（12 / 34）、`E-TYPE-ASSIGN`（6 / 19）、`E-IR-SHAPE`（5 / 5）、`E-TYPE-OPERATOR`（4 / 11）、`E-CHECK-MISSING-RETURN`（4 / 4）。
- 本轮 23 个提交（卡 1–23）由编排者按 TDD 红绿与提交门禁完成；过程如实记录两轮回归：卡 4 在首头造成 2 个 `pass→FAIL`（卡 22 修复），卡 22 的 NULL 宏识别在次头造成 3 个 `E-CHECK-NULL-DEREF` 假阳性（卡 23 修复）；最终头重跑全链、验收、红态复核与 RP19，pass→FAIL 0。
- 验收：98 片段期望返回码矩阵三个二进制各 98/98；18-TU 回归集 r14 与 r15 都是 17/17；807 片段矩阵 FIXED 3（`ao02`、`h2g`、`ww42`）/ BROKE 1（`c8`，clang 判定为 r14 误接受纠正，不是新增错误行为）/ 其它变化 0。
- 目标文件通道（EP5）：601 个通过 check 的 TU 中 **5** 个产出 `.o`（与 EP1–EP4 相同的 5 个）；596 个失败，主要卡在聚合返回值（412：`i_uid_into_vfsuid` 234、`BORROWED_FD` 159、构造函数 18、`reciprocal_value` 1）、位域结构体字段（139）、闭包/间接调用（18+1）、下游 clang 拒绝（17）、`E-IR-LOCAL` 槽位（9）。
- **L2 门禁（链接产出可引导镜像）未达成**：RP19 仍有 209 个失败 TU，最宽墙为 `E-C11-SYNTAX`（68）、`E-PP-INCLUDE-NOT-FOUND`（41）、`E-CHECK-UNINIT-READ`（34）、`E-C11-DECLARATION`（12）、`E-TYPE-ASSIGN`（6）等。L3 可启动内核、L4 用户态与桌面未开始。

## 8. 验证报告

**8.1 r15 集成验收（编排者实测，最终头 `70c28fb`，2026-12-20 18:54 – 19:37）**

- 集成：`integrate/l2-fixes-r15` @ `70c28fb`（工作树 `wt/i03`；r14 `62685c7` + 23 个提交，线性无合并）；卫生：Cargo diff 0 行、新增 allow/ignore 0、冲突标记 0、改动 crate 文件超 300 行 0（`fix/v08/r15final.out`）；`cargo fmt --all -- --check` rc=0。
- 全量测试单次调用（`--no-fail-fast`，`fix/i15/fulltest.log`，18:54:22 → 19:03:21）：323 个目标，2009 通过，0 失败，4 忽略。
- clippy（全部目标，`-D warnings`）rc=0（25.24 秒）；发布构建 rc=0（18.43 秒），`bin/utiny-r15` sha16 `a520fde69d5fc3b5`、25,288,648 字节；调试二进制 `bin/utiny-r15-dbg` sha16 `700d140fbaf25e9a`、54,188,864 字节（19:03:21 刷新）。
- 验收 `r15accept`（19:25:35 → 19:35:53）：98 片段期望返回码矩阵 r14 发布 / r15 发布 / r15 调试 各 98/98；18-TU 回归集 r14 与 r15 都是 17/17；`kernel/user` 两个二进制都是 rc=1、201 错误、无 panic（首错仍为 `kernel/user.c:40 E-TYPE-UNION-INIT`）；807 片段矩阵 FIXED 3（`ao02`、`h2g`、`ww42`）/ BROKE 1（`c8`，clang 判为误接受纠正，见 4.4）/ 其它变化 0。
- r15 上仍红的 clang 干净片段 6 个（`fix/v08/w9-redlist-r15.txt`，与 r14 相同的 6 个）：`w9t_01`、`w9s_07`、`w9s_08`、`w9s_21`、`w9m_11`、`w9_39`。
- 门禁链日志 `fix/v08/r15final.out`（次头 `d7be141` 的链日志保留在 `fix/v08/i15chain.out`）；验收日志 `fix/v08/r15accept.out`；前两轮头 `04d4225` / `d7be141` 的链与探针见 2.3 第 4 条与 `rp19-pre22/`、`rp19-pre23/`。

**8.2 内核探针 RP19（最终头 debug `700d140fbaf25e9a`，810 个 TU，`stdlib=false` + `__OPTIMIZE__=1`）**

**8.2 内核探针 RP19（最终头 debug `700d140fbaf25e9a`，810 个 TU，`stdlib=false` + `__OPTIMIZE__=1`）**

- 结果：**601 通过 / 209 失败 / 0 panic / 0 超时**；通过按桶 boot 27、image 568、vdso 4、host 2；失败按桶 image 162、host 41、boot 4、vdso 2。
- 对比 RP18（r14，同输入清单）：pass→pass 423、fail→PASS **178**、pass→FAIL **0**、fail→fail 209；fail→fail 中 other 错误减少 55、不变 147、变多 7（均为仍失败 TU 清除前置墙后的下一层错误；例见 3 节）；`only asm goto/varargs` TU 为 0。逐 TU 明细见 `rp19-facts.txt` / `rp19-movement.txt`。
- 三次 RP19（如实）：首轮 `04d4225`（归档 `rp19-pre22/`）594 通过 / 216 失败，含 2 个 pass→FAIL（卡 4 回归）；次轮 `d7be141`（归档 `rp19-pre23/`）597 通过 / 213 失败，含 3 个 pass→FAIL（卡 22 NULL 识别假阳性）；最终头 `70c28fb` 601 通过 / 209 失败，pass→FAIL 0（卡 23 修复 3 个回归并多修复 1 个 TU）。
- 首错分布（全部 209 失败 TU，`rp19-movement.txt`）：`E-C11-SYNTAX` 68、`E-PP-INCLUDE-NOT-FOUND` 41、`E-CHECK-UNINIT-READ` 34、`E-C11-DECLARATION` 12、`E-TYPE-ASSIGN` 6、`E-IR-SHAPE` 5、`E-TYPE-OPERATOR` 4、`E-CHECK-MISSING-RETURN` 4、`E-C11-STATIC-INIT` 3、`E-CHECK-NULL-DEREF` 3、`E-C11-LVALUE` 3、`E-TYPE-BITFIELD` 3、`E-TYPE-UNKNOWN-FIELD` 3，以及 2 个 TU 各 7 个码（`E-TYPE-STRUCT-INIT`、`E-IR-TYPE`、`E-IR-LOCAL`、`E-TYPE-ARRAY-LENGTH`、`E-TYPE-INCOMPLETE`、`E-UNSUPPORTED-FEATURE`、`E-LOCAL-SLOT-LIMIT`）与 1 个 TU 各 6 个码（`E-TYPE-QUALIFIER-DISCARD`、`E-C11-UNDEFINED-FUNCTION`、`E-TYPE-INDEX`、`E-IR-CAST`、`E-IR-ENTRY`、`E-TYPE-UNION-INIT`）；`E-CHECK-ARRAY-BOUNDS`、`E-C11-GENERIC-NO-MATCH`、`E-TYPE-CONST-WRITE` 首错清零。
- 首错聚类（image+boot；完整聚类 `fix/v08/rp19-cluster.txt`）：`E-CHECK-UNINIT-READ` `dmaengine.h:1125` 6、`E-IR-SHAPE` 5、`E-C11-SYNTAX` `typeof` 数组访问 4、`filter.h:1846` 4、`hdreg.h:58` 2、`ipv6.h:1030` 2、`E-IR-LOCAL` 2，其余单 TU 簇；含错聚类见 `rp19-walls.txt`（每 TU 诊断上限 1024）。
- 耗时：整轮 **53 分 09 秒**（结果文件首末 19:37:14 → 20:30:23；驱动 19:37:13 → 20:30:47）；单 TU 合计 18,948 秒、平均 23.39 秒、中位数 24.30 秒、p90 39.80 秒、p99 50.10 秒、最大 62.1 秒（`kernel/fork.o`）；慢 TU 前 8：`kernel/fork.o` 62.1、`kernel/sched/core.o` 59.5、`init/main.o` 56.9、`drivers/base/core.o` 55.2、`kernel/sched/build_utility.o` 53.4、`arch/x86/kernel/setup.o` 53.2、`kernel/sched/fair.o` 53.1、`arch/x86/events/intel/core.o` 50.4。
- 说明：RP19 与 RP18 使用相同 `rp10-*.json` 清单（均含 `__OPTIMIZE__=1`、`stdlib=false`），没有输入变化；但清单仍与 Kbuild 的 `-fshort-wchar` / `-funsigned-char` 有差异（2.4 第 1 条），影响 UNKNOWN。

**8.3 自检与 R8 四道门（`fix/v08/selfcheck-r15.log` / `gates-r15.txt` / `evidence-r15.txt`）**

- `bash scripts/self-check.sh` 输出 `PASS: self-check`（rc=0；`schema_self_check` 4 通过、`llms_txt_sync` 5 通过）。
- 在最终头 `70c28fb` 的全量测试单次调用日志里逐个核对：Compiler Oracle（`compiler_oracle` 33 通过）、Diagnostics Quality Oracle（`rustc_diagnostics_parity` 7 通过）、Incremental/Parallel Parity（`incremental_parity` 5 通过、`v03_m5_parallel_incremental` 4 通过）、Frontend SPI Contract（`frontend_spi_contract` 4 通过），以及 `compiler_cli` 14、`pure_compiler_cli_contract` 3、`ir_vm` 23、`fixture_known_red_ratchet` 2，全部 0 失败。

**8.4 覆盖率门禁（AGENTS.md 原样单次命令，19:04:06 → 19:25:35，1275 秒，目标目录先清空）**

- rc=0；插桩下 323 个目标、2009 通过、0 失败、4 忽略，与未插桩全量门禁一致（`could-not-compile=0`）；行覆盖 134,270 / 162,743 = **82.50%**（门槛 80%），函数覆盖 6,611 / 7,635 = **86.59%**，1101 个 profraw（`fix/i15/lcov-r15.info`）。
- 按 crate 的行覆盖见 `kernel-l2-r15-coverage.txt`（从 lcov 汇总；门槛是工作区整体）。

**8.5 逐修复红态复核（`fix/v08/red-recheck-r15.txt`，最终头 `70c28fb`）**

- `verify-red.sh 62685c7 integrate/l2-fixes-r15`：`checked=23 red-assert=23 red-compile=0 not-red=0 invalid=0`，`checkout errors recorded: 0`（19:35:57 → 19:37:02）。
- 23 个有测试文件提交的父提交红态逐条见证据 `kernel-l2-r15-red-recheck.txt`，全部 RED-ASSERT；`04d4225` 在父提交上为 1 通过 / 1 失败（新增的常量诊断保留测试通过，槽位上限测试失败），`d7be141`、`70c28fb` 在各自父提交上均为 0 通过 / 2 失败。

**8.6 用户裁决记录**

r14 报告 8.6 的条目沿用；本轮新增 0 条。已裁决未实现项见 4.5 第 6 条。

**8.7 分支与仓库状态**

`verify/linux-7.3.8-tinycore-17.1` 由 `302a35b`（r14 报告）前进到合并提交 `c5ce3f9`（`integrate/l2-fixes-r15` @ `70c28fb` 并入验证分支）再加本报告提交；标签 `l2-r15`（annotated）打在报告提交上，`l2-r14` 是它的祖先。没有 push；`main` 仍是 `9d0e22b`；F: 主检出只接收分支引用与标签。

**8.8 证据清单（仓库内 `docs/acceptance/evidence/`，均为小体积文本）**

| 文件 | 内容 |
|---|---|
| `kernel-l2-r15-fulltest-summary.txt` | 全量测试单次调用的全部 `Running` / `test result` 行 + 汇总 |
| `kernel-l2-r15-commits.txt` | r14..r15 提交清单（21 条）与改动量 |
| `kernel-l2-r15-acceptance.txt` | 98 片段矩阵、18-TU 回归集、807 片段矩阵（`r15accept.out` + `accept-r15-summary.txt`） |
| `kernel-l2-r15-rp19-summary.txt` | RP19 汇总、聚类（对 RP18）、逐 TU 迁移、耗时 |
| `kernel-l2-r15-selfcheck.txt` | 自检、R8 四道门、二进制身份 |
| `kernel-l2-r15-coverage.txt` | 规范单次覆盖率运行 + 按 crate |
| `kernel-l2-r15-red-recheck.txt` | 逐修复红态复核（21 RED-ASSERT） |
| `kernel-l2-r15-snippets.txt` | r15 上仍红的 clang 干净片段 |
| `kernel-l2-r15-walls.txt` | RP18 → RP19 全量诊断含计数与 by_code/首错分布 |
| `kernel-l2-r15-emit-probe.txt` | EP5 目标文件通道探针 |
| `kernel-l2-r15-card.txt` | r15 23 个提交与各卡红/绿/门禁摘要 |
| `kernel-l2-r15-movement.txt` | RP18 → RP19 迁移细节：首错去向、pass/fail 迁移、首错码分布 |

仓库外证据位置：集成门 `fix/i15/{build,fulltest,clippy,release,coverage-canonical}.log`、`fix/i15/lcov-r15.info`、`fix/v08/r15final.out`（前两轮链 `fix/v08/i15chain.out` 及归档）；卡 `fix/r15/c*`（红/绿/门禁/汇总）；探针目录 `/home/admi/utiny-work/rp19/`（`res/*.json`、`diag/*.out`）、`/home/admi/utiny-work/rp18/`（对照）、`rp19-pre22/` 与 `rp19-pre23/`（归档）；聚类 `fix/v08/rp19-cluster.txt`、`fix/v08/rp19-facts.txt`、`fix/v08/rp19-walls.txt`、`fix/v08/rp19-movement.txt`、`fix/v08/rp19.out`；验收 `fix/v08/r15accept.out`、`fix/v08/accept-r15-summary.txt`；EP5 `fix/v08/emit15.out`、`fix/v08/r15-emit.jsonl`；片段清单 `fix/v08/w9-redlist-r15.txt`；红态 `fix/v08/red-recheck-r15.txt`；编排脚本 `D:\Temp\utiny-orch\*.sh`。

**8.9 EP5：目标文件通道（最终头发布二进制 `a520fde69d5fc3b5`）**

**8.9 EP5：目标文件通道（最终头发布二进制 `a520fde69d5fc3b5`）**

- 做法：对 RP19 里通过 `check` 的 **601** 个 TU，逐个执行 `utiny build --emit obj --target native --target-triple x86_64-unknown-linux-gnu --backend c11-emit --cc-arg -O0 --safety-checks off`（无入口语义沿用用户追认）；耗时约 14 分 46 秒（20:30:47 → 20:45:33，4 并发；`fix/v08/emit15.out` / `r15-emit.jsonl`）。
- 结果：**产出目标文件 5 / 601**：`arch/x86/kernel/cpu/capflags.o`（34,464 字节）、`arch/x86/lib/misc.o`（6,800）、`drivers/tty/vt/consolemap_deftbl.o`（1,680）、`scripts/mod/empty.o`（664）、`tools/objtool/libsubcmd/subcmd-config.o`（1,440）；与 EP1–EP4 的 5 个相同、字节数一致。
- 失败 596 个，按原因：`E-LIR-UNSUPPORTED-TYPE` 551 个——聚合返回值 412（`call to i_uid_into_vfsuid returns an aggregate value` 234、`function BORROWED_FD returns an aggregate value` 159、`class_jump_label_lock_constructor` 15、`class_irq_constructor` 2、`class_raw_spinlock_irqsave_constructor` 1、`reciprocal_value` 1）、位域结构体字段 139（`bitfield struct fields are not yet lowerable to LIR`）；`E-NATIVE-UNSUPPORTED-INST` 19 个——闭包/间接调用 18、函数指针常量指向模块外 extern thunk 1；`E-NATIVE-TOOLCHAIN-FAILED` 17 个下游 clang 拒绝生成的 C（类型冲突、未声明标识符、`-Werror` 等）；`E-IR-LOCAL` 9 个（`local slot N is not declared`）。
- 结论：L2 的“链接”门前，前端/中端墙之后仍有 LIR / c11-emit 的墙；本轮只量不修，立项见 4.5 第 6 条。

**8.10 UNKNOWN 与保留意见汇总**

- 内置子代理通道故障的原因 UNKNOWN；TinyCore 根文件系统落盘路径 UNKNOWN；r2–r7 的全量测试目标数与覆盖率沿用 r8 报告的 UNKNOWN。
- `.wslconfig` 的 `autoMemoryReclaim=disabled` 是否被 WSL 3.5.0 真正采用 UNKNOWN（沿用 r13）。
- 探针清单缺 Kbuild 的 `-fshort-wchar` / `-funsigned-char` 语义（2.4 第 1 条）：修正清单后的通过数与 RP19 的精确差异 UNKNOWN；本轮保持清单与 RP18 相同。
- 覆盖率单次命令本轮最终头 1275 秒（中间头 `04d4225` 533 秒、`d7be141` 818 秒、r14 1416 秒、r13 524 秒；差异原因 UNKNOWN，与页缓存/冷目标及 I/O 压力有关但未逐项测量）。
- 残留墙的根因与后续工作见 4.2/4.5；未定位项标注 UNKNOWN。
- RP19 的 `rp19/diag/*.out` 每 TU 上限 1024 条错误、`rp19/res/*.json` 的 `other` 上限 60 条；“含”计数来自全量诊断，首错分布来自 `res/*.json`。