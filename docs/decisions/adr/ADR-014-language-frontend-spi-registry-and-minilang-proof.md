# ADR-014：通用多语言前端 SPI（`LanguageFrontend`）、`FrontendRegistry` 与参考第三语言零侵入证明

- 状态：M0 已批准（2026-12-03）
- 日期：2026-12-03
- 关联规格：`SPEC-SPI-001`、`SPEC-CAP-001`、`SPEC-GRAPH-001`、`SPEC-LINK-001`

## 背景与问题

代码盘点发现，语言 profile 硬编码散布在 4 个核心 crate 的 13 个位置：
- `utiny-core/src/project.rs`（`validate_profile`、`validate_profile_target_pair`、`is_v2_profile`/`is_v3_profile`）；
- `utiny-core/src/workspace.rs`（`C11_V3_PROFILE` 头文件扫描、`is_v3_profile`）；
- `utiny-ir/src/v2/{verify.rs, module.rs, artifact.rs}`（封闭 4-profile `match` 与 `main` 签名硬编码）；
- `utiny-driver/src/{lib.rs, graph.rs, parallel.rs, cache.rs, artifact_io.rs, evidence.rs, semantics.rs}`（语言分支 `if/match` 调度）。

这导致每接入一门新语言都必须侵入修改 4 个核心 crate，无法兑现“任意语言实现前端 SPI 即获全部编译器红利”的平台定位。

## 决策与冻结公共接口（M0 共享契约）

### 1. 元数据描述符与无环注册机制（`utiny-core/src/project.rs`）

