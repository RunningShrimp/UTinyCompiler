# L2 真实规模验证报告（Linux 7.3.8 + TinyCore 17.1）· r16 · 2026-12-21

- 集成对象：`integrate/l2-fixes-r16` @ `cd309e8`（r15 `70c28fb` + 25 个提交；线性、无合并提交）；验证分支 `verify/linux-7.3.8-tinycore-17.1` 由 `58a3685`（r15 报告）前进到合并提交 `4073f65`（本轮代码并入）再加本报告提交；本轮标签 `l2-r16`（本地，未推送）。
- 事实来源：卡证据目录 `fix/r16c*` 与 `fix/r16/c*`，集成门日志 `fix/i16/`，探针 `rp20/` 与 `rp19/`，编排者底稿 `fix/v08/`，以及第 8.8 节的证据文件。标注：**实测**＝编排者脚本量过；**推断**＝有旁证但未直接量；**UNKNOWN**＝没有可靠数据。
- 执行方式：子代理通道沿用 r14/r15 的故障状态（本轮未再尝试）；25 个提交（卡 1–25）由编排者按同一 TDD 红绿 + 提交门禁路径完成；集成、门禁、验收、探针与报告由编排者完成。
- 本轮探针输入与 RP19 相同（freestanding 清单 + `__OPTIMIZE__=1`，`stdlib=false`），没有修改探针清单；因此 RP19→RP20 是同一输入下的编译器对照。清单仍缺 Kbuild 的 `-fshort-wchar` 与 `-funsigned-char` 语义（见 2.4 第 1 条）。
> **L2 门禁（链接产出可引导镜像）未达成。** r16 最终头 `cd309e8` 调试二进制在 810 个 config-l3 C TU 上通过 **653** 个（r15 RP19 为 601）。RP19→RP20（同输入清单）：pass→pass 601、fail→PASS 52、pass→FAIL 0、fail→fail 157（其中 fewer 20 / same 132 / more 5，more 均为仍失败 TU 的下一层暴露，不是通过状态回退）。当前最宽墙：`E-CHECK-UNINIT-READ`（首错 43 / 含 62）、`E-PP-INCLUDE-NOT-FOUND`（41 / 41）、`E-C11-SYNTAX`（20 / 20）、`E-TYPE-ASSIGN`（6 / 12）、`E-TYPE-OPERATOR`（6 / 8）、`E-TYPE-UNKNOWN-FIELD`（5 / 14）、`E-C11-STATIC-INIT`（5 / 11）、`E-TYPE-BITFIELD`（4 / 10）。
> 最终头门禁全绿（全量测试 327 目标 / 2029 通过 / 0 失败 / 4 忽略；行覆盖 82.50%（134,558 / 163,104，576 秒单次规范命令）；clippy/release/fmt rc=0）；验收 98 片段矩阵 r15 98/98、r16 发布/调试 96/98（`y10`/`y13` 两个旧缺口现通过，clang 判定 rc=0）、18-TU 回归 17/17、807 片段矩阵 FIXED 7 / BROKE 0；逐提交红态复核 24 个有测试提交全部 RED-ASSERT（`cd309e8` 无测试文件，NO-TEST-FILES）；RP20 pass→fail 0。当前最宽剩余墙：`E-CHECK-UNINIT-READ`（首错 43 / 含 62）、`E-PP-INCLUDE-NOT-FOUND`（41 / 41）、`E-C11-SYNTAX`（20 / 20）、`E-TYPE-ASSIGN`（6 / 12）、`E-TYPE-OPERATOR`（6 / 8）、`E-TYPE-UNKNOWN-FIELD`（5 / 14）、`E-C11-STATIC-INIT`（5 / 11）、`E-TYPE-BITFIELD`（4 / 10）。L3、L4 未开始。

## 1. 环境基线表

| 项 | 值 | 来源 |
|---|---|---|
| 宿主 / Linux 环境 | 沿用 r14/r15 报告（Windows 10.0.26300 x64、WSL2 Ubuntu 26.04.1、ext4 1007 GB、VHD 在 F: 机械盘） | 沿用 r14/r15 报告 |
| 页缓存回收与 I/O | 沿用 `.wslconfig`（`autoMemoryReclaim=disabled`）；本轮集成链、验收、逐修复红态、EP6 与 RP20 全程串行；RP20 期间以 `fix/v08/CARGO-HALT` 阻止 cargo/rustc 并发 | 实测（脚本） |
| Rust / 本机 C | rustc 1.99.1（`RUSTUP_TOOLCHAIN=1.99.1`）；Ubuntu clang 21.1.8（经 `ccshim`） | 实测 |
| 构建环境变量 | 门禁/覆盖率 `CARGO_BUILD_JOBS=4`，构建 `6`；`CARGO_PROFILE_DEV_DEBUG=0`、`CARGO_PROFILE_TEST_DEBUG=0`、`CARGO_PROFILE_RELEASE_DEBUG=0`；`target-i04`（集成/门禁）、`target-cov16`（覆盖率）、`target-red`（红态复核，临时） | 实测 |
| 仓库 | 主检出 `F:\workSpace-self\UTinyCompiler`（`main` @ `9d0e22b`，未动）；ext4 克隆 `/home/admi/utiny-work/UTinyCompiler`；集成工作树 `wt/i03`；文档工作树 `wt/i04` | 实测 |
| 被测对象 | Linux 7.3.8（`orch-probe/kcopy`，Makefile `VERSION = 7 PATCHLEVEL = 3 SUBLEVEL = 8`）；config-l3；TinyCore 17.1 | 实测 / 沿用 |
| 内核构建口径 | `clang -std=gnu11 --target=x86_64-linux-gnu`，三个强制包含；探针清单沿用 r14/r15 的 `__OPTIMIZE__=1`；清单仍缺 Kbuild 的 `-fshort-wchar` 与 `-funsigned-char` 语义（2.4） | 实测 |
| 本轮二进制（最终头 `cd309e8`） | 调试 `fae2916db309c704`（54,232,272 字节，`bin/utiny-r16-dbg`，2026-12-21 00:20:27）；发布 `650bf2fed821fea9`（25,329,744 字节，`bin/utiny-r16`，2026-12-21 00:21:45） | 实测 |

## 2. 编排台账

### 2.1 集成轮次（r2–r14 沿用 r15 报告第 2.1 节，未重测）

| 轮次 | 头提交 | 发布二进制（字节 / sha16） | 全量测试（目标/通过/失败/忽略） | 行覆盖 |
|---|---|---|---|---|
| r13 | `f2a7420` | 25037744 / `7fa114fd8a74227b` | 282 / 1929 / 0 / 4 | 82.44%（132,283 / 160,454） |
| r14 | `62685c7` | 25180704 / `45df73f39eb02f47` | 300 / 1974 / 0 / 4 | 82.49%（133,548 / 161,893） |
| r15 | `70c28fb` | 25288648 / `a520fde69d5fc3b5` | 323 / 2009 / 0 / 4 | 82.50%（134,270 / 162,743） |
| r16 | `cd309e8` | 25,329,744 / `650bf2fed821fea9` | 327 / 2029 / 0 / 4 | 82.50%（134,558 / 163,104） |

### 2.2 本轮修复卡台账（2026-12-20 – 2026-12-21，25 个提交）

