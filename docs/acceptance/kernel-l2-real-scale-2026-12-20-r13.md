# L2 真实规模验证报告（Linux 7.3.8 + TinyCore 17.1）· r13 · 2026-12-20

- 集成对象：`integrate/l2-fixes-r13` @ `f2a7420`（r12 `2ac7893` + 3 个提交：卡 `va1d` 的 3 个 cherry-pick `d908b81` / `3040f4a` / `f2a7420`；没有合并提交）；验证分支 `verify/linux-7.3.8-tinycore-17.1` 由 `43fb396`（r12 报告）前进到合并提交（本轮代码并入）再加本报告提交；本轮标签 `l2-r13`（本地，未推送）。
- 事实来源：卡证据目录 `fix/va1d`、`fix/va1d2`，集成门日志 `fix/i13/`，探针 `rp17/` 与 `rp16/`，编排者底稿 `fix/v08/`，以及第 8.8 节的证据文件。标注：**实测**＝编排者脚本量过；**卡自报并经编排者复核**＝提交说明里的数字，编排者用逐修复红态复核与全量套件独立核对过；**推断**＝有旁证但未直接量；**UNKNOWN**＝没有可靠数据。
- 执行方式：内置子代理通道仍坏（报 `Model request failed`，原因 UNKNOWN）。本轮单卡 `va1d`（W13-A：变参函数定义——`__builtin_va_list` 与 `__builtin_va_start/va_end/va_copy/va_arg`，IR/LIR/c11-emit/VM/llvm-ir 与规格同步；卡分支 `fix/va1d-variadic-defs`，工作树 `wt/k17`）由编排者在同一 TDD 红绿 + 提交门禁路径上分 3 个提交完成（功能 `11e3b0a`、规格 `5cb1ac2`、RP17 首轮暴露的 `va_start` 校验缺陷修复 `51ed9b4`）；集成、门禁、验收、探针与报告由编排者完成。

> **L2 门禁（链接产出可引导镜像）未达成。** r13 最终头 `f2a7420` 调试二进制在 810 个 config-l3 C TU 上通过 29 个（r12 为 28，新增 `arch/x86/boot/printf.o`，回退 0）。r12 报告最宽的墙——变参函数定义（`__builtin_va_start`/`__builtin_va_end` 含 527、首错 189；`uninitialized args` 524；更正后的计数，见 2.4）——作为错误已清零：RP17 中 0 条提到 `va_list`/`__builtin_va` 的诊断、`E-ABI-VARARGS-UNSUPPORTED` 0 个 TU，W13-A 的 `va_list`、四个内建与 c11-emit `, ...` 渲染落地；RP17 首轮同时暴露了 W13-A 的一个校验缺陷（`va_start` 的最后具名参数按槽位最大值判断，被取地址的较早参数使它误报 `E-C11-TYPE`，3 个内核 TU 中招；最后具名参数被取地址时触发 `E-IR-SHAPE` 与 c11-emit 错寄存器），已在 `f2a7420` 按签名下标修复并重跑全套。189 个原以 va_list 族为首错的 TU 前移到下一层墙（123 `mm.h` LVALUE、33 128 位整数、14 `u_flags`、12 `return_address`、4 `ubuf` 等），所以通过数只增 1：526 个 TU 其它错误减少、255 个不变、0 个变多。当前最宽的墙是 128 位整数（首错 131 / 含 185）、R11 `mm.h` LVALUE（126 / 464）、`__builtin_frame_address`（75 / 128）、`apic.h:253`（28 首错 / 42 含）、匿名成员 `u_flags`（28 / 215）、`E-IR-SHAPE`（23 / 24）、`pci.h:625`（19 / 24）、`__builtin_prefetch`（14 / 36）、`__builtin_return_address`（13 含单例 / 209）、`bpfptr.h:18`（10 / 179），以及既有的 `E-TYPE-QUALIFIER-DISCARD` 假阳性（5 / 26）。最终头门禁全绿（全量测试 282 目标 / 1929 通过 / 0 失败 / 4 忽略，行覆盖 82.44%）。验收：98 片段矩阵三个二进制各 98/98；782 片段矩阵 FIXED 9、BROKE 0。目标文件通道 EP3：29 个通过 check 的 TU 里 5 个产出 `.o`（同 EP1/EP2 的 5 个）。另对 r12 报告的墙表“含”数给出勘误（`r12-walls.sh` 键截断缺陷少计 1–3 个 TU）。L3、L4 未开始。

## 1. 环境基线表

| 项 | 值 | 来源 |
|---|---|---|
| 宿主 | Windows 10.0.26300 x64，31.6 GB 内存（r12 报告实测）；WSL 3.0.5.0，内核 6.18.58.1-microsoft-standard-WSL2 | 沿用 r12 报告 |
| Linux 环境 | WSL2 发行版 `Ubuntu` 26.04.1，用户 `admi`；ext4 根 1007 GB，门禁链 1 实测（03:54）可用 765 GB（21% 用），门禁链 2（05:39）可用 751 GB（22% 用）；WSL 内 `free` 显示总 15 GB（04:36 实测可用 13 GB） | 实测 |
| 虚拟磁盘位置 | Ubuntu 的 ext4 VHD 是 `F:\WSL\ext4.vhdx`，落在 F: 的 ST2000DM005 SATA 机械盘（磁盘 0，1.9 TB；r12 发现，本轮未变） | 沿用 r12 报告 |
| Windows 盘 | F: 1.9 TB（30% 用）；D: 201 GB（承载 `pagefile.sys`）；C: NVMe 752.6 GB | 沿用 r12 报告（本轮未重测） |
| 页缓存回收与磁盘 I/O | 沿用 r12 的 `.wslconfig`（`[wsl2] autoMemoryReclaim=disabled`）与重 I/O 任务严格串行的做法；本轮门禁链、验收、RP17 全程串行（首头与最终头各一轮），RP17 期间以 `CARGO-HALT` 禁止 cargo/rustc（两次探针链启动时 cargo/rustc 进程均为 0/0） | 实测 |
| Rust 工具链 | rustc 1.99.1（`RUSTUP_TOOLCHAIN=1.99.1`） | 实测（门日志） |
| 本机 C 编译器 | Ubuntu clang 21.1.8（经 `ccshim` 让 `cc` 指向它） | 实测 |
| 构建环境变量 | 门禁/覆盖率 `CARGO_BUILD_JOBS=4`，构建 `6`；`CARGO_PROFILE_DEV_DEBUG=0`、`CARGO_PROFILE_TEST_DEBUG=0`；每棵树单独 `CARGO_TARGET_DIR`（集成 `target-i04`、卡 `target-k17`、覆盖率 `target-cov13`、红态复核 `target-red`） | 实测（脚本与日志） |
| 仓库 | 主检出 `F:\workSpace-self\UTinyCompiler`（`main` @ `9d0e22b`，未动）；ext4 克隆 `/home/admi/utiny-work/UTinyCompiler`；验证分支见 8.7 | 实测 |
| 被测对象 | Linux 7.3.8 源码（探针用的是 `orch-probe/kcopy` 下的副本，Makefile 为 `VERSION = 7 PATCHLEVEL = 3 SUBLEVEL = 8`）；config-l3 配置沿用 r9 报告；TinyCore 17.1 | 实测 / 沿用 |
| 内核构建口径 | `clang -std=gnu11 --target=x86_64-linux-gnu`，三个强制包含，都在探针清单的 `forced_includes` 里 | 沿用 r9 报告 |
| 本轮二进制（最终头 `f2a7420`） | 调试 `a7bb93fd875a5a0b`（53,638,184 字节，`bin/utiny-r13-dbg`，05:39:02）；发布 `7fa114fd8a74227b`（25,037,744 字节，`bin/utiny-r13`，05:39:43） | 实测 |
| 中间二进制（已作废） | 2 提交头 `3040f4a`：调试 `d3e5319201c1b26f`（53,649,128 字节）、发布 `6b41598ebdc55ad6`（25,038,656 字节）。其上的门禁、覆盖率（132,287 / 160,458）、验收与 RP17 首轮测量已被 `f2a7420` 上的复测取代（2.3 第 8 条；旧产物归档在 `fix/v08/head1-3040f4a/` 与 `rp17-pre/`） | 实测 |

## 2. 编排台账

### 2.1 集成轮次（r2–r7 沿用 r8 报告第 2.1 节，未重测）