为保持严格单向依赖（`utiny-core ← utiny-ir ← utiny-frontends ← utiny-driver ← utiny-cli`），在 `utiny-core` 定义纯数据描述符与线程安全元数据目录：

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IrVersion {
    V1,
    V2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntrySignaturePolicy {
    I32Return,
    UnitReturn,
    AnyScalarOrUnit,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileDescriptor {
    pub profile: String,
    pub language_family: String,
    pub target: String,
    pub ir_version: IrVersion,
    pub supports_workspace_manifest: bool,
    pub allow_inserted_lex_spans: bool,
    pub header_extensions: Vec<String>,
    pub source_extensions: Vec<String>,
    pub entry_policy: EntrySignaturePolicy,
    pub supports_stdlib: bool,
    pub supports_parallel_modules: bool,
    pub supports_multi_error_recovery: bool,
}

pub fn register_profile_descriptor(desc: ProfileDescriptor);
pub fn lookup_profile(profile: &str) -> Option<ProfileDescriptor>;
pub fn all_registered_profiles() -> Vec<ProfileDescriptor>;
```
- `utiny-core` 初始预置既有 6 个内置 profile 描述符（保障不链接 `utiny-frontends` 的 `utiny-core`/`utiny-ir` 独立单测 100% 兼容，且继续拒绝未知 profile 如 `c0-unknown/0.1`、`future/0.1`）；
- `FrontendRegistry::register()` 自动调用 `register_profile_descriptor(frontend.descriptor())`，从而任何新注册语言（含参考第三语言或外部 Rust 库调用方自定义语言）无需修改 `utiny-core` 或 `utiny-ir` 即可通过全部 profile 校验、工作区捕获、`.utmod`/`.utir` 校验与 VM 执行。

### 2. `LanguageFrontend` SPI 与 `FrontendRegistry`（`crates/utiny-frontends/src/{spi.rs, registry.rs}`）

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompilationMode {
    WholeProjectV1,
    WholeProjectV2,
    ModularV2,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FrontendCapabilityEntry {
    pub id: String,
    pub status: String,
    pub milestone: String,
    pub acceptance_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FrontendCapabilities {
    pub descriptor: ProfileDescriptor,
    pub compilation_mode: CompilationMode,
    pub features: Vec<String>,
    pub type_capabilities: Vec<FrontendCapabilityEntry>,
    pub explanations: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct FrontendGraphNode {
    pub id: String,
    pub kind: &'static str, // "header" | "stdlib" | "module" | "file"
    pub label: String,
    pub path: Option<String>,
    pub module_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct FrontendGraphEdge {
    pub from: String,
    pub to: String,
    pub kind: &'static str, // "includes" | "imports" | "links_stdlib" | "contains"
    pub source: Option<SourceSpan>,
}

#[derive(Debug, Clone, Default)]
pub struct FrontendDependencyGraph {
    pub extra_nodes: Vec<FrontendGraphNode>,
    pub extra_edges: Vec<FrontendGraphEdge>,
    pub module_deps: BTreeMap<String, Vec<String>>,
}

#[derive(Debug, Clone)]
pub struct UnitCacheInput {
    pub source_digest: String,
    pub cache_key_material: Vec<u8>,
}

pub struct UnitCompileContext<'a> {
    pub workspace: &'a WorkspaceSnapshot,
    pub module: &'a ModuleSnapshot,
    pub target: &'a str,
    pub snapshot_id: &'a str,
    pub dep_interfaces: &'a BTreeMap<String, String>,
    pub dep_exports: &'a BTreeMap<String, utiny_ir::v2::VerifiedModuleIrV2>,
    pub collect_facts: bool,
    pub limits: DiagnosticLimits,
}

#[derive(Debug, Clone)]
pub struct FrontendUnitOutput {
    pub module_id: String,
    pub source_digest: String,
    pub interface_digest: String,
    pub module_ir: Option<ModuleIrV2>,
    pub facts: AnalysisFacts,
    pub diagnostics: DiagnosticBag,
}

pub enum FrontendProgram {
    None,
    V1(ProgramIr),
    V2(ProgramIrV2),
}

pub struct ProjectCompileContext<'a> {
    pub workspace: &'a WorkspaceSnapshot,
    pub target: &'a str,
    pub snapshot_id: &'a str,
    pub require_entry: bool,
    pub collect_facts: bool,
    pub jobs: usize,
    pub limits: DiagnosticLimits,
    pub lex_cache: Option<&'a mut dyn LexCache>,
    pub body_cache_v1: Option<&'a mut dyn BodyCache>,
    pub body_cache_v2: Option<&'a mut dyn BodyCacheV2>,
}

pub struct FrontendProjectOutput {
    pub program: FrontendProgram,
    pub facts: AnalysisFacts,
    pub diagnostics: DiagnosticBag,
    pub package_interfaces: BTreeMap<String, (String, String)>,
}

pub trait LanguageFrontend: Send + Sync {
    fn descriptor(&self) -> ProfileDescriptor;
    fn capabilities(&self) -> FrontendCapabilities;

    /// 可选工作区自动发现钩子（如 go.mod / compile_commands.json）
    fn discover_workspace(&self, _root: &Path) -> Option<DiagnosticResult<ProjectInput>> {
        None
    }

    /// 提取模块/文件/头文件/标准库依赖边（驱动 utiny graph、impact --transitive 与波次并行）
    fn extract_dependencies(
        &self,
        ws: &WorkspaceSnapshot,
    ) -> Result<FrontendDependencyGraph, DiagnosticBag>;

    /// ModularV2 模式：计算单模块缓存键材料（含直接依赖 InterfaceDigest，支撑通用 Early Cutoff）
    fn prepare_unit_key(
        &self,
        _ws: &WorkspaceSnapshot,
        _module: &ModuleSnapshot,
        _dep_interfaces: &BTreeMap<String, String>,
    ) -> Result<UnitCacheInput, DiagnosticBag> {
        Err(DiagnosticBag::from_single(*Diagnostic::project_config(
            "E-SPI-MODE",
            "frontend does not implement ModularV2 unit compilation",
            "use compile_project for whole-project frontends",
        )))
    }

    /// ModularV2 模式：编译单个模块为 ModuleIrV2 + AnalysisFacts + DiagnosticBag
    fn compile_unit(&self, _ctx: &UnitCompileContext<'_>) -> FrontendUnitOutput {
        unreachable!("only called when CompilationMode::ModularV2")
    }

    /// WholeProjectV1 / WholeProjectV2 模式：整项目编译
    fn compile_project(&self, _ctx: &mut ProjectCompileContext<'_>) -> FrontendProjectOutput {
        unreachable!("only called for WholeProjectV1/WholeProjectV2")
    }

    /// 可选虚拟标准库归档（供通用链接器按需拉取）
    fn stdlib_archives(&self, _ws: &WorkspaceSnapshot) -> Vec<&'static VerifiedLibraryArchive> {
        Vec::new()
    }

    fn entry_symbol(&self) -> &'static str {
        "main"
    }

    /// 注册本语言错误码解释规则
    fn explain_rules(&self) -> Vec<ExplainRule> {
        Vec::new()
    }

    /// 为本语言诊断生成结构化可验证补丁建议
    fn build_suggestions(&self, _diagnostic: &Diagnostic, _snapshot: &Snapshot) -> Vec<Suggestion> {
        Vec::new()
    }
}

pub struct FrontendRegistry { /* BTreeMap<String, Arc<dyn LanguageFrontend>> */ }
impl FrontendRegistry {
    pub fn new() -> Self;
    pub fn register(&mut self, frontend: Arc<dyn LanguageFrontend>) -> DiagnosticResult<()>;
    pub fn get(&self, profile: &str) -> Option<&Arc<dyn LanguageFrontend>>;
    pub fn profiles(&self) -> Vec<&str>;
    pub fn all_explain_rules(&self) -> Vec<ExplainRule>;
    pub fn discover_root(&self, root: &Path) -> Option<DiagnosticResult<ProjectInput>>;
    pub fn builtin() -> &'static Self;
}
```

### 3. 通用驱动分发（零语言硬编码）

- `utiny-driver/src/lib.rs`：`Session` 持有 `Arc<FrontendRegistry>`（默认 `FrontendRegistry::builtin()`，且提供 `Session::with_registry(...)` 便于测试动态注入自定义语言）；
- `utiny-driver/src/graph.rs`：调用 `frontend.extract_dependencies(ws)`，用通用 Tarjan SCC 与 Kahn 分层算法输出 `DependencyGraph`；
- `utiny-driver/src/parallel.rs`：实现通用 `compile_modular_v2_parallel(frontend, ws, ...)` 按 `topo_layers` 波次并行调用 `frontend.prepare_unit_key` + 磁盘 `.utmod` 缓存（Early Cutoff）+ `frontend.compile_unit` + `verify_module_ir_v2` + `link_modules_v2`，同时服务 `c11/0.3` 与 `minilang/0.1` 及未来任意模块化语言。

### 4. 参考第三语言选型草案：`minilang/0.1`（M0 待确认）

- Profile：`minilang/0.1`；Target：`utiny-vm64-v2`；Mode：`CompilationMode::ModularV2`；Entry：`EntrySignaturePolicy::I32Return`；扩展名：`.mlang`。
- 语法特性：
  - 模块声明与导入：`module math;`、`import util;`（支持跨模块 `util::fn_name(...)` 调用与循环导入检测 `E-DEP-CYCLE`）；
  - 可见性：`pub fn` 导出 vs `fn` 私有（用于验证私有体改动触发上游 `InterfaceDigest` 不变 → 下游模块 Early Cutoff 零重编）；
  - 标量与聚合类型：`i32`、`i64`、`f64`、`bool`、`struct Name { field: Type, ... }`（支持字段读取与结构体字面量）；
  - 控制流与表达式：`let x: T = expr;`、赋值、`if/else`、`while`、`return`、算术/比较/逻辑运算与显式类型转换 `i32(x)` / `f64(x)`；
  - 完整多错误恢复 + `MiniType::Error` 毒化抑制 + `E-MINILANG-*` 全量 `ExplainRule` + `machine_applicable` 补丁建议（缺失分号、显式数值转换）。

## 备选方案与权衡

- **备选 A**：使用动态库插件（`libloading` / C ABI `.dylib`/`.so`）加载新语言前端。
  - **否决理由**：违反 R5（引入第三方依赖与 `unsafe` FFI），且破坏构建确定性与零外部依赖约束。
- **备选 B**：选用更重的类 TypeScript 子集 `tinyts/0.1` 作为参考第三语言。
  - **权衡**：`minilang/0.1`（推荐）语法更紧凑清晰（约 600–800 行纯 Rust），覆盖多模块 `import`、`pub`/私有可见性、标量+结构体、显式转换、多错误恢复与毒化抑制等全部平台验收维度，且测试维护成本更低；若用户偏好 `tinyts/0.1` 语法风格，可在 M0 暂停点裁决切换。

## 验证方案与子 Agent 分工

- **波次 1 · 子 Agent B 独占写边界**：`crates/utiny-frontends/src/{spi.rs, registry.rs, c0*, go0*, c11*, go1*}` 及 `tests/v04_frontend_recovery.rs`。
- **波次 2 · 子 Agent D 独占写边界**：`crates/utiny-frontends/src/minilang/` + `registry.rs` 1 行注册 + `tests/frontend_spi_contract.rs`（**严禁改动 `utiny-core`/`utiny-ir`/`utiny-driver`/`utiny-cli`**）。
- **波次 2 · 子 Agent E 独占写边界**：`tests/loop_engine_contract.rs`、`tests/rustc_diagnostics_parity.rs`。
- **验收测试 ID**：`TEST-SPI-REG-01`、`TEST-SPI-MIGRATE-01`、`TEST-SPI-MINILANG-E2E-01`、`TEST-SPI-MINILANG-DIAG-01`、`TEST-SPI-MINILANG-GRAPH-PAR-01`、`TEST-SPI-MINILANG-LOOP-01`。
- **验证命令**：`cargo test --locked --workspace --test frontend_spi_contract`、`git diff --name-only` 零核心改动审计。
