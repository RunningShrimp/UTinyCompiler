# ADR-012：多错误恢复 `DiagnosticBag`、毒化级联抑制、`rustc` 渲染器与全量 `ExplainRegistry`

- 状态：M0 已批准（2026-12-03）
- 日期：2026-12-03
- 关联规格：`SPEC-FEEDBACK-001`、`SPEC-DIAG-001`

## 背景与问题

截至 `0.3` 基线，`UTinyCompiler` 诊断链路存在三大短板：
1. `utiny_core::diagnostic::DiagnosticResult<T> = Result<T, Box<Diagnostic>>` 与 `utiny-driver` 遇首个错误立即早停（fail-fast），无法单次返回全部独立诊断，也无毒化类型（poison）防级联抑制；
2. `utiny-cli/src/main.rs` 仅打印裸字节偏移 `file:start..end`，缺少 1-based 行列号、源码上下文窗口、主/副范围下划线与宏回溯链；
3. `utiny-driver/src/diagnostics.rs` 仅硬编码 1 条修复建议（`syntax.return_semicolon`）与 8 条 `explain` 规则，而仓库实际已存在 196 个 `E-*` 错误码。

## 决策与冻结公共接口（M0 共享契约）

### 1. `utiny-core/src/diagnostic.rs` 与 `diagnostic_bag.rs`（冻结结构体与签名）

```rust
pub const DEFAULT_MAX_DIAGNOSTICS: usize = 64;
pub const MAX_DIAGNOSTICS_CAP: usize = 1024;
pub const DEFAULT_MAX_RECOVERY_STEPS: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct DiagnosticLocation {
    pub line: usize,       // 1-based UTF-8 line
    pub column: usize,     // 1-based UTF-8 scalar column
    pub end_line: usize,   // 1-based end line
    pub end_column: usize, // 1-based end column
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Applicability {
    MachineApplicable,
    MaybeApplicable,
    ManualOnly,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SuggestionEdit {
    pub file: String,
    pub start: usize,
    pub end: usize,
    pub original_digest: String, // "sha256:<64-hex>"
    pub replacement: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Suggestion {
    pub applicability: Applicability,
    pub snapshot_id: String, // "sha256:<64-hex>"
    pub edits: Vec<SuggestionEdit>,
    pub preconditions: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

/// 跨编辑稳定指纹：基于规范属性哈希，剔除易变字节偏移与行号
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct DiagnosticFingerprint(pub String); // "sha256:<64-hex>"

impl DiagnosticFingerprint {
    pub fn compute(
        code: &str,
        logical_file: Option<&str>,
        anchor: Option<&str>,
        constraint_id: Option<&str>,
        expected: Option<&serde_json::Value>,
        actual: Option<&serde_json::Value>,
        normalized_message: &str,
    ) -> Self;
}

/// 确定性字节偏移 -> 1-based (line, column) 索引
pub struct LineIndex { /* precomputed line start byte offsets */ }
impl LineIndex {
    pub fn from_str(source: &str) -> Self;
    pub fn line_col(&self, byte_offset: usize) -> (usize, usize);
    pub fn location(&self, start: usize, end: usize) -> DiagnosticLocation;
    pub fn line_text<'a>(&self, source: &'a str, line_1based: usize) -> Option<&'a str>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiagnosticLimits {
    pub max_diagnostics: usize,
    pub max_recovery_steps: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TruncationMeta {
    pub truncated: bool,
    pub returned_count: usize,
    pub total_count: usize,
    pub max_diagnostics: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_response_bytes: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub truncated_reason: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct DiagnosticBag { /* items, poisoned_symbols, suppressed_cascade_count, limits */ }

impl DiagnosticBag {
    pub fn new(limits: DiagnosticLimits) -> Self;
    pub fn with_max_diagnostics(max_diagnostics: usize) -> Self;
    pub fn push(&mut self, diagnostic: Diagnostic);
    pub fn push_boxed(&mut self, diagnostic: Box<Diagnostic>);
    pub fn poison_symbol(&mut self, symbol_key: impl Into<String>, root_fingerprint: impl Into<String>);
    pub fn is_poisoned(&self, symbol_key: &str) -> bool;
    pub fn poisoned_root(&self, symbol_key: &str) -> Option<&str>;
    pub fn record_suppressed_cascade(&mut self, root_fingerprint: Option<&str>);
    pub fn suppressed_cascade_count(&self) -> usize;
    pub fn is_empty(&self) -> bool;
    pub fn has_errors(&self) -> bool;
    pub fn len(&self) -> usize;
    pub fn merge(&mut self, other: DiagnosticBag);
    pub fn into_raw(self) -> Vec<Diagnostic>;
    pub fn finalize(self, files: &std::collections::BTreeMap<String, String>) -> FinalizedDiagnostics;
}

#[derive(Debug, Clone)]
pub struct FinalizedDiagnostics {
    pub diagnostics: Vec<Diagnostic>,
    pub total_count: usize,
    pub suppressed_cascade_count: usize,
    pub truncation: TruncationMeta,
}

/// 绑定快照与原始切片摘要的确定性建议构造器
pub struct SuggestionBuilder;
impl SuggestionBuilder {
    pub fn single_edit(
        snapshot: &crate::source::Snapshot,
        file: &str,
        start: usize,
        end: usize,
        replacement: impl Into<String>,
        applicability: Applicability,
        title: Option<String>,
    ) -> Option<Suggestion>;

    pub fn multi_edit(
        snapshot: &crate::source::Snapshot,
        edits: &[(&str, usize, usize, String)],
        applicability: Applicability,
        title: Option<String>,
    ) -> Option<Suggestion>;
}
```

### 2. `Diagnostic` 与 `RelatedSpan` 向后兼容增量字段