| 轮次 | 头提交 | 发布二进制（字节 / sha16） | 全量测试（目标/通过/失败/忽略） | 行覆盖 |
|---|---|---|---|---|
| r8 | `2cd3f65` | 24502912 / `c0a99f530c65e43d` | 243 / 1675 / 0 / 4 | 82.18% |
| r9 | `39e44f0` | 24645360 / `4684ad43a6d06399` | 252 / 1760 / 0 / 4 | 82.28% |
| r10 | `3a57d52` | 24653760 / `b13c36985356df59` | 258 / 1784 / 0 / 4 | 82.32% |
| r11 | `a1f4ab8` | 24686400 / `157bf836679e65eb` | 268 / 1831 / 0 / 4 | 82.39% |
| r12 | `2ac7893` | 24880248 / `63b668571153ae70` | 280 / 1905 / 0 / 4 | 82.42%（131,788 / 159,900） |
| r13 | `f2a7420` | 25037744 / `7fa114fd8a74227b` | 282 / 1929 / 0 / 4（05:33:39 → 05:39:02，单次调用） | **82.44%**（132,283 / 160,454；AGENTS.md 原样的单次 `cargo llvm-cov`，524 秒，插桩下同样 282 / 1929 / 0 / 4、`could-not-compile=0`；`fix/i13/lcov-r13.info`） |

### 2.2 本轮修复卡台账（2026-12-20 03:04 – 05:32）

| 卡（分支） | 提交（卡分支） | 内容 | 集成提交 |
|---|---|---|---|
| `va1d`（`fix/va1d-variadic-defs`，工作树 `wt/k17`） | `11e3b0a` | W13-A：变参函数定义——`__builtin_va_list` 为 x86-64 SysV `struct __va_list_tag[1]`（24 字节、8 对齐）；`__builtin_va_start/va_end/va_copy/va_arg` 下降；IR v2 `MarkVariadic` + `VaStart/VaEnd/VaCopy/VaArg`、verify、VM/llvm-ir 拒绝；LIR 同名指令与 `Call.variadic_tail`；c11-emit `, ...` 签名与 clang 内建渲染；退役 `variadic_guard_fn.rs`（59 文件，+2113/−186） | `d908b81` |
| | `5cb1ac2` | docs(specs)：同步 SPEC-ABI-001（ABI-CC-07、§2.1/§9/§10/§12/§15.4、draft.30）与 SPEC-STD-001（AC-STD-NATIVE-21）对变参定义与内建的描述（2 文件，+13/−11） | `3040f4a` |
| `va1d2`（同一分支与工作树，续于 `va1d`） | `51ed9b4` | W13-A 修正（RP17 首轮暴露）：`__builtin_va_start(ap, last)` 的最后具名参数按**签名下标**校验并发射，不再用槽位最大值；`BodyLowerer` 记录最后具名参数名与 0 基下标；新增 2 个原生运行测试（5 文件，+103/−25） | `f2a7420` |

卡的提交走编排者的提交门禁（300 行棘轮、卫生、fmt、构建、定向测试、这些目标上的 clippy `-D warnings`），门输出在 `fix/va1d/{red-1,full-pre,commit-*}.log`、`fix/va1d2/{red,green,full,gate.out,probe.txt}` 与 `fix/v08/va1d-gate.out`。

### 2.3 过程事件（如实）

1. **工人通道**：内置子代理通道仍报 `Model request failed`（原因 UNKNOWN）；本轮单卡 `va1d`/`va1d2` 由编排者在本机按 TDD 红绿（`va1d-red.sh` → `va1d-full.sh` → `va1d-gate.sh`；`va1d2-red.sh` → `va1d2-green.sh` → `va1d2-full.sh` → `va1d2-gate.sh`）与提交门禁完成。规格同步单列一个提交（`5cb1ac2`），使红绿复核只针对行为提交。
2. **为过 300 行棘轮与卫生检查的调整（无行为变化）**：新增 IR 指令使注册文件 `instruction.rs` 由 458 行变为 482 行，同步更新 `tests/crate_file_oversize/mod.rs` 的钉数与历史说明；`analysis.rs`（312 行）把 `ExternProto` 移到 `fnctx.rs`、压缩模块注释到 298；`lower_impl_fn.rs`（306 行）把参数溢出序言抽到新文件 `param_cells.rs`（44 行）后 278；`local.rs` 302 → 300（删注释）；`scan_call` 的 `too_many_arguments` 用 `CallSite` 结构体消除 `#[allow]`（卫生检查禁新增 `#[allow]`）；`card-commit2.sh` 补了删除文件与已注册文件的跳过（`variadic_guard_fn.rs` 被删）。`51ed9b4` 的改动保持在 300 行内（`lower_va_builtin_fn.rs` 297、`lower_impl_fn.rs` 285、`lowerer_struct.rs` 50、`global_init_fn.rs` 176）。
3. **红态（`fix/va1d/red-1.log`）**：在 r12 源（`2ac7893`）上放入修复后的测试文件，4 个目标失败、24 个用例失败（`abi_cc07_varargs` 3 通过 / 2 失败、`c_variadic_defs` 1 / 11、`c_variadic_prototypes` 3 / 1、`ir_va_builtins` 0 / 10；合计 7 通过 / 24 失败），全部是断言失败、无编译错误（`ir_va_builtins` 用 serde JSON 断言指令标签，避免在旧源上引用新枚举变体）。**绿态**：预门禁全套 282 目标 / 1927 通过 / 0 失败 / 4 忽略（`fix/va1d/full-pre.log`，03:36:17 → 03:39:23）。
4. **集成链 1 `i13chain`（首头 `3040f4a`，03:47:38 → 04:14:06）**：卫生 0 问题（Cargo diff 0 行、新增 allow/ignore 0、冲突标记 0、改动 crate 文件超 300 行 0）；debug 构建、fmt rc=0、点名 16/16；单次全量门禁 282 / 1927 / 0 / 4（300 秒）；clippy rc=0（29 秒）；发布构建 rc=0（47 秒）；覆盖率单次规范命令 rc=0，1154 秒，插桩下 282 / 1927 / 0 / 4、`could-not-compile=0`，132,287 / 160,458 = 82.44%。
5. **验收 1 `r13accept`（首头 `3040f4a`，04:14:14 → 04:24:16）**：98 片段期望返回码矩阵 r12 发布 / r13 发布 / r13 调试各 98/98；18-TU 回归集 r12 与 r13 都是 17/17（`kernel/user` 首错从 `fs.h:2414 __builtin_va_start is not declared` 前移到 `mm.h:1126 E-C11-LVALUE`）；780 片段矩阵 r12 → r13：FIXED 7（`va_03`、`va_04`、`va_08`、`va_09`、`va_10`、`va_11`、`w9s_15`）、BROKE 0、其它变化 0。
6. **RP17 首轮（首头 debug `d3e53192`，04:24:25 → 05:14:14，49 分 49 秒）**：810/810 完成，29 通过 / 781 失败 / 0 panic / 0 超时（比 RP16 新增 1 个 `arch/x86/boot/printf.o`，回退 0）。墙 `__builtin_va_start`/`__builtin_va_end`/`uninitialized args` 作为错误清零；同时**暴露了 W13-A 自身的一个缺陷**：3 个内核 TU 出现新的 `E-C11-TYPE`（"`fmt` is not the last named parameter of this variadic function"）。首头产物已归档到 `fix/v08/head1-3040f4a/`，探针目录归档为 `rp17-pre/`。
7. **`va_start` 校验缺陷（05:22 – 05:32 修复）**：根因（读码 + 最小复现确认）：`lower_va_start` 用“参数的槽位最大值”判断最后具名参数，而 `spill_addressed_params` 给被取地址的参数（`&dev->kobj`、`&env->buf[...]`、`&s->x` 的基名会被 `collect_addressed_names` 标记）分配一个高于所有参数槽位的栈单元槽位并改写 `loc.slot`，于是 `va_start(vargs, fmt)` 被误判为非最后参数；最后具名参数本身被取地址时（`int *pn = &n; va_start(ap, n);`）`VaStart.last_param` 取到栈单元槽位，触发 `E-IR-SHAPE: VaStart last_param is out of bounds for the function signature`，c11-emit 也会渲染错寄存器。最小复现 `snip/pva1.c`、`snip/pva2.c`（clang 21.1.8 `-std=gnu11 -fsyntax-only` 均 rc=0；`utiny-r13-dbg`（`d3e53192`）对 pva1 报 `E-C11-TYPE`、对 pva2 报 `E-IR-SHAPE`）。修复：`BodyLowerer` 新增 `variadic_last_param: Option<(String, u32)>`（最后具名参数名与 0 基签名下标，`lowerer_struct.rs` / `lower_impl_fn.rs` / `global_init_fn.rs`），`lower_va_start` 按名字校验并发射该下标（`lower_va_builtin_fn.rs`）。测试：`tests/c_variadic_defs.rs` 新增两个原生运行测试（较早参数被取地址的内核形状；最后具名参数被取地址）。红态 12 通过 / 2 失败（`fix/va1d2/red.txt`）→ 绿态 14 通过 / 0 失败（`ir_va_builtins` 10 通过，`fix/va1d2/green.txt`）→ 全套 282 / 1929 / 0 / 4（274 秒，`fix/va1d2/full.txt`）→ 卡门禁提交 `51ed9b4`（`fix/va1d2/gate.out`）→ cherry-pick 为 `f2a7420`。修复后的卡二进制（`a7bb93fd`）复测：pva1/pva2 均 rc=0；3 个内核 TU 的 `last named parameter` 均为 0 条，非忽略错误数各少 1（`drivers/base/core.o` 70→69、`fs/fs_context.o` 58→57、`lib/kobject_uevent.o` 66→65，`fix/va1d2/probe.txt`）。
8. **集成链 2 `i13chain2`（最终头 `f2a7420`，05:33:20 → 05:48:39）**：3 个提交、无合并提交；卫生 0 问题；debug 构建、fmt rc=0、点名 16/16（19 秒）；单次全量门禁 282 / 1929 / 0 / 4（323 秒，05:33:39 → 05:39:02）；debug `a7bb93fd875a5a0b`（53,638,184 字节）；clippy rc=0（20 秒）；发布构建 rc=0（20 秒）→ `7fa114fd8a74227b`（25,037,744 字节）；覆盖率单次规范命令 rc=0，524 秒（先删目标目录 `target-cov13`），插桩下 282 / 1929 / 0 / 4、`could-not-compile=0`，132,283 / 160,454 = 82.44%，函数 6,499 / 7,515 = 86.48%，1060 个 profraw。
9. **验收 2 `r13accept2`（最终头 `f2a7420`，05:49:1x → 06:01:14）**：98 片段期望返回码矩阵 r12 发布 / r13 发布（`7fa114fd`）/ r13 调试（`a7bb93fd`）各 98/98（无 mismatch）；18-TU 回归集 r12 与 r13 都是 17/17，`kernel/user` 两个二进制都是 rc=1、201 错误、无 panic，首错从 r12 的 `fs.h:2414 function __builtin_va_start is not declared` 前移到 r13 的 `mm.h:1126 E-C11-LVALUE cannot take address of non-addressable local dst`；片段矩阵 780 + 2 个新增复现 `pva1`/`pva2` 共 **782** 行：保持通过 598、保持失败 175、**FIXED 9**（`pva1`、`pva2`、`va_03`、`va_04`、`va_08`、`va_09`、`va_10`、`va_11`、`w9s_15`）、BROKE 0、其它变化 0。
10. **RP17 第二轮（最终头 debug `a7bb93fd`，06:01:27 → 06:58:33，57 分钟）**：810/810 完成，29 通过 / 781 失败 / 0 panic / 0 超时；与首头相比 3 个误报 `E-C11-TYPE` 消失（`E-C11-TYPE` 含计数 45，与 RP16 相同；`last named parameter` 0 条），通过集与首错分布与首头一致；与 RP16 对比新增 1 个 `arch/x86/boot/printf.o`、回退 0（8.2）。
11. **逐修复红态复核（`2ac7893..f2a7420`，3 个提交）**：`verify-red.sh` 输出 `checked=2 red-assert=1 red-compile=0 not-red=0 invalid=1`、`checkout errors recorded: 0`（06:58:36 → 06:59:19）。`d908b81` 记 INVALID（`rc=101 results=0 could-not-compile=1`）：该提交为新增 LIR 字段 `Call.variadic_tail` 改写了两个既有测试目标，它们在父提交源上编译失败，cargo 因此未运行其余目标；其 4 个行为目标的独立红态复核（`r13-red-independent.sh`，07:00:31 → 07:00:58）为 `results=4 passed=7 failed=24 could-not-compile=0`（全部断言失败，见 8.5）。`3040f4a` 纯规格文档记 NO-TEST-FILES。`f2a7420` 为 RED-ASSERT（父提交 `3040f4a`，`c_variadic_defs`：12 通过 / 2 失败，`could-not-compile=0`，失败的两个用例正是新增测试）。