| 卡 | 集成提交 | 内容 | 红态 / 绿态（提交说明/复核） |
|---|---|---|---|
| 1 | `c8fa4c5` | 溢出内建 out-pointer 在降级操作数前写入槽位（修 5 个 E-IR-SHAPE TU） | `c_gnu_builtins_overflow` 红 6/1，绿 7/7 |
| 2 | `4bfae04` | 数组复合字面量目标跨分支时溢出到临时槽 | `c_ir_shape_stmt_expr_spill` 红 5/1，绿 6/6 |
| 3 | `d35e9e0` | aligned 数组成员经 `strip_aligned` 只退化一次 | `c_aligned_type_compat` 红 2/1，绿 3/3 |
| 4 | `d53a73c` | `types_compatible_p` 解析抽象函数指针类型 | `c_builtin_types_compatible_p` 红 9/1，绿 10/10 |
| 5 | `e65b111` | `typeof` 操作数解析括号内逗号表达式 | `c_typeof_compound_literal_arg` 红 3/1，绿 4/4 |
| 6 | `3ef02c3` | `sizeof`/`_Alignof` 解析完整抽象类型名 | `c_sizeof_type_name_abstract` 红 0/1，绿 1/1 |
| 7 | `bd09963` | `typeof` 操作数接受后缀 `++`/`--` | `c_typeof_builtin_call_args` 红 1/1，绿 2/2 |
| 8 | `552719d` | 函数类型参数调整（decay）为函数指针 | `c_declarator_fnptr_forms` 红 18/1，绿 19/19 |
| 9 | `03535a0` | `sizeof` 操作数推断 `_Generic` 表达式类型 | `c_sizeof_expr_static_type` 红 6/2，绿 8/8 |
| 10 | `c0c679a` | 语句表达式静态定型（供 `sizeof` 使用）；大范围方法改 `&mut self` | 首轮 `c_sizeof_expr_static_type` 红 6/2、绿 5/3（旧 fixture 冲突）；调整 fixture 后红 6/2、绿 8/8 |
| 11 | `b67e48f` | 函数指针强制转换经抽象类型名解析 | `c_declarator_fnptr_forms` 红 19/1，绿 20/20 |
| 12 | `7114942` | 局部数组长度探针折叠 `sizeof(expr)` | `c_aligned_type_compat` 红 3/1，绿 4/4 |
| 13 | `60bb222` | 普通标签直接位于 `case`/`default` 前 | `c_goto_init` 红 2/1，绿 3/3 |
| 14 | `b630dbc` | `typeof` 下标数组时剥离 `Aligned` 包装 | `c_aligned_type_compat` 红 4/1，绿 5/5 |
| 15 | `086e18e` | 常量上下文对一般 `sizeof` 表达式定型 | `c_sizeof_type_name_abstract` 红 1/1，绿 2/2 |
| 16 | `046fa45` | 提高 `typeof` 表达式嵌套深度上限（16→64） | `c_typeof_builtin_call_args` 红 2/1，绿 3/3 |
| 17 | `01132b4` | `typeof` 语句表达式中镜像 `__auto_type` 局部变量 | `c_typeof_stmt_expr` 红 6/1，绿 7/7 |
| 18 | `4913050` | 函数 typedef 多声明符列表登记全部函数声明 | `c_function_typedef_list` 红 0/1，绿 1/1 |
| 19 | `0442dc1` | 函数式宏的 `(` 在后续非空行时仍展开 | `c_macro_multiline_cond` 红 5/1，绿 6/6 |
| 20 | `b08bb23` | 局部变量允许遮蔽文件作用域全局变量 | `c_local_shadow_global` 红 0/1，绿 1/1 |
| 21 | `cae6136` | 函数指针 typedef 对象保持为全局变量 | `c_fnptr_typedef_global` 红 0/1，绿 1/1 |
| 22 | `5b207ca` | 不可达代码中分配的临时槽在 block0 声明 | `c_ir_shape_stmt_expr_spill` 红 6/1，绿 7/7 |
| 23 | `dce2fd2` | c11-emit 支持间接函数调用（非闭包） | `native_obj_global_defs` 红 15/1（rc=101），绿 16/16（rc=0） |
| 24 | `d412576` | 输入/仅 clobber 的 asm 输出空 output 区段（`:` 占位） | `c11_native_asm_macro_operands` 红 4/1，绿 5/5 |
| 25 | `cd309e8` | 删去 `process_file.rs` 4 个空行，满足 300 行棘轮（无行为变化） | 门禁 `c_macro_multiline_cond` 6/6 等通过；fmt/build/clippy rc=0 |

卡的每次提交都走编排者提交门禁（300 行棘轮、卫生、fmt、构建、定向测试、目标 clippy `-D warnings`）；证据在 `fix/r16c*`（红/绿日志）、`fix/r16/c*`（门禁日志）与 8.8 的汇总文件。

### 2.3 过程事件（如实）

1. **工人通道**：内置子代理通道沿用 r14/r15 的 `Model request failed` 故障状态（本轮未再尝试，原因 UNKNOWN）；25 个卡全部由编排者直接按 TDD 红绿与提交门禁完成。
2. **卡 10 首轮 fixture 冲突**：语句表达式静态定型后，旧测试 `sizeof_of_an_untyped_shape_is_an_error` 的 `h3_ng1` 语句表达式形状变成可定型，首轮绿态 3 个断言失败；把该夹具改为块作用域 `extern int g; x;`（真正不可静态定型）后重跑红-2/绿-2（红 6 通过/2 失败，绿 8/8），提交门禁通过。测试改动与原因在提交 `c0c679a` 与 `tests/c_sizeof_expr_static_type.rs` 中可复核。
3. **卡 23 CLI 测试路径**：间接调用测试通过 `utiny` 二进制执行，普通 `card-redgreen.sh` 用的目标目录二进制不是最新；改用 `r16-rg-cli.sh` 在红/绿两态各重建 `utiny-cli` 二进制并运行 `native_obj_global_defs`（红 rc=101，绿 rc=0）；实现中 `analysis.rs` 一度超过 300 行，把间接调用校验移入 `call.rs::scan_indirect_call` 后回到 296 行。
4. **卡 25 棘轮违规与首次链中止（如实）**：卡 19 的调用与 rustfmt 使 `crates/utiny-frontend-cpreproc/src/process_file.rs` 达到 304 行；首次启动的 r16 链在 `r16-a.sh` 卫生报告中打印了 `OVER 300: crates/utiny-frontend-cpreproc/src/process_file.rs (304)`，但该脚本未把 `over>0` 当作失败，链继续进入了全量测试；发现后立即以已验证 PID 终止该链（`fix/v08/r16final.out` 被重写），在 `cd309e8` 删除 4 个空行并修正 `r16-a.sh` 使其在超限时 `exit 5`，随后在 `cd309e8` 重新启动完整链。该事件没有产生任何发布/探针结果，最终数据均来自 `cd309e8` 的链。
5. **最终头集成链（`cd309e8`）**：卫生 Cargo diff 0、allow/ignore 0、冲突标记 0、超 300 行 0；debug 构建 4.17 秒 + fmt rc=0；全量测试单次调用 327 目标 / 2029 通过 / 0 失败 / 4 忽略（00:14:08 → 00:20:27，379 秒）；clippy `-D warnings` rc=0（27.53 秒）；release 构建 rc=0（47.57 秒，`bin/utiny-r16` sha16 `650bf2fed821fea9`、25,329,744 字节，00:21:45）；调试二进制 `bin/utiny-r16-dbg` sha16 `fae2916db309c704`、54,232,272 字节（00:20:27 刷新）；规范覆盖率单次命令 rc=0（576 秒，00:21:45 → 00:31:22，行 82.50%，函数 86.56%）。
6. **验收 `r16accept`**：00:31:22 → 00:41:42（约 10 分 20 秒）；98 片段期望返回码矩阵 `utiny-r15` 98/98，`utiny-r16` 发布与调试各 96/98（mismatch `y10=0(exp 1)`、`y13=0(exp 1)`，均为 r6-snips 中登记的旧缺口期望，r16 已接受且 clang 21.1.8 `-std=gnu11 -fsyntax-only` 对两者均 rc=0）；18-TU 回归集 `utiny-r15` 与 `utiny-r16` 都是 17/17，`kernel/user` 两个二进制都是 rc=1、201 错误、无 panic（首错仍为 `kernel/user.c:40 E-TYPE-UNION-INIT`）；807 行片段矩阵（`utiny-r15` → `utiny-r16`）保持通过 640、保持失败 160、**FIXED 7**（`js04`、`x1`、`x5`、`x6`、`y10`、`y13`、`y13b`）、**BROKE 0**、其它变化 0。
7. **逐修复红态复核（`70c28fb..cd309e8` 共 25 个提交）**：`verify-red.sh 70c28fb integrate/l2-fixes-r16` 输出 `checked=24 red-assert=24 red-compile=0 not-red=0 invalid=0`、`checkout errors recorded: 0`；24 个有测试文件提交在各自父提交上全部 RED-ASSERT，`cd309e8`（仅删 4 个空行）为 NO-TEST-FILES。
8. **自检与 R8**：`bash scripts/self-check.sh` 输出 `PASS: self-check`（rc=0）；最终头单次全量日志内逐项核对 R8 四道门与 `fixture_known_red_ratchet` 全绿（8.3）。
9. **RP20（最终头 `cd309e8`）**：RP20（最终头 `cd309e8`）：653 通过 / 157 失败 / 0 panic / 0 超时；pass→pass 601、fail→PASS 52、pass→FAIL 0、fail→fail 157（fewer 20 / same 132 / more 5）；结果文件 00:43:11 → 01:38:38（55 分 27 秒）；首错分布与墙见第 3、4 节。

### 2.4 对 r15 报告的勘误与输入说明

1. **探针清单的字符模型差异（沿用 r15，未修正）**：`rp10-*.json` 清单仍缺内核 Kbuild 的 `-fshort-wchar` 与 `-funsigned-char` 语义（`Makefile:607-608`）；清单中 `__SIZEOF_WCHAR_T__=4`、`__WCHAR_TYPE__=int`、`__WCHAR_MAX__=2147483647`，且无 `__CHAR_UNSIGNED__`；内核实际 `wchar_t` 为 16 位、普通 `char` 为无符号。本轮保持与 RP19 相同清单，以便 RP19→RP20 是同一输入的编译器对照；该差异对 RP20 通过数的影响 **UNKNOWN**。
2. **r15 报告结论沿用**：r15 的 `601/810` 与 `EP5 5/601` 是 r15 的结果；本轮不重解释 r15 数据，RP20/EP6 为本轮新测量。
3. **卡 25 是纯行数清理**：无行为变化，因此没有新增红/绿测试证据；`verify-red` 对它报告 `NO-TEST-FILES`（不计入 checked 计数），其余 24 个提交均需通过 RED-ASSERT 复核。