在 `Diagnostic` 新增（均标注 `#[serde(default, skip_serializing_if = "Option::is_none")]`）：
- `pub location: Option<DiagnosticLocation>`
- `pub fingerprint: Option<String>`
- `pub anchor: Option<String>`
- `pub root_cause_rank: Option<u32>`
- `pub suppressed_cascade_count: Option<usize>`

在 `RelatedSpan` 新增（均标注 `#[serde(default, skip_serializing_if = "Option::is_none")]`）：
- `pub location: Option<DiagnosticLocation>`
- `pub kind: Option<String>`（`"declaration" | "parameter" | "macro_expansion" | "macro_definition" | "import_site" | "conflict"`）

### 3. 确定性排序键与阶段优先级

`stage_order(stage)`:
`project_input(0)` < `preprocess(10)` < `import(15)` < `parse(20)` < `bind(30)` < `type_check(40)` < `link(50)` < `ir_verify(60)` < `lower(70)` < `runtime(80)` < `other(90)`。

最终诊断列表按全序元组严格排序：
`(stage_order, root_cause_rank, file, start, end, code, fingerprint)`，确保任意 `--jobs N` 并行归并结果与串行 `--jobs 1` 逐字节一致。

### 4. `ExplainRule` 与全错误码 `ExplainRegistry`（`utiny-core/src/diagnostic_explain.rs`）

```rust
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExplainExample {
    pub bad: String,
    pub good: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExplainRule {
    pub explain_id: String,
    pub code: String,
    pub category: String,
    pub stage: String,
    pub summary: String,
    pub rule: String, // 保持 0.1 response["result"]["rule"] 100% 兼容
    pub applicable_profiles: Vec<String>,
    pub next_actions: Vec<serde_json::Value>,
    pub examples: Vec<ExplainExample>,
}

pub struct ExplainRegistry { /* BTreeMap<String, ExplainRule> */ }
impl ExplainRegistry {
    pub fn with_core_rules() -> Self;
    pub fn register(&mut self, rule: ExplainRule);
    pub fn register_alias(&mut self, alias_id: impl Into<String>, target_id: &str);
    pub fn lookup(&self, id: &str, profile: Option<&str>) -> Option<&ExplainRule>;
    pub fn all_ids(&self) -> Vec<&str>;
}
```
- 内置核心目录覆盖现有全部 196 个 `E-*` 错误码及 0.4 新增的 `E-OVERLAY-*` / `E-SPI-*` 错误码与约束 ID 别名（`syntax.return_semicolon`、`type.argument`、`type.assign.exact`、`type.argument.exact`、`type.conversion.go_explicit` 等）；
- 每个通过 SPI 注册的 `LanguageFrontend` 通过 `explain_rules()` 追加本语言规则，实现零侵入自动覆盖。

### 5. 纯 ASCII `rustc` 级终端渲染器（`crates/utiny-cli/src/render.rs`）

渲染规则（严格零 ANSI 颜色、零终端宽度探测、100% 兼容 `compiler_cli` 与 `compiler_oracle`）：
```text
{file}:{start}..{end}: {severity}[{code}]: {message} [category={category} stage={stage}]
  --> {file}:{line}:{column}
   |
 2 |     var a int32 = 1
   |         - variable 'a' declared here
 ...
 5 |     var x float32 = a
   |                     ^ expected float32, found int32
   |
  = expected={expected}
  = actual={actual}
  = constraint_id={constraint_id}
  = help: {help}
  = note: {note}
  = suggestion ({applicability}): {file}:{line}:{col} -> `{replacement}`
```
- 首行保留 `{file}:{start}..{end}:` 前缀以及 `[category=... stage=...]`，保障所有既有 `compiler_cli`（`stderr.starts_with("{file}:")`）与 `compiler_oracle`（`stderr.contains("{file}:{s}..{e}:")`、`expected=`、`actual=`、`constraint_id=`、`related.label`）断言零回归；
- 当存在宏展开 `related`（`kind == Some("macro_definition" | "macro_expansion")` 或标签含 `macro`）时，输出 `::: {header}:{line}:{col}` 展开回溯栈；
- 多错误时按序逐条渲染并在末尾输出 `error: aborting due to N previous errors (K cascade errors suppressed)`。

## 备选方案与权衡

- **备选 A**：引入第三方源码渲染 crate（如 `ariadne` / `miette` / `codespan-reporting`）。
  - **否决理由**：违反 R5 依赖最小化原则，且第三方渲染器常包含 Unicode 框线/终端宽度自适应/ANSI 颜色转义，难以保证跨 OS/终端字节级确定性及向后兼容既有 CLI 断言。
- **备选 B（采用）**：纯 `std` 自研 `LineIndex` + 纯 ASCII `rustc` 渲染器（约 200 行无 `unsafe` 代码），零新增依赖，100% 跨平台逐字节确定且天然兼容既有断言。

## 验证方案与子 Agent 分工

- **独占写边界（子 Agent A）**：`crates/utiny-core/src/diagnostic*.rs`、`crates/utiny-driver/src/diagnostics*.rs`、`crates/utiny-cli/src/render*.rs` 及 `tests/v04_diagnostics_unit.rs`。
- **交接与验收测试 ID**：`TEST-FB-BAG-01`、`TEST-FB-CASCADE-01`、`TEST-FB-FINGERPRINT-01`、`TEST-FB-RENDER-01`、`TEST-FB-EXPLAIN-ALL-01`、`TEST-FB-SUGGEST-01`、`TEST-FB-ADVERSARIAL-01`。
- **验证命令**：`cargo test --locked --workspace --test rustc_diagnostics_parity`、`cargo test --locked --workspace --test compiler_cli`、`cargo test --locked --workspace --test compiler_oracle`。