### 2.4 对 r12 报告的勘误

1. **r12 报告 4.5 第 2 条列出的变参剩余工作中，VA-1 D 片与 c11-emit 的变参签名/内建渲染（VA-1 切片 C）已在 r13 落地**（`d908b81`），不再是待办；内置 VM 对 `VaStart/VaEnd/VaCopy/VaArg` 报 `E-UNSUPPORTED-FEATURE`（仅作 Oracle）维持 r12 的口径。
2. **墙表“含”计数更正**：r12 的 `r12-walls.sh` 在把对象名转成去重键时写的是 `obj[:-3]`（本意去掉 `.o` 两个字符，实际截去三个字符），把 `arch/x86/events/intel/{p4,p6,pt}.o` 折叠为同一个键 `.../p`、把 `arch/x86/kernel/{i8253,i8259}.o` 折叠为 `.../i825`，810 个 TU 只剩 807 个键，导致 r12 报告第 3、4 节的 RP16“含”数（以及按同法重算的 RP15 列）少计 1–3 个 TU。更正后的 RP16 列（`rp17-walls.txt`，键按 `list.txt` 映射、不截断）：`__builtin_va_start` 527（原 525）、`__builtin_va_end` 527（525）、`uninitialized args (fs.h va_list)` 524（522）、`__builtin_frame_address` 128（126）、`__builtin_return_address` 209（207）、`__init_begin` 369（367）、`mm.h E-C11-LVALUE` 464（462）、`u_flags` 215（212）、`bpfptr.h:18` 179（177）、`apic.h:253` 42（40）、`__SCT__` 45（43）；`128-bit` 185、`pci.h:625` 24、`efi.h:1127` 8、`E-TYPE-QUALIFIER-DISCARD` 26、`E-IR-SHAPE` 24 不变；`E-CHECK-UNINIT-READ` 537。首错数来自 `res/*.json`，不受该缺陷影响。本报告第 3、4 节的 RP16 列一律用更正后的数。
3. **RP16 中 `__builtin_va_arg` 的解析错误不在墙表的 `__builtin_va_arg` 行里**：RP16 里 `va_arg(...)` 的失败被记作调用处的 `E-C11-SYNTAX`（例如 `arch/x86/boot/printf.c:162` `expected expression`），消息不含 `__builtin_va_arg`，所以该行 RP16 计数为 0；r13 解析 `Expr::VaArg` 后 `printf.o` 直接通过。
4. **其余无勘误**：RP16 通过集 28 个与 RP17 的 `pass->pass` 28 一致；RP16 的首错分布与 `rp17-movement.txt` 重算一致（如 `__builtin_va_start` 首错 189）。

## 3. 分级进度表

| 级别 | 状态 | 依据 |
|---|---|---|
| L0 环境探测与基线复现 | 完成 | 第 1 节环境表 |
| L1 单 TU 压力探测 | 完成 | K 系列缺口清单与最小复现 |
| L2 整树接入 | **部分** | 前端/中端：config-l3 的 810 个 C TU，r12 通过 28 个（RP16），r13 通过 29 个（RP17，freestanding 清单，0 panic / 0 超时）；目标文件通道：29 个通过 check 的 TU 里产出 5 个 `.o`（EP3）；**链接产出可引导镜像：未达成** |
| L3 可启动内核 | 未开始 | 被 L2 门禁阻断 |
| L4 用户态与桌面 | 未开始 | 同上 |

L2 门禁未达成的阻断（RP17 实测；"首错"＝该 TU 的第一条非 asm goto/变参错误，全部失败 TU 781 个、image+boot 734 个；"含"＝从 `rp17/diag/*.out` 全量诊断（每 TU 上限 1024 条）统计出现该错误的 TU 数，RP16 列为更正后的数，见 2.4；`rp17-walls.txt` / `rp17-cluster.txt` / `rp17-movement.txt`）：

