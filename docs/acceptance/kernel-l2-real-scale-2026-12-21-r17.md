# L2 真实规模验证报告（Linux 7.3.8 + TinyCore 17.1）· r17 · 2026-12-21

- 集成对象：`integrate/l2-fixes-r17` @ `2ae166f`（r16 `cd309e8` + 12 个提交；线性、无合并提交）；验证分支 `verify/linux-7.3.8-tinycore-17.1` 由 `45fa8be`（r16 报告）前进到合并提交 `71f3d80`（本轮代码并入）再加本报告提交；本轮标签 `l2-r17`（本地，未推送）。
- 事实来源：卡证据目录 `fix/r17c*` 与 `fix/r17/c*`，集成门日志 `fix/i17/`，探针 `rp21/` 与 `rp20/`，编排者底稿 `fix/v08/`，以及第 8.8 节的证据文件。标注：**实测**＝编排者脚本量过；**推断**＝有旁证但未直接量；**UNKNOWN**＝没有可靠数据。
- 执行方式：子代理通道沿用 r14–r16 的故障状态（本轮未再尝试）；12 个提交（卡 1–12）由编排者按同一 TDD 红绿 + 提交门禁路径完成；集成、门禁、验收、探针与报告由编排者完成。
- 本轮探针输入与 RP20 相同（freestanding 清单 + `__OPTIMIZE__=1`，`stdlib=false`），没有修改探针清单；因此 RP20→RP21 是同一输入下的编译器对照。清单仍缺 Kbuild 的 `-fshort-wchar` 与 `-funsigned-char` 语义（见 2.4 第 1 条）。
> **L2 门禁（链接产出可引导镜像）未达成。** r17 最终头 `2ae166f` 调试二进制在 810 个 config-l3 C TU 上通过 **690** 个（r16 RP20 为 653）。RP20→RP21（同输入清单）：pass→pass 653、fail→PASS 37、pass→FAIL 0、fail→fail 120（fewer 14 / same 104 / more 2，more 均为仍失败 TU 的下一层暴露，不是通过状态回退）。当前最宽墙：`E-PP-INCLUDE-NOT-FOUND` 41、`E-CHECK-UNINIT-READ` 首错 26 / 含 37、`E-C11-SYNTAX` 9、`E-TYPE-OPERATOR` 8、`E-TYPE-ASSIGN` 6、`E-CHECK-MISSING-RETURN` 4、`E-IR-TYPE` 4、`E-CHECK-NULL-DEREF` 3；`E-C11-STATIC-INIT`、`E-TYPE-BITFIELD`、`E-C11-LVALUE`、`E-TYPE-UNKNOWN-FIELD` 等显著下降。
> 最终头门禁全绿（全量测试 338 目标 / 2053 通过 / 0 失败 / 4 忽略；行覆盖 82.50%（134,756 / 163,343，574 秒单次规范命令）；clippy/release/fmt rc=0）；验收 98 片段矩阵 r16 与 r17 发布/调试均 96/98（`y10`/`y13` 旧缺口期望，clang rc=0）、18-TU 回归 17/17、807 片段矩阵 FIXED 13 / BROKE 0；逐提交红态复核 12 个有测试提交全部 RED-ASSERT；RP21 pass→fail 0。当前最宽剩余墙：`E-PP-INCLUDE-NOT-FOUND`（41/41）、`E-CHECK-UNINIT-READ`（首错 26 / 含 37）、`E-C11-SYNTAX`（9/9）、`E-TYPE-OPERATOR`（8/9）、`E-TYPE-ASSIGN`（6/10）、`E-CHECK-MISSING-RETURN`（4/4）、`E-IR-TYPE`（4/4）、`E-CHECK-NULL-DEREF`（3/4）、`E-TYPE-UNKNOWN-FIELD`（2/5）。L3、L4 未开始。

## 1. 环境基线表

| 项 | 值 | 来源 |
|---|---|---|
| 宿主 / Linux 环境 | 沿用 r14–r16 报告（Windows 10.0.26300 x64、WSL2 Ubuntu 26.04.1、ext4 1007 GB、VHD 在 F: 机械盘） | 沿用 |
| 页缓存回收与 I/O | 沿用 `.wslconfig`（`autoMemoryReclaim=disabled`）；本轮集成链、验收、逐修复红态、EP7 与 RP21 全程串行；RP21 期间以 `fix/v08/CARGO-HALT` 阻止 cargo/rustc 并发 | 实测（脚本） |
| Rust / 本机 C | rustc 1.99.1（`RUSTUP_TOOLCHAIN=1.99.1`）；Ubuntu clang 21.1.8（经 `ccshim`） | 实测 |
| 构建环境变量 | 门禁/覆盖率 `CARGO_BUILD_JOBS=4`，构建 `6`；`CARGO_PROFILE_DEV_DEBUG=0`、`CARGO_PROFILE_TEST_DEBUG=0`、`CARGO_PROFILE_RELEASE_DEBUG=0`；`target-i04`（集成/门禁）、`target-cov17`（覆盖率）、`target-red`（红态复核，临时） | 实测 |
| 仓库 | 主检出 `F:\workSpace-self\UTinyCompiler`（`main` @ `9d0e22b`，未动）；ext4 克隆 `/home/admi/utiny-work/UTinyCompiler`；集成工作树 `wt/i03`；文档工作树 `wt/i04` | 实测 |
| 被测对象 | Linux 7.3.8（`orch-probe/kcopy`，Makefile `VERSION = 7 PATCHLEVEL = 3 SUBLEVEL = 8`）；config-l3；TinyCore 17.1 | 实测 / 沿用 |
| 内核构建口径 | `clang -std=gnu11 --target=x86_64-linux-gnu`，三个强制包含；探针清单沿用 r14–r16 的 `__OPTIMIZE__=1`；清单仍缺 Kbuild 的 `-fshort-wchar` 与 `-funsigned-char` 语义（2.4） | 实测 |
| 本轮二进制（最终头 `2ae166f`） | 调试 `42a508472a6de0ca`（54,261,456 字节，`bin/utiny-r17-dbg`，2026-12-21 03:38:39）；发布 `ba486e60949cc6d9`（25,338,488 字节，`bin/utiny-r17`，2026-12-21 03:39:30） | 实测 |

## 2. 编排台账

### 2.1 集成轮次（r2–r15 沿用 r16 报告第 2.1 节，未重测）

| 轮次 | 头提交 | 发布二进制（字节 / sha16） | 全量测试（目标/通过/失败/忽略） | 行覆盖 |
|---|---|---|---|---|
| r13 | `f2a7420` | 25037744 / `7fa114fd8a74227b` | 282 / 1929 / 0 / 4 | 82.44%（132,283 / 160,454） |
| r14 | `62685c7` | 25180704 / `45df73f39eb02f47` | 300 / 1974 / 0 / 4 | 82.49%（133,548 / 161,893） |
| r15 | `70c28fb` | 25288648 / `a520fde69d5fc3b5` | 323 / 2009 / 0 / 4 | 82.50%（134,270 / 162,743） |
| r16 | `cd309e8` | 25329744 / `650bf2fed821fea9` | 327 / 2029 / 0 / 4 | 82.50%（134,558 / 163,104） |
| r17 | `2ae166f` | 25,338,488 / `ba486e60949cc6d9` | 338 / 2053 / 0 / 4 | 82.50%（134,756 / 163,343） |

### 2.2 本轮修复卡台账（2026-12-21，12 个提交）