## 3. 分级进度表

| 级别 | 状态 | 依据 |
|---|---|---|
| L0 环境探测与基线复现 | 完成 | 第 1 节环境表 |
| L1 单 TU 压力探测 | 完成 | K 系列缺口清单与最小复现（沿用） |
| L2 整树接入 | **部分** | 前端/中端：config-l3 的 810 个 C TU，r16 通过 **653** 个（RP20，freestanding 清单 + `__OPTIMIZE__=1`，与 RP19 同输入；157 失败，0 panic，0 超时）；目标文件通道：**15 / 653**（EP6）；**链接产出可引导镜像：未达成** |
| L3 可启动内核 | 未开始 | 被 L2 门禁阻断 |
| L4 用户态与桌面 | 未开始 | 同上 |

L2 门禁未达成的阻断（RP20 实测；"首错"＝该 TU 的第一条非忽略错误，`rp20/res/*.json`；"含"＝从 `rp20/diag/*.out` 全量诊断（每 TU 上限 1024 条）统计出现该错误的 TU 数；`fix/v08/rp20-walls.txt` / `rp20-cluster.txt` / `rp20-movement.txt`）：

1. **`E-CHECK-UNINIT-READ`**：首错 **43** / 含 **62**。最大簇为 `include/linux/dmaengine.h:1125` `spinlock_flags`（首错 10 / 含 12，如 `drivers/tty/serial/8250/8250_core.o`、`8250_mid.o`）；其余为单 TU 形状（`fs/proc/array.c:599` `min_flt`、`block/bio.c:581` `p`、`fs/iomap/buffered-io.c:542`、`mm/vmstat.c:1562`、`lib/scatterlist.c:347`、`mm/vmscan.c:737`、`mm/swapfile.c:3851`、`mm/mprotect.c:387`、`kernel/exit.c:224`、`kernel/printk/nbcon.c:1532`、`mm/slub.c:5819` 等）；含错里还有 `filter.h:760` `ret`（4）与 `flow_offload.h:380` `last_hw_stats`（4）。
2. **`E-PP-INCLUDE-NOT-FOUND`**：首错 **41** / 含 **41**。host 桶 41 个失败 TU 中 39 个 `E-PP` + 2 个 `E-UNSUPPORTED-FEATURE`；vdso 2 个 `E-PP`（如 `arch/x86/entry/vdso/vdso64/vclock_gettime.o`）。host 形状如 `tools/include/linux/types.h:5:1`、`arch/x86/tools/relocs.h:5:1`、`scripts/kconfig/conf.c:6:1`、`scripts/sorttable.c:23:1`：探针清单 `stdlib=false` 且未给宿主 libc 头文件路径，沿用 r15 未修。
3. **`E-C11-SYNTAX`**：首错 **20** / 含 **20**。`include/uapi/linux/hdreg.h:58` 等 named bit-field union 占 2 首错（`block/ioctl.o`、`drivers/block/virtio_blk.o`）；其余 18 个为单 TU 形状：`arch/x86/kernel/cpu/cacheinfo.c:190`、`kernel/time/clocksource.c:369`（unknown member in typeof）、`kernel/events/core.c:10551`、`arch/x86/events/intel/core.c:8604`、`arch/x86/lib/csum-partial_64.c:82`、`lib/vdso/datastore.c:85`、`kernel/sched/deadline.c:2652`、`arch/x86/events/intel/ds.c:342`、`include/linux/eventpoll.h:97`、`arch/x86/events/amd/ibs.c:1101`、`fs/ioctl.c:533`、`drivers/tty/vt/keyboard.c:2113`、`arch/x86/mm/pat/memtype.c:372`、`fs/namei.c:2629`、`mm/percpu.c:2488`（sizeof 未知）、`fs/readdir.c:207`、`fs/select.c:789`、`drivers/virtio/virtio_ring.c:281`。旧 `typeof`/`sizeof` 大簇已随 r16 提交清零。
4. **`E-TYPE-UNKNOWN-FIELD` / `E-C11-STATIC-INIT` / `E-TYPE-BITFIELD`**：`E-TYPE-UNKNOWN-FIELD` 首错 5 / 含 14，最大簇 `include/linux/filter.h:747` `struct bpf_prog has no field insnsi`（首错 2 / 含 4），其余为下一层（`mm`、`fs`、`kernel` 单 TU）；`E-C11-STATIC-INIT` 首错 5 / 含 11（`arch/x86/kernel/alternative.c:2201` `int3_exception_nb`、`fs/kernfs/file.c` `kernfs_notify_work`、`drivers/char/random.c` `next_reseed`、`kernel/reboot.c` `cad_work`、`lib/vsprintf.c` `fill_ptr_key_nb`——静态局部量非常量初始化式）；`E-TYPE-BITFIELD` 首错 4 / 含 10（`hdreg.h` named bit-field union 等）。
5. **其余中等墙**：`E-TYPE-ASSIGN` 首错 6 / 含 12（`arch/x86/boot/pm.c:69`、`arch/x86/pci/irq.c:966` 等，分散形状）；`E-TYPE-OPERATOR` 6 / 8（多为 ternary 分支不兼容）；`E-CHECK-MISSING-RETURN` 4 / 4（`fs/kernfs/mount.o`、`fs/open.o`、`drivers/tty/tty_ldsem.o`、`mm/vmalloc.o`）；`E-CHECK-NULL-DEREF` 3 / 4（`fs/super.o:851`、`mm/gup.c:1393`、`mm/page_alloc.c:3415`）；`E-C11-LVALUE` 首错 3 / 含 15（`arch/x86/events/zhaoxin/core.c:541` 与 `arch/x86/events/intel/p6.c:255` 的 `&__quirk`、`arch/x86/kernel/apic/hw_nmi.c:56` 的 `&nmi_cpu_backtrace`：不可寻址局部取地址）；`E-C11-DECLARATION` 首错 2 / 含 13（`kernel/sched/fair.c` `__builtin_strcmp` 未声明 1、`init/init_task.c:24` `unknown local init_task` 1；含错还有 `kernel/events/core.c` `rec`/`__F`/`__Fp`、`drivers/hid/hid-core.c` `dispatch_type`、`lib/vdso/datastore.c` `addr`、`fs/file_table.c` `__auto_type uevent`、`drivers/tty/vt/keyboard.c` `kbs` 等）；`E-TYPE-ARRAY-LENGTH` 2、`E-TYPE-STRUCT-INIT` 2、`E-LOCAL-SLOT-LIMIT` 2、`E-IR-TYPE` 2、`E-UNSUPPORTED-FEATURE` 2（host 2），以及单 TU 首错 `E-IR-CAST`、`E-TYPE-INDEX`、`E-IR-ENTRY`、`E-TYPE-UNION-INIT`、`E-TYPE-QUALIFIER-DISCARD` 各 1；`E-TYPE-INCOMPLETE`、`E-IR-SHAPE`、`E-IR-LOCAL`、`E-C11-UNDEFINED-FUNCTION` 首错清零。只含 asm goto/变参错误的 TU 为 **0**。

RP19→RP20 逐 TU 迁移（`rp20-movement.txt`）：601 个 RP19 通过 TU 全部保持通过（pass→pass 601），pass→fail **0**；52 个 RP19 失败 TU 新通过（fail→PASS 52）；其余 157 个仍失败，其中含错数减少 20、不变 132、变多 5（`arch/x86/kernel/cpu/bugs.o`、`fs/select.o`、`kernel/events/core.o`、`kernel/extable.o`、`lib/vsprintf.o`；均为仍失败 TU，清除前置语法墙后显露下一层错误，例如 `bugs.o` 由 `filter.h:1846 E-C11-SYNTAX` 前移到 `filter.h:747 E-TYPE-UNKNOWN-FIELD`/uninit，不是通过状态回退）。新通过的 52 个 TU 主要在 boot/image 桶（含原有 5 个 E-IR-SHAPE 中全部 5 个、`E-IR-LOCAL` 2 个、旧 `typeof`/`sizeof`/`__UNIQUE_ID`/`fs_param_is_*`/`wait_event` 等簇；完整清单见 `rp20-facts.txt` / `rp20-movement.txt`）。

## 4. 缺口清单

### 4.1 r15 报告的缺口/墙在 r16 的状态