1. **128 位整数运算**（`E-ABI-INT128-UNSUPPORTED`，`math64.h:52` 等）：首错 **131**（image+boot 130），含 **185**。需要 IR/后端支持；r12 时首错 98，va_list 墙消失后成为最宽的首错墙（33 个原 va_list 首错 TU 落到这里）。
2. **R11 局部结构体数组成员**（`mm.h:1126…1272` `E-C11-LVALUE`，`cannot take address of non-addressable local dst / to_and / to_test / to_set / to_clear`）：首错 **126**（image+boot 125），含 **464**。未修（W9M-1 只修了它暴露出的两条侧缺口）。189 个原 va_list 首错 TU 中 123 个落到这里。
3. **`__builtin_frame_address` / `__builtin_return_address` / `__builtin_prefetch`**：`frame_address`（`stacktrace.h:96`、`perf_event.h:1602`）首错 **75**、含 **128**；`return_address`（`ftrace.h:1177`、`sockptr.h:122/136`、`perf_event.h:1602`）首错 **12**（`ftrace.h:1177`）加 1 个单例（`iter.c:119`）、含 **209**；`__builtin_prefetch`（`blk-mq.h:801`）首错 **14**、含 **36**。需要 IR 支持（R15 未变）。
4. **`mm.h:4169` `conflicting types for '__init_begin'`**（`E-C11-DECLARATION`）：含 **369**；首错 0。真实位置 UNKNOWN。
5. **匿名成员被报为不存在的字段**：`irq_work.h:32` `struct __call_single_node has no field u_flags` 首错 **28**、含 **215**；`uio.h:376` `struct iov_iter has no field ubuf` 首错 **4**、含 **130**；`bpfptr.h:18`（匿名结构体 `kernel`/`user` 字段，两个匿名结构 id：8+2）首错 **10**、含 **179**。未侦察。
6. **`apic.h:253` `E-CHECK-MISSING-RETURN`**（`static inline u32 native_apic_msr_read(u32 reg) { BUG(); }`，`BUG()` 不返回）：首错 **28**、含 **42**。另有 `apic.h` 一组 `unknown local __SCT__apic_call_*` 与 `called object is not a function or function pointer`（各 38–39 个 TU，含 `__SCT__` **45** 个 TU，首错 1）。未侦察。
7. **`E-IR-SHAPE`**（`operand stack does not match the instructions or terminator`，位置 None）：首错 **23**、含 **24**（与 RP16 相同）。需侦察。
8. **`pci.h:625` 数组指示符越界**（`array designator index 20 out of bounds for length 6`）：首错 **19**、含 **24**。未侦察。
9. **小聚类**（均未侦察）：`efi.h:1127`（首错 7、含 8）、`node.h:53`（首错 5）、`filter.h:1846`（首错 4）、`dmaengine.h:1125` `spinlock_flags` 未初始化（首错 4）、`memory-tiers.h:111`（首错 3）、`ptrace`（2）、`hdreg.h:58`（2）、`ipv6.h:1030`（2）、`sha3.h:119`（2）、`realmode.h:86`（2）。
10. **`E-TYPE-QUALIFIER-DISCARD` 假阳性**（`implicit conversion discards 'const' qualifier from pointer target`，`p->field = <array of const T *>` 形状）：首错 **5**、含 **26**（与 RP16 相同）。W9M-1 的内存路径赋值转换检查暴露的既有数组退化类型模型缺陷（r12 报告 4.5 第 1 条）。未修。
11. **接入项**：宿主工具 41 个 TU（39 个缺 libc 头文件路径，2 个 `E-UNSUPPORTED-FEATURE`）与 vdso 6 个 TU。

189 个原以 va_list 族（`__builtin_va_start`/`__builtin_va_end` 未声明与 `__builtin_va_start is only valid...`/`uninitialized args`）为 RP16 首错的 TU，在 RP17 的去向（`rp17-movement.txt`）：`mm.h:1126` LVALUE 123、128 位整数 33、`u_flags` 14、`return_address` 12、`ubuf` 4、`pci.h:625` 1、`kobject.c:357` `err_str` 未初始化 1、`seq_buf.c:420` `unsigned char*`→`char*` 1；直接通过 0（`printf.o` 不在其中：它的 RP16 首错是 `va_arg` 的解析错误 `E-C11-SYNTAX`）。

RP16 → RP17 墙状态（"含"列用更正后的 RP16 数，`rp17-walls.txt`）：

| r12 报告的墙 | RP16 含 | RP17 含 | 状态 |
|---|---|---|---|
| 变参函数定义 `__builtin_va_start` | 527（首错 189） | 0 | **已修**（W13-A：`d908b81`；`f2a7420` 修其校验缺陷） |
| `__builtin_va_end` | 527 | 0 | **已修** |
| `__builtin_va_copy` | 3 | 0 | **已修** |
| `uninitialized args (fs.h va_list)` | 524 | 0 | **已修** |
| `E-CHECK-UNINIT-READ`（全部） | 537 | 111 | 降 426 |
| `E-C11-DECLARATION`（全部） | 554 | 425 | 降 129 |
| `__builtin_object_size` / `__builtin_strlen` / `__func__` | 0 / 0 / 0 | 0 / 0 / 0 | 保持清零 |
| R9 `&extern` 接口对象族 / R6 `rcupdate.h` / R13 `sections.h` | 0 / 0 / 0 | 0 / 0 / 0 | 保持清零 |
| R11 `mm.h` LVALUE | 464 | 464 | 未修 |
| N3 `__init_begin` | 369 | 369 | 未修 |
| N5 `u_flags` / `ubuf` | 215 / 130 | 215 / 130 | 未修 |
| R15 `return_address` / `frame_address` | 209 / 128 | 209 / 128 | 未修 |
| 128 位整数 | 185 | 185 | 未修 |
| `bpfptr.h:18` | 179 | 179 | 未修 |
| `__builtin_prefetch` | 36 | 36 | 未修 |
| `apic.h:253` / `__SCT__` | 42 / 45 | 42 / 45 | 未修 |
| `pci.h:625` | 24 | 24 | 未修 |
| `E-TYPE-QUALIFIER-DISCARD` 假阳性 | 26 | 26 | 未修 |
| `E-IR-SHAPE` | 24 | 24 | 未修 |
| `efi.h:1127` | 8 | 8 | 未修 |

## 4. 缺口清单

### 4.1 r12 报告的 15 条缺口/墙在 r13 的状态

| 条目 | RP16 含 | RP17 含 | 状态（RP17 实测） |
|---|---|---|---|
| N1 `__builtin_object_size`（`uaccess.h`、`ucopysize.h`） | 0 | 0 | 保持清零（W12-B） |
| N2 变参函数定义（`fs.h:2414`） | 527（首错 189） | 0 | **已修**：W13-A（`d908b81`：`__builtin_va_list`、`va_start/va_end/va_copy/va_arg`、IR/LIR/c11-emit/VM/llvm-ir；`f2a7420`：`va_start` 最后具名参数按下标校验；`3040f4a`：规格同步） |
| N3 `__init_begin` 类型冲突（`mm.h:4169`） | 369 | 369 | 未修；真实位置 UNKNOWN |
| N4 `__builtin_strlen` 未声明（`seq_file.h:129`） | 0 | 0 | 保持清零（W12-C） |
| N5 匿名成员 `u_flags` / `ubuf` | 215 / 130 | 215 / 130 | 未修 |
| N6 `__func__` 未声明 | 0 | 0 | 保持清零（W12-C2） |
| N7 `pci.h:625` 数组指示符越界 | 24 | 24 | 未修 |
| R6 `READ_ONCE` 函数指针成员（`rcupdate.h`） | 0 | 0 | 保持清零（W9M-4b） |
| R9 `&extern` 接口对象族 | 0 | 0 | 保持清零（W9M-3） |
| R10 文件作用域初始化式引用 extern 接口对象 | 0 | 0 | 保持清零（W9M-3） |
| R11 `mm.h` 局部结构体数组成员 | 464 | 464 | 未修 |
| R13 `sections.h:159` `extern char[]` 转整数 | 0 | 0 | 保持清零（W9M-2） |
| R15 `frame_address` / `return_address` | 128 / 209 | 128 / 209 | 未修；需 IR 支持 |
| 变参调用（`E-ABI-VARARGS-UNSUPPORTED`） | 0 | 0 | 保持清零（W12-A）；r13 起变参定义也支持 |
| W9L 族遗留（`_Generic` / 三元 / `typeof`） | 0 | 0 | 保持清零；`E-C11-GENERIC-NO-MATCH`、`E-C11-STATIC-ASSERT` 均为 0 |

### 4.2 本轮量出的墙（RP17 全量诊断；"首错/含"为 TU 数）

