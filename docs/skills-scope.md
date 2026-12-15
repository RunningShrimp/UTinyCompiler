# G4 技能裁剪

依据 [轮 4 五矩阵](./project/INSTANCE.md) 与上游 `validators/check_booklist.py` 的 `RUNTIME_SKILL_GROUPS`。这是实例化的技能选择结果。技能源库由 Bootstrap 按阶段读取，G4 当前核对源文件和选择结果。G5.5 确认后在 S6 处理独立运行时挂载。

| 范围 | 计划保留的专项技能 | 计划裁剪 |
|---|---|---|
| L 架构 | `arch-review`、`adr`、`dependency-cycle` | `design-system`（L-C 关闭）。L-B 和 L-F 关闭且无专属运行时技能 |
| D 详细设计 | `detail-design`、`api-contract`、`state-concurrency`、`traceability` | `data-model-review`（D-C 关闭） |
| P 产品 | `product-design`、`roadmap`、`experiment-design`、`product-positioning` | P-E 关闭且无专属技能。共享 `product-design` 仍适用 |
| C 编码 | `coding-implement`、`commit-checkpoint`、`self-repair-loop`、`secure-coding`、`observability-instrument` | C 组均启用。C-F 两项始终保留 |

专项技能共 18 项，计划选择 16 项。共享技能由任一归属组启用。通用 Bootstrap、规格评审和自检仍从上游源库按需加载。项目当前不涉及数据库迁移，也不选用领域模板组。

S6 如配置独立目录，通过 `SUPERPROJECT_RUNTIME_SKILLS_DIR` 提供直接包含 `<skill>/SKILL.md` 的位置，并用 `python3 validators/check_booklist.py .` 验证。未配置独立目录时，仅挂载检查记 `N/A`。任何项目技能正文最多 300 行，规则详见 [验证矩阵](./validators/validation-matrix.md)。