| 条目 | RP19 含 | RP20 含 | RP20 首错 | 状态 |
|---|---|---|---|---|
| `E-C11-SYNTAX` | 68 | 20 | 20 | 大幅下降（`typeof`/`sizeof`/`_Generic`/函数指针/宏跨行等旧簇清零）；余 `hdreg.h` named bit-field 2 + 18 单 TU |
| `E-CHECK-UNINIT-READ` | 62 | 62 | 43 | 含不变；首错 34→43 因语法墙清除后显露；`dmaengine.h:1125` 10 首错 / 12 含仍最大 |
| `E-PP-INCLUDE-NOT-FOUND` | 41 | 41 | 41 | 未变；host 39 `E-PP` + 2 `E-UNSUPPORTED-FEATURE`，vdso 2 `E-PP` |
| `E-C11-DECLARATION` | 34 | 13 | 2 | 下降（`unknown local _res` 8→0、`__UNIQUE_ID` 清零）；余 `fair.c __builtin_strcmp`、`init_task` 等 |
| `E-IR-TYPE` | 2 | 2 | 2 | 未变 |
| `E-TYPE-ASSIGN` | 19 | 12 | 6 | 下降；首错仍 6（分散形状） |
| `E-TYPE-QUALIFIER-DISCARD` | 1 | 1 | 1 | 未变 |
| `E-TYPE-INCOMPLETE` | 6 | 1 | 0 | 基本清零（sizeof 不完整类型簇随 r16 清零） |
| `E-LOCAL-SLOT-LIMIT` | 3 | 3 | 2 | 未变 |
| `E-CHECK-ARRAY-BOUNDS` | 1 | 1 | 1 | 未变 |
| `E-TYPE-BITFIELD` | 10 | 10 | 4 | 未变（`hdreg.h` named bit-field union 等） |
| `E-TYPE-OPERATOR` | 11 | 8 | 6 | 略降；多为 ternary 分支不兼容 |
| `E-C11-LVALUE` | 15 | 15 | 3 | 含不变；首错 3（不可寻址局部取地址 `__quirk`/`nmi_cpu_backtrace`） |
| `E-CHECK-MISSING-RETURN` | 4 | 4 | 4 | 未变 |
| `E-CHECK-NULL-DEREF` | 4 | 4 | 3 | 未变（3 首错单 TU 形状） |
| `E-IR-SHAPE` | 5 | 0 | 0 | 清零（卡 1/2/22） |
| `E-TYPE-UNKNOWN-FIELD` | 11 | 14 | 5 | 含 11→14（下一层显露）；首错 3→5，`filter.h:747` `bpf_prog` `.insnsi` 2 首错/4 含 |
| `E-C11-STATIC-INIT` | 10 | 11 | 5 | 首错 3→5（静态局部量非常量初始化式 5 个） |
| `E-TYPE-ARRAY-LENGTH` | 3 | 3 | 2 | 未变 |
| `E-TYPE-STRUCT-INIT` | 2 | 2 | 2 | 未变 |
| `E-UNSUPPORTED-FEATURE` | 2 | 2 | 2 | 未变（host 2） |
| `E-IR-CAST` / `E-IR-ENTRY` / `E-TYPE-UNION-INIT` | 1 / 1 / 1 | 1 / 1 / 1 | 1 / 1 / 1 | 各 1 首错 |
| `E-TYPE-INDEX` | 3 | 1 | 1 | 下降 |
| `E-IR-LOCAL` | 2 | 0 | 0 | 清零（卡 22） |
| `E-C11-UNDEFINED-FUNCTION` | 1 | 0 | 0 | 清零 |
| `E-C11-STATIC-ASSERT` / `E-TYPE-FLEX-ARRAY` / `E-TYPE-STRUCT-FIELD` | 0 / 0 / 0 | 1 / 1 / 1 | 见 `rp20-walls.txt` | 新显露的下一层含错（各 1 个 TU，不是 pass 回退） |
| `unknown local _res` | 8 | 0 | — | 清零（卡 4/8/18 等） |
| `dmaengine.h:1125` | 12 | 12 | — | 未变（`spinlock_flags` 跨调用条件关联） |
| `hdreg.h:38` (named bitfield union) | 2 | 2 | — | 未修 |
| `kernel/user.c:40` | 1 | 1 | — | 未修（嵌套匿名联合体初始化） |

### 4.2 本轮量出的墙（RP20 全量诊断；"首错/含"为 TU 数）

| ID | 位置 | 错误 | 首错 / 含 | 备注 |
|---|---|---|---|---|
| Q1 | `dmaengine.h:1125` 等 | `E-CHECK-UNINIT-READ` | 43 / 62 | `spinlock_flags` 10/12；其余 33 首错为单 TU 形状；含错 `filter.h:760` `ret` 4、`flow_offload.h:380` `last_hw_stats` 4 |
| Q2 | host/vdso | `E-PP-INCLUDE-NOT-FOUND` | 41 / 41 | host 39 E-PP + 2 E-UNSUPPORTED-FEATURE，vdso 2 E-PP；manifest `stdlib=false` 未给宿主 libc 头文件路径 |
| Q3 | `hdreg.h:58` 等 | `E-C11-SYNTAX` | 20 / 20 | `hdreg.h` named bit-field union 2；其余 18 个单 TU 形状（`cacheinfo.c:190`、`clocksource.c:369`、`events/core.c:10551`、`events/intel/core.c:8604`、`csum-partial_64.c:82`、`datastore.c:85`、`deadline.c:2652`、`ds.c:342`、`eventpoll.h:97`、`ibs.c:1101`、`ioctl.c:533`、`keyboard.c:2113`、`memtype.c:372`、`namei.c:2629`、`percpu.c:2488`、`readdir.c:207`、`select.c:789`、`virtio_ring.c:281`） |
| Q4 | `filter.h:747` 等 | `E-TYPE-UNKNOWN-FIELD` | 5 / 14 | `bpf_prog` 无成员 `insnsi` 2/4；余为下一层单 TU |
| Q5 | `arch/x86/kernel/alternative.c:2201` 等 | `E-C11-STATIC-INIT` | 5 / 11 | 静态局部量非常量初始化式 5 个（`int3_exception_nb`、`kernfs_notify_work`、`next_reseed`、`cad_work`、`fill_ptr_key_nb`） |
| Q6 | `hdreg.h:38` 等 | `E-TYPE-BITFIELD` | 4 / 10 | named bit-field as direct union member 等 |
| Q7 | 分散 | `E-TYPE-ASSIGN` | 6 / 12 | `arch/x86/boot/pm.c:69`、`arch/x86/pci/irq.c:966` 等 |
| Q8 | ternary 分支 | `E-TYPE-OPERATOR` | 6 / 8 | 多为分支类型不兼容 |
| Q9 | `kernfs/mount.c:291`、`open.c:196`、`tty_ldsem.c:117`、`vmalloc.c:178` | `E-CHECK-MISSING-RETURN` | 4 / 4 | 未变 |
| Q10 | `super.c:851`、`gup.c:1393`、`page_alloc.c:3415` | `E-CHECK-NULL-DEREF` | 3 / 4 | 未变 |
| Q11 | `zhaoxin/core.c:541`、`intel/p6.c:255`、`hw_nmi.c:56` | `E-C11-LVALUE` | 3 / 15 | `&__quirk` / `&nmi_cpu_backtrace` 不可寻址局部取地址；含错 15 |
| Q12 | `kernel/sched/fair.c:544`、`init/init_task.c:24` 等 | `E-C11-DECLARATION` | 2 / 13 | `__builtin_strcmp` 未声明；`unknown local init_task`；含错 `rec`/`__F`/`__Fp`、`dispatch_type`、`addr`、`__auto_type uevent`、`kbs` 等 |
| Q13 | 小簇 | `E-TYPE-ARRAY-LENGTH` 2/3、`E-TYPE-STRUCT-INIT` 2/2、`E-LOCAL-SLOT-LIMIT` 2/3、`E-IR-TYPE` 2/2、`E-UNSUPPORTED-FEATURE` 2/2；单 TU `E-IR-CAST`、`E-TYPE-INDEX`、`E-IR-ENTRY`、`E-TYPE-UNION-INIT`、`E-TYPE-QUALIFIER-DISCARD` 各 1 | — | 见 `rp20-walls.txt` / `rp20-cluster.txt` |

RP20 首错聚类（image+boot，`rp20-cluster.txt`）：`E-CHECK-UNINIT-READ dmaengine.h:1125` 10、`E-C11-SYNTAX hdreg.h:58` 2、`E-TYPE-UNKNOWN-FIELD filter.h:747` 2；其余均为单 TU 簇（`fair.c:544`、`init_task.c:24`、`core.c:541`/`hw_nmi.c:56`/`p6.c:255`、5 个 static-init、18 个 syntax、3 个 null-deref、4 个 missing-return 等）。逐 TU 迁移与首错去向见 `rp20-movement.txt`。

### 4.3 本轮引入并已修的回归/缺陷