| ID | 位置 | 内核代码 | 首错 / 含 | 备注 |
|---|---|---|---|---|
| P1 | `math64.h:52` 等 | 128 位整数运算（`E-ABI-INT128-UNSUPPORTED`） | 131 / 185 | 需要 IR/后端支持；r12 首错 98，现为最宽首错墙 |
| P2 | `mm.h:1126…1272` | `E-C11-LVALUE`（同 R11 主缺口） | 126 / 464 | 123 个原 va_list 首错 TU 落到这里 |
| P3 | `stacktrace.h:96`、`ftrace.h:1177`、`blk-mq.h:801` | `__builtin_frame_address` / `__builtin_return_address` / `__builtin_prefetch` 未声明 | 75 / 128；12（+1 单例）/ 209；14 / 36 | 需要 IR 支持 |
| P4 | `irq_work.h:32`、`uio.h:376`、`bpfptr.h:18` | 匿名成员 `u_flags` / `ubuf` / bpfptr `kernel`/`user` | 28 / 215；4 / 130；10 / 179 | 未侦察 |
| P5 | `apic.h:253`、`apic.h:398…458` | `E-CHECK-MISSING-RETURN`；`__SCT__apic_call_*` 桩对象族 | 28 / 42；1 / 45（各 38–39 个 TU） | 未侦察 |
| P6 | `pci.h:625` | 数组指示符越界 | 19 / 24 | 未侦察 |
| P7 | 位置 None | `E-IR-SHAPE` | 23 / 24 | 未侦察（同 RP16） |
| P8 | `efi.h:1127` 等 | `efi.h:1127`（7/8）、`node.h:53`（5）、`filter.h:1846`（4）、`dmaengine.h:1125`（4）、`memory-tiers.h:111`（3）、`ptrace`/`hdreg.h:58`/`ipv6.h:1030`/`sha3.h:119`/`realmode.h:86`（各 2） | 未侦察 |
| P9 | 多处 | `E-TYPE-QUALIFIER-DISCARD` 假阳性（`p->field = <array of const T *>` 等） | 5 / 26 | 既有缺陷，未修（r12 报告 4.5 第 1 条） |

### 4.3 r13 引入并已修的一处缺陷

1. **`f2a7420`（W13-A `va_start` 校验修正，RP17 首轮发现）**：`d908b81` 的 `lower_va_start` 用参数槽位的最大值判断最后具名参数；`spill_addressed_params` 会给被取地址的参数分配新的栈单元槽位（高于全部参数槽位），于是 (a) 较早参数被取地址时（内核 `dev_set_name` `&dev->kobj`、`logfc`、`add_uevent_var` `&env->buf[...]`）合法的 `va_start(ap, fmt)` 被误报 `E-C11-TYPE`（RP17 首轮 3 个 TU 中招；`E-C11-TYPE` 含计数 45→48），(b) 最后具名参数本身被取地址时 `VaStart.last_param` 发射栈单元槽位，IR verify 报 `E-IR-SHAPE`，c11-emit 也会渲染错寄存器。最小复现 `snip/pva1.c`（较早参数被取地址）与 `snip/pva2.c`（最后具名参数被取地址），clang 21.1.8 rc=0，首头 r13 调试二进制 rc=1。修复：`BodyLowerer` 记录最后具名参数的名字与 0 基签名下标，`lower_va_start` 按名字校验并发射签名下标；新增两个原生运行测试。红 12 通过 / 2 失败 → 绿 14 通过 / 0 失败；全套 282 / 1929 / 0 / 4；修复后 3 个内核 TU 的 `last named parameter` 均 0 条、非忽略错误数各少 1；pva1/pva2 rc=0。首头 `3040f4a` 上的其它全部测量已作废并在 `f2a7420` 上重跑（2.3 第 8–11 条）。
2. **说明**：这是本轮改动自己引入、由 r13 自己的探针抓到并在 r13 内修掉的缺陷；RP17（`rp16 -> rp17`）`pass->fail` 为 0，`MORE other` 为 0。

### 4.4 验收矩阵（最终头 `f2a7420`，无 BROKE）

- 780 + 2 片段矩阵（`utiny-r12` 发布 → `utiny-r13` 发布）：保持通过 598、保持失败 175、**FIXED 9**（`pva1`、`pva2`、`va_03`、`va_04`、`va_08`、`va_09`、`va_10`、`va_11`、`w9s_15`）、**BROKE 0**、其它变化 0。新增的 `pva1`/`pva2` 是 2.3 第 7 条的复现片段（验收 1 在首头 `3040f4a` 上对 780 片段得 FIXED 7、BROKE 0，即无 `pva1`/`pva2` 两行，已作废）。
- 98 片段期望返回码矩阵：`utiny-r12` 对照 98/98、`utiny-r13` 98/98、`utiny-r13-dbg` 98/98，mismatch 均为 none。
- 18-TU 回归集（RP5 的 17 个通过 TU + `kernel/user`）：`utiny-r12` 与 `utiny-r13` 都是 17/17；`kernel/user` 两个二进制都是 rc=1、201 个错误（采集上限）、无 panic；r12 首错 `fs.h:2414`（`__builtin_va_start`），r13 首错前移到 `mm.h:1126`（`E-C11-LVALUE`，R11 墙）。

### 4.5 其他缺口与已知问题

1. **`E-TYPE-QUALIFIER-DISCARD` 假阳性（未修，r12 报告 4.5 第 1 条，4.2 P9）**：26 个 TU 含、5 个首错，与 RP16 相同；本轮未读码定位，最小复现不变（`kernel-l2-r12-qualifier-fp.txt`）。
2. **变参的剩余工作**：内置 VM 对 `VaStart/VaEnd/VaCopy/VaArg` 报 `E-UNSUPPORTED-FEATURE`（VM 仅作 Oracle，按设计）；`va_list` 聚合体 `va_arg` 按 ABI-CC-07 拒绝并带 help（内核诊断里 0 条）；c11-emit 的变参函数原型/定义与内建渲染已随 W13-A 实现。
3. **asm goto**：LIR 与 c11-emit 渲染（AG-3，`fix/ag1/PLAN.md`）；SPEC-STD-001 的 asm goto 条款修订。未做。
4. **c11-emit / LIR 目标文件通道的墙（EP3 实测）**：闭包或间接调用 17 个 TU（含新通过 check 的 `arch/x86/boot/printf.o`，报在函数 `io_delay`；`kernel/time/timecounter.o` 报在 `timecounter_init`）、函数指针常量指向模块外 extern thunk 1 个（`kernel/sys_ni.o`）、生成的 C 被 clang 拒绝 5 个（`arch/x86/boot/compressed/cpuflags.c` 与 `arch/x86/boot/cpuflags.c:2266` 内联汇编约束、`arch/x86/boot/string.c` 的 `<stdin>:61` `memcmp` 声明冲突、`lib/bcd.c:489` 与 `lib/math/int_pow.c:290` 的 `missing terminating '"'`）、动态文件作用域初始化式 1 个（`lib/ctype.o`）。只量未修，需立项。
5. **已知偶发竞态**：`cache_compiler_identity` 与 `native_testkit::utiny_bin` 并发 `cargo build -p utiny-cli --bin utiny` 时的 `ETXTBSY`（r12 集成首轮出现过 1 次）。本轮 4 次全量门禁（含覆盖率插桩两次）未复现；未修。
6. **r12 报告 4.5 第 6 条的三个 clang-vs-utiny 不一致**（函数值赋给指向函数指针的指针、常量语境 `void *` 乘法、`_Static_assert(g() == 1)`）本轮未重测，状态沿用 r12。
7. **已知差异（沿用 r12，未变）**：`(struct point){1,2}.y` 语法错误；数组成员初始化式不支持花括号省略；`p ? p : b`、`p == b`、`p + b`（数组与指针混用）clang 接受、utiny 拒绝且不带位置；数组 → `_Bool` / 整数的隐式转换；`typeof((T){…})` 的数组长度不随初始化式补全；`typeof` 定型器的二元合成对混合类型一律给 `int`。
8. **用户裁决的未实现项**：asm goto 的 LIR/c11-emit 渲染、`--emit obj` 无入口规格条目、16 位 realmode 目标、宿主工具清单的 libc 头文件路径、寄存器钉扎不被任何 codegen 遵守——均未实现。

### 4.6 仍红的 clang 干净片段

r13 上仍被拒绝的 clang 干净片段 **10** 个（r12 为 11 个，`w9s_15` 已通过；探针清单共 21 个，新增的 `pva1`/`pva2` 已通过）：`w9t_01`（`struct folio*` → `struct list_head*`）、`w9t_03`（`E-IR-SHAPE`）、`w9t_14` / `w9t_20`（`extern __typeof__(f) alias;`）、`w9s_07` / `w9s_08`（`(const char (*)[32])p` 抽象声明符）、`w9s_18`（数组成员作实参，同 R11）、`w9s_21`（经匿名结构的位域）、`w9m_11`（匿名 union 里的标量成员）、`w9_39`（局部槽位上限 1024）。源码与首错见 `kernel-l2-r13-snippets.txt`。

## 5. 修复提交列表

`2ac7893..integrate/l2-fixes-r13` 共 **3** 个提交（清单与改动量见证据 `kernel-l2-r13-commits.txt`，61 个文件、+2204 / −197 行）；Cargo.toml / Cargo.lock 相对 r12 无变化（diff 0 行），无新增第三方依赖。

