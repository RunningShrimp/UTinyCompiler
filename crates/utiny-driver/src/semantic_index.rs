//! TEST-SEMANTIC-INDEX (OPT-09 · Wave 3 · T22): read-only semantic query over
//! compiled IR programs (V1 and V2). Builds a sorted symbol/call index from a
//! `CompiledProgram` and answers `symbols | refs | calls | impact` questions
//! with deterministic JSON-serializable output. Pure: no I/O, no cache writes;
//! the query entry point itself lives in `query_runner`.

use std::collections::BTreeMap;

use serde::Serialize;

use crate::outcomes::CompiledProgram;
use utiny_ir::Instruction;
use utiny_ir::v2::InstructionV2;

/// One symbol in the program index: an IR function definition or a native
/// import declaration (V2 `extern_imports`).
#[derive(Debug, Clone, Serialize, PartialEq, Eq, PartialOrd, Ord)]
pub struct SymbolEntry {
    pub name: String,
    /// `"function"` for an IR definition, `"extern"` for a native import.
    pub kind: &'static str,
    /// Whole-program C ABI export (V2 `exports`); V1 programs export nothing.
    pub exported: bool,
    #[serde(rename = "extern")]
    pub is_extern: bool,
}

/// One resolved call edge: `caller` invokes `callee` at compile time.
#[derive(Debug, Clone, Serialize, PartialEq, Eq, PartialOrd, Ord)]
pub struct CallEdge {
    pub caller: String,
    pub callee: String,
    /// `"direct"` for a compile-time resolved call, `"extern"` for a native
    /// import call site (V2 `CallExtern`).
    pub call_kind: &'static str,
}

/// Sorted semantic index over one compiled program.
#[derive(Debug, Clone)]
pub struct SemanticIndex {
    pub symbols: Vec<SymbolEntry>,
    pub calls: Vec<CallEdge>,
    /// callee -> resolved call edges, key-sorted, edges sorted per callee.
    pub refs: BTreeMap<String, Vec<CallEdge>>,
}

impl SemanticIndex {
    /// Transitive reverse-call closure of `name`, sorted, excluding `name`.
    pub fn impact(&self, name: &str) -> Vec<String> {
        let mut reverse: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for edge in &self.calls {
            reverse
                .entry(edge.callee.as_str())
                .or_default()
                .push(edge.caller.as_str());
        }
        let mut impacted: Vec<String> = Vec::new();
        let mut frontier = vec![name.to_owned()];
        while let Some(current) = frontier.pop() {
            let callers = match reverse.get(current.as_str()) {
                Some(callers) => callers,
                None => continue,
            };
            for caller in callers {
                if *caller == name || impacted.iter().any(|seen| seen == *caller) {
                    continue;
                }
                impacted.push((*caller).to_owned());
                frontier.push((*caller).to_owned());
            }
        }
        impacted.sort();
        impacted
    }
}

/// Extracts the sorted symbol/call index from a V1 or V2 program. Duplicate
/// edges (same caller/callee/kind) are collapsed so the answer depends only on
/// the program content. Compiler-internal symbols (the `__`-prefixed runtime
/// and injected-module names frontends synthesize) are not indexed.
pub fn build_index(program: &CompiledProgram) -> SemanticIndex {
    let mut symbols: Vec<SymbolEntry> = Vec::new();
    let mut calls: Vec<CallEdge> = Vec::new();
    match program {
        CompiledProgram::V1(ir) => {
            let ir = ir.program();
            for function in &ir.functions {
                let Some(name) = semantic_name(&function.name) else {
                    continue;
                };
                symbols.push(SymbolEntry {
                    name,
                    kind: "function",
                    exported: false,
                    is_extern: false,
                });
                collect_v1_calls(&function.name, function, ir, &mut calls);
            }
        }
        CompiledProgram::V2(ir) => {
            let ir = ir.program();
            for function in &ir.functions {
                let Some(name) = semantic_name(&function.name) else {
                    continue;
                };
                let exported = ir.exports.contains_key(&function.name);
                symbols.push(SymbolEntry {
                    name,
                    kind: "function",
                    exported,
                    is_extern: false,
                });
                collect_v2_calls(&function.name, function, ir, &mut calls);
            }
            for import in &ir.extern_imports {
                symbols.push(SymbolEntry {
                    name: import.symbol.clone(),
                    kind: "extern",
                    exported: false,
                    is_extern: true,
                });
            }
        }
    }
    symbols.sort();
    // One source symbol can lower to several IR forms (an entry shim plus the
    // module definition); the query speaks in source names, so collapse them.
    symbols.dedup_by(|a, b| a.name == b.name);
    calls.sort();
    calls.dedup();
    let mut refs: BTreeMap<String, Vec<CallEdge>> = BTreeMap::new();
    for edge in &calls {
        refs.entry(edge.callee.clone())
            .or_default()
            .push(edge.clone());
    }
    SemanticIndex {
        symbols,
        calls,
        refs,
    }
}

