# py3 深裁替代路线调研（2026-12-11）

任务来源：用户对「py3 深裁语义收窄（392→~150）」的裁决要求先搜索资料调研有没有别的办法。本文档为调研结论，供裁决参考。

## 架构事实（本轮代码侦察实证）

- builtins 体系的主体是 **Python 源码 prelude**：`crates/utiny-frontend-python/resources/py_core_rt.py`（1,123 行、76 个 def），经 `pyrt/py_core_rt.rs` 的 `include_str!` 编译进每个 `py3/0.1` 程序——392 个 IR 函数的主体即此 prelude 的 def 集。
- 名字读取链：`lower/emit_py_call.rs:115 emit_name_read` → `lower/bool_const.rs:128 emit_global_read`：module attr → builtins attr（`emit_cell_read(2)` ObjHasAttr/ObjGetAttr）→ miss 时 `blk_fail` 调 `__py_name_error` helper（`bool_const.rs:185`）raise NameError。
- `__py_name_error` 自身是 py_core_rt.py 里的 Python 函数——NameError 路径本身也经 IR 函数与动态派发。AST 删注册实验（10:25 轮次）炸 `E-VM-FRAME-BUDGET` 的机制推断：被删名字的 miss 进入 `__py_name_error`，其异常构造链引用了同样被删/未注册的名字，形成 miss→NameError→miss 递归（未逐帧验证，机制自洽）。

## 业界参照（web 调研）

- **CPython** `Tools/build/freeze_modules.py`：显式清单冻结（builtins 以 `_pybuiltins.py` 冻结为 `builtins` ID）；core modules（sys/builtins）走静态 `INITTAB` 表 + `interp->builtins_copy`。无自动闭包裁剪。
- **MicroPython**：frozen modules/bytecode + manifest 显式声明冻结集；大量 builtins 用 C 原生实现（不占 Python 函数表）。无自动闭包裁剪。
- **RustPython**：`stdlib_inits: HashMap<name, make_module_func>` **模块级懒注册表**（`import_builtin` 按名调用工厂函数），函数级仍需实例化。
- 共同点：三大实现都不做「自动证明闭包后删除」，一律显式声明或原生实现——因为 Python 动态性（getattr/eval/字符串构造调用）使完备闭包理论上不可判定。

## 可选路线评估

| 路线 | 语义 | 成本 | 判定 |
|---|---|---|---|
| A. 语义收窄（392→150，删未注册 def） | 收窄（未注册 builtins 运行时 NameError） | 低（AST 过滤器已在） | 待裁决原案 |
| B. VM 原生化高频 builtins（MicroPython C 实现模式） | 无损 | 高（逐个实现；且与「VM=纯 IR 验证 Oracle」哲学冲突，VM 需懂 Python 语义） | 不推荐 |
| C. 惰性字节码物化（frozen bytecode 模式：未用 def body 转 DynConst 数据，运行时物化） | 无损 | 很高（VM 需新增字节码字符串→函数物化机制，动摇 IR 函数表模型） | 不推荐 |
| D. 修 `__py_name_error` 自举自足性（helper 链直调、不经 dict 派发） | 无损但**不解锁深裁**（只是让 miss 路径正确报 NameError 而非递归爆栈）——属独立工程质量改进 | 低 | 可作为独立小项实施（与深裁解耦） |
| E. 修复闭包收集器（摸清 intrinsic_binding 派发网，完善名字集合） | 无损 | 中；上限受动态性限制，深裁幅度不可保证 | 仅在用户要求「无损+尽量裁」时做 |

## 结论

语义无损的深裁没有廉价路径：B/C 需动 VM 哲学或模型，D 不减少函数数，E 幅度不可控。若目标是 IR 缩减，A（语义收窄）仍是唯一低成本方案；若目标是语义绝对无损，建议维持保守版 392（d6dc62b）为终态，D（NameError 路径健壮性）可作为独立工程改进单独立项。

## 修订（2026-12-11 11:45，实施后实测）：route A 收益估计作废

本文原估计 route A（prelude 注册窄化）可把 IR 从 392 函数降到 ~150。实测推翻：

- 实验装置：注册窄化机制（`narrow_builtins_fn.rs`：DYNAMIC_KEEP 28 个 `emit_helper_call` 静态名 + 用户模块自由名 + prelude 顶层非 def/class 语句自由名为种子，def 体调用闭包到不动点）已完整实现并运行（`PY3_DUMP_NARROW=1` 探针）。
- 实测数据（minimal 程序 `def add + print`）：prelude 顶层 def 共 **195** 个；种子直接命中 **104**（DYNAMIC 28 + 每类一个的 `_ctor_*` 构造器约 60 + `print` 等 bootstrap 名）；闭包级联把其余 91 个全部收入——**DROPPED 恒为空**。
- 根因：prelude def 图被「每类构造器 + 动态 helper 名 + def 间真实调用边」三层钉死，形成强连通网；IR 层 `prune_unreachable_functions`（d6dc62b）已经裁到同一闭包，AST 层窄化与它重合，无可裁增量。
- 裁决：**route A 全部回撤**（2026-12-11，新文件与接线均已删除，仅保留 route D）。392→150 的空间若存在，只能在 68 类注册与 intrinsic 全家的物化策略里（route C/B 领域），不属于本文 route A 范围。
- 保留成果：route D（`__py_name_error` 直发化，miss 路径自足；`emit_global_read` 经 class allocator + `__ut_raise_packet` 直发，prelude helper 从 IR 消失）+ 哨兵测试 `tests/p55_py3_semantic_narrow.rs`（3 项：helper 不可见 + E-PY-BIND 静态门保持 / 精确 stdout / 动态 helper 路径存活）。