| 提交 | 内容 | 测试目标（用例数） | 红态复核：放到父提交上失败/总数 |
|---|---|---|---|
| `d908b81` | W13-A：变参函数定义——`__builtin_va_list`（`struct __va_list_tag[1]`，24 字节、8 对齐）与 `__builtin_va_start/va_end/va_copy/va_arg`；IR v2 `MarkVariadic` + `VaStart/VaEnd/VaCopy/VaArg`、verify、VM/llvm-ir 拒绝；LIR 同名指令与 `Call.variadic_tail`；c11-emit `, ...` 签名与 clang 内建渲染；退役 `variadic_guard_fn.rs`（59 文件，+2113/−186） | `c_variadic_defs`（12）+ `ir_va_builtins`（10）+ `abi_cc07_varargs`（5）+ `c_variadic_prototypes`（4）（另改 2 个既有目标的 `variadic_tail: 0`） | 行为目标 24 / 31（7 通过 / 24 失败，`could-not-compile=0`）；`verify-red.sh` 记 INVALID（2 个既有目标在父提交上因 `variadic_tail` 字段编译失败，cargo 未运行任何测试，见 8.5） |
| `3040f4a` | docs(specs)：同步 SPEC-ABI-001（ABI-CC-07、§2.1/§9/§10/§12/§15.4、draft.30）与 SPEC-STD-001（AC-STD-NATIVE-21）对变参定义与内建的描述（2 文件，+13/−11） | — | 不适用（纯规格文档） |
| `f2a7420` | W13-A 修正（RP17）：`va_start` 的最后具名参数按签名下标校验并发射；`BodyLowerer` 记录最后具名参数名与 0 基下标；新增 2 个原生运行测试（5 文件，+103/−25） | `c_variadic_defs`（14） | 2 / 14（RED-ASSERT，父提交 `3040f4a`） |

红态复核（8.5）：`d908b81` 的 4 个行为目标在父提交 `2ac7893` 上 7 通过 / 24 失败（`could-not-compile=0`），两个既有目标因新字段编译失败；`f2a7420` 的 `c_variadic_defs` 在父提交 `3040f4a` 上 2 / 14 失败（RED-ASSERT）；`3040f4a`（纯规格文档）不适用。

## 6. 性能与体积对照表

| 轮次 | 发布二进制（字节） | 全量测试 | 行覆盖 |
|---|---|---|---|
| r8 | 24502912 | 243 / 1675 / 0 / 4 | 82.18% |
| r9 | 24645360 | 252 / 1760 / 0 / 4 | 82.28% |
| r10 | 24653760 | 258 / 1784 / 0 / 4 | 82.32% |
| r11 | 24686400 | 268 / 1831 / 0 / 4 | 82.39% |
| r12 | 24880248 | 280 / 1905 / 0 / 4 | 82.42% |
| r13 | 25037744 | 282 / 1929 / 0 / 4 | 82.44% |

| 性能项 | 数值 | 来源 |
|---|---|---|
| RP17 整轮墙钟（最终头 debug `a7bb93fd`，6 个 worker） | 57 分钟（06:01:27 → 06:58:33，810 个 TU） | 实测 |
| 单 TU 耗时（debug，全部 810 个 TU） | 中位数 24.70 秒，p90 45.20 秒，p99 61.20 秒，最大 72.8 秒（`kernel/sched/core.o`）；合计 20,257 秒（平均 25.01 秒） | 实测 |
| r13 构建 + fmt + 点名测试（最终头） | 19 秒（05:33:20 → 05:33:39：debug 构建、fmt rc=0、点名 16/16） | 实测 |
| r13 全量测试（单次调用） | 323 秒（05:33:39 → 05:39:02，282 个目标） | 实测 |
| r13 clippy（全部目标）+ 发布构建 | 40 秒（05:39:03 → 05:39:43；clippy 20 秒、release 20 秒） | 实测 |
| r13 覆盖率（单次命令） | 524 秒（05:39:43 → 05:48:39，目标目录先清空；首头 `3040f4a` 上同一命令冷页缓存 1154 秒，差异原因 UNKNOWN，推测与页缓存状态有关） | 实测 |
| 验收（98 片段 × 3 个二进制、18-TU 回归集、782 片段矩阵） | 约 12 分钟（05:49:1x → 06:01:14） | 实测 |
| 逐修复红态复核（3 个提交）+ self-check + R8 + 独立红态复核 | 46 秒（06:58:36 → 06:59:22：verify-red 43 秒，随后 self-check 与 R8 核对 3 秒）；独立行为红态复核 27 秒（07:00:31 → 07:00:58） | 实测 |
| EP3 目标文件通道探针（29 个通过 check 的 TU） | 5 秒（07:00:16 → 07:00:21） | 实测 |
| r13 卡 `va1d2` 红/绿、全套与门禁 | 红/绿 0.8 秒；全套 274 秒（05:27:33 → 05:32:07）；门禁 14 秒（05:32:22 → 05:32:35） | 实测 |
| 首头 `3040f4a`（作废，对照） | 全量门禁 300 秒、覆盖率 1154 秒、RP17 49 分 49 秒（04:24:25 → 05:14:14；中位数 22.50 秒，p90 38.00 秒，p99 50.30 秒，最大 60.5 秒，合计 17,754 秒） | 实测（`head1-3040f4a/`） |
| RP16 整轮墙钟（r12 debug，对照） | 49 分 33 秒（中位数 22.40 秒，p90 38.40 秒，p99 50.70 秒，最大 60.1 秒，合计 17,687 秒） | 实测（r12 报告） |
| r12 覆盖率（单次命令，对照） | 385 秒（暖页缓存；冷页缓存同一命令 1495 秒） | 实测（r12 报告） |

## 7. 结论

验证到 L2（部分）。

- r13（`f2a7420`）门禁实测：全量测试 282 目标 / 1929 通过 / 0 失败 / 4 忽略；行覆盖 82.44%（132,283 / 160,454，门槛 80%），函数覆盖 86.48%；clippy 与发布构建 rc=0；`cargo fmt --all -- --check` rc=0；`self-check` PASS；R8 四道门通过（8.3）。
- 前端/中端整树探针（RP17，freestanding 清单，810 个 config-l3 C TU，调试二进制 `a7bb93fd875a5a0b`）：通过 29、失败 781、0 panic、0 超时；对比 RP16（r12）28 → 29，新增通过 1（`arch/x86/boot/printf.o`，r12 首错为 `printf.c:162` 的 `va_arg` 解析错误），回退 0；其它错误减少 526 个、不变 255 个、变多 0 个。r12 最宽的墙——变参函数定义（`__builtin_va_start` 527→0、`__builtin_va_end` 527→0、`__builtin_va_copy` 3→0、`uninitialized args` 524→0）——作为错误清零；RP17 中 0 条提到 `va_list`/`__builtin_va` 的诊断，`E-ABI-VARARGS-UNSUPPORTED` 0 个 TU。189 个原 va_list 首错 TU 前移到下一层墙（123 `mm.h` LVALUE、33 128 位整数、14 `u_flags`、12 `return_address`、4 `ubuf`、1+1+1 三个单例），因此通过数只增 1。
- 本轮修复一处 r13 自己引入、被 RP17 首轮抓到的缺陷（`f2a7420`：`va_start` 最后具名参数按签名下标校验；此前按槽位最大值比较，被取地址的参数会使其误报 `E-C11-TYPE`——3 个内核 TU 中招——并让被取地址的最后具名参数触发 `E-IR-SHAPE` 与 c11-emit 错寄存器），修正后卡门禁、集成链、验收、RP17、红态复核、EP3 全部在 `f2a7420` 上重跑；首头 `3040f4a` 的测量已作废并归档。
- 验收：98 片段期望返回码矩阵三个二进制各 98/98；18-TU 回归集 r12 与 r13 都是 17/17；782 片段矩阵 FIXED 9 / BROKE 0 / 其它变化 0。
- 目标文件通道（EP3）：29 个通过 `check` 的 TU 里 5 个产出 `.o`（与 EP1/EP2 相同的 5 个、字节数一致：`capflags.o` 34,464、`misc.o` 6,800、`consolemap_deftbl.o` 1,680、`subcmd-config.o` 1,440、`empty.o` 664）；其余 24 个卡在 c11-emit / LIR：17 闭包或间接调用（含新通过的 `printf.o`，报在 `io_delay`）、1 extern thunk、5 生成的 C 被 clang 拒绝、1 动态文件作用域初始化式。
- **L2 门禁（链接产出可引导镜像）未达成**：当前最宽的墙是 128 位整数（首错 131 / 含 185）、R11 `mm.h` LVALUE（126 / 464）、`__builtin_frame_address`（75 / 128）、`apic.h:253` `E-CHECK-MISSING-RETURN`（28 / 42）、匿名成员 `u_flags`（28 / 215）、`E-IR-SHAPE`（23 / 24）、`pci.h:625`（19 / 24）、`__builtin_prefetch`（14 / 36）、`__builtin_return_address`（首错 12+1 / 含 209）、`bpfptr.h:18`（10 / 179），以及 `E-TYPE-QUALIFIER-DISCARD` 假阳性（5 / 26）与 `__init_begin`（含 369，首错 0）。
- 对 r12 报告的墙表“含”数给出勘误（`r12-walls.sh` 键截断缺陷少计 1–3 个 TU，2.4 第 2 条）。
- L3 可启动内核、L4 用户态与桌面未开始。

