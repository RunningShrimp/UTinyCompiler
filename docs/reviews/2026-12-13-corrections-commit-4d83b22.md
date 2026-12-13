# 勘误 · 提交 4d83b22 说明与证据文档（2026-12-13）

来源：只读审查 R2 的 R2-23（docs/reviews/2026-12-13-multiagent-readonly-review-r2.md:134）与裁决 24/29（:372-375）。本文件只更正记录，不改写原提交 4d83b22 与既有证据文档；下表每条给出原句、实测值与复现命令。基线核对日：2026-12-13。

## 1. 「c-expat / c-lz4 / c-xxhash all zero diagnostics」（提交说明）

- 原句：`4d83b22` 提交说明（`git log -1 --format=%B 4d83b22`）。
- 实测：c-expat `check` exit 1（默认上限 5 error + 59 warning + 1 note；`--max-errors 1024` 下 5 error + 434 warning，error 为 E-C11-CALL-TYPE ×4、E-TYPE-ASSIGN ×1）；c-lz4 exit 1（2 × E-IR-AGGREGATE-SIZE `fixed array exceeds 64 KiB`，位于 src/lz4hc.h:207:24 与 :224）；c-xxhash exit 0 但带 14 条 W-UNUSED-INCLUDE。
- 复现（仓库根）：`rm -rf acceptance/lang-fixtures/<夹具>/.utiny && cargo run --locked --bin utiny -- check --manifest acceptance/lang-fixtures/<夹具>/project.json`，夹具 ∈ {c-expat, c-lz4, c-xxhash}。

## 2. 「cpp-fmt and cpp-nlohmann both zero (897->0 today)」（提交说明）

- 实测：cpp-fmt 默认上限显示 64 条；`--max-errors 1024` 下 546 error（E-CPP-TEMPLATE-INST 288、E-CPP-BIND 212、E-CPP-CONSTEXPR 16、E-CPP-OVERLOAD-NO-MATCH 12、E-CPP-NULL-DEREF 8、E-CPP-REDEF 6）。cpp-nlohmann 夹具缺 project.json 与 main.cpp，`check` exit 2 E-MANIFEST-READ；补齐清单与两行驱动后 298 error，其中 E-CPP-SYNTAX 253 条落在虚拟头 :1:1。证据文档 c-expat-rescan-and-nseries-2026-12-12.md:84 自记 cpp-fmt 仍剩 1024 条语义车道诊断；「897」在仓库内检索无出处。
- 复现（仓库根）：`rm -rf acceptance/lang-fixtures/cpp-fmt/.utiny && cargo run --locked --bin utiny -- check --manifest acceptance/lang-fixtures/cpp-fmt/project.json --max-errors 1024`。

## 3. 「12 new integration bins」（提交说明）

- 实测：该提交新增的测试二进制是 9 个；「12」= 9 新增 + 3 既有文件修改。以 `git show --stat 4d83b22 -- tests/` 新文件计数为准。

## 4. 「all green」（提交说明，见 R2-09）

- 实测（修复前基线，2026-12-13）：`cargo test --locked --workspace --all-targets` exit 101，统计 1048 passed / 8 failed / 1 ignored；8 个红测为 cpp_anon_agg ×5、m1_scalars ×2、v03_m4_virtual_stdlib ×1；正式覆盖率命令（cargo llvm-cov --locked --all-features --workspace --lcov --output-path lcov.info --fail-under-lines 80）exit 101 无报告。
- 本轮修复（2026-12-13）：聚合初始化发射（checker var_decl 聚合路径）、cast 转发集合、虚拟头探针与引用成员四层修复后，三目标重跑全绿（/tmp/r2_run2.log：cpp_anon_agg 5/5、m1_scalars 9/9、v03_m4_virtual_stdlib 5/5）；全仓与覆盖率门禁结果见 docs/INSTANCE.md 同日 Gate 记录。

## 5. 「SUITE_EXIT=0，159/159」（repair-task-list-final-inventory-2026-12-12.md:4）

- 实测：该数字的证据在仓库外，仓库内检索不到对应清单或日志，无法复核。按 R6 记为 UNKNOWN。

## 备注

- --max-errors 取值范围 1–1024；默认上限 64 只截 warning（error 恒全量报出）。只记 error 数时默认配置够用；连 warning 一起记须 `--max-errors 1024`。
- c-expat / c-lz4 的 error 数在止损（5.3 动作 7/8）前是预期形态，门禁按「已知红」基线管理，见审查报告 5.3 表与裁决 30。