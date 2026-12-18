# L2 真实规模验证报告（Linux 7.3.8 + TinyCore 17.1）· r8 · 2026-12-19

- 集成对象：`integrate/l2-fixes-r8` @ `2cd3f65`（验证分支 `verify/linux-7.3.8-tinycore-17.1` 由 `3d67fae` 快进至此）；r7→r8 共 12 个提交，`3d67fae..integrate/l2-fixes-r8` 共 114 个提交。
- 事实来源：编排者底稿 `/home/admi/utiny-work/fix/v08/facts.md`（2026-12-19 02:30）、`facts-auto.txt` 及第 8 节列出的证据；本报告不引入底稿之外的数字。标注沿用底稿：**实测**＝编排者脚本量过；**推断**＝有旁证但未直接量；**卡自报**＝来自修复卡回报、编排者未逐项复核。

> **L2 门禁（链接产出可引导镜像）未达成。** 决定性阻断：`asm goto`（RP10 中 655 个 TU 首错）、变参函数（20 个 TU 首错）、32 位目标缺失；均待用户裁决（见第 8 节）。L3、L4 未开始。

## 1. 环境基线表

| 项 | 值 | 来源 |
|---|---|---|
| 宿主 | Windows 10.0.26300 x64，24 逻辑核，15 GB 内存 | 实测 |
| Linux 环境 | WSL2 发行版 `Ubuntu` 26.04.1，用户 `admi`；VHD 在 C: 盘（已设 sparse）；ext4 根 1007 GB，报告时剩 722 GB | 实测 |
| Windows D: 盘 | 201 GB，报告时剩 6.1 GB（97%）；编排脚本在 `D:\Temp\utiny-orch\`（约 400 个脚本，合计不到 2 MB） | 实测 |
| Rust 工具链 | rustc 1.99.1（Rust 2024；`RUSTUP_TOOLCHAIN=1.99.1`。默认的 1.100.1 会让无关测试失败） | 实测 |
| 本机 C 编译器 | Ubuntu clang 21.1.8（`/usr/bin/clang`，经 `ccshim` 让 `cc` 指向它）；gcc 15.2 仅作对照基线 | 实测 |
| 覆盖率工具 | cargo-llvm-cov 0.9.4 | 实测 |
| 构建环境变量 | `CARGO_BUILD_JOBS=4`（集成 6）、`CARGO_PROFILE_DEV_DEBUG=0`、`CARGO_PROFILE_TEST_DEBUG=0`、`CARGO_PROFILE_RELEASE_DEBUG=0`，每棵树单独 `CARGO_TARGET_DIR` | 实测 |
| 仓库 | 主检出 `F:\workSpace-self\UTinyCompiler`（`main` @ `9d0e22b`，未动）；ext4 克隆 `/home/admi/utiny-work/UTinyCompiler`；验证分支 `verify/linux-7.3.8-tinycore-17.1` @ `3d67fae` → 快进到 r8 | 实测 |
| 被测对象 | Linux 7.3.8 源码树；gcc 基线树 `/home/admi/utiny-work/kernel-baseline/linux-7.3.8`（tinyconfig）与 `/home/admi/utiny-work/kernel-l3/build-l3`（config-l3）；TinyCore 17.1 | 路径实测；TinyCore 根文件系统的落盘路径 UNKNOWN（可 `ls /home/admi/utiny-work` 后补） |
| 内核构建口径 | `clang -std=gnu11 --target=x86_64-linux-gnu`，三个强制包含（`compiler-version.h`、`compiler_types.h`、`kconfig.h`），全部在探针清单的 `forced_includes` 里 | 实测 |

## 2. 编排台账

### 2.1 集成轮次（r1 为 `integrate/l1-fixes` @ `f2fbad4`，2026-12-16 16:38，属此前报告范围；自动采集见 `facts-auto.txt`）

| 轮次 | 头提交 | 发布二进制（字节 / sha16） | 全量测试（目标/通过/失败/忽略） | 行覆盖 |
|---|---|---|---|---|
| r2 | `12f211a` | 23927536 / `6eaa698516042392` | UNKNOWN | 82.40%（`fix/i02/lcov.info`） |
| r3 | `01edd27` | 24387520 / `566d8b1166e342a4` | UNKNOWN | UNKNOWN |
| r4 | `30eebdb` | 24405992 / `6f1bee0d387ca426` | UNKNOWN | 80.02%（`fix/i04/lcov-r4.info`） |
| r5 | `e15325b` | 24451856 / `8b6a328199e43de3` | 1534 / 0 / 4（目标数 UNKNOWN） | 82.09%（`fix/i05/lcov-r5.info`，带保留意见：191 个需要拉起 utiny 的测试在该次拆分跑法下失败，机制见 2.4 第 3 条） |
| r6 | `03098e9` | 24471024 / `5f29eaf1c3763b0f` | UNKNOWN | 未测（UNKNOWN） |
| r7 | `448fb33` | 24484744 / `e7eabf48ede67b0a` | 235 / 1602 / 0 / 4 | 未测（UNKNOWN） |
| r8 | `2cd3f65` | 24502912 / `c0a99f530c65e43d` | 243 / 1675 / 0 / 4（2026-12-19 02:24，单次调用求和） | **82.18%**（129,490 / 157,577；AGENTS.md 原样的单次 `cargo llvm-cov`，292 秒，插桩下同样 243 / 1675 / 0 / 4；`fix/v08/lcov-r8.info`） |

### 2.2 第八波修复卡台账（2026-12-18 夜 – 12-19）

| 卡 | 调用上限 | 实际调用 / tokens | 结果 |
|---|---|---|---|
| W5-Q | UNKNOWN | 145 / 23.2M | `bd313cc` → amend 为 `22196c9`（规格与提交说明含错误事实） |
| W5-P | UNKNOWN | 34 / UNKNOWN | `4ca6a5b` → amend 为 `f1eb0fc` |
| W5-P2 | UNKNOWN | UNKNOWN | `63a3800` |
| W5-O | UNKNOWN | UNKNOWN | 未提交，编排者接管 |
| W5-O2 | UNKNOWN | 44 / UNKNOWN | `e242b22` |
| W5-R | UNKNOWN | UNKNOWN | 嵌套指定初始化一半没编译过，搁置（`/home/admi/utiny-work/fix/w5r/saved/`） |
| W5-R2 | — | 编排脚本 | `9683b75` → 两次 amend → `69754da` |
| W5-L / W5-L2 | UNKNOWN | 33 / 37（合计） | `12850d5` |
| W5-S / W5-S2 | UNKNOWN | 30（S2）/ UNKNOWN | `7628cfc` |
| W5-T | UNKNOWN | UNKNOWN | `9949b88`，带回归（见 2.3 事件 1） |
| W5-T2 | 16 | 16 / 0.66M | `49d3090`；用满预算后没读自己的输出，编排者全部重测 |
| W5-U | 24 | **108** / 22.09M | `b1cfd27`；超出上限 4.5 倍；性能结论是推断，实测差 25 倍（见 2.3 事件 3） |
| W5-U2 | — | 编排脚本 | `7177063`（r8 分支上为 `2cd3f65`） |

### 2.3 第八波过程事件（如实）

1. **W5-T 回归**：TU 内有前置错误时，后面的函数体以"不生成 IR"的模式下降，每个循环的 continue 目标都是 `None`，W5-T 把它读成"没有循环"，每个 `continue` 都误报 `E-C11-LOOP-CONTROL`（不可达代码同样）。expat 已知红夹具 5 → 7；r8 首次全量测试在第 121 个目标停下；带回归的发布二进制已删除；RP10 首次运行停止并丢弃 73 条结果。W5-T2 修复后重跑。
2. **默认缓存不校验编译器身份**：换编译器后仍返回旧产物和旧的"干净"结果。由此产生过一次错误结论（"原生通道 const 数组长度缺陷"），相关规格与提交说明已更正；W5-U + W5-U2 修复。
3. **W5-U 首版的开销**：把身份定义成整个可执行文件的 SHA-256，debug 构建（52 MB）每次进程启动约 750 毫秒（实测：热缓存 check 3 → 757 毫秒；expat 夹具 1.36 → 2.13 秒；`frontend_spi_contract` 不到 1 秒 → 5 秒）。卡用发布版 `sha256sum` 代理后推断"进程内 20–30 毫秒"（推断），没有实测自己的 debug 二进制。W5-U2 改为一次 stat。
4. **内核清单 `stdlib=true`**：RP5–RP9 的 818 份全部如此，而内核是 freestanding；RP10 起订正为 `false`。
5. **规格条目与证据指针错误**：W5-T2 的 AC-STD-NATIVE-25 三处更正（`c38a184`）：条目原写"维持既有拒绝"，实测 r7 对无循环的 switch 里的 `continue` 是静默接受（rc=0），W5-T 起才拒绝，属行为收紧；卡引用的 `ratchet.txt` 是红态不是绿态证据；两个 UNKNOWN 形态已补测。

### 2.4 核验与作废记录（如实）

1. **红态复核首版作废**：每轮拷进工作树的测试文件没有清理，切换父提交的 checkout 被静默拒绝而脚本没检查返回码，结果所有提交都测在了 r7 上，80 秒"查完"并报 11/11 红。作废后重写重跑（见 8.5）。
2. **覆盖率运行脚本首版作废**：不论成败都返回 0，驱动脚本据此写完成标记——汇总阶段只有 1.89%（只跑完 lib/bins）却被标记完成；另有批次文件名对不上（`batch-01.txt` 被找成 `batch-batch-01.txt`）。作废后改为把各阶段返回码传出并修正文件名，重跑。
3. **拆分覆盖率跑法作废**：插桩运行下 243 个目标里有 56 个测试失败（第 1 批 33 个、第 2 批 23 个；未插桩全量门禁 1675 通过、0 失败，通过数正好差 56），第 1、2 批没有完成标记，但汇总照样运行并以 82.00% 返回 0。该 82.00% 只说明跑过的测试覆盖率够，不代表整套测试在插桩下是绿的，不能作为门禁结果。根因（实测）：这些测试运行时若发现被拉起的 utiny 二进制比测试程序旧，会嵌套执行 `cargo build -p utiny-cli --bin utiny`，然后到 `<目标目录>/llvm-cov-target/debug/utiny` 取二进制；拆分跑法里嵌套构建写到了 `<目标目录>/debug/utiny`，于是 `spawn utiny: NotFound`。目标目录热起来后单独重跑该目标是 2/2 通过。r5 那次 191 个 spawn 型测试失败的保留意见与此同型。产物已改名 `cov08/lcov-split-invalid.info` 并附 `INVALID.txt`。教训：覆盖率门禁一律跑 AGENTS.md 原样的单次命令，并把插桩下的通过/失败数与未插桩全量门禁逐项核对，不能只看百分比。

### 2.5 更早轮次调用数（编排者记录）

W4-B 212 次、零提交；2026-12-18 一个小修复卡 627 次（85M tokens）、一个集成卡 638 次（196M tokens），上限都是 110；W5-H 在上限 10 和 8 的两轮里又用了 66 次（13M tokens）；W5-I 112 次（上限 40，15M tokens）；K-11 与 W5-K1 停在 30/30，W5-M 停在 33。全目标的 tokens 总量 UNKNOWN（没有集中记账）。

## 3. 分级进度表

| 级别 | 状态 | 依据 |
|---|---|---|
| L0 环境探测与基线复现 | 完成 | 第 1 节环境表；gcc 基线树与 config-l3 内核（细节不在本底稿范围，见 `docs/verification/` 与既有报告） |
| L1 单 TU 压力探测 | 完成 | K 系列缺口清单与最小复现（`/home/admi/utiny-work/fix/k35p/REPROS.md` 等） |
| L2 整树接入 | **部分** | 前端/中端：config-l3 的 810 个 C TU（探针清单）r3–r5 通过 17 个，r8 通过 21 个（RP10，freestanding 清单，0 panic / 0 超时）；**链接产出可引导镜像：未达成** |
| L3 可启动内核 | 未开始 | 被 L2 门禁与第 8 节待裁决项阻断 |
| L4 用户态与桌面 | 未开始 | 同上 |

整树首轮参照（2026-12-14，`docs/acceptance/kernel-l2-tree-report.md`）：33,272 个 TU、67 通过（0.20%）。

L2 门禁未达成的阻断（按规模排序，实测）：

1. `asm goto`（`arch/x86/include/asm/cpufeature.h:99`）：r5 上 810 个 TU 里 568 个以它为首错；r7 的 167 个非 asm TU 里 83 个；r8（RP10，freestanding 清单）655 个，另有 23 个 TU 不以它为首错但前 100 条错误里含它。解析期即拒绝，所在 TU 即使函数未被引用也失败。需要用户裁决。
2. 变参函数（`_printk` 一族）：`E-ABI-VARARGS-UNSUPPORTED`；RP10 里 20 个 TU 以它为首错（18 个在 `arch/x86/include/asm/alternative.h:114`）。需要用户裁决。
3. 32 位目标：`arch/x86/boot/compressed` 是 32 位代码，现有目标只有 `utiny-vm64-v2` / x86_64 三元组。
4. 其余编译器缺口见第 4 节。

## 4. 缺口清单（均未派卡）

编译器缺口（实测，除标注外）：

1. `asm goto` —— L2 的决定性阻断，待裁决。
2. 变参函数调用（K-20）—— 待裁决。
3. 32 位目标 —— L3 必需，待裁决。
4. 嵌套指定初始化 `.a.b = v`（`filter.h:1846`，4 个 TU）。
5. `E-IR-CAST`：`"0"[0] <= c` 被拒（wp13）。
6. 定值分析漏报：循环体可能零次执行时，循环后读取不报 `E-CHECK-UNINIT-READ`（wp03）。
7. `E-IR-PTR-ARITH`：`boot/compressed/string.o` 的指针排序比较。
8. union 的具名位域作为直接成员：clang `v.all = 0x10005` 得 0x5，带符号 3 位 `w.s = 4` 得 -4；utiny 需要真正的位域语义。
9. `v.b.a = 1`（ww30，`lower_field_ptr_from_ptr.rs:102`）。
10. `typedef struct { long x; } T __attribute__((__aligned__)); T a[2];` utiny 接受，clang 拒绝（ao08）。
11. 相同内容的字符串字面量不做地址池化（clang 池化）。
12. 每个墙只涉及 1 个 TU 的长尾约 40 个。
13. `_Alignof(表达式)` 不支持；严格 profile（c11/0.3）不支持 `typeof`。
14. `static __auto_type`；文件作用域 `__auto_type` 推导为 long 时 c11-emit 渲染成非法 C；重名匿名成员；`typeof` 内嵌套语句表达式；`bvec.h:174`、`bpf.h:569`；`apic.h:428` static_call；透明 union 在 VM 无输出；位域成员级 packed；裸 `__uint128`；llvm-ir 路由三项；`printf` 多变参；按值聚合跨 C ABI；位域结构体全局初始化；间接调用缺口。（推断：来自探针首错与卡回报，未逐条最小复现。）

已记录的已知差异（行为与 clang 不同）：非常量 `case` 标签被接受并在运行期求值；带内建调用的块作用域数组变成 VLA；负数字面量实参的静态初始化式仍被拒；文件作用域内建调用初始化、可变文件作用域全局在原生通道 `E-LIR-UNSUPPORTED-INST`；函数指针与 0 比较；抽象声明符；typedef 顶层 const 不强制；块作用域不能遮蔽；extern 不定长数组占位；`sizeof s` 无括号；未知转义静默接受；cpreproc 在引号外有 4 处 Latin-1 码点；struct 成员位置的 `(属性 *成员名)`；诊断位置落在预处理后文本的字节偏移上会错位（expat 的 6732 报成 6730）。

预处理器异常（不阻塞，根因 UNKNOWN）：首目录里放重复头文件时 utiny 返回 rc=0，但丢弃该次包含的宏与诊断。

接入项（不是编译器缺陷，L3 前要解决）：`relocs` 等 3 个宿主工具 TU 需要 glibc 头文件，清单不接受根外路径；vdso 两个 TU 缺 `lib/vdso/*.c` 头文件路径。

保留意见：

- r6、r7 两轮没有测覆盖率（AGENTS.md 命令区的覆盖率门禁在这两轮没有真实结果）。
- r5 的覆盖率 82.09% 带保留意见（见 2.1）；r5 那次 191 个 spawn 型测试失败与拆分跑法的 56 个失败同型（实测：r5 的拆分跑法日志 `/home/admi/utiny-work/fix/i05/logs/cov2-batch-01..04.log` 里是同一处 `tests/abi_cc12_parallel_determinism.rs:67` 的 `spawn utiny: NotFound`，四个批次分别失败 33、52、66、143 个测试；根因见 2.4 第 3 条）。
- 2026-12-19 01:00 之前未带 `--cache-dir` 的原生通道读数都可能是陈旧缓存；受影响的结论已用全新缓存重测，未重测的个别读数 UNKNOWN。

## 5. 修复提交列表

`3d67fae..integrate/l2-fixes-r8` 共 **114** 个提交（完整清单见证据 `docs/acceptance/evidence/kernel-l2-r8-commits.txt`）；r7→r8 共 12 个，逐条由编排者用自己的脚本复核（值对照 clang：VM 通道 + c11-emit 原生通道、全新缓存目录；98 片段期望返回码矩阵；真实内核 TU；已知红夹具棘轮）：

| r8 提交 | 卡 | 内容 | 验收要点 |
|---|---|---|---|
| `e6ec754` | W5-Q `22196c9` | freestanding 下 `sprintf` 一族保留 TU 内声明；运行期 `__builtin_mem*` 下降为同名调用 | 新增 2 个内核 TU（cpucheck.o、regs.o）；卡的首版规格与提交说明含错误事实，已 amend 更正 |
| `38eac4f` | W5-P `f1eb0fc` | break/continue 在定值分析里是路径终结符 | 新增 1 个内核 TU（boot/string.o）；提交说明含错误归因，已 amend |
| `31474cf` | W5-P2 `63a3800` | 循环出口的定值状态只合并可达出口 | 条件恒真的循环仍不合并出口（已知缺口，写进 AC-24） |
| `71e0e90` | W5-O2 `e242b22` | 裸 `aligned` 属性 = 最大有用对齐（16） | ao01–ao09 九个片段对 clang；`T a[2]`（ao08）utiny 接受而 clang 拒绝，记为缺口 |
| `1a4fd73` | W5-R2 `69754da` | 不定长 `char` 数组长度取整个字符串字面量串 | cc1 等片段原生通道由 3 变为 clang 的 6；嵌套指定初始化的另一半没做完，搁置在 `/home/admi/utiny-work/fix/w5r/saved/` |
| `9a260b3` | W5-L2 `12850d5` | `typeof(<内建调用>)` | tl01–tl10 对 clang |
| `4dfe812` | W5-T `9949b88` | switch 里的 `continue` 跳到最内层循环的继续点 | wp15：utiny 9 → clang 的 1（修复前 VM 与原生两通道同错）；但引入回归（见 2.3 事件 1） |
| `e5c0fc2` | W5-T2 `49d3090` | `continue` 只认真循环：TU 内有前置错误或代码不可达时不再误报 `E-C11-LOOP-CONTROL` | expat 已知红夹具由 7 回到 5；e6/e7/e9/e12f/e13a–e13e 与 r7 对照一致（e13e 例外：clang 报 2 个错、W5-T2 报 2 个、r7 漏报 1 个）；补测 t2a–t2g 七个形态两通道全对，r7 全错 |
| `c38a184` | 编排者（文档） | AC-STD-NATIVE-25 三处更正 | 见 2.3 事件 5 |
| `727c0b6` | W5-S2 `7628cfc` | `MarkReadonly` 的操作数在 InstructionV2→LIR 提升里被消费 | 十五个片段两通道对 clang（修复前原生通道段错误/陷阱） |
| `48587a7` | W5-U `b1cfd27` | 所有增量缓存键混入编译器身份 | 功能正确（矩阵 98/98、七个目标 55 用例、换编译器后缓存不命中），但实现不可接受（见 2.3 事件 3） |
| `2cd3f65` | W5-U2 `7177063`（编排脚本） | 身份改为"可执行文件长度 + 修改时间"，一次 stat | 热缓存 check 中位数 2 毫秒（W5-U 首版 757 毫秒）；红态 `fix/w5u2/red.txt`、绿态 `fix/w5u2/green.txt`；`v4/rt` 运行时对象缓存已审计（键含内嵌 C 源摘要，无需身份） |

红态复核摘要（详见 8.5）：r7..r8 的 11 个带测试的提交，其新增或修改的测试放回各自父提交（源码取父提交、测试取修复）全部失败，没有"没红"的提交。

## 6. 性能与体积对照表

| 轮次 | 发布二进制（字节） | 全量测试 | 行覆盖 |
|---|---|---|---|
| r2 | 23927536 | UNKNOWN | 82.40% |
| r3 | 24387520 | UNKNOWN | UNKNOWN |
| r4 | 24405992 | UNKNOWN | 80.02% |
| r5 | 24451856 | 1534 / 0 / 4（目标数 UNKNOWN） | 82.09%（带保留意见） |
| r6 | 24471024 | UNKNOWN | 未测（UNKNOWN） |
| r7 | 24484744 | 235 / 1602 / 0 / 4 | 未测（UNKNOWN） |
| r8 | 24502912 | 243 / 1675 / 0 / 4 | 82.18%（129,490 / 157,577） |

r8 二进制（实测）：debug `6af2372b4e764ef0` 52,567,184 字节；发布 `c0a99f530c65e43d` 24,502,912 字节。

| 性能项 | 数值 | 来源 |
|---|---|---|
| 单 TU 耗时（debug，RP7 的 810 条记录） | 中位数 12.4 秒，p90 25.5 秒，最大 42.8 秒 | 实测 |
| 单 TU 耗时（debug，RP9 的 167 条） | 中位数 13.9 秒，p90 29.5 秒，最大 49.0 秒 | 实测 |
| RP10 整轮墙钟 | 45 分钟（02:33:19 → 03:18:47，810 个 TU，6 个 worker） | 实测 |
| RP7 整轮墙钟 | UNKNOWN（分块可续跑） | — |
| r8 全量测试（单次调用） | 约 4 分钟（02:20:16 → 02:24:22，243 个目标） | 实测 |
| r8 覆盖率（单次命令） | 292 秒（03:38:19 → 03:43:25，目标目录先清空） | 实测 |
| W5-U 首版缓存身份开销 | 热缓存 check 3 → 757 毫秒；expat 夹具 1.36 → 2.13 秒；`frontend_spi_contract` 不到 1 秒 → 5 秒 | 实测 |
| W5-U2 一次 stat | 热缓存 check 中位数 2 毫秒 | 实测 |
| 整树首轮（2026-12-14）参照 | 33,272 TU，67 通过（0.20%），墙钟约 106 分钟、约 5.2 TU/s，峰值内存 UNKNOWN | 实测（`docs/acceptance/kernel-l2-tree-report.md`） |

## 7. 结论

验证到 L2（部分）。

- r8（`2cd3f65`）门禁实测：全量测试 243 目标 / 1675 通过 / 0 失败 / 4 忽略；行覆盖 82.18%（129,490 / 157,577，门槛 80%）；`self-check` PASS；R8 四道门通过（见第 8 节）。
- 前端/中端整树探针（RP10，freestanding 清单，810 个 config-l3 C TU）：通过 21、失败 789、0 panic、0 超时；对比 RP7（r5）17 → 21，回退 0。
- **L2 门禁（链接产出可引导镜像）未达成**：`asm goto`（655 个 TU 首错）、变参（20 个 TU 首错）、32 位目标缺失，待用户裁决。
- L3 可启动内核、L4 用户态与桌面未开始。

## 8. 验证报告

**8.1 r8 集成验收（编排者实测，2026-12-19 02:15–02:32）**

- 集成：`integrate/l2-fixes-r8` @ `2cd3f65`；clippy（全部目标，`-D warnings`）rc=0；发布构建 rc=0；Cargo 相对 r7 无清单变化（diff 0 行）。
- 全量测试单次调用：243 个目标，1675 通过，0 失败，4 忽略（02:20:16 → 02:24:22）；具名测试（W5-T2、W5-S2、W5-U、W5-U2 的测试目标 + 已知红夹具棘轮）19 个目标全部通过（`fix/i08/named3.log`）。
- 98 片段期望返回码矩阵：r7 发布 98/98、r8 发布 98/98、r8 debug 98/98，mismatch 均为 none。
- 18-TU 回归集（RP5 的 17 个通过 TU + `kernel/user`，每轮集成都重跑）：三个二进制（r7 发布、r8 发布、r8 debug）全部 17/17；`kernel/user` 三个都是 rc=1、201 个错误、无 panic，首错 `cpufeature.h:99` asm goto。
- 第八波值对照（r8 发布，全新缓存，clang 21.1.8 `-std=gnu11 -O0` 的程序退出码）：ww45、wp02、wp19、wp03、wp14–wp16、wq01、wq02、wq04、wq05、t2a–t2f、wp07、fq01、fq02、ww40、ww41、ww44、ao01、ao03–ao06、ao09、cc1–cc5、cc7a、s6、tl01–tl03、tl05、tl08 的 VM 值与原生通道退出码等于 clang；wq03、t2g、tl07 与 clang 同样拒绝。已知差异照旧：ww20 与 fq04（变参，`E-ABI-VARARGS-UNSUPPORTED`）、ww21（VM 通道链接失败：外部符号未定义；原生通道 rc=0 与 clang 相同）。
- 定值分析比 clang 默认更严（不是误报）：wp06 clang 默认不警告、加 `-Wconditional-uninitialized` 才报，r7 静默通过，r8 报 `E-CHECK-UNINIT-READ`；wp08 r7 报 1 个变量，r8 报 2 个，clang 两个警告。
- 缓存身份按值验证（debug 与发布二进制，02:15 与 02:30，结果相同）：缓存先由 r7 写入；修复前的 r8 二进制会复用（对照：wq03 的 `check` 静默通过、wp15 的 VM 值是 9、cc1 的原生值是 3）；最终 r8 三条通道全部重算并给出 clang 的结果（报 `E-C11-LOOP-CONTROL`、1、6）。

**8.2 内核探针 RP10（r8 debug `6af2372b4e764ef0`，810 个 TU，`stdlib=false`，首次如实模拟 freestanding）**

- 结果：**21 通过 / 789 失败 / 0 panic / 0 超时**；对比 RP7（r5）同 810 个 TU：17 → 21，新增通过 4 个（`arch/x86/boot/cpucheck.o`、`regs.o`、`string.o`、`video-vesa.o`），回退 0 个；对比 RP9（r7 的 167 个非 asm TU）：0 → 4。r5 之后连续两轮（RP8、RP9）新增通过都是 0，RP10 是第一次转正。
- 首错分布：`E-C11-ASM-GOTO` 655（`cpufeature.h:99`）、`E-C11-SYNTAX` 48、`E-PP-INCLUDE-NOT-FOUND` 41（宿主工具 TU 缺 libc 头文件，如 `tools/include/linux/types.h:5` 的 `stdbool.h`、`relocs.h:5` 的 `stdio.h`；vdso 两个 TU 缺 `lib/vdso/*.c`）、`E-ABI-VARARGS-UNSUPPORTED` 20（18 个在 `alternative.h:114` 的 `_printk`）、`E-TYPE-INCOMPLETE` 8、`E-C11-DECLARATION` 5、`E-TYPE-ASSIGN` 3、`E-UNSUPPORTED-FEATURE` 2，另有 7 个各 1 条（`E-IR-PTR-ARITH`、`E-C11-STATIC-INIT`、`E-LOCAL-SLOT-LIMIT`、`E-TYPE-ARRAY-LENGTH`、`E-C11-LVALUE`、`E-TYPE-STRUCT-INIT`、`E-CHECK-UNINIT-READ`）。首错是 asm goto 的 655；前 100 条错误里含 asm goto 的 678；首错是变参的 20；既非 asm goto 也非变参首错的 TU 有 91 个。

**8.3 自检与 R8 四道门（2026-12-19 03:45，`selfcheck.out` / `gates.txt` / `evidence.txt`）**

- `bash scripts/self-check.sh` 输出 `PASS: self-check`（rc=0）。
- 在 r8 全量测试单次调用日志里逐个核对：Compiler Oracle（`compiler_oracle` 33 通过）、Diagnostics Quality Oracle（`rustc_diagnostics_parity` 7 通过）、Incremental/Parallel Parity（`incremental_parity` 5 通过、`v03_m5_parallel_incremental` 4 通过）、Frontend SPI Contract（`frontend_spi_contract` 4 通过），以及 `compiler_cli` 14、`pure_compiler_cli_contract` 3、`ir_vm` 23、`fixture_known_red_ratchet` 2、`schema_self_check` 4、`llms_txt_sync` 5，全部 0 失败。

**8.4 覆盖率门禁（AGENTS.md 原样单次命令，03:38:19 → 03:43:25，292 秒，目标目录先清空）**

- rc=0；插桩下 243 个目标、1675 通过、0 失败、4 忽略，与未插桩全量门禁一致（`could-not-compile=0`）；行覆盖 129,490 / 157,577 = **82.18%**（门槛 80%），函数覆盖 6,317 / 7,336 = 86.11%，967 个 profraw。这是 r8 的覆盖率门禁结果（`fix/v08/lcov-r8.info`）。
- 按 crate 的行覆盖：`utiny-frontend-c` 84.55%（16,259 / 19,230）、`utiny-frontend-cpreproc` 86.54%、`utiny-backend` 81.32%、`utiny-lir` 84.20%、`utiny-ir` 82.80%、`utiny-driver` 92.76%、`utiny-core` 83.56%、`utiny-cli` 87.38%；最低为 `utiny-frontend-minilang` 72.47%、`utiny-frontend-rust` 76.28%、`utiny-frontend-cpp` 77.22%（门槛是工作区整体，不是单个 crate）。

**8.5 逐修复红态复核（`fix/v08/red-recheck.txt`，03:25–03:30）**

r7..r8 的 11 个带测试的提交，把其新增或修改的测试文件放回各自父提交（源码取父提交、测试取修复），全部失败，没有"没红"的提交：W5-Q 6/7、W5-P 3/6、W5-P2 3/12、W5-O2 9/10、W5-R2 4/5、W5-L2 9/9、W5-T 4/7、W5-T2 2/11、W5-S2 13/13、W5-U 4/4（失败数/总数）。W5-U2 的两个新用例引用修复新增的 `executable_identity`，在父提交上是编译失败；其行为红态单独留存（`fix/w5u2/red.txt`：TEST-C-CACHE-ID-05 在"内容相同、修改时间更晚的副本必须得到不同身份"处失败，06 实测 1.1 秒超过 250 毫秒上限）。文档提交 `c38a184` 没有测试文件。

**8.6 待用户裁决（对话框未获答复，不视为否决；裁决前未改 `check`/`build` 默认行为）**

1. `asm goto`：实现、拒绝保留、还是产品范围变更。
2. 未被引用的 `static` 函数是否跳过下降（影响 asm goto/变参的波及面）。
3. 32 位目标（L3 必需）。
4. freestanding 下的安全检查/陷阱策略（原生对象经 `utiny_trap` 引用 `exit`/`fprintf`，freestanding 不可用）。
5. 变参（K-20）；无入口 `--emit obj` 的语义；T2 严格门控；L4 的 C++ 口径。

**8.7 分支与仓库状态**

`verify/linux-7.3.8-tinycore-17.1` 由 `3d67fae` 快进到 `integrate/l2-fixes-r8` @ `2cd3f65`（仅快进；没有 push、没有打 tag、没有发布；`main` 仍是 `9d0e22b`；Windows 上的主检出 `F:\workSpace-self\UTinyCompiler` 未改动，是否同步回去等用户确认）。本报告的提交位于 `2cd3f65` 之上，验证分支随后快进到该提交。

**8.8 证据清单（仓库内 `docs/acceptance/evidence/`，均为小体积文本）**

| 文件 | 字节 | 内容 |
|---|---|---|
| `kernel-l2-r8-fulltest-summary.txt` | 23118 | `/home/admi/utiny-work/fix/i08/fulltest.log` 全部 `test result:` 行 + 首行时间与末尾 |
| `kernel-l2-r8-commits.txt` | 13803 | `3d67fae..integrate/l2-fixes-r8` 提交清单（114 条） |
| `kernel-l2-r8-acceptance.txt` | 11864 | r8 验收：矩阵、18-TU 回归集、第八波值对照、缓存身份（`r8-accept.out`） |
| `kernel-l2-r8-rp10-summary.txt` | 4936 | RP10 汇总（`rp10-sum.out`） |
| `kernel-l2-r8-selfcheck.txt` | 4060 | 自检与 R8 四道门（`selfcheck.out` + `gates.txt`） |
| `kernel-l2-r8-red-recheck.txt` | 2479 | 逐修复红态复核 |
| `kernel-l2-r8-coverage.txt` | 863 | 规范单次覆盖率运行（`coverage-canonical.out`） |

仓库外证据位置（照抄底稿，报告只引用不拷贝大文件）：r8 全量测试 `/home/admi/utiny-work/fix/i08/fulltest.log`（clippy `fix/i08/clippy.log`、发布 `fix/i08/release.log`）；r7 全量测试 `/home/admi/utiny-work/fix/i07/fulltest.log`；缓存身份红绿 `/home/admi/utiny-work/fix/w5u2/red.txt`、`green.txt`（W5-U 实测 `fix/w5u/orch-ab-*.log`）；RP10 `/home/admi/utiny-work/rp10/res/*.json`（汇总 `rp10-sum.sh`），RP7/RP8/RP9 `/home/admi/utiny-work/rp7|rp8|rp9/res/`；覆盖率 `/home/admi/utiny-work/fix/v08/lcov-r8.info`、`coverage-canonical.log`（拆分跑法的作废产物在 `/home/admi/utiny-work/cov08/lcov-split-invalid.info`，附 `INVALID.txt`）；自检与四道门 `/home/admi/utiny-work/fix/v08/self-check.log`、`gates.txt`、`evidence.txt`；探针片段与清单 `/home/admi/utiny-work/orch-probe/snip/*.c`、`m-*.json`、`kcopy/rp10-*.json`；编排脚本 `D:\Temp\utiny-orch\*.sh`。

**8.9 UNKNOWN 与保留意见汇总**

- TinyCore 根文件系统落盘路径 UNKNOWN；r2/r3/r4/r6 全量测试目标数 UNKNOWN；r3/r6/r7 行覆盖 UNKNOWN；RP7 整轮墙钟 UNKNOWN（分块可续跑）；第八波多数卡的调用上限与部分 tokens UNKNOWN，全目标 tokens 总量 UNKNOWN（没有集中记账）；整树首轮峰值内存 UNKNOWN；预处理器重复头文件异常根因 UNKNOWN。
- 保留意见见第 4 节：r6、r7 未测覆盖率；r5 覆盖率 82.09% 带保留意见；2026-12-19 01:00 之前未带 `--cache-dir` 的原生通道读数可能有陈旧缓存（受影响结论已用全新缓存重测，未重测的个别读数 UNKNOWN）。