## 8. 验证报告

**8.1 r13 集成验收（编排者实测，最终头 `f2a7420`，2026-12-20 05:33 – 06:01）**

- 集成：`integrate/l2-fixes-r13` @ `f2a7420`（工作树 `wt/i03`；r12 `2ac7893` + 3 个 cherry-pick，线性 3 个提交、无合并提交）；卫生：Cargo diff 0 行、新增 allow/ignore 0、冲突标记 0、改动的 crate 文件超 300 行 0（`fix/v08/i13chain2.out`）；`cargo fmt --all -- --check` rc=0；点名测试 16 个目标在链首轮全部通过。
- 全量测试单次调用（`--no-fail-fast`，`fix/i13/fulltest.log`，05:33:39 → 05:39:02）：282 个目标，1929 通过，0 失败，4 忽略。
- clippy（全部目标，`-D warnings`）rc=0（20 秒）；发布构建 rc=0（20 秒），`bin/utiny-r13` sha16 `7fa114fd8a74227b`、25,037,744 字节；调试二进制 `bin/utiny-r13-dbg` sha16 `a7bb93fd875a5a0b`、53,638,184 字节（05:39:02）。
- 验收 `r13accept2`（05:49:1x → 06:01:14）：98 片段期望返回码矩阵 r12 发布 / r13 发布 / r13 调试 各 98/98；18-TU 回归集 r12 与 r13 都是 17/17；`kernel/user` 两个二进制都是 rc=1、201 错误、无 panic（首错从 `fs.h:2414` 前移到 `mm.h:1126`）；782 片段矩阵 FIXED 9 / BROKE 0 / 其它变化 0。
- r13 上仍红的 clang 干净片段 10 个（4.6，`fix/v08/w9-redlist-r13.txt`）。
- 最终头的门禁链日志是 `fix/v08/i13chain2.out`；首头 `3040f4a` 的 `i13chain.out` / `r13accept.out` 已归档到 `fix/v08/head1-3040f4a/`，作废。

**8.2 内核探针 RP17（最终头 debug `a7bb93fd875a5a0b`，810 个 TU，`stdlib=false`，06:01:27 → 06:58:33）**

- 结果：**29 通过 / 781 失败 / 0 panic / 0 超时**；通过按桶 boot 19、image 8、host 2；失败按桶 image 722、host 41、boot 12、vdso 6。
- 对比 RP16（r12）同 810 个 TU：`pass->pass` 28、`fail->PASS` 1（`arch/x86/boot/printf.o`；RP16 首错 `E-C11-SYNTAX` `arch/x86/boot/printf.c:162:25 expected expression`，即 `va_arg` 解析）、`pass->FAIL` 0、`fail->fail fewer other` 526、`same count` 255、`MORE other` 0。
- 首错分布（全部 781 个失败 TU）：`E-ABI-INT128-UNSUPPORTED` 131、`E-C11-SYNTAX` 126、`E-C11-LVALUE` 126、`E-C11-DECLARATION` 119、`E-TYPE-UNKNOWN-FIELD` 65、`E-TYPE-ASSIGN` 47、`E-PP-INCLUDE-NOT-FOUND` 41、`E-CHECK-MISSING-RETURN` 29、`E-IR-SHAPE` 24、`E-CHECK-UNINIT-READ` 21、`E-TYPE-ARRAY-INIT` 19、`E-TYPE-INCOMPLETE` 9、`E-TYPE-QUALIFIER-DISCARD` 5、`E-TYPE-CONST-WRITE` 5，其余 8 个码共 12 个 TU（`E-TYPE-BITFIELD` 2、`E-TYPE-ARRAY-LENGTH` 2、`E-UNSUPPORTED-FEATURE` 2，`E-IR-PTR-ARITH`/`E-IR-ENTRY`/`E-C11-UNDEFINED-FUNCTION`/`E-CHECK-ARRAY-BOUNDS`/`E-LOCAL-SLOT-LIMIT`/`E-TYPE-OPERATOR`/`E-TYPE-INDEX`/`E-TYPE-STRUCT-INIT` 各 1）。
- 首错聚类（image+boot 734 个 TU）见第 3 节与 `kernel-l2-r13-rp17-summary.txt`；完整聚类在 `fix/v08/rp17-cluster.txt`（只列前 40 个簇，单 TU 簇被截断）。首错位置沿用 utiny 的报告位置，定位根因以宏展开字段与 clang 干净的最小片段为准。
- 只剩 asm goto / 变参错误的 TU：**0**（与 RP16 相同）。
- 与 RP17 首轮（首头 `3040f4a`，`rp17-pre/`）对照：通过集、首错分布一致；首轮 3 个 TU 的 `E-C11-TYPE` 误报（`last named parameter`）在最终头 0 条，`E-C11-TYPE` 含计数 45（RP16 也是 45）。首轮整轮耗时 49 分 49 秒（中位数 22.50 秒，p90 38.00 秒，p99 50.30 秒，最大 60.5 秒，合计 17,754 秒）；最终头整轮 57 分钟（中位数 24.70 秒，p90 45.20 秒，p99 61.20 秒，最大 72.8 秒 `kernel/sched/core.o`，合计 20,257 秒），差异原因 UNKNOWN（未逐项测量）。

**8.3 自检与 R8 四道门（`fix/v08/selfcheck-r13.log` / `gates-r13.txt` / `evidence-r13.txt`）**

- `bash scripts/self-check.sh` 输出 `PASS: self-check`（rc=0；`schema_self_check` 4 通过、`llms_txt_sync` 5 通过）。
- 在最终头 `f2a7420` 的全量测试单次调用日志里逐个核对：Compiler Oracle（`compiler_oracle` 33 通过）、Diagnostics Quality Oracle（`rustc_diagnostics_parity` 7 通过）、Incremental/Parallel Parity（`incremental_parity` 5 通过、`v03_m5_parallel_incremental` 4 通过）、Frontend SPI Contract（`frontend_spi_contract` 4 通过），以及 `compiler_cli` 14、`pure_compiler_cli_contract` 3、`ir_vm` 23、`fixture_known_red_ratchet` 2，全部 0 失败。

**8.4 覆盖率门禁（AGENTS.md 原样单次命令，05:39:43 → 05:48:39，524 秒，目标目录先清空）**

- rc=0；插桩下 282 个目标、1929 通过、0 失败、4 忽略，与未插桩全量门禁一致（`could-not-compile=0`）；行覆盖 132,283 / 160,454 = **82.44%**（门槛 80%），函数覆盖 6,499 / 7,515 = 86.48%，1060 个 profraw（`fix/i13/lcov-r13.info`）。
- 按 crate 的行覆盖见 `kernel-l2-r13-coverage.txt`（从 lcov 汇总；门槛是工作区整体）。

**8.5 逐修复红态复核（`fix/v08/red-recheck-r13.txt` / `red13-behavioral.txt`，最终头 `f2a7420`）**

- `verify-red.sh 2ac7893 integrate/l2-fixes-r13`：`checked=2 red-assert=1 red-compile=0 not-red=0 invalid=1`，`checkout errors recorded: 0`。
- `d908b81`（W13-A 功能）：`rc=101 INVALID | results=0 passed=0 failed=0 ignored=0 could-not-compile=1`。原因：该提交同时把两个既有测试目标（`tests/backend_c11_emit.rs`、`tests/lir_p2_3_passes_c_core.rs`）改成使用新 LIR 字段 `Call.variadic_tail`，它们在父提交 `2ac7893` 的源码上编译失败，cargo 因此未运行任何目标（编译错误不是行为红态）。独立红态复核（`r13-red-independent.sh`，把该提交的 4 个行为测试文件放到父提交源码上）：`results=4 passed=7 failed=24 ignored=0 could-not-compile=0`——`abi_cc07_varargs` 3 通过 / 2 失败、`c_variadic_defs` 1 / 11、`c_variadic_prototypes` 3 / 1、`ir_va_builtins` 0 / 10；全部是断言失败（`ir_va_builtins` 经 serde JSON 断言指令标签，故能在旧源上编译）。与卡阶段红态（`fix/va1d/red-1.log`）一致。
- `3040f4a`（docs(specs)）：`NO-TEST-FILES`，不适用（纯规格文档）。
- `f2a7420`（W13-A 修正）：`parent=3040f4a |c_variadic_defs| rc=101 RED-ASSERT | results=1 passed=12 failed=2 ignored=0 could-not-compile=0`；失败的 2 个用例为 `va_start_accepts_the_last_named_parameter_when_an_earlier_one_is_addressed` 与 `va_start_accepts_an_addressed_last_parameter`。

