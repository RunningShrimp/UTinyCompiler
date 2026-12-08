# P3.1y 证据：ABI-VER-03/06/07 规则文本与矩阵外默认不兼容（2026-12-08）

## 目标

SPEC-ABI-001 §8.1 的「已实现」条目（P3.1w）只覆盖 ABI-VER-01/02/04/05；ABI-VER-03（矩阵外变更默认不兼容）、ABI-VER-06（无运行期协商/禁混链）、ABI-VER-07（规则文本与弃用窗口）缺链接面行为与诊断锚。侦察中发现真实缺陷：同名 struct 字段标量类翻转（`a: i64` → `a: f64`，size/align/offset 全等）时，链接器把两模块的类型**静默统一**成一个全局 TypeId，import 的 exact_match 变真、链接成功——无任何诊断，直接违反 ABI-VER-03。

## 侦察（2026-12-08 18:38–18:40）

- 根因：`crates/utiny-ir/src/v2/linker/merge.rs` 的 `Struct` 去重谓词只比 nominal_id+size+align+has_flex_array+字段数；`TaggedEnum` 只比 nominal_id+变体数。均不比较字段/载荷**类型**。
- import 判定分支（`linker/imports.rs`）：`layout_only` → `E-ABI-LAYOUT-MISMATCH`（锚 ABI-BOUND-02）；跨语言 → `E-ABI-SIGNATURE-MISMATCH`（锚 ABI-BOUND-01）；同语言 else 分支（约 189-197 行）无任何 ABI 锚。`layout_compat::common_fields_compatible` 要求同名字段 ty 相等（i64 vs f64 → false；双方都是指针 → true），故标量类翻转正确地落同语言 `E-LINK-SIGNATURE-MISMATCH` 分支，只是 message/help 无 VER-03 语义锚。

## 实现（4 文件）

- `crates/utiny-ir/src/v2/linker/type_compat.rs`：新增 `pub(super) struct_fields_unify` / `tagged_variants_unify`——对候选条目逐字段/逐变体比较：字段名、byte_offset、bitfield、tag 精确相等，且 `remap_type_id(本地字段 ty)` 等于全局条目字段 ty 或满足 `pointer_qualifier_compat`（tagged 载荷无指针豁免）。memo 先绑定候选 TypeId 保证自引用字段终止，克隆候选字段再比较以释放借用。
- `crates/utiny-ir/src/v2/linker/merge.rs`：`Struct`/`TaggedEnum` 两个去重命中臂改为「先绑定 memo[id]=Some(候选 gid)，克隆候选条目，调 unify 助手；命中即合并，碰撞则 memo[id]=None 落入 fall-through 新建独立条目」——碰撞时两个类型并存，import 路径按不同 TypeId 报 mismatch。顶部显式 `use super::type_compat::{struct_fields_unify, tagged_variants_unify};`（教训：`use super::*` 的 glob 不含父模块显式 use 重导出的新名）。
- `crates/utiny-ir/src/v2/linker/imports.rs`：同语言签名不匹配分支 message 追加 `(ABI-VER-03: a change with no row in the SPEC-ABI-001 8.2 compatibility matrix defaults to incompatible)`，help 改为「only deltas with a row in the SPEC-ABI-001 8.2 compatibility matrix are linkable」。
- `tests/abi_ver_matrix.rs`：头注释更新；新增测试 12 `test_abi_ver_matrix_12_out_of_matrix_class_change_defaults_incompatible`（provider `Cell{a:i64}` vs consumer `Cell{a:f64}` 按值进出，断言 link 失败 + `E-LINK-SIGNATURE-MISMATCH` + message 含 `ABI-VER-03`）与测试 13 `test_abi_ver_matrix_13_out_of_matrix_tagged_payload_change_defaults_incompatible`（tagged enum 载荷 i64→f64 翻转，经指针字段过 C 边界：首版 struct 按值携带 tagged enum 被 fixture verify 的 ABI-LAYOUT-07 拒绝，诊断 help 明示指针为正解后改 `pointer_to(tagged)`）。

## 红态（2026-12-08 18:42）

`cargo test --locked --test abi_ver_matrix`（实现合并修复前）：**11 passed; 1 failed**——测试 12 断言 `link_program_modules` 失败却成功返回（`an out-of-matrix change must fail: VerifiedIrV2 {...}`），合并表中只剩一个 `Cell` 字段（F64），双方共用同一 TypeId(15)：同名同形状类型被静默统一，ABI-VER-03 违规实证。测试 13 首版 fixture 在 verify 期被 `E-ABI-TYPE-UNSUPPORTED`（ABI-LAYOUT-07）拒绝（18:42），按 help 改指针字段后过 verify。

## 绿态（2026-12-08 18:42–18:43）

`cargo test --locked --test abi_ver_matrix`：**13 passed; 0 failed; 0 ignored**（P3.1w 的 11 项 + 新 12/13）。关键路径：tagged 载荷碰撞 → `Box` 保留两个条目 → 指针目标 gid 不同 → struct 字段不 unify → struct 两个条目 → import 精确/不透明/限定匹配全 false；layout_only 判定的 conjunction 因 size/align/count/offset 全等为 false → 同语言 `E-LINK-SIGNATURE-MISMATCH` + ABI-VER-03 锚。

## 门禁（最终树，2026-12-08）

- `cargo fmt --all -- --check`：通过（实现期首跑 `cargo fmt --all` 已应用格式）。
- `cargo test --locked --test crate_file_layout --test frontend_crate_layout`：2 passed + 6 passed（merge.rs ≈274 行、type_compat.rs ≈190 行、imports.rs ≈244 行，均低于非前端 300 行上限）。
- `cargo clippy --locked --workspace --all-targets -- -D warnings`：**通过，EXIT:0**（`/tmp/utiny-p31y-clippy.log`）。
- `cargo test --locked --workspace --all-targets`（后台全量，`/tmp/utiny-p31y-full.log`）：**118 结果块 / 766 passed / 0 failed / 1 ignored，EXIT:0**（较 P3.1x 基线 118 块/764 passed 新增本测试 12/13 两项）。
- `bash scripts/self-check.sh`（`/tmp/utiny-p31y-selfcheck.log`）：**PASS，EXIT:0**。

## 文档

- SPEC-ABI-001 升 **draft.22**：状态行补 P3.1y；§8.1 已实现条目补 ABI-VER-03/06/07 链接面与文本（并注明 VER-06/07 既有覆盖）；§8.2 注 11 → 13 fixtures；§10 `TEST-ABI-VER-MATRIX` 行计数与红态更新；§16 新增 draft.22 变更行。`docs/specs/README.md` 状态行同步 draft.22。

## 提交

- 14083be feat(abi): enforce ABI-VER-03 out-of-matrix default incompatibility (P3.1y)（crates/utiny-ir/src/v2/linker/{merge.rs,type_compat.rs,imports.rs}、tests/abi_ver_matrix.rs；4 文件 157 insertions）
- 本文与 SPEC draft.22（状态行、§8.1 已实现条目补 ABI-VER-03/06/07、§8.2 注 11→13、§10 行计数、§16 draft.22 变更行）与 README 同步见 docs 提交。