| 卡 | 集成提交 | 内容 | 红态 / 绿态（提交说明/复核） |
|---|---|---|---|
| 1 | `b6ce766` | 重复 `if` 条件守卫：同一成员条件为分支内初始化的局部变量建立 init guard（修 `dmaengine.h:1125` `spinlock_flags` 首错 10 / 含 12） | `c_uninit_repeated_condition` 红 2 失败 / 3，绿 3/3 |
| 2 | `cb78e62` | `__auto_type` 局部声明接受名字后的声明属性（`__cleanup__`），使内核 `scoped_user_access` 宏可解析 | `c_auto_type_cleanup_attr` 红 2 失败 / 2，绿 2/2 |
| 3 | `eba7515` | union 指针访问匿名 struct 位域成员（`perf_mem_data_src` 等）走位域读写路径 | `c_union_anon_bitfield_arrow` 红 2 失败 / 2，绿 2/2（含 VM 值校验） |
| 4 | `f7c4590` | 静态局部量的常量初始化接受自地址（含 `.field` 链）与函数指示符（`DECLARE_WORK`、`register_nmi_handler`、`x86_add_quirk`） | `c_static_local_init_addr` 红 3 失败 / 3，绿 3/3（含 VM 一次性初始化校验） |
| 5 | `8db58ab` | `__builtin_strcmp` 字面量常量折叠/外部 `strcmp` 回退 + `__builtin_extract_return_addr` 指针恒等 | `c_builtin_strcmp_extract_addr` 红 2 失败 / 2，绿 2/2 |
| 6 | `04fd0f3` | 解析匿名 union 成员之后的柔性数组（`DECLARE_FLEX_ARRAY`：`bpf_prog.insnsi`、`dev_pagemap.ranges`） | `c_flex_anon_member` 红 2 失败 / 2，绿 2/2 |
| 7 | `22be354` | union 对象 `.` 访问位域成员（`ds.c omr.omr_source`、`cacheinfo.c l2.assoc`）走读/写位域路径 | `c_union_dot_bitfield` 红 2 失败 / 2，绿 2/2（含 VM） |
| 8 | `b135e2a` | GNU cast-to-union：`(union U)value` 选取兼容成员并 `MakeUnion` | `c_cast_to_union` 红 2 失败 / 2，绿 2/2（含 VM） |
| 9 | `b10eef8` | 局部变量遮蔽同名 typedef 时按表达式标识符解析（`memtype.c mtrr_type`） | `c_local_shadows_typedef` 红 2 失败 / 2，绿 2/2（含 VM） |
| 10 | `27d1d31` | 无花括号的 case/语句体接受声明（`keyboard.c __free(kfree) *kbs`、`namei.c`） | `c_case_declaration` 红 2 失败 / 2，绿 2/2（含 VM） |
| 11 | `2cae507` | 抽象类型名支持指针到数组 `(const char(*)[32])` 转换类型 | `c_cast_array_pointer` 红 2 失败 / 2，绿 2/2（含 VM） |
| 12 | `2ae166f` | union 直接命名位域成员（`hdreg.h unsigned all:16;`）通过宽度校验并按同类型成员布局 | `c_bpf_parse_union_bitfield` 红 1 失败 / 4（旧 pin 更新后），绿 4/4 |

卡的每次提交都走编排者提交门禁（300 行棘轮、卫生、fmt、构建、定向测试、目标 clippy `-D warnings`）；证据在 `fix/r17c*`（红/绿日志）、`fix/r17/c*`（门禁日志）与 8.8 的汇总文件。

### 2.3 过程事件（如实）

1. **工人通道**：内置子代理通道沿用 r14–r16 的 `Model request failed` 故障状态（本轮未再尝试，原因 UNKNOWN）；12 个卡全部由编排者直接按 TDD 红绿与提交门禁完成。
2. **卡 9/10 的提交顺序整理**：卡 10 的改动曾与卡 9 同时留在工作区；为保持一提交一事，临时还原 `parse_statement.rs` 中卡 10 的声明分支并通过 `.git/info/exclude` 暂不纳入卡 10 测试文件，先提交卡 9（`b10eef8`），随后恢复并重跑卡 10 红绿（基线 `b10eef8`）提交 `27d1d31`。
3. **卡 12 的旧测试更新**：原 `tests/c_bpf_parse_union_bitfield.rs` 的 TEST-C-BPF-04 断言命名直接 union 位域报 `E-TYPE-BITFIELD`；内核 `hdreg.h` 出现该合法 GNU/C11 形状，故把该 pin 改为接受并校验布局/读写（8+5=13），在父提交上重跑红态为 1 失败 / 3 通过，绿态 4/4。
4. **卡 12 的行数棘轮**：`parse_union_specifier_fn.rs` 初次改动加 rustfmt 后 301 行，合并分支并把位域解析移入新文件 `parse_union_bitfield_fn.rs` 后回到 298 行，门禁通过。
5. **最终头集成链（`2ae166f`）**：卫生 Cargo diff 0、allow/ignore 0、冲突标记 0、超 300 行 0；debug 构建与 fmt rc=0（03:32:23 → 03:32:38）；全量测试单次调用 338 目标 / 2053 通过 / 0 失败 / 4 忽略（03:32:38 → 03:38:39，361 秒）；clippy `-D warnings` rc=0、release 构建 rc=0（03:38:39 → 03:39:30，51 秒；`bin/utiny-r17` sha16 `ba486e60949cc6d9`、25,338,488 字节）；调试二进制 `bin/utiny-r17-dbg` sha16 `42a508472a6de0ca`（03:38:39 刷新）；规范覆盖率单次命令 rc=0（574 秒，03:39:30 → 03:49:05，行 82.50%，函数 86.59%）。
6. **验收 `r17accept`**：03:49:05 → 03:59:14（约 10 分 09 秒）；98 片段期望返回码矩阵 r16 发布/r17 发布/r17 调试均 96/98（即同 r16 的 `y10`/`y13` 两个旧缺口期望；clang 21.1.8 对两者 rc=0）；18-TU 回归集 r16/r17 均 17/17，`kernel/user` 均 rc=1、201 错误、无 panic；807 行片段矩阵（r16→r17）保持通过 647、保持失败 147、**FIXED 13**（`a4`、`h11`、`h2`、`h4`、`h5`、`h6`、`h9`、`w9s_07`、`w9s_08`、`w9s_21`、`x2`、`x3`、`x7`）、**BROKE 0**、其它变化 0。
7. **逐修复红态复核（`cd309e8..2ae166f` 共 12 个提交）**：`verify-red.sh cd309e8 integrate/l2-fixes-r17` 输出 `checked=12 red-assert=12 red-compile=0 not-red=0 invalid=0`、`checkout errors recorded: 0`；12 个提交在各自父提交上全部 RED-ASSERT。
8. **自检与 R8**：`bash scripts/self-check.sh` 输出 `PASS: self-check`（rc=0）；最终头单次全量日志内逐项核对 R8 四道门与 `fixture_known_red_ratchet` 全绿（8.3）。
9. **RP21（最终头 `2ae166f`）**：RP21（最终头 `2ae166f`）：690 通过 / 120 失败 / 0 panic / 0 超时；pass→pass 653、fail→PASS 37、pass→FAIL 0、fail→fail 120（fewer 14 / same 104 / more 2）；结果文件 04:00:15 → 04:56:28（56 分 13 秒）；首错分布与墙见第 3、4 节。

### 2.4 对 r16 报告的勘误与输入说明

1. **探针清单的字符模型差异（沿用 r15/r16，未修正）**：`rp10-*.json` 清单仍缺内核 Kbuild 的 `-fshort-wchar` 与 `-funsigned-char` 语义（`Makefile:607-608`）；本轮保持与 RP20 相同清单，以便 RP20→RP21 是同一输入的编译器对照；该差异对 RP21 通过数的影响 **UNKNOWN**。
2. **验收 98 片段矩阵的旧缺口期望**：`r6-snips.sh` 期望表仍登记 `y10`/`y13` 期望 1；r16 起两者已接受（clang rc=0），故 r16/r17 均报告 96/98，而 807 片段全量矩阵在 r17 上 FIXED 13 / BROKE 0。
3. **卡 12 的行为变更**：命名直接 union 位域从“报 E-TYPE-BITFIELD”改为接受并作为同类型 union 成员处理；这会影响 `hdreg.h` 及任何此前的负向断言（已更新 TEST-C-BPF-04）。