**8.6 用户裁决记录**

r12 报告 8.6 的条目沿用；本轮新增 0 条。已裁决且本轮实现：变参函数定义（VA-1 D 片 / W13-A，`d908b81`/`3040f4a`/`f2a7420`）。已裁决未实现：asm goto 的 LIR 与 c11-emit 渲染（AG-3，`fix/ag1/PLAN.md`）、`--emit obj` 无入口规格条目、16 位 realmode 目标、宿主工具清单的 libc 头文件路径、寄存器钉扎不被任何 codegen 遵守。

**8.7 分支与仓库状态**

`verify/linux-7.3.8-tinycore-17.1` 由 `43fb396`（r12 报告）前进到合并提交（`integrate/l2-fixes-r13` @ `f2a7420` 并入验证分支）再加本报告提交；标签 `l2-r13`（annotated）打在报告提交上，`l2-r12` 是它的祖先。没有 push；`main` 仍是 `9d0e22b`；F: 主检出只接收分支引用与标签。

**8.8 证据清单（仓库内 `docs/acceptance/evidence/`，均为小体积文本）**

| 文件 | 内容 |
|---|---|
| `kernel-l2-r13-fulltest-summary.txt` | 全量测试单次调用的全部 `Running` / `test result` 行 + 汇总 |
| `kernel-l2-r13-commits.txt` | r12..r13 提交清单（3 条）与改动量 |
| `kernel-l2-r13-acceptance.txt` | 98 片段矩阵、18-TU 回归集、782 片段矩阵（`r13accept2.out` + `accept-r13-summary.txt`） |
| `kernel-l2-r13-rp17-summary.txt` | RP17 汇总、聚类（对 RP16）、逐 TU 迁移、耗时 |
| `kernel-l2-r13-selfcheck.txt` | 自检、R8 四道门、二进制身份 |
| `kernel-l2-r13-coverage.txt` | 规范单次覆盖率运行 + 按 crate |
| `kernel-l2-r13-red-recheck.txt` | 逐修复红态复核 + `d908b81` 的独立行为红态复核 |
| `kernel-l2-r13-snippets.txt` | r13 上仍红的 clang 干净片段 |
| `kernel-l2-r13-walls.txt` | RP16 → RP17 全量诊断含计数与 by_code（更正后的 RP16 列） |
| `kernel-l2-r13-emit-probe.txt` | EP3 目标文件通道探针 |
| `kernel-l2-r13-card.txt` | 卡 `va1d`/`va1d2` 的提交说明、红态、预门禁与全套、门禁输出、`va_start` 复现与内核 TU 复测 |
| `kernel-l2-r13-movement.txt` | RP16 → RP17 迁移细节：va_list 首错族的去向、新错误种类、首错码分布 |

仓库外证据位置：集成门 `fix/i13/{build,named,fulltest,clippy,release,coverage-canonical}.log`、`fix/i13/lcov-r13.info`、`fix/i13/cherry-*.log`、`fix/v08/i13chain2.out`；首头归档 `fix/v08/head1-3040f4a/`（`i13chain.out`、`r13accept.out`、首轮 `rp17-*` 与 `r13-emit.*`）与 `/home/admi/utiny-work/rp17-pre/`；卡 `fix/va1d`、`fix/va1d2`（红绿、全套、门禁、`probe.txt`、`msg-*.txt`）、`fix/v08/va1d-*.out`；RP17 目录 `/home/admi/utiny-work/rp17/`（`res/*.json`、`diag/*.out`）、聚类 `fix/v08/rp17-cluster.txt`、`fix/v08/rp17-facts.txt`、`fix/v08/rp17-walls.txt`、`fix/v08/rp17-movement.txt`、链输出 `fix/v08/r13probe.out`；验收 `fix/v08/r13accept2.out`、`fix/v08/accept-r13-summary.txt`；EP3 `fix/v08/r13-emit.txt/.jsonl`；片段清单 `fix/v08/w9-redlist-r13.txt`；独立红态 `fix/v08/red13-behavioral.txt/.log`；编排脚本 `D:\Temp\utiny-orch\*.sh`。

**8.9 EP3：目标文件通道（最终头发布二进制 `7fa114fd8a74227b`）**

- 做法：对 RP17 里通过 `check` 的 29 个 TU，逐个执行 `utiny build --emit obj --target native --target-triple x86_64-unknown-linux-gnu --backend c11-emit --cc-arg -O0 --safety-checks off`（无入口，用户已追认该语义）；耗时 5 秒。
- 结果：**产出目标文件 5 / 29**：`arch/x86/kernel/cpu/capflags.o`（34,464 字节）、`arch/x86/lib/misc.o`（6,800）、`drivers/tty/vt/consolemap_deftbl.o`（1,680）、`scripts/mod/empty.o`（664）、`tools/objtool/libsubcmd/subcmd-config.o`（1,440）。与 EP1/EP2 的 5 个相同、字节数一致；新通过 check 的 `arch/x86/boot/printf.o` 没有产出对象。
- 失败 24 个，按原因：
  1. **17 个** `E-NATIVE-UNSUPPORTED-INST`：c11-emit 不能下降闭包或间接调用 / 函数值——`arch/x86/boot/printf.o` 报在函数 `io_delay`，`kernel/time/timecounter.o` 报在 `timecounter_init`，其余为既有 boot TU 的 `io_delay` / `in_idx` 头文件内联形状。
  2. **1 个** `E-NATIVE-UNSUPPORTED-INST`：函数指针常量指向模块外的 extern thunk（`kernel/sys_ni.o`）。
  3. **5 个** `E-NATIVE-TOOLCHAIN-FAILED`：下游 clang 拒绝了生成的 C——`arch/x86/boot/compressed/cpuflags.c` 与 `arch/x86/boot/cpuflags.c:2266`（内联汇编约束）、`arch/x86/boot/string.c`（`<stdin>:61` `conflicting types for 'memcmp'`）、`lib/bcd.c:489` 与 `lib/math/int_pow.c:290`（`warning: missing terminating '"' character`，字符串字面量转义）。
  4. **1 个** `E-LIR-UNSUPPORTED-INST`：动态文件作用域全局初始化式（`lib/ctype.o`）。
- 结论：L2 的“链接”门前，前端/中端墙之后还有 c11-emit / LIR 的墙；本轮只量不修，立项见 4.5 第 4 条。

**8.10 UNKNOWN 与保留意见汇总**

- 内置子代理通道故障的原因 UNKNOWN；工人根会话本轮失效的原因 UNKNOWN（无法从本机会话侧观测）。
- TinyCore 根文件系统落盘路径 UNKNOWN；r2–r7 的全量测试目标数与覆盖率沿用 r8 报告的 UNKNOWN。
- `.wslconfig` 的 `autoMemoryReclaim=disabled` 是否被 WSL 3.0.5.0 真正采用 UNKNOWN（沿用 r12 的保留意见）。
- 覆盖率单次命令在首头 `3040f4a` 上 1154 秒、在最终头 `f2a7420` 上 524 秒，差异原因 UNKNOWN（未逐项测量；推测与页缓存状态有关）；RP17 首轮 49 分 49 秒、最终头 57 分钟，差异原因 UNKNOWN（最终头运行期间 `/proc/loadavg` 为 6–8）。
- P4（`bpfptr.h:18` 匿名结构体成员）、P7（`E-IR-SHAPE` 23 个首错 TU）、P5（`__SCT__` 族、`apic.h:253`）、P3 的 `__init_begin`、P6（`pci.h:625`）的真实出错位置或根因 UNKNOWN；P9（`E-TYPE-QUALIFIER-DISCARD` 假阳性）的根因未读码定位（仅最小复现确认是数组退化类型模型缺陷）。
- P1（128 位整数）需要的 IR/后端设计未定；R15（`__builtin_frame_address`/`__builtin_return_address`）的 IR 支持设计未定。
- r12 报告 4.5 第 6 条的三个 clang-vs-utiny 不一致本轮未重测。
- RP17 的 `rp17/diag/*.out` 每 TU 上限 1024 条错误、`rp17/res/*.json` 的 `other` 上限 60 条；"含"计数来自全量诊断，首错分布来自 `res/*.json` 与全量诊断两种口径（本报告首错分布取全量诊断重算，二者一致）。
- 8.4 的覆盖率按 crate 明细本轮未在报告正文展开，见证据文件。