1. **无 pass→FAIL**：RP20 对 RP19 的 601 个通过 TU 全部保持通过（pass→pass 601，pass→fail 0）。
2. **fail→fail 中 more=5（不是通过状态回退）**：`arch/x86/kernel/cpu/bugs.o`（旧首错 `filter.h:1846 E-C11-SYNTAX` → 新首错 `filter.h:747 E-TYPE-UNKNOWN-FIELD`/uninit `ret`/`last_hw_stats`）、`fs/select.o`（`select.c:789 expected symbol ;`，仍失败且含错增加）、`kernel/events/core.o`（`core.c:10551 expected symbol )` + `rec` 未声明）、`kernel/extable.o`、`lib/vsprintf.o`（static local 初始化式）；均为仍失败 TU 在清除前置墙后显露下一层错误。逐 TU 明细见 `rp20-movement.txt`。
3. **新显露的含错码**：`E-C11-STATIC-ASSERT` 0→1、`E-TYPE-FLEX-ARRAY` 0→1、`E-TYPE-STRUCT-FIELD` 0→1，均为仍失败 TU 的下一层含错（不是新增 pass 失败）。
4. **r15 回归修复保留**：r15 的卡 22/23 修复在 r16 最终头通过全量与 RP20 复核，pass→fail 0。

### 4.4 验收矩阵（最终头 `cd309e8`）

- 807 行片段矩阵（`utiny-r15` 发布 → `utiny-r16` 发布）：保持通过 640、保持失败 160、**FIXED 7**（`js04` 全局 `__builtin_strlen` 数组长度、`x1`/`x5`/`x6`、`y10` 全局常量数组 `sizeof(s[0])` 静态断言、`y13` 局部数组遮蔽同名全局数组、`y13b`）、**BROKE 0**、其它变化 0。
- 98 片段期望返回码矩阵：`utiny-r15` 对照 98/98、`utiny-r16` 发布 96/98、`utiny-r16-dbg` 96/98；两处 mismatch 为 `y10=0(exp 1)` 与 `y13=0(exp 1)`，都是 r6-snips 注释登记的旧缺口基线（现已通过）；clang 21.1.8 `-std=gnu11 -fsyntax-only snip/y10.c` 与 `snip/y13.c` 均为 rc=0，因此不是回归。
- 18-TU 回归集：`utiny-r15` 与 `utiny-r16` 都是 17/17；`kernel/user` 两个二进制都是 rc=1、201 错误、无 panic，首错同为 `kernel/user.c:40 E-TYPE-UNION-INIT`。
- r16 上仍红的 clang 干净片段 6 个（与 r15 相同，`fix/v08/w9-redlist-r16.txt`）：`w9t_01`、`w9s_07`、`w9s_08`、`w9s_21`、`w9m_11`、`w9_39`。

### 4.5 其他缺口与已知问题

1. **RP20 剩余墙（157 个失败 TU）**：`E-CHECK-UNINIT-READ`（首错 43 / 含 62，`dmaengine.h:1125` `spinlock_flags` 10/12 为主，其余 33 个单 TU 形状）；`E-PP-INCLUDE-NOT-FOUND`（41，host 39 + 2 host `E-UNSUPPORTED-FEATURE`，vdso 2；探针清单 `stdlib=false` 未给宿主 libc 头文件路径）；`E-C11-SYNTAX`（20，`hdreg.h` named bit-field union 2 + 18 个单 TU 形状）；`E-TYPE-UNKNOWN-FIELD`（首错 5 / 含 14，`filter.h:747` `bpf_prog` `.insnsi`）、`E-C11-STATIC-INIT`（5/11，静态局部量非常量初始化式）、`E-TYPE-BITFIELD`（4/10，named bit-field union 等）、`E-TYPE-ASSIGN`（6/12）、`E-TYPE-OPERATOR`（6/8）、`E-CHECK-MISSING-RETURN`（4/4）、`E-CHECK-NULL-DEREF`（3/4）、`E-C11-LVALUE`（3/15，不可寻址局部取地址）、`E-C11-DECLARATION`（2/13，`__builtin_strcmp`、`unknown local init_task` 等）；其余单 TU 小簇见 4.2/`rp20-walls.txt`。
2. **探针清单字符模型差异**：见 2.4 第 1 条；`rp10-*.json` 缺 `-fshort-wchar`/`-funsigned-char` 语义，修正后的通过数 UNKNOWN；本轮保持与 RP19 同输入。
3. **host 工具与 vdso 的 `E-PP-INCLUDE-NOT-FOUND`（41 失败）**：host 41 个失败 TU 中 39 个缺 libc 头文件（如 `tools/include/linux/types.h:5`、`arch/x86/tools/relocs.h:5`、`scripts/kconfig/conf.c:6`、`scripts/sorttable.c:23`），2 个为 `E-UNSUPPORTED-FEATURE`；vdso 2 个缺 include 路径（`arch/x86/entry/vdso/common/vclock_gettime.c:16`）。沿用 r15 未修，清单是否应改为宿主 `stdlib=true`/补系统 include 路径属于输入口径问题，影响 UNKNOWN。
4. **EP6 代码通道墙**：653 个通过 check 的 TU 中 15 个产出 `.o`；638 个失败：`E-LIR-UNSUPPORTED-TYPE` 602（聚合返回值 457、位域结构体字段 145）、`E-NATIVE-TOOLCHAIN-FAILED` 26、`E-IR-LOCAL` 9、`E-NATIVE-UNSUPPORTED-INST` 1。本轮卡 23/24 已消除间接调用与仅输入 asm 的两类墙；聚合返回值/位域字段尚未实现，详见 8.9。
5. **用户裁决未实现项**（沿用 r13/r14/r15）：asm goto 的 LIR/c11-emit 渲染、`--emit obj` 无入口规格条目、16 位 realmode 目标、宿主工具 libc 头文件路径、寄存器钉扎不被任何 codegen 遵守。`.S` 预处理管线已由用户批准立项，本轮未扩展实现（沿用）。
6. **已知差异**（沿用 r12–r15，本轮未重测）：`(struct point){1,2}.y` 语法错误；数组成员初始化花括号省略；数组/指针混合运算若干形状；数组到 `_Bool`/整数隐式转换；`typeof((T){...})` 数组长度补全；`typeof` 二元合成混合类型一律给 `int`；flexible array 成员指定初始化（`struct pid`/`mm_struct`/`dev_pagemap`）。
7. **偶发竞态**（沿用 r12）：`cache_compiler_identity` / `native_testkit::utiny_bin` 并发构建 `utiny` 的 `ETXTBSY`；本轮未复现。
8. **验证脚本口径**：`r6-snips.sh` 的 98 片段期望表保留旧缺口期望（`y10`/`y13` 期望 1），r16 将两片段修正为 clang 一致（rc=0），故报告 96/98 而全量矩阵 FIXED 7/BROKE 0；两者均经 clang 21.1.8 复核。

## 5. 修复提交列表

`70c28fb..integrate/l2-fixes-r16` 共 **25** 个提交（58 个文件、+1188 / −190 行；清单见证据 `kernel-l2-r16-commits.txt`）；`Cargo.toml` / `Cargo.lock` 相对 r15 无变化（diff 0 行），无新增第三方依赖。逐提交红态复核见 8.5：24 个有测试提交全部 RED-ASSERT；`cd309e8` 无行为测试，为 NO-TEST-FILES（不计入 checked）。

| 提交 | 内容 | 测试目标（红态失败/总数） |
|---|---|---|
| `c8fa4c5` | 卡 1：溢出内建 out-pointer 先存槽 | `c_gnu_builtins_overflow` |
| `4bfae04` | 卡 2：数组复合字面量跨分支溢出 | `c_ir_shape_stmt_expr_spill` |
| `d35e9e0` | 卡 3：aligned 数组成员单次 strip | `c_aligned_type_compat` |
| `d53a73c` | 卡 4：types_compatible_p 抽象函数指针 | `c_builtin_types_compatible_p` |
| `e65b111` | 卡 5：typeof 括号逗号表达式 | `c_typeof_compound_literal_arg` |
| `3ef02c3` | 卡 6：sizeof/_Alignof 抽象类型名 | `c_sizeof_type_name_abstract` |
| `bd09963` | 卡 7：typeof 后缀 ++/-- | `c_typeof_builtin_call_args` |
| `552719d` | 卡 8：函数类型参数 decay | `c_declarator_fnptr_forms` |
| `03535a0` | 卡 9：sizeof 推断 _Generic 类型 | `c_sizeof_expr_static_type` |
| `c0c679a` | 卡 10：语句表达式静态定型 | `c_sizeof_expr_static_type` |
| `b67e48f` | 卡 11：函数指针 cast 抽象类型名 | `c_declarator_fnptr_forms` |
| `7114942` | 卡 12：局部数组长度 sizeof 折叠 | `c_aligned_type_compat` |
| `60bb222` | 卡 13：标签直接位于 case/default 前 | `c_goto_init` |
| `b630dbc` | 卡 14：typeof 下标 Aligned 数组 | `c_aligned_type_compat` |
| `086e18e` | 卡 15：常量上下文一般 sizeof 表达式 | `c_sizeof_type_name_abstract` |
| `046fa45` | 卡 16：typeof 嵌套深度上限 64 | `c_typeof_builtin_call_args` |
| `01132b4` | 卡 17：typeof 语句表达式 __auto_type 镜像 | `c_typeof_stmt_expr` |
| `4913050` | 卡 18：函数 typedef 多声明符 | `c_function_typedef_list` |
| `0442dc1` | 卡 19：函数式宏 `(` 跨行展开 | `c_macro_multiline_cond` |
| `b08bb23` | 卡 20：局部变量遮蔽全局 | `c_local_shadow_global` |
| `cae6136` | 卡 21：函数指针 typedef 全局对象 | `c_fnptr_typedef_global` |
| `5b207ca` | 卡 22：不可达代码临时槽声明 | `c_ir_shape_stmt_expr_spill` |
| `dce2fd2` | 卡 23：c11-emit 间接调用 | `native_obj_global_defs` |
| `d412576` | 卡 24：仅输入/仅 clobber asm 空 output 冒号 | `c11_native_asm_macro_operands` |
| `cd309e8` | 卡 25：process_file 空行（300 行棘轮） | 无行为测试（门禁定向测试通过） |

