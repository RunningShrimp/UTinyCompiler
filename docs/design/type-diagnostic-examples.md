# 类型诊断与复验样例

以下样例是 `go0/0.2` 设计契约，用于说明 Agent 如何定位“浮点实参传给整数形参”。它不是当前 `go0/0.1` 的已实现输出。示例中的 `snapshot_id` 和 `compiler_identity` 是固定格式占位值，实际响应必须使用本次捕获的真实值。

## 人读模式

```text
error[E-TYPE-ARGUMENT]: expected int, found f32
 --> main.go0:4:12
  |
4 |     take(1.5)
  |          ^^^ expected int argument
  |
  = parameter declared at math.go0:1:11 as int
  = constraint: go0/0.2 does not perform implicit numeric conversion
  = help: pass an int expression whose value has the intended meaning
  = note: no machine-applicable edit is offered because the intended rounding is unknown
  = next: query capabilities for explicit conversion support, then re-run check on a new snapshot
```

## JSON 响应

```json
{
  "schema_version": "utiny.response.v1",
  "operation": "check",
  "request_id": "req-type-argument-001",
  "status": "failed",
  "compiler_identity": {
    "version": "0.2.0-design",
    "build_id": "sha256:compiler-build-placeholder"
  },
  "snapshot_id": "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
  "coverage": {
    "files": ["main.go0", "math.go0"],
    "stages": ["capture", "parse", "type_check"],
    "language_rules": ["go0/0.2"]
  },
  "diagnostics": [
    {
      "code": "E-TYPE-ARGUMENT",
      "category": "user_source",
      "severity": "error",
      "stage": "type_check",
      "message": "expected int, found f32",
      "primary": {"file": "main.go0", "start": 44, "end": 47},
      "related": [
        {"file": "math.go0", "start": 28, "end": 31, "label": "parameter type"}
      ],
      "expected": {"kind": "type", "display": "int", "canonical": "i32", "type_id": null},
      "actual": {"kind": "type", "display": "f32", "canonical": "f32", "type_id": 3},
      "constraint_id": "go0/0.2.call.argument-exact-type",
      "help": ["pass an int expression whose value has the intended meaning"],
      "note": ["the profile does not implicitly convert f32 to int"],
      "suggestions": [],
      "alternatives": [
        {
          "applicability": "manual_only",
          "text": "Choose an explicit conversion only after capabilities reports its rounding and range rules."
        }
      ],
      "explain_id": "type.argument.exact",
      "next_actions": [
        {"kind": "capabilities", "target": "type.conversion.explicit"},
        {"kind": "check", "target": "new_snapshot"}
      ]
    }
  ],
  "result": {
    "language_profile": "go0/0.2",
    "target": "utiny-vm32-v1",
    "type_rules_version": "type-rules-v2",
    "recheck": {"required": true, "reason": "source_snapshot_changed"}
  }
}
```

## JSONL 事件记录

在未来允许 JSONL 顺序事件时，事件仍然引用同一快照和诊断。P0 继续使用单响应 JSON v1。

```jsonl
{"event":"diagnostic","snapshot_id":"sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","code":"E-TYPE-ARGUMENT","primary":{"file":"main.go0","start":44,"end":47},"expected":"i32","actual":"f32","constraint_id":"go0/0.2.call.argument-exact-type"}
{"event":"next_action","snapshot_id":"sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","action":"capabilities","target":"type.conversion.explicit"}
{"event":"recheck_required","snapshot_id":"sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb","status":"pending"}
```

## 修复与重新检查

Agent 选择一个具有明确舍入和范围规则的修复，或改用整数表达式。修改后必须重新捕获快照 B。预期成功响应为 `status: ok`、`diagnostics: []`，并包含新的 `snapshot_id`、`type_table_digest`、`numeric_semantics_version` 和 `ir_type_verify: passed`。快照 A 的诊断、IR 和验证结果不能被当作快照 B 的结果。