## 3. 分级进度表

| 级别 | 状态 | 依据 |
|---|---|---|
| L0 环境探测与基线复现 | 完成 | 第 1 节环境表 |
| L1 单 TU 压力探测 | 完成 | K 系列缺口清单与最小复现（沿用） |
| L2 整树接入 | **部分** | 前端/中端：config-l3 的 810 个 C TU，r17 通过 **690** 个（RP21，freestanding 清单 + `__OPTIMIZE__=1`，与 RP20 同输入；120 失败，0 panic，0 超时）；目标文件通道：**15 / 690**（EP7）；**链接产出可引导镜像：未达成** |
| L3 可启动内核 | 未开始 | 被 L2 门禁阻断 |
| L4 用户态与桌面 | 同上 | 同上 |

L2 门禁未达成的阻断（RP21 实测；"首错"＝该 TU 的第一条非忽略错误，`rp21/res/*.json`；"含"＝从 `rp21/diag/*.out` 全量诊断（每 TU 上限 1024 条）统计出现该错误的 TU 数；`fix/v08/rp21-walls.txt` / `rp21-cluster.txt` / `rp21-movement.txt`）：

1. **`E-PP-INCLUDE-NOT-FOUND`**：首错 **41** / 含 **41**，与 RP20 持平。host 桶 41 个失败 TU 中 39 个 `E-PP` + 2 个 `E-UNSUPPORTED-FEATURE`；vdso 2 个 `E-PP`（`vclock_gettime.o` 等）。清单 `stdlib=false` 且未给宿主 libc 头文件路径，沿用 r16 未修。
2. **`E-CHECK-UNINIT-READ`**：首错 **26** / 含 **37**（r16 为 43/62）。`dmaengine.h:1125` 簇 12→**0**（卡 1 修复）；最大剩余簇为 `include/net/flow_offload.h:380` `last_hw_stats`（首错 3 / 含 4，`arch/x86/kernel/cpu/bugs.o`、`fs/select.o`、`kernel/extable.o` 等）；其余 23 个首错为单 TU 形状（`fs/proc/array.c:599` `min_flt`、`block/bio.c:581` `p`、`block/blk-mq.c:4617` `old_node`、`kernel/sched/core.c:3289` `err`、`fs/dcache.c:2991` `n`、`kernel/sched/fair.c:9205` `task_util`、`mm/filemap.c:2727` `flags`、`fs/sysfs/group.c:188` `kn`、`arch/x86/lib/insn-eval.c:1767` `modrm_mod`、`arch/x86/kernel/apic/io_apic.c:990` `irq`、`fs/kernel_read_file.c:123` `copied`、`kernel/dma/mapping.c:659` `cpu_addr`、`mm/mm_init.c:2397` `huge`、`mm/mremap.c:1977` `last_end`、`drivers/pci/pci.c:1295` `bridge`、`fs/pnode.c:339` `copy`、`arch/x86/kernel/cpu/rdrand.c:39` `prev`、`lib/scatterlist.c:347` `prv_max_ents`、`mm/slub.c:5819` `flags` 等）。
3. **`E-C11-SYNTAX`**：首错 **9** / 含 **9**（r16 为 20/20）。`hdreg.h` named bit-field union、`typeof`/`sizeof`/`scope` 等旧簇已清零；余下为单 TU：`kernel/time/clocksource.c:369` 与 `drivers/virtio/virtio_ring.c:281`（unknown member in typeof）、`kernel/events/core.c:10551`（round_down 展开 expected symbol )）、`arch/x86/events/intel/core.c:8558`（static_call_update 宏 expected expression）、`kernel/sched/deadline.c:2652`（expected symbol ,）、`fs/ioctl.c:533` 与 `block/ioctl.c:670`（expected expression）、`mm/percpu.c:2488` 与 `fs/readdir.c:295`（unsupported sizeof(expression)）。
4. **`E-TYPE-OPERATOR` / `E-TYPE-ASSIGN`**：`E-TYPE-OPERATOR` 首错 8 / 含 9（r16 为 6/8，多为 ternary 分支不兼容或下一层）；`E-TYPE-ASSIGN` 首错 6 / 含 10（`arch/x86/pci/irq.c:966`、`drivers/tty/serial/8250/8250_pci.c:1148` 等分散形状）。
5. **其余中等墙**：`E-CHECK-MISSING-RETURN` 4/4（`fs/kernfs/mount.o`、`fs/open.o`、`drivers/tty/tty_ldsem.o`、`mm/vmalloc.o`）；`E-IR-TYPE` 4/4（`arch/x86/kernel/cpu/common.o` 等 expected TypeId(65) actual TypeId(6)）；`E-CHECK-NULL-DEREF` 3/4（`fs/super.o:851`、`mm/gup.c:1393`、`mm/page_alloc.c:3415`）；`E-TYPE-STRUCT-INIT` 2/2；`E-UNSUPPORTED-FEATURE` 2/2（host）；`E-C11-DECLARATION` 首错 2/含 7（`drivers/tty/serial/8250/8250_core.c:531` `unknown local serial8250_reg`、`init/init_task.c:24` `unknown local init_task`；含错 `kernel/events/core.c` `rec`/`__F`/`__Fp`、`arch/x86/events/intel/core.c` `__F`/`__Fp`、`fs/readdir.c` `reclen`、`drivers/virtio/virtio_ring.c` `__ai_ptr`、`drivers/hid/hid-core.c` `dispatch_type`）；`E-TYPE-ARRAY-LENGTH` 2/3、`E-LOCAL-SLOT-LIMIT` 2/2、`E-TYPE-UNKNOWN-FIELD` 2/5（`kernel/pid.c` `.numbers`、`mm/init-mm.c` `.flexible_array` 柔性数组成员初始化式）；`E-C11-LVALUE` 首错 1/含 6（`drivers/char/random.c:1319` 不可修改左值；含错 `mei/bus-fixup.c` `req`、`arch/x86/boot/pm.c` `boot_gdt`、`fs/readdir.c` `__x` 不可寻址局部取地址）；单 TU 首错 `E-TYPE-QUALIFIER-DISCARD`、`E-TYPE-INCOMPLETE`、`E-TYPE-INDEX`、`E-IR-CAST`、`E-IR-ENTRY`、`E-TYPE-UNION-INIT` 各 1。只含 asm goto/变参错误的 TU 为 **0**；`E-C11-STATIC-INIT` 首错/含 5/11→**0/0**，`E-TYPE-BITFIELD` 4/10→**0/0**（卡 3/7/12）。

RP20→RP21 逐 TU 迁移（`rp21-movement.txt`）：653 个 RP20 通过 TU 全部保持通过（pass→pass 653），pass→fail **0**；37 个 RP20 失败 TU 新通过（fail→PASS 37）；其余 120 个仍失败，其中含错数减少 14、不变 104、变多 2（`block/ioctl.o` 与 `fs/readdir.o`：均为仍失败 TU，`hdreg.h`/scoped 宏修好后显露下一层 syntax，不是通过状态回退）。37 个新通过 TU 包括 7 个 8250/serial TU（卡 1 修 `spinlock_flags`）、8 个 perf-event TU（卡 3/7/8/12 等）、3 个 static-init/LValue TU（卡 4）以及 keyboard/memtype/csum/vdso 等（完整清单与旧首错见 `rp21-movement.txt` / `rp21-facts.txt`）。

