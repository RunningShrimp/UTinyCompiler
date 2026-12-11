# Route A 复活 · 用户代码驻留 + side table 外置分离（2026-12-11）

关联：goal-3259a8bb（用户指令「① route A 复活：专攻 init 执行性调用收窄（唯一能真正缩体积的路，但上轮已证难判定）； 继续」）。前序证据：`py3-route-c-lazy-2026-12-11.md`（route C 收益证伪留痕）、`py3-deep-prune-alternatives-2026-12-11.md`（五线调研）。

## 结论

py3 `--emit utir` 主产物从 **14.98 MB → 1.50 MB（−89.7%）**，落在设计稿「≤3 MB」验收线内；`snapshot_id` 与基线逐字节一致（`sha256:0e8e943b…2341ab`），语义无损。

## 实测裁定（route A 语义修正）

上一轮 P55 route A 回撤的根因是驻留判定过保守：`__py_mod_builtins` 模块 init 的 217 条 CallDirect 以「全簇驻留」不动点把 340 个互调孤岛全部钉住。本轮实测：从 main + 6 原语 + 闭包目标出发的传递调用闭包只有 **12 个函数**，其余 328 个 prelude 体是可移出的。据此保留 route C 分区机制，修正两点：

- **RA-1 用户代码驻留**（`lazy_partition_fn.rs`）：分区只收 prelude 注入体（`builtins:` / `__py_` / `__ut_` 前缀），用户自有函数即使未被引用也保持驻留——语义查询索引（T22 symbols/calls/impact）与用户诊断以主表名为键，stub 化会隐藏用户符号（红态证据：`query_cli.rs:275` 期望 helper+main=2 实得 1，过滤后 8/8 绿）。
- **RA-2 side table 外置**（`publish_build_fn.rs`）：route C 实测主件 14.98 MB 的体积主体就是内嵌 `lazy_functions`（13.4 MB），外置后主件只剩驻留布局 1.5 MB（init 1.23 MB 硬地板 + type_table 0.05 MB + stub 槽位）。

## 机制

- **写出**：`publish_build`（`crates/utiny-driver/src/artifact_io/publish_build_fn.rs`）V2 分支把 `lazy_functions` 从 program 克隆出、主表清空，经新构造 `VerifiedIrV2::with_program`（`inst.rs`，local_counts 复用合法——主表函数未动）重建信封 encode；伴生 JSON 写 `<output>.lazy`（`side_table_path`）。
- **读入**：`load_artifact` 在 `decode_and_verify` 后调 `attach_side_table`——主表含 `__lazy:` stub 且内嵌表空时读伴生回填，经 `VerifiedArtifactV2::with_verified_ir`（`artifact_format_v2.rs`，新增 `Clone`）换 IR 层；无 stub 或表内嵌（旧布局）时原样返回，向后兼容。
- **verify 放宽**（`verify/ir.rs`）：stub 配对/签名校验仅在表非空（内嵌布局）时执行；表空（外置布局）保留 stub 形状校验，缺失/失配由 `materialize_lazy_functions` 兜底 `E-IR-LAZY-STUB`（带 stub 名）。
- **防御**：伴生缺失/坏 JSON → 新诊断 `E-ARTIFACT-LAZY-SIDE-MISSING`（help: keep the `<artifact>.lazy` companion file next to the artifact or rebuild）。实测：mv 走伴生 → run 报该码；放回 → snapshot 正常。

## 验证（真实输出）

- 全仓：`cargo test --locked --workspace`（结果见本轮日志，全绿）；定向六套 `m6_cli`(1) + `artifact_lazy_side_table`(8) + `m6_parity_compat`(23) + `query_cli`(8) + `ir_vm`(4) + `v03_m6_large_stress`(2) = 46 passed。
- fmt `--check` OK；clippy `-D warnings` OK。
- 体积/等价：`prog_split.utir` 1,545,078 B；伴生 13,433,256 B；`run` snapshot `sha256:0e8e943b…2341ab` 与内嵌基线一致（`artifact_digest` 因布局不同而不同：`91580d58…`，属预期——digest 覆盖 payload 字节）。

## 边界与留痕

- `--emit exe/obj/llvm-ir/c11` 等非 utir 产物路径不分区（分区仅在 `produce_program` 后 utir 发布线触发，与 route C 相同）；`PY3_NO_LAZY=1` 仍可回退全驻留布局。
- 「≤3 MB」验收线从 route C 证据文档的作废状态**恢复达成**——恢复依据是本轮 RA-2 外置分离，不是内嵌收益（route C 证据文档中「收益≈0、验收线作废」的记录对内嵌布局仍然成立）。
- 下一步（如继续收窄）：init 执行性调用的过程间死代码剪除（328 个可移体已在伴生文件，可按调用图惰性加载策略进一步裁剪伴生体积；不阻塞本验收）。