## 6. 性能与体积对照表

| 轮次 | 发布二进制（字节） | 全量测试 | 行覆盖 |
|---|---|---|---|
| r12 | 24880248 | 280 / 1905 / 0 / 4 | 82.42% |
| r13 | 25037744 | 282 / 1929 / 0 / 4 | 82.44% |
| r14 | 25180704 | 300 / 1974 / 0 / 4 | 82.49% |
| r15 | 25288648 | 323 / 2009 / 0 / 4 | 82.50%（134,270 / 162,743） |
| r16 | 25,329,744 | 327 / 2029 / 0 / 4 | 82.50%（134,558 / 163,104） |

| 性能项 | 数值 | 来源 |
|---|---|---|
| r16 构建 + fmt（最终头） | 约 23 秒（00:13:45 → 00:14:08：卫生检查、debug 构建 4.17 秒、fmt rc=0） | 实测 |
| r16 全量测试（单次调用） | 379 秒（00:14:08 → 00:20:27，327 个目标） | 实测 |
| r16 clippy（全部目标）+ 发布构建 | 77 秒（00:20:28 → 00:21:45；clippy 27.53 秒、release 47.57 秒） | 实测 |
| r16 覆盖率（单次命令，清空 `target-cov16`） | 576 秒（00:21:45 → 00:31:22；插桩下 327 / 2029 / 0 / 4，`could-not-compile=0`，行 82.50%，函数 86.56%，1105 profraw） | 实测 |
| 验收（98 片段 × 3 个二进制、18-TU 回归集、807 片段矩阵） | 约 10 分 20 秒（00:31:22 → 00:41:42） | 实测 |
| self-check/R8、逐修复红态复核（24 个有测试提交）、redlist | 约 1 分 26 秒（00:41:42 → 00:43:08） | 实测 |
| RP20 整轮墙钟（最终头 debug `fae2916db309c704`，6 个 worker） | 55 分 27 秒（结果文件首末 00:43:11 → 01:38:38；驱动 00:43:09 → 01:39:03） | 实测 |
| RP20 单 TU 耗时（debug，810 个 TU） | 中位数 25.30 秒，p90 41.20 秒，p99 56.30 秒，最大 63.9 秒（`kernel/fork.o`）；合计 19,673 秒（平均 24.29 秒）；慢 TU 前 8：`kernel/fork.o` 63.9、`init/do_mounts.o` 63.6、`kernel/events/core.o` 62.5、`kernel/sched/core.o` 61.3、`lib/vsprintf.o` 61.0、`fs/select.o` 61.0、`init/main.o` 59.4、`kernel/sched/build_utility.o` 58.5 | 实测 |
| EP6 目标文件通道探针（653 个通过 check 的 TU，4 并发） | 16 分 47 秒（01:39:03 → 01:55:50，4 并发；`fix/v08/emit16.out` / `r16-emit.jsonl`） | 实测 |
| 首次链中止（卡 25 棘轮发现前） | 约 00:09 启动，00:10 卫生检查报 `process_file.rs` 304 行后终止；无发布/探针数据 | 实测（过程事件） |

## 7. 结论

验证到 L2（部分）。

- r16（`cd309e8`）门禁实测：全量测试 327 目标 / 2029 通过 / 0 失败 / 4 忽略；行覆盖 82.50%（134,558 / 163,104，门槛 80%），函数覆盖 86.56%（6,623 / 7,651）；clippy `-D warnings` 与发布构建 rc=0；`cargo fmt --all -- --check` rc=0；`self-check` PASS；R8 四道门通过（8.3）。
- 前端/中端整树探针（RP20，freestanding 清单 + `__OPTIMIZE__=1`，与 RP19 同输入，810 个 config-l3 C TU，最终调试二进制 `fae2916db309c704`）：通过 **653**、失败 **157**、0 panic、0 超时；对比 RP19（601 通过）：pass→pass 601、fail→PASS **52**、pass→FAIL **0**、fail→fail 157（fewer 20 / same 132 / more 5，more 均为仍失败 TU 的下一层暴露）。r15 最宽墙变化：`E-C11-SYNTAX` 68→20、`E-IR-SHAPE` 5→0、`E-IR-LOCAL` 2→0、`E-C11-DECLARATION` 34→13（首错 12→2）、`E-TYPE-INCOMPLETE` 6→1、`E-TYPE-ASSIGN` 19→12、`E-TYPE-OPERATOR` 11→8；`E-CHECK-UNINIT-READ` 62→62（首错 34→43 因前置语法墙清除显露）、`E-PP-INCLUDE-NOT-FOUND` 41→41、`E-TYPE-BITFIELD` 10→10、`E-C11-LVALUE` 15→15、`E-TYPE-UNKNOWN-FIELD` 11→14（下一层显露）、`E-C11-STATIC-INIT` 10→11。当前最宽墙：`E-CHECK-UNINIT-READ`（43/62）、`E-PP-INCLUDE-NOT-FOUND`（41/41）、`E-C11-SYNTAX`（20/20）、`E-TYPE-UNKNOWN-FIELD`（5/14）、`E-C11-STATIC-INIT`（5/11）、`E-TYPE-ASSIGN`（6/12）、`E-TYPE-OPERATOR`（6/8）、`E-TYPE-BITFIELD`（4/10）。
- 本轮 25 个提交（卡 1–25）由编排者按 TDD 红绿与提交门禁完成；过程如实记录卡 10 首轮 fixture 冲突后调整重跑、卡 25 棘轮超限导致首次链中止并以 `cd309e8` 清理后重跑全链；最终头重跑全链、验收、红态复核、RP20 与 EP6，pass→FAIL 0。
- 验收：98 片段期望返回码矩阵 r15 98/98、r16 发布/调试 96/98（仅 `y10`/`y13` 两个旧缺口期望，两者 clang 21.1.8 rc=0，全量矩阵亦列为 FIXED）；18-TU 回归集 r15/r16 均 17/17；807 片段矩阵 FIXED 7（`js04`、`x1`、`x5`、`x6`、`y10`、`y13`、`y13b`）/ BROKE 0 / 其它变化 0。
- 逐修复红态：verify-red 检查 24 个有测试提交全部 RED-ASSERT，`cd309e8` 无测试文件（NO-TEST-FILES）。
- 目标文件通道（EP6）：653 个通过 check 的 TU 中 **15** 个产出 `.o`（新增 10 个 boot 对象；r15 为 5/601）；638 个失败，主要卡在聚合返回值 457、位域结构体字段 145、下游 clang 拒绝 26、`E-IR-LOCAL` 9、模块外 extern thunk 1。
- **L2 门禁（链接产出可引导镜像）未达成**：RP20 仍有 157 个失败 TU（最宽为 `E-CHECK-UNINIT-READ` 43/62、`E-PP-INCLUDE-NOT-FOUND` 41/41、`E-C11-SYNTAX` 20/20），EP6 仅 15/653 产出对象。L3 可启动内核、L4 用户态与桌面未开始。

## 8. 验证报告

**8.1 r16 集成验收（编排者实测，最终头 `cd309e8`，2026-12-21）**