## 4. 缺口清单

### 4.1 r16 报告的缺口/墙在 r17 的状态

| 条目 | RP20 含 | RP21 含 | RP21 首错 | 状态 |
|---|---|---|---|---|
| `E-C11-SYNTAX` | 20 | 9 | 9 | 下降（卡 2/7/9/10/11/12 等修多类）；余 9 个单 TU |
| `E-CHECK-UNINIT-READ` | 62 | 37 | 26 | 下降；`dmaengine.h:1125` 12→0（卡 1）；`flow_offload.h:380` 3 首错 / 4 含 |
| `E-PP-INCLUDE-NOT-FOUND` | 41 | 41 | 41 | 未变；host 39 E-PP + 2 unsupported，vdso 2 E-PP |
| `E-C11-DECLARATION` | 13 | 7 | 2 | 下降；`fair.c __builtin_strcmp` 清零（卡 5）；余 `serial8250_reg`、`init_task` 等 |
| `E-TYPE-ASSIGN` | 12 | 10 | 6 | 略降；卡 8 清 `ibs.c` cast-to-union |
| `E-TYPE-QUALIFIER-DISCARD` | 1 | 1 | 1 | 未变 |
| `E-TYPE-INCOMPLETE` | 1 | 1 | 1 | 未变 |
| `E-LOCAL-SLOT-LIMIT` | 3 | 3 | 2 | 未变 |
| `E-CHECK-ARRAY-BOUNDS` | 1 | 1 | 1 | 未变 |
| `E-TYPE-BITFIELD` | 10 | 0 | 0 | 清零（卡 3/7/12） |
| `E-TYPE-OPERATOR` | 8 | 9 | 8 | 含略升（下一层显露） |
| `E-C11-LVALUE` | 15 | 6 | 1 | 下降；卡 4 清 `__quirk`/nmi guard 簇 |
| `E-CHECK-MISSING-RETURN` | 4 | 4 | 4 | 未变 |
| `E-TYPE-UNKNOWN-FIELD` | 14 | 5 | 2 | 下降；卡 6 清 `bpf_prog.insnsi`/`dev_pagemap.ranges`；余 flex 成员初始化 `.numbers`/`.flexible_array` |
| `E-IR-TYPE` | 2 | 4 | 4 | 含 2→4（下一层显露） |
| `E-C11-STATIC-INIT` | 11 | 0 | 0 | 清零（卡 4） |
| `E-TYPE-ARRAY-LENGTH` | 3 | 3 | 2 | 未变 |
| `E-TYPE-STRUCT-INIT` | 2 | 2 | 2 | 未变 |
| `E-UNSUPPORTED-FEATURE` | 2 | 2 | 2 | 未变（host 2） |
| `E-C11-STATIC-ASSERT` / `E-TYPE-FLEX-ARRAY` / `E-TYPE-STRUCT-FIELD` | 1 / 1 / 1 | 1 / 2 / 1 | 见 `rp21-walls.txt` | 单 TU 含错 |
| `E-CHECK-NULL-DEREF` | 4 | 4 | 3 | 未变 |
| `E-IR-CAST` / `E-IR-ENTRY` / `E-TYPE-INDEX` / `E-TYPE-UNION-INIT` | 1 / 1 / 1 / 1 | 1 / 1 / 1 / 1 | 各 1 | 单 TU |
| `E-TYPE-QUALIFIER-DISCARD` | 1 | 1 | 1 | 未变 |
| `dmaengine.h:1125` | 12 | 0 | — | 清零（卡 1） |
| `hdreg.h:38` (named bitfield union) | 2 | 0 | — | 清零（卡 12） |
| `kernel/user.c:40` | 1 | 1 | — | 未修（嵌套匿名联合体初始化） |

### 4.2 本轮量出的墙（RP21 全量诊断；"首错/含"为 TU 数）

| ID | 位置 | 错误 | 首错 / 含 | 备注 |
|---|---|---|---|---|
| Q1 | host/vdso | `E-PP-INCLUDE-NOT-FOUND` | 41 / 41 | host 39 E-PP + 2 E-UNSUPPORTED-FEATURE，vdso 2 E-PP；manifest `stdlib=false` 未给宿主 libc 头文件路径 |
| Q2 | `flow_offload.h:380` + 23 个单 TU | `E-CHECK-UNINIT-READ` | 26 / 37 | `last_hw_stats` 3/4；`dmaengine.h:1125` 12→0；余单 TU 形状见 `rp21-cluster.txt` |
| Q3 | 9 个单 TU | `E-C11-SYNTAX` | 9 / 9 | `clocksource.c:369`、`virtio_ring.c:281`（typeof 成员）、`events/core.c:10551`（round_down）、`intel/core.c:8558`（static_call_update）、`deadline.c:2652`、`fs/ioctl.c:533`、`block/ioctl.c:670`、`mm/percpu.c:2488`、`fs/readdir.c:295` |
| Q4 | 8 个 TU | `E-TYPE-OPERATOR` | 8 / 9 | ternary 分支/运算符类型，含下一层显露 |
| Q5 | 6 个 TU | `E-TYPE-ASSIGN` | 6 / 10 | `arch/x86/pci/irq.c:966`、`8250_pci.c:1148` 等 |
| Q6 | `kernfs/mount.c:291`、`open.c:196`、`tty_ldsem.c:117`、`vmalloc.c:178` | `E-CHECK-MISSING-RETURN` | 4 / 4 | 未变 |
| Q7 | `arch/x86/kernel/cpu/common.o` 等 | `E-IR-TYPE` | 4 / 4 | expected TypeId(65) actual TypeId(6) |
| Q8 | `super.c:851`、`gup.c:1393`、`page_alloc.c:3415` | `E-CHECK-NULL-DEREF` | 3 / 4 | 未变 |
| Q9 | `kernel/pid.c`、`mm/init-mm.c` | `E-TYPE-UNKNOWN-FIELD` | 2 / 5 | 柔性数组成员 `.numbers` / `.flexible_array` 初始化式 |
| Q10 | `8250_core.c:531`、`init_task.c:24` 等 | `E-C11-DECLARATION` | 2 / 7 | 含错 `rec`/`__F`/`__Fp`/`reclen`/`__ai_ptr`/`dispatch_type` |
| Q11 | 分散 | `E-C11-LVALUE` / 其他单 TU | 1 / 6 等 | `random.c:1319` 左值；含错不可寻址局部；`E-TYPE-STRUCT-INIT` 2/2、`E-TYPE-ARRAY-LENGTH` 2/3、`E-LOCAL-SLOT-LIMIT` 2/2、`E-UNSUPPORTED-FEATURE` 2/2，单 TU `E-TYPE-QUALIFIER-DISCARD`/`E-TYPE-INCOMPLETE`/`E-TYPE-INDEX`/`E-IR-CAST`/`E-IR-ENTRY`/`E-TYPE-UNION-INIT` 各 1 |

RP21 首错聚类（image+boot，`rp21-cluster.txt`）：`E-CHECK-UNINIT-READ flow_offload.h:380` 3、`E-IR-TYPE` 2；其余均为单 TU 簇。逐 TU 迁移与首错去向见 `rp21-movement.txt`。

### 4.3 本轮引入并已修的回归/缺陷