/// `__m<unit>_<name>` mangles per-unit symbols; queries speak in source names.
fn display_name(name: &str) -> &str {
    if let Some(rest) = name.strip_prefix("__m") {
        if let Some(underscore) = rest.find('_') {
            if rest[..underscore].chars().all(|c| c.is_ascii_digit()) && underscore > 0 {
                return &rest[underscore + 1..];
            }
        }
    }
    name
}

/// Resolves the query-facing name of an IR symbol: `None` for compiler-
/// internal symbols (`__`-prefixed runtime names and injected modules), the
/// source-level name otherwise (mangle and module prefixes stripped).
fn semantic_name(raw: &str) -> Option<String> {
    let name = display_name(raw);
    let (module, tail) = match name.split_once(':') {
        Some((module, tail)) => (Some(module), tail),
        None => (None, name),
    };
    // `builtins:*` and `__*:*` are frontend-injected namespaces; user code
    // lives under plain names or its own module (`main:helper`).
    let injected = matches!(module, Some(m) if m == "builtins" || m.starts_with("__"));
    if injected || tail.starts_with("__") || tail.is_empty() {
        return None;
    }
    Some(tail.to_owned())
}

fn collect_v1_calls(
    caller: &str,
    function: &utiny_ir::FunctionIr,
    ir: &utiny_ir::ProgramIr,
    calls: &mut Vec<CallEdge>,
) {
    for block in &function.blocks {
        for instruction in &block.instructions {
            if let Instruction::Call { function: target } = instruction {
                if let Some(callee) = ir.functions.get(*target) {
                    if let (Some(caller), Some(callee)) =
                        (semantic_name(caller), semantic_name(&callee.name))
                    {
                        calls.push(CallEdge {
                            caller,
                            callee,
                            call_kind: "direct",
                        });
                    }
                }
            }
        }
    }
}

fn collect_v2_calls(
    caller: &str,
    function: &utiny_ir::v2::FunctionIrV2,
    ir: &utiny_ir::v2::ProgramIrV2,
    calls: &mut Vec<CallEdge>,
) {
    for block in &function.blocks {
        for instruction in &block.instructions {
            match instruction {
                InstructionV2::CallDirect { function: target }
                | InstructionV2::CallDirectVariadic {
                    function: target, ..
                } => {
                    if let Some(callee) = ir.functions.get(*target) {
                        if let (Some(caller), Some(callee)) =
                            (semantic_name(caller), semantic_name(&callee.name))
                        {
                            calls.push(CallEdge {
                                caller,
                                callee,
                                call_kind: "direct",
                            });
                        }
                    }
                }
                InstructionV2::CallExtern { import_idx }
                | InstructionV2::CallExternVariadic { import_idx, .. } => {
                    if let Some(import) = ir.extern_imports.get(*import_idx) {
                        calls.push(CallEdge {
                            caller: caller.to_owned(),
                            callee: import.symbol.clone(),
                            call_kind: "extern",
                        });
                    }
                }
                _ => {}
            }
        }
    }
}