- 集成：`integrate/l2-fixes-r16` @ `cd309e8`（工作树 `wt/i03`；r15 `70c28fb` + 25 个提交，线性无合并）；卫生：Cargo diff 0 行、新增 allow/ignore 0、冲突标记 0、改动 crate 文件超 300 行 0（`fix/v08/r16final.out`）；`cargo fmt --all -- --check` rc=0。
- 全量测试单次调用（`--no-fail-fast`，`fix/i16/fulltest.log`，00:14:08 → 00:20:27，379 秒）：327 个目标，2029 通过，0 失败，4 忽略。
- clippy（全部目标，`-D warnings`）rc=0（27.53 秒）；发布构建 rc=0（47.57 秒），`bin/utiny-r16` sha16 `650bf2fed821fea9`、25,329,744 字节（00:21:45）；调试二进制 `bin/utiny-r16-dbg` sha16 `fae2916db309c704`、54,232,272 字节（00:20:27 刷新）。
- 验收 `r16accept`（00:31:22 → 00:41:42，约 10 分 20 秒）：98 片段期望返回码矩阵 `utiny-r15` 98/98、`utiny-r16` 发布 96/98、`utiny-r16-dbg` 96/98；两处 mismatch 为 `y10=0(exp 1)`、`y13=0(exp 1)`（旧缺口期望，现通过；clang 21.1.8 `-std=gnu11 -fsyntax-only` 对 `snip/y10.c` 与 `snip/y13.c` 均 rc=0）；18-TU 回归集 r15 与 r16 都是 17/17；`kernel/user` 两个二进制都是 rc=1、201 错误、无 panic；807 片段矩阵 FIXED 7（`js04`、`x1`、`x5`、`x6`、`y10`、`y13`、`y13b`）/ BROKE 0 / 其它变化 0（保持通过 640、保持失败 160）。
- r16 上仍红的 clang 干净片段 6 个（`fix/v08/w9-redlist-r16.txt`）：`w9t_01`、`w9s_07`、`w9s_08`、`w9s_21`、`w9m_11`、`w9_39`。
- 日志：门禁链 `fix/v08/r16final.out`；验收 `fix/v08/r16accept.out`；验收摘要 `fix/v08/accept-r16-summary.txt`；探针见 8.2；覆盖率日志 `fix/i16/coverage-canonical.log`。

**8.2 内核探针 RP20（最终头 debug `fae2916db309c704`，810 个 TU，`stdlib=false` + `__OPTIMIZE__=1`）**

- 结果：**653 通过 / 157 失败 / 0 panic / 0 超时**（`rp20/res/*.json` 810/810）；通过按桶 boot 29、image 618、vdso 4、host 2；失败按桶 image 112、host 41、boot 2、vdso 2（`rp20-cluster.txt`）。
- 对比 RP19（r15，同输入清单）：pass→pass 601、fail→PASS **52**、pass→FAIL **0**、fail→fail 157；fail→fail 中 other 错误减少 20、不变 132、变多 5（仍失败 TU 的下一层暴露，见 4.3）；只含 asm goto/变参错误的 TU 为 0。52 个新通过 TU 的清单与逐 TU 首错去向见 `rp20-facts.txt` / `rp20-movement.txt`；新通过覆盖全部 5 个旧 E-IR-SHAPE TU、2 个旧 E-IR-LOCAL TU、旧 `typeof`/`sizeof`/`__UNIQUE_ID`/`fs_param_is_*`/`wait_event`/duplicate 等簇，例如 `fs/exec.o`、`fs/proc/proc_sysctl.o`、`lib/kobject_uevent.o`、`mm/vma.o`、`mm/vma_exec.o`、`arch/x86/kernel/apic/apic.o`、`kernel/ptrace.o`、`kernel/sys.o`、`drivers/tty/vt/consolemap.o`、`drivers/misc/mei/hw-me.o`、`block/blk-settings.o`、`mm/mempool.o`、`init/do_mounts.o` 等。
- 首错分布（全部 157 失败 TU，`rp20-facts.txt` / `rp20-movement.txt`）：`E-CHECK-UNINIT-READ` 43、`E-PP-INCLUDE-NOT-FOUND` 41、`E-C11-SYNTAX` 20、`E-TYPE-ASSIGN` 6、`E-TYPE-OPERATOR` 6、`E-C11-STATIC-INIT` 5、`E-TYPE-UNKNOWN-FIELD` 5、`E-TYPE-BITFIELD` 4、`E-CHECK-MISSING-RETURN` 4、`E-CHECK-NULL-DEREF` 3、`E-C11-LVALUE` 3、`E-TYPE-ARRAY-LENGTH` 2、`E-TYPE-STRUCT-INIT` 2、`E-LOCAL-SLOT-LIMIT` 2、`E-IR-TYPE` 2、`E-C11-DECLARATION` 2、`E-UNSUPPORTED-FEATURE` 2，以及单 TU 首错 `E-IR-CAST`、`E-TYPE-INDEX`、`E-IR-ENTRY`、`E-TYPE-UNION-INIT`、`E-TYPE-QUALIFIER-DISCARD` 各 1；`E-IR-LOCAL`、`E-IR-SHAPE`、`E-TYPE-INCOMPLETE`、`E-C11-UNDEFINED-FUNCTION` 首错清零。
- 首错聚类（image+boot；完整聚类 `rp20-cluster.txt`）：`E-CHECK-UNINIT-READ` `dmaengine.h:1125` 10、`E-C11-SYNTAX` `hdreg.h:58` 2、`E-TYPE-UNKNOWN-FIELD` `filter.h:747` 2（`bpf_prog` `.insnsi`）；其余单 TU 簇（`fair.c:544 __builtin_strcmp`、`init_task.c:24`、`zhaoxin/core.c:541`/`intel/p6.c:255`/`hw_nmi.c:56` 不可寻址局部、5 个 static-init、18 个 syntax、3 个 null-deref、4 个 missing-return 等）。含错聚类见 `rp20-walls.txt`（每 TU 诊断上限 1024）。
- 耗时：整轮 **55 分 27 秒**（结果文件首末 00:43:11 → 01:38:38；驱动 00:43:09 → 01:39:03）；单 TU 合计 19,673 秒、平均 24.29 秒、中位数 25.30 秒、p90 41.20 秒、p99 56.30 秒、最大 63.9 秒（`kernel/fork.o`）；慢 TU 前 8：`kernel/fork.o` 63.9、`init/do_mounts.o` 63.6、`kernel/events/core.o` 62.5、`kernel/sched/core.o` 61.3、`lib/vsprintf.o` 61.0、`fs/select.o` 61.0、`init/main.o` 59.4、`kernel/sched/build_utility.o` 58.5。
- 说明：RP20 与 RP19 使用相同 `rp10-*.json` 清单（`stdlib=false` + `__OPTIMIZE__=1`），没有输入变化；清单仍与 Kbuild 的 `-fshort-wchar` / `-funsigned-char` 有差异（2.4 第 1 条），该差异对 RP20 的影响 **UNKNOWN**。

**8.3 自检与 R8 四道门（`fix/v08/selfcheck-r16.log` / `gates-r16.txt` / `evidence-r16.txt`）**

- `bash scripts/self-check.sh` 输出 `PASS: self-check`（rc=0；`schema_self_check` 4 通过、`llms_txt_sync` 5 通过；`fix/v08/selfcheck-r16.log`）。
- 在最终头 `cd309e8` 的全量测试单次调用日志里逐个核对：Compiler Oracle（`compiler_oracle` 33 通过）、Diagnostics Quality Oracle（`rustc_diagnostics_parity` 7 通过）、Incremental/Parallel Parity（`incremental_parity` 5 通过、`v03_m5_parallel_incremental` 4 通过）、Frontend SPI Contract（`frontend_spi_contract` 4 通过），以及 `compiler_cli` 14、`pure_compiler_cli_contract` 3、`ir_vm` 23、`fixture_known_red_ratchet` 2，全部 0 失败（`fix/v08/gates-r16.txt` / `evidence-r16.txt`）。

**8.4 覆盖率门禁（AGENTS.md 原样单次命令，目标目录先清空）**

- rc=0；插桩下 327 个目标、2029 通过、0 失败、4 忽略，与未插桩全量门禁一致（`could-not-compile=0`）；行覆盖 134,558 / 163,104 = **82.50%**（门槛 80%），函数覆盖 6,623 / 7,651 = **86.56%**，1105 个 profraw（`fix/i16/lcov-r16.info`）。
- 单次命令耗时 **576 秒**（00:21:45 → 00:31:22；目标目录 `target-cov16` 先清空）；按 crate 的行覆盖见 `kernel-l2-r16-coverage.txt`（从 lcov 汇总；门槛是工作区整体）。

**8.5 逐修复红态复核（`fix/v08/red-recheck-r16.txt`，最终头 `cd309e8`）**

- `verify-red.sh 70c28fb integrate/l2-fixes-r16`：`checked=24 red-assert=24 red-compile=0 not-red=0 invalid=0`，`checkout errors recorded: 0`；24 个有测试文件提交的父提交红态逐条见证据 `kernel-l2-r16-red-recheck.txt`，全部 RED-ASSERT（如 `0442dc1` 5 通过/1 失败、`4913050` 0/1、`cae6136` 0/1、`5b207ca` 6/1、`dce2fd2` 15/1、`d412576` 4/1）。
- `cd309e8`（卡 25）只删 4 个空行、无测试文件，`verify-red` 输出 `NO-TEST-FILES`（不计入 checked）；其意图是满足 300 行棘轮，行为由门禁定向测试（`c_macro_multiline_cond` 6/6 等）验证。
- `verify-red` 对 `dce2fd2`（卡 23）的父提交记录为 RED-ASSERT（15 通过 / 1 失败）；提交时用 `r16-rg-cli.sh` 重建 binary 的红绿证据为 `fix/r16c23/red-1.txt`（rc=101）/ `green-1.txt`（rc=0）。