1. **无 pass→FAIL**：RP21 对 RP20 的 653 个通过 TU 全部保持通过（pass→pass 653，pass→fail 0）。
2. **fail→fail 中 more=2（不是通过状态回退）**：`block/ioctl.o`（`hdreg.h` named bit-field union 修好后显露 `case` 表达式语法错误 `block/ioctl.c:670`）与 `fs/readdir.o`（scoped 宏修好后显露 `sizeof(namlen)` 等 `fs/readdir.c:295`）；两者在 RP20 仍失败，未计入 pass→fail。
3. **下一层含错波动**：`E-IR-TYPE` 含 2→4、`E-TYPE-OPERATOR` 含 8→9、`E-TYPE-FLEX-ARRAY` 1→2 均为仍失败 TU 清除前置墙后的下一层显露；`E-TYPE-UNKNOWN-FIELD` 14→5、`E-C11-DECLARATION` 13→7、`E-C11-LVALUE` 15→6 等为净下降。
4. **旧测试 pin 更新**：卡 12 把 `tests/c_bpf_parse_union_bitfield.rs` 的 TEST-C-BPF-04 由“命名直接 union 位域报 E-TYPE-BITFIELD”改为“接受并验证布局/读写”，经父提交重跑红态（3 通过/1 失败）与提交绿态（4/4）确认。

### 4.4 验收矩阵（最终头 `2ae166f`）

- 807 行片段矩阵（`utiny-r16` 发布 → `utiny-r17` 发布）：保持通过 647、保持失败 147、**FIXED 13**（`a4`、`h11`、`h2`、`h4`、`h5`、`h6`、`h9`、`w9s_07`、`w9s_08`、`w9s_21`、`x2`、`x3`、`x7`）、**BROKE 0**、其它变化 0。
- 98 片段期望返回码矩阵：`utiny-r16` 对照 96/98、`utiny-r17` 发布 96/98、`utiny-r17-dbg` 96/98；两处 mismatch 仍为 `y10=0(exp 1)` 与 `y13=0(exp 1)`，均为 `r6-snips.sh` 登记的旧缺口基线（r16 起已通过；clang 21.1.8 `-std=gnu11 -fsyntax-only` 对两者 rc=0），不是回归。
- 18-TU 回归集：`utiny-r16` 与 `utiny-r17` 都是 17/17；`kernel/user` 两个二进制都是 rc=1、201 错误、无 panic，首错同为 `kernel/user.c:40 E-TYPE-UNION-INIT`。
- r17 上仍红的 clang 干净片段 **3** 个（`fix/v08/w9-redlist-r17.txt`）：`w9t_01`、`w9m_11`、`w9_39`；r16 的 6 个中 `w9s_07`、`w9s_08`、`w9s_21` 已通过。

### 4.5 其他缺口与已知问题

1. **RP21 剩余墙（120 个失败 TU）**：`E-PP-INCLUDE-NOT-FOUND`（41，host 39 + 2 个 `E-UNSUPPORTED-FEATURE`，vdso 2；清单 `stdlib=false` 未给宿主 libc 头文件路径）；`E-CHECK-UNINIT-READ`（首错 26 / 含 37；`flow_offload.h:380` `last_hw_stats` 3/4 与 23 个单 TU 形状；`dmaengine.h:1125` 已清零）；`E-C11-SYNTAX`（9 个单 TU：clocksource/virtio_ring typeof 成员、events/core round_down、intel/core static_call_update、deadline、fs/ioctl、block/ioctl、mm/percpu sizeof、fs/readdir sizeof）；`E-TYPE-OPERATOR`（8/9）、`E-TYPE-ASSIGN`（6/10）、`E-CHECK-MISSING-RETURN`（4/4）、`E-IR-TYPE`（4/4）、`E-CHECK-NULL-DEREF`（3/4）、`E-TYPE-STRUCT-INIT`（2/2）、`E-C11-DECLARATION`（2/7，`serial8250_reg`、`init_task` 等）、`E-TYPE-UNKNOWN-FIELD`（2/5，`.numbers`/`.flexible_array` 柔性数组成员初始化式）、`E-LOCAL-SLOT-LIMIT`（2/2）、`E-TYPE-ARRAY-LENGTH`（2/3）、`E-C11-LVALUE`（1/6）。
2. **探针清单字符模型差异**：见 2.4 第 1 条；`rp10-*.json` 缺 `-fshort-wchar`/`-funsigned-char` 语义，修正后的通过数 UNKNOWN；本轮保持与 RP20 同输入。
3. **host 工具与 vdso 的 `E-PP-INCLUDE-NOT-FOUND`（41 失败）**：沿用 r15/r16 未修；清单是否应改为宿主 `stdlib=true`/补系统 include 路径属于输入口径问题，影响 UNKNOWN。
4. **EP7 代码通道墙**：690 个通过 check 的 TU 中 15 个产出 `.o`；675 个失败：`E-LIR-UNSUPPORTED-TYPE` 638（聚合返回值 491、位域结构体字段 147）、`E-NATIVE-TOOLCHAIN-FAILED` 27、`E-IR-LOCAL` 9、`E-NATIVE-UNSUPPORTED-INST` 1。聚合返回值/位域字段的 LIR/c11-emit 尚未实现。
5. **柔性数组成员初始化式**：`kernel/pid.c` `.numbers = {{...}}` 与 `mm/init-mm.c` `.flexible_array = ...` 仍报 `E-TYPE-UNKNOWN-FIELD`（`init_tree` 只为普通字段建槽）；GNU 静态初始化柔性数组需要额外尾部存储，未实现。
6. **用户裁决未实现项**（沿用 r13–r16）：asm goto 的 LIR/c11-emit 渲染、`--emit obj` 无入口规格条目、16 位 realmode 目标、宿主工具 libc 头文件路径、寄存器钉扎不被任何 codegen 遵守、`.S` 预处理管线扩展。
7. **已知差异**（沿用 r12–r16，本轮未重测）：`(struct point){1,2}.y` 语法错误；数组成员初始化花括号省略；数组/指针混合运算若干形状；数组到 `_Bool`/整数隐式转换；`typeof((T){...})` 数组长度补全；`typeof` 二元合成混合类型一律给 `int`；flexible array 成员指定初始化（`struct pid`/`mm_struct`/`dev_pagemap`）。
8. **偶发竞态**（沿用 r12）：`cache_compiler_identity` / `native_testkit::utiny_bin` 并发构建 `utiny` 的 `ETXTBSY`；本轮未复现。
9. **验证脚本口径**：`r6-snips.sh` 的 98 片段期望表保留旧缺口期望（`y10`/`y13` 期望 1），r16/r17 已修正为 clang 一致（rc=0），故报告 96/98 而全量矩阵 FIXED 13/BROKE 0；两者均经 clang 21.1.8 复核。

## 5. 修复提交列表

`cd309e8..integrate/l2-fixes-r17` 共 **12** 个提交（35 个文件、+1272 / −120 行；清单见证据 `kernel-l2-r17-commits.txt`）；`Cargo.toml` / `Cargo.lock` 相对 r16 无变化（diff 0 行），无新增第三方依赖。逐提交红态复核见 8.5：12 个有测试提交全部 RED-ASSERT。

| 提交 | 内容 | 测试目标（红态失败/总数） |
|---|---|---|
| `b6ce766` | 卡 1：重复 if 条件 init guard | `c_uninit_repeated_condition` |
| `cb78e62` | 卡 2：`__auto_type` 尾部声明属性 | `c_auto_type_cleanup_attr` |
| `eba7515` | 卡 3：union 指针匿名位域成员 | `c_union_anon_bitfield_arrow` |
| `f7c4590` | 卡 4：静态局部自地址/函数指示符常量初始化 | `c_static_local_init_addr` |
| `8db58ab` | 卡 5：`__builtin_strcmp` 与 `__builtin_extract_return_addr` | `c_builtin_strcmp_extract_addr` |
| `04fd0f3` | 卡 6：匿名 union 成员后的柔性数组 | `c_flex_anon_member` |
| `22be354` | 卡 7：union `.` 位域成员 | `c_union_dot_bitfield` |
| `b135e2a` | 卡 8：GNU cast-to-union | `c_cast_to_union` |
| `b10eef8` | 卡 9：局部变量遮蔽 typedef | `c_local_shadows_typedef` |
| `27d1d31` | 卡 10：case 体无花括号声明 | `c_case_declaration` |
| `2cae507` | 卡 11：指针到数组抽象转换类型 | `c_cast_array_pointer` |
| `2ae166f` | 卡 12：union 直接命名位域 | `c_bpf_parse_union_bitfield` |

## 6. 性能与体积对照表

| 轮次 | 发布二进制（字节） | 全量测试 | 行覆盖 |
|---|---|---|---|
| r13 | 25037744 | 282 / 1929 / 0 / 4 | 82.44% |
| r14 | 25180704 | 300 / 1974 / 0 / 4 | 82.49% |
| r15 | 25288648 | 323 / 2009 / 0 / 4 | 82.50%（134,270 / 162,743） |
| r16 | 25329744 | 327 / 2029 / 0 / 4 | 82.50%（134,558 / 163,104） |
| r17 | 25,338,488 | 338 / 2053 / 0 / 4 | 82.50%（134,756 / 163,343） |

| 性能项 | 数值 | 来源 |
|---|---|---|
| r17 构建 + fmt（最终头） | 约 15 秒（03:32:23 → 03:32:38：卫生检查、debug 构建、fmt rc=0） | 实测 |
| r17 全量测试（单次调用） | 361 秒（03:32:38 → 03:38:39，338 个目标） | 实测 |
| r17 clippy（全部目标）+ 发布构建 | 51 秒（03:38:39 → 03:39:30） | 实测 |
| r17 覆盖率（单次命令，清空 `target-cov17`） | 574 秒（03:39:30 → 03:49:05；插桩下 338 / 2053 / 0 / 4，`could-not-compile=0`，行 82.50%，函数 86.59%，1116 profraw） | 实测 |
| 验收（98 片段 × 3 个二进制、18-TU 回归集、807 片段矩阵） | 约 10 分 09 秒（03:49:05 → 03:59:14） | 实测 |
| self-check/R8、逐修复红态复核（12 个提交）、redlist | 59 秒（03:59:14 → 04:00:13） | 实测 |
| RP21 整轮墙钟（最终头 debug `42a508472a6de0ca`，6 个 worker） | 56 分 13 秒（结果文件首末 04:00:15 → 04:56:28；驱动 04:00:13 → 04:56:52） | 实测 |
| RP21 单 TU 耗时（debug，810 个 TU） | 中位数 25.80 秒，p90 42.20 秒，p99 57.60 秒，最大 63.9 秒（`kernel/fork.o`）；合计 20,050 秒（平均 24.75 秒）；慢 TU 前 8：`kernel/fork.o` 63.9、`kernel/events/core.o` 63.6、`init/do_mounts.o` 61.8、`kernel/sched/core.o` 61.2、`fs/select.o` 61.1、`lib/vsprintf.o` 60.5、`init/main.o` 60.0、`drivers/base/core.o` 57.8 | 实测 |
| EP7 目标文件通道探针（690 个通过 check 的 TU，4 并发） | 17 分 42 秒（04:56:52 → 05:14:34） | 实测 |

## 7. 结论

验证到 L2（部分）。

- r17（`2ae166f`）门禁实测：全量测试 338 目标 / 2053 通过 / 0 失败 / 4 忽略；行覆盖 82.50%（134,756 / 163,343，门槛 80%），函数覆盖 86.59%（6,634 / 7,661）；clippy `-D warnings` 与发布构建 rc=0；`cargo fmt --all -- --check` rc=0；`self-check` PASS；R8 四道门通过（8.3）。
- 前端/中端整树探针（RP21，freestanding 清单 + `__OPTIMIZE__=1`，与 RP20 同输入，810 个 config-l3 C TU，最终调试二进制 `42a508472a6de0ca`）：通过 **690**、失败 **120**、0 panic、0 超时；对比 RP20（653 通过）：pass→pass 653、fail→PASS **37**、pass→FAIL **0**、fail→fail 120（fewer 14 / same 104 / more 2，more 均为仍失败 TU 的下一层暴露）。r16 的墙大幅下降或清零：`E-CHECK-UNINIT-READ` 62→37 含（首错 43→26；`dmaengine.h:1125` 12→0）、`E-C11-SYNTAX` 20→9、`E-C11-DECLARATION` 13→7、`E-C11-LVALUE` 15→6、`E-C11-STATIC-INIT` 11→0、`E-TYPE-BITFIELD` 10→0、`E-TYPE-UNKNOWN-FIELD` 14→5、`E-TYPE-ASSIGN` 12→10；`E-PP-INCLUDE-NOT-FOUND` 41→41 保持；`E-IR-TYPE` 2→4（下一层显露）。当前最宽墙：`E-PP-INCLUDE-NOT-FOUND`（41）、`E-CHECK-UNINIT-READ`（首错 26 / 含 37）、`E-C11-SYNTAX`（9）、`E-TYPE-OPERATOR`（8）、`E-TYPE-ASSIGN`（6）、`E-CHECK-MISSING-RETURN`（4）、`E-IR-TYPE`（4）、`E-CHECK-NULL-DEREF`（3）。
- 本轮 12 个提交（卡 1–12）由编排者按 TDD 红绿与提交门禁完成；卡 9/10 的提交顺序整理与卡 12 旧 pin 更新已在 2.3 如实记录。最终头重跑全链、验收、红态复核、RP21 与 EP7，pass→FAIL 0。
- 验收：98 片段期望返回码矩阵 r16/r17 发布/调试均 96/98（`y10`/`y13` 旧缺口期望，clang rc=0）；18-TU 回归集 r16/r17 均 17/17；807 片段矩阵 FIXED 13（`a4`、`h11`、`h2`、`h4`、`h5`、`h6`、`h9`、`w9s_07`、`w9s_08`、`w9s_21`、`x2`、`x3`、`x7`）/ BROKE 0 / 其它变化 0。
- 逐修复红态：verify-red 检查 12 个提交全部 RED-ASSERT；r17 上仍红的 clang 干净片段降至 3 个（`w9t_01`、`w9m_11`、`w9_39`）。
- 目标文件通道（EP7）：690 个通过 check 的 TU 中 **15** 个产出 `.o`（与 r16 相同）；675 个失败，主要卡在聚合返回值 491、位域结构体字段 147、下游 clang 拒绝 27、`E-IR-LOCAL` 9、模块外 extern thunk 1；本轮新增的 37 个通过 TU 全部落在 LIR 墙。
- **L2 门禁（链接产出可引导镜像）未达成**：RP21 仍有 120 个失败 TU（最宽为 `E-PP-INCLUDE-NOT-FOUND` 41、`E-CHECK-UNINIT-READ` 26/37、`E-C11-SYNTAX` 9），EP7 仅 15/690 产出对象。L3 可启动内核、L4 用户态与桌面未开始。

## 8. 验证报告

**8.1 r17 集成验收（编排者实测，最终头 `2ae166f`，2026-12-21）**

- 集成：`integrate/l2-fixes-r17` @ `2ae166f`（工作树 `wt/i03`；r16 `cd309e8` + 12 个提交，线性无合并）；卫生：Cargo diff 0 行、新增 allow/ignore 0、冲突标记 0、改动 crate 文件超 300 行 0（`fix/v08/r17final.out`）；`cargo fmt --all -- --check` rc=0。
- 全量测试单次调用（`--no-fail-fast`，`fix/i17/fulltest.log`，03:32:38 → 03:38:39，361 秒）：338 个目标，2053 通过，0 失败，4 忽略。
- clippy（全部目标，`-D warnings`）rc=0；发布构建 rc=0（51 秒，03:38:39 → 03:39:30），`bin/utiny-r17` sha16 `ba486e60949cc6d9`、25,338,488 字节；调试二进制 `bin/utiny-r17-dbg` sha16 `42a508472a6de0ca`（03:38:39 刷新）。
- 验收 `r17accept`（03:49:05 → 03:59:14，约 10 分 09 秒）：98 片段期望返回码矩阵 `utiny-r16`、`utiny-r17` 发布、`utiny-r17-dbg` 均 96/98（两处 mismatch 仍为 `y10=0(exp 1)`、`y13=0(exp 1)`，旧缺口期望；clang 21.1.8 对两者 rc=0）；18-TU 回归集 r16 与 r17 都是 17/17；`kernel/user` 两二进制均 rc=1、201 错误、无 panic（首错仍为 `kernel/user.c:40 E-TYPE-UNION-INIT`）；807 片段矩阵 FIXED 13（`a4`、`h11`、`h2`、`h4`、`h5`、`h6`、`h9`、`w9s_07`、`w9s_08`、`w9s_21`、`x2`、`x3`、`x7`）/ BROKE 0 / 其它变化 0（保持通过 647、保持失败 147）。
- 日志：门禁链 `fix/v08/r17final.out`；验收 `fix/v08/r17accept.out`；摘要 `fix/v08/accept-r17-summary.txt`；覆盖率日志 `fix/i17/coverage-canonical.log`。

**8.2 内核探针 RP21（最终头 debug `42a508472a6de0ca`，810 个 TU，`stdlib=false` + `__OPTIMIZE__=1`）**

- 结果：**690 通过 / 120 失败 / 0 panic / 0 超时**（`rp21/res/*.json` 810/810）；通过按桶 boot 29、image 655、vdso 4、host 2；失败按桶 image 75、host 41、boot 2、vdso 2（`rp21-cluster.txt`）。
- 对比 RP20（r16，同输入清单）：pass→pass 653、fail→PASS **37**、pass→FAIL **0**、fail→fail 120；fail→fail 中 other 错误减少 14、不变 104、变多 2（`block/ioctl.o`、`fs/readdir.o`，仍失败 TU 的下一层暴露）；只含 asm goto/变参错误的 TU 为 0。37 个新通过 TU 及旧首错见 `rp21-movement.txt` / `rp21-facts.txt`；包含 8250/serial 7 个（卡 1）、perf-event 8 个（卡 3/7/8/12）、static-init/LValue 3 个（卡 4）、keyboard/memtype/csum/vdso 等。
- 首错分布（全部 120 失败 TU，`rp21-walls.txt` / `rp21-movement.txt`）：`E-PP-INCLUDE-NOT-FOUND` 41、`E-CHECK-UNINIT-READ` 26、`E-C11-SYNTAX` 9、`E-TYPE-OPERATOR` 8、`E-TYPE-ASSIGN` 6、`E-CHECK-MISSING-RETURN` 4、`E-IR-TYPE` 4、`E-CHECK-NULL-DEREF` 3、`E-TYPE-STRUCT-INIT` 2、`E-UNSUPPORTED-FEATURE` 2、`E-C11-DECLARATION` 2、`E-TYPE-ARRAY-LENGTH` 2、`E-LOCAL-SLOT-LIMIT` 2、`E-TYPE-UNKNOWN-FIELD` 2，以及单 TU 首错 `E-TYPE-QUALIFIER-DISCARD`、`E-TYPE-INCOMPLETE`、`E-TYPE-INDEX`、`E-IR-CAST`、`E-IR-ENTRY`、`E-C11-LVALUE`、`E-TYPE-UNION-INIT` 各 1；`E-C11-STATIC-INIT`、`E-TYPE-BITFIELD` 首错清零。
- 首错聚类（image+boot；完整聚类 `rp21-cluster.txt`）：`E-CHECK-UNINIT-READ` `flow_offload.h:380` 3、`E-IR-TYPE` 2；其余均为单 TU 簇（9 个 syntax 位置见 4.2）。
- 耗时：整轮 **56 分 13 秒**（结果文件首末 04:00:15 → 04:56:28；驱动 04:00:13 → 04:56:52）；单 TU 合计 20,050 秒、平均 24.75 秒、中位数 25.80 秒、p90 42.20 秒、p99 57.60 秒、最大 63.9 秒（`kernel/fork.o`）；慢 TU 前 8：`kernel/fork.o` 63.9、`kernel/events/core.o` 63.6、`init/do_mounts.o` 61.8、`kernel/sched/core.o` 61.2、`fs/select.o` 61.1、`lib/vsprintf.o` 60.5、`init/main.o` 60.0、`drivers/base/core.o` 57.8。
- 说明：RP21 与 RP20 使用相同 `rp10-*.json` 清单（`stdlib=false` + `__OPTIMIZE__=1`），没有输入变化；清单仍与 Kbuild 的 `-fshort-wchar` / `-funsigned-char` 有差异（2.4 第 1 条），该差异对 RP21 的影响 **UNKNOWN**。

**8.3 自检与 R8 四道门（`fix/v08/selfcheck-r17.log` / `gates-r17.txt` / `evidence-r17.txt`）**

- `bash scripts/self-check.sh` 输出 `PASS: self-check`（rc=0；`schema_self_check` 4 通过、`llms_txt_sync` 5 通过；`fix/v08/selfcheck-r17.log`）。
- 在最终头 `2ae166f` 的全量测试单次调用日志里逐个核对：Compiler Oracle（`compiler_oracle` 33 通过）、Diagnostics Quality Oracle（`rustc_diagnostics_parity` 7 通过）、Incremental/Parallel Parity（`incremental_parity` 5 通过、`v03_m5_parallel_incremental` 4 通过）、Frontend SPI Contract（`frontend_spi_contract` 4 通过），以及 `compiler_cli` 14、`pure_compiler_cli_contract` 3、`ir_vm` 23、`fixture_known_red_ratchet` 2，全部 0 失败（`fix/v08/gates-r17.txt` / `evidence-r17.txt`）。

**8.4 覆盖率门禁（AGENTS.md 原样单次命令，目标目录先清空）**

- rc=0；插桩下 338 个目标、2053 通过、0 失败、4 忽略，与未插桩全量门禁一致（`could-not-compile=0`）；行覆盖 134,756 / 163,343 = **82.50%**（门槛 80%），函数覆盖 6,634 / 7,661 = **86.59%**，1116 个 profraw（`fix/i17/lcov-r17.info`）。
- 单次命令耗时 **574 秒**（03:39:30 → 03:49:05；目标目录 `target-cov17` 先清空）；按 crate 的行覆盖见 `kernel-l2-r17-coverage.txt`（从 lcov 汇总；门槛是工作区整体）。

**8.5 逐修复红态复核（`fix/v08/red-recheck-r17.txt`，最终头 `2ae166f`）**

- `verify-red.sh cd309e8 integrate/l2-fixes-r17`：`checked=12 red-assert=12 red-compile=0 not-red=0 invalid=0`，`checkout errors recorded: 0`；12 个提交的父提交红态逐条见证据 `kernel-l2-r17-red-recheck.txt`，全部 RED-ASSERT（卡 11 与卡 10 父提交上均为 0 通过 / 2 失败，卡 12 为 3 通过 / 1 失败）。
- 说明：卡 12 更新了 `tests/c_bpf_parse_union_bitfield.rs` 的旧高度 pin（从期望 E-TYPE-BITFIELD 改为接受并检查布局）；父提交上重跑该文件得到 3 通过 / 1 失败（RED-ASSERT），提交上 4/4 通过。

**8.6 用户裁决记录**