**8.6 用户裁决记录**

r15 报告 8.6 的条目沿用；本轮新增 0 条。已裁决未实现项见 4.5。

**8.7 分支与仓库状态**

`verify/linux-7.3.8-tinycore-17.1` 由 `58a3685`（r15 报告）前进到合并提交 `4073f65`（`integrate/l2-fixes-r16` @ `cd309e8` 并入验证分支）再加本报告提交；标签 `l2-r16`（annotated）打在报告提交上，`l2-r15` 是它的祖先。没有 push；`main` 仍是 `9d0e22b`；F: 主检出只接收分支引用与标签。

**8.8 证据清单（仓库内 `docs/acceptance/evidence/`，均为小体积文本）**

| 文件 | 内容 |
|---|---|
| `kernel-l2-r16-fulltest-summary.txt` | 全量测试单次调用的全部 `Running` / `test result` 行 + 汇总 |
| `kernel-l2-r16-commits.txt` | r15..r16 提交清单（25 条）与改动量 |
| `kernel-l2-r16-acceptance.txt` | 98 片段矩阵、18-TU 回归集、807 片段矩阵（`r16accept.out` + `accept-r16-summary.txt`） |
| `kernel-l2-r16-rp20-summary.txt` | RP20 汇总、聚类（对 RP19）、逐 TU 迁移、耗时 |
| `kernel-l2-r16-selfcheck.txt` | 自检、R8 四道门、二进制身份 |
| `kernel-l2-r16-coverage.txt` | 规范单次覆盖率运行 + 按 crate |
| `kernel-l2-r16-red-recheck.txt` | 逐修复红态复核 |
| `kernel-l2-r16-snippets.txt` | r16 上仍红的 clang 干净片段 |
| `kernel-l2-r16-walls.txt` | RP19 → RP20 全量诊断含计数与首错分布 |
| `kernel-l2-r16-emit-probe.txt` | EP6 目标文件通道探针 |
| `kernel-l2-r16-card.txt` | r16 25 个提交与各卡红/绿/门禁摘要 |
| `kernel-l2-r16-movement.txt` | RP19 → RP20 迁移细节：首错去向、pass/fail 迁移、首错码分布 |

仓库外证据位置：集成门 `fix/i16/{build,fulltest,clippy,release,coverage-canonical}.log`、`fix/i16/lcov-r16.info`、`fix/v08/r16final.out`；卡 `fix/r16c*`（红/绿）与 `fix/r16/c*`（门禁/汇总）；探针目录 `/home/admi/utiny-work/rp20/`（`res/*.json`、`diag/*.out`）、`/home/admi/utiny-work/rp19/`（对照）；聚类 `fix/v08/rp20-cluster.txt`、`fix/v08/rp20-facts.txt`、`fix/v08/rp20-walls.txt`、`fix/v08/rp20-movement.txt`、`fix/v08/rp20.out`；验收 `fix/v08/r16accept.out`、`fix/v08/accept-r16-summary.txt`；EP6 `fix/v08/emit16.out`、`fix/v08/r16-emit.jsonl`；片段清单 `fix/v08/w9-redlist-r16.txt`；红态 `fix/v08/red-recheck-r16.txt`；编排脚本 `D:\Temp\utiny-orch\*.sh`。

**8.9 EP6：目标文件通道（最终头发布二进制 `650bf2fed821fea9`）**

- 做法：对 RP20 里通过 `check` 的 **653** 个 TU，逐个执行 `utiny build --emit obj --target native --target-triple x86_64-unknown-linux-gnu --backend c11-emit --cc-arg -O0 --safety-checks off`（无入口语义沿用用户追认）；耗时 **16 分 47 秒**（01:39:03 → 01:55:50，4 并发；`fix/v08/emit16.out` / `r16-emit.jsonl`）。
- 结果：**产出目标文件 15 / 653**（r15 EP5 为 5 / 601）：10 个新产出均在 boot 桶——`arch/x86/boot/compressed/cpuflags.o`（36,064 字节）、`arch/x86/boot/a20.o`（37,952）、`arch/x86/boot/cmdline.o`（40,136）、`arch/x86/boot/cpu.o`（84,392）、`arch/x86/boot/cpucheck.o`（172,992）、`arch/x86/boot/cpuflags.o`（33,032）、`arch/x86/boot/edd.o`（824）、`arch/x86/boot/memory.o`（42,984）、`arch/x86/boot/regs.o`（10,648）、`arch/x86/boot/version.o`（1,000）；沿用 EP5 的 5 个为 `arch/x86/kernel/cpu/capflags.o`（34,464）、`arch/x86/lib/misc.o`（6,800）、`drivers/tty/vt/consolemap_deftbl.o`（1,680）、`scripts/mod/empty.o`（664）、`tools/objtool/libsubcmd/subcmd-config.o`（1,440）。
- 失败 638 个，按原因：`E-LIR-UNSUPPORTED-TYPE` 602——聚合返回值 457（`call to i_uid_into_vfsuid returns an aggregate value` 250、`function BORROWED_FD returns an aggregate value, which would point into the callee frame` 188、`class_jump_label_lock_constructor` 15、`class_irq_constructor` 2、`class_raw_spinlock_irqsave_constructor` 1、`reciprocal_value` 1）、位域结构体字段 145（`bitfield struct fields are not yet lowerable to LIR`）；`E-NATIVE-TOOLCHAIN-FAILED` 26 个下游 clang 拒绝生成的 C（`conflicting types for 'memcmp'/'strncmp'/'printf'/'putchar'/'snprintf'`、asm 模板 `missing terminating '"'`、`array has incomplete element type`、`-Werror` 初始化告警、`use of undeclared identifier 'inat_escape_t'`、`unknown symbolic operand name` 等）；`E-IR-LOCAL` 9 个（`local slot N is not declared`：`arch/x86/entry/vdso/vdso64/vdso64-image.o` 54、`drivers/base/bus.o` 102、`drivers/base/cacheinfo.o` 27、`drivers/base/cpu.o` 90、`drivers/input/serio/serio.o` 8、`kernel/irq/irqdesc.o` 101、`kernel/irq_work.o` 74、`kernel/irq/spurious.o` 8、`kernel/utsname_sysctl.o` 52）；`E-NATIVE-UNSUPPORTED-INST` 1 个（`kernel/sys_ni.o` 模块外 extern thunk 函数指针常量，函数 `ip_within_syscall_gate`）。
- 与 r15 EP5 对照：卡 23（间接调用）与卡 24（仅输入/仅 clobber asm）把 c11-emit 的可产对象从 5 提到 15（新增 10 个 boot 对象）；r15 的 18 个闭包/间接调用与 17 个下游 clang 拒绝不再是当前主因（间接调用墙 18→0；下游 clang 拒绝 26 中多为 asm 引号等新形状）。剩余最大代码墙仍是聚合返回值（457）与位域结构体字段（145），LIR/c11-emit 尚未实现。

**8.10 UNKNOWN 与保留意见汇总**

- 内置子代理通道故障的原因 UNKNOWN；TinyCore 根文件系统落盘路径 UNKNOWN；r2–r7 的全量测试目标数与覆盖率沿用 r8 报告的 UNKNOWN。
- `.wslconfig` 的 `autoMemoryReclaim=disabled` 是否被 WSL 3.5.0 真正采用 UNKNOWN（沿用 r13）。
- 探针清单缺 Kbuild 的 `-fshort-wchar` / `-funsigned-char` 语义（2.4 第 1 条）：修正清单后的通过数与 RP20 的精确差异 UNKNOWN；本轮保持清单与 RP19 相同。
- 覆盖率单次命令本轮 576 秒（r15 1275 秒、r14 1416 秒、r13 524 秒；差异原因 UNKNOWN，与页缓存/冷目标及 I/O 压力有关但未逐项测量）。
- RP20 中 5 个 fail→fail `more` TU（`arch/x86/kernel/cpu/bugs.o`、`fs/select.o`、`kernel/events/core.o`、`kernel/extable.o`、`lib/vsprintf.o`）清除前置墙后显露的下一层完整范围 UNKNOWN；它们不是 pass→fail。
- host 工具/vdso 的 41 个 `E-PP-INCLUDE-NOT-FOUND` 是否纯由探针清单口径导致、或还需系统头文件解析代码修复，UNKNOWN（本轮只读码定位入口，未修改清单或预处理器）。
- EP6 下游 clang 拒绝 26 个的具体修复面、`E-IR-LOCAL` 9 个的槽位根因 UNKNOWN（只按 `r16-emit.jsonl` 归类）。
- RP20 的 `rp20/diag/*.out` 每 TU 上限 1024 条错误、`rp20/res/*.json` 的 `other` 上限 60 条；“含”计数来自全量诊断，首错分布来自 `res/*.json`。