r16 报告 8.6 的条目沿用；本轮新增 0 条。已裁决未实现项见 4.5。

**8.7 分支与仓库状态**

`verify/linux-7.3.8-tinycore-17.1` 由 `45fa8be`（r16 报告）前进到合并提交 `71f3d80`（`integrate/l2-fixes-r17` @ `2ae166f` 并入验证分支）再加本报告提交；标签 `l2-r17`（annotated）打在报告提交上，`l2-r16` 是它的祖先。没有 push；`main` 仍是 `9d0e22b`；F: 主检出只接收分支引用与标签。

**8.8 证据清单（仓库内 `docs/acceptance/evidence/`，均为小体积文本）**

| 文件 | 内容 |
|---|---|
| `kernel-l2-r17-fulltest-summary.txt` | 全量测试单次调用的全部 `Running` / `test result` 行 + 汇总 |
| `kernel-l2-r17-commits.txt` | r16..r17 提交清单（12 条）与改动量 |
| `kernel-l2-r17-acceptance.txt` | 98 片段矩阵、18-TU 回归集、807 片段矩阵（`r17accept.out` + `accept-r17-summary.txt`） |
| `kernel-l2-r17-rp21-summary.txt` | RP21 汇总、聚类（对 RP20）、逐 TU 迁移、耗时 |
| `kernel-l2-r17-selfcheck.txt` | 自检、R8 四道门、二进制身份 |
| `kernel-l2-r17-coverage.txt` | 规范单次覆盖率运行 + 按 crate |
| `kernel-l2-r17-red-recheck.txt` | 逐修复红态复核 |
| `kernel-l2-r17-snippets.txt` | r17 上仍红的 clang 干净片段 |
| `kernel-l2-r17-walls.txt` | RP20 → RP21 全量诊断含计数与首错分布 |
| `kernel-l2-r17-emit-probe.txt` | EP7 目标文件通道探针 |
| `kernel-l2-r17-card.txt` | r17 12 个提交与各卡红/绿/门禁摘要 |
| `kernel-l2-r17-movement.txt` | RP20 → RP21 迁移细节：首错去向、pass/fail 迁移、首错码分布 |

仓库外证据位置：集成门 `fix/i17/{build,fulltest,clippy,release,coverage-canonical}.log`、`fix/i17/lcov-r17.info`、`fix/v08/r17final.out`；卡 `fix/r17c*`（红/绿）与 `fix/r17/c*`（门禁/摘要）；探针目录 `/home/admi/utiny-work/rp21/`（`res/*.json`、`diag/*.out`）、`/home/admi/utiny-work/rp20/`（对照）；聚类 `fix/v08/rp21-cluster.txt`、`fix/v08/rp21-facts.txt`、`fix/v08/rp21-walls.txt`、`fix/v08/rp21-movement.txt`、`fix/v08/rp21.out`；验收 `fix/v08/r17accept.out`、`fix/v08/accept-r17-summary.txt`；EP7 `fix/v08/emit17.out`、`fix/v08/r17-emit.jsonl`；片段清单 `fix/v08/w9-redlist-r17.txt`；红态 `fix/v08/red-recheck-r17.txt`；编排脚本 `D:\Temp\utiny-orch\*.sh`。

**8.9 EP7：目标文件通道（最终头发布二进制 `ba486e60949cc6d9`）**

- 做法：对 RP21 里通过 `check` 的 **690** 个 TU，逐个执行 `utiny build --emit obj --target native --target-triple x86_64-unknown-linux-gnu --backend c11-emit --cc-arg -O0 --safety-checks off`（无入口语义沿用用户追认）；耗时 **17 分 42 秒**（04:56:52 → 05:14:34，4 并发；`fix/v08/emit17.out` / `r17-emit.jsonl`）。
- 结果：**产出目标文件 15 / 690**（r16 EP6 为 15 / 653）：与 r16 相同的 15 个对象——`arch/x86/boot/compressed/cpuflags.o`（36,064 字节）、`arch/x86/boot/a20.o`（37,952）、`arch/x86/boot/cmdline.o`（40,136）、`arch/x86/boot/cpu.o`（84,392）、`arch/x86/boot/cpucheck.o`（172,992）、`arch/x86/boot/cpuflags.o`（33,032）、`arch/x86/boot/edd.o`（824）、`arch/x86/boot/memory.o`（42,984）、`arch/x86/boot/regs.o`（10,648）、`arch/x86/boot/version.o`（1,000）、`arch/x86/kernel/cpu/capflags.o`（34,464）、`arch/x86/lib/misc.o`（6,800）、`drivers/tty/vt/consolemap_deftbl.o`（1,680）、`scripts/mod/empty.o`（664）、`tools/objtool/libsubcmd/subcmd-config.o`（1,440）。r17 新增的 37 个通过 check 的 TU（perf-event/8250/serial/static-init 等）全部停在 LIR 墙，未新增 `.o`。
- 失败 675 个，按原因：`E-LIR-UNSUPPORTED-TYPE` 638——聚合返回值 491（`i_uid_into_vfsuid` 268、`BORROWED_FD` 204、`class_jump_label_lock_constructor` 15、`class_irq_constructor` 2、`class_raw_spinlock_irqsave_constructor` 1、`reciprocal_value` 1）、位域结构体字段 147（`bitfield struct fields are not yet lowerable to LIR`）；`E-NATIVE-TOOLCHAIN-FAILED` 27 个下游 clang 拒绝生成的 C；`E-IR-LOCAL` 9 个（`local slot N is not declared`）；`E-NATIVE-UNSUPPORTED-INST` 1 个（`kernel/sys_ni.o` 模块外 extern thunk 函数指针常量）。
- 与 r16 EP6 对照：通过 check 的 TU 从 653 增至 690（+37），产出的对象仍为 15 个；聚合返回值失败 457→491、位域字段 145→147、clang 拒绝 26→27。L2 的 LIR/c11-emit 墙没有在本轮被攻破，EP7 只量不修。

**8.10 UNKNOWN 与保留意见汇总**

- 内置子代理通道故障的原因 UNKNOWN；TinyCore 根文件系统落盘路径 UNKNOWN；r2–r7 的全量测试目标数与覆盖率沿用 r8 报告的 UNKNOWN。
- `.wslconfig` 的 `autoMemoryReclaim=disabled` 是否被 WSL 3.5.0 真正采用 UNKNOWN（沿用 r13）。
- 探针清单缺 Kbuild 的 `-fshort-wchar` / `-funsigned-char` 语义（2.4 第 1 条）：修正清单后的通过数与 RP21 的精确差异 UNKNOWN；本轮保持清单与 RP20 相同。
- 覆盖率单次命令本轮 574 秒（r16 576 秒、r15 1275 秒、r14 1416 秒、r13 524 秒；差异原因 UNKNOWN，与页缓存/冷目标及 I/O 压力有关但未逐项测量）。
- RP21 中 2 个 fail→fail `more` TU（`block/ioctl.o`、`fs/readdir.o`）清除 `hdreg.h`/scoped 宏墙后显露的下一层完整范围 UNKNOWN；它们不是 pass→fail。
- host 工具/vdso 的 41 个 `E-PP-INCLUDE-NOT-FOUND` 是否纯由探针清单口径导致、或还需系统头文件解析代码修复，UNKNOWN（本轮未修改清单或预处理器）。
- EP7 下游 clang 拒绝 27 个、`E-IR-LOCAL` 9 个与聚合返回值 491/位域字段 147 的逐步修复面 UNKNOWN（只按 `r17-emit.jsonl` 归类）。
- RP21 的 `rp21/diag/*.out` 每 TU 上限 1024 条错误、`rp21/res/*.json` 的 `other` 上限 60 条；“含”计数来自全量诊断，首错分布来自 `res/*.json`。