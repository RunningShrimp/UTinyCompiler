//! Python 3.12+ AST -> `utiny.ir.v2` code generator (`SPEC-PY-001`, `ADR-017 §2.2-2.3`).
//!
//! Lowering strategy:
//! - Every Python value is a `DynValue`; every Python local is a heap-allocated cell inside a
//!   per-function closure environment struct (`[globals, registry, builtins, (defaults...),
//!   captured..., params..., locals..., (generator temp cells...)]`).
//! - All dynamic semantics (attribute/MRO resolution, operator dunders, calls, iteration,
//!   exceptions) are delegated to the `__py_rt` Python layer (`pyrt.rs`) and the
//!   `PY_BUILTINS_RUNTIME` library; the lower emits only control flow, cell/env management,
//!   native global reads, and structured exception plumbing (`TryPush`/`CatchValue`/`ThrowAt`).
//! - Generators are explicit state machines: the factory builds the shared env and a
//!   `CID_GENERATOR` object; the step function dispatches on `__state__` and resumes after
//!   each `yield` with all locals persisted in env cells.
//! - Exceptions travel as a structured `{exc: DynValue, display: String}` packet TypeId so
//!   uncaught tracebacks render the Python exception class name (`E-VM-UNCAUGHT-EXCEPTION`).

use crate::ast::Alias;
use crate::runtime::BUILTIN_CLASSES;
use crate::runtime::CID_NAME_ERROR;
use crate::runtime::CID_TYPE;

use super::ast::{
    Arguments, BinOp, ClassDef, CmpOp, Comprehension, Constant, Expr, ExprKind, FStringPart,
    FunctionDef, PyModule, Span, Stmt, StmtKind, UnaryOp,
};
use super::checker::{is_type_checking_guard, resolve_relative_module, stmts_contain_yield};
use super::runtime::{
    CID_FIRST_USER_CLASS, CID_MODULE, FnBuilder, IntrinsicTable, PyIrTypes, emit_all_intrinsics,
    emit_class_allocator, rt_span,
};
use std::collections::{BTreeMap, BTreeSet};
use utiny_base::diagnostic::SourceSpan;
use utiny_ir::v2::{
    BlockIrV2, CompareOpV2, DynBinaryOp, DynContainerOp, DynLiteral, DynUnaryOp, FunctionIrV2,
    InstructionV2, ProgramIrV2, TerminatorV2, TypeId, TypeKind, TypeTable,
};

// --- bool_const ---
impl<'a> FnCtx<'a> {
    fn bool_const(&mut self, b: bool) -> Temp {
        let t = self.temp_alloc();
        self.fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Bool(b),
        });
        self.t_store(t);
        t
    }

    fn temp_alloc(&mut self) -> Temp {
        let n_cells = self.env_n_cells;
        if let Some(g) = &mut self.gstate {
            if let Some(slot) = g.temp_free.pop() {
                return Temp::Cell(slot);
            }
            if g.temp_next < n_cells {
                let slot = g.temp_next;
                g.temp_next += 1;
                return Temp::Cell(slot);
            }
            // Pool exhausted: recycle the pool base deterministically (temps never nest this deep).
            return Temp::Cell(n_cells - GEN_TEMP_CELLS);
        }
        Temp::Ir(self.fb.alloc_dyn_temp())
    }

    fn temp_free(&mut self, t: Temp) {
        match t {
            Temp::Ir(slot) => self.fb.free_dyn_temp(slot),
            Temp::Cell(slot) => {
                if let Some(g) = &mut self.gstate {
                    g.temp_free.push(slot);
                }
            }
        }
    }

    fn t_load(&mut self, t: Temp) {
        match t {
            Temp::Ir(slot) => self.fb.emit(InstructionV2::LoadLocal(slot)),
            Temp::Cell(slot) => self.emit_cell_read(slot),
        }
    }

    fn t_store(&mut self, t: Temp) {
        match t {
            Temp::Ir(slot) => self.fb.emit(InstructionV2::StoreLocal(slot)),
            Temp::Cell(slot) => self.emit_cell_write_from_stack(slot),
        }
    }

    /// Pushes the value of env cell `slot` (a DynValue) onto the stack.
    fn emit_cell_read(&mut self, slot: usize) {
        self.fb.emit(InstructionV2::LoadLocal(self.env_local));
        self.fb.emit(InstructionV2::FieldPtr {
            ptr_ty: self.env_ptr_ty,
            field_idx: slot,
            out_ptr_ty: self.ptr_ptr_dyn,
        });
        self.fb.emit(InstructionV2::LoadPtrAt {
            ptr_ty: self.ptr_ptr_dyn,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
        self.fb.emit(InstructionV2::LoadPtrAt {
            ptr_ty: self.types.ptr_dyn_ty,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
    }

    /// Pops a DynValue from the stack and stores it into env cell `slot`.
    fn emit_cell_write_from_stack(&mut self, slot: usize) {
        let tmp = self.fb.alloc_dyn_temp();
        self.fb.emit(InstructionV2::StoreLocal(tmp));
        self.fb.emit(InstructionV2::LoadLocal(self.env_local));
        self.fb.emit(InstructionV2::FieldPtr {
            ptr_ty: self.env_ptr_ty,
            field_idx: slot,
            out_ptr_ty: self.ptr_ptr_dyn,
        });
        self.fb.emit(InstructionV2::LoadPtrAt {
            ptr_ty: self.ptr_ptr_dyn,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
        self.fb.emit(InstructionV2::LoadLocal(tmp));
        self.fb.emit(InstructionV2::StorePtrAt {
            ptr_ty: self.types.ptr_dyn_ty,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
        self.fb.free_dyn_temp(tmp);
    }

    /// Creates a fresh heap cell holding the value currently on the stack;
    /// returns the IR local slot holding the cell pointer.
    fn emit_new_cell_from_stack(&mut self) -> usize {
        let v = self.fb.alloc_dyn_temp();
        self.fb.emit(InstructionV2::StoreLocal(v));
        let cp = self.fb.alloc_local(self.types.ptr_dyn_ty);
        self.fb.emit(InstructionV2::HeapAllocAt {
            ptr_ty: self.types.ptr_dyn_ty,
            count_on_stack: false,
            source: self.sp(),
        });
        self.fb.emit(InstructionV2::StoreLocal(cp));
        self.fb.emit(InstructionV2::LoadLocal(cp));
        self.fb.emit(InstructionV2::LoadLocal(v));
        self.fb.emit(InstructionV2::StorePtrAt {
            ptr_ty: self.types.ptr_dyn_ty,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
        self.fb.free_dyn_temp(v);
        cp
    }

    /// Reads a module-global (or builtin) name; native inline implementation.
    fn emit_global_read(&mut self, name: &str) -> Temp {
        let res = self.temp_alloc();
        let blk_mod = self.fb.new_block();
        let blk_no_mod = self.fb.new_block();
        let blk_bi = self.fb.new_block();
        let blk_fail = self.fb.new_block();
        let blk_end = self.fb.new_block();
        // if hasattr(modobj, name): res = getattr
        self.emit_cell_read(0);
        self.fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Str(name.as_bytes().to_vec()),
        });
        self.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ObjHasAttr,
            arity: 2,
            source: self.sp(),
        });
        self.fb.branch(blk_mod, blk_no_mod);
        self.fb.switch_to(blk_mod);
        self.emit_cell_read(0);
        self.fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Str(name.as_bytes().to_vec()),
        });
        self.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ObjGetAttr,
            arity: 2,
            source: self.sp(),
        });
        self.t_store(res);
        self.fb.jump(blk_end);
        // elif hasattr(builtins, name): res = getattr(builtins)
        self.fb.switch_to(blk_no_mod);
        self.emit_cell_read(2);
        self.fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Str(name.as_bytes().to_vec()),
        });
        self.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ObjHasAttr,
            arity: 2,
            source: self.sp(),
        });
        self.fb.branch(blk_bi, blk_fail);
        self.fb.switch_to(blk_bi);
        self.emit_cell_read(2);
        self.fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Str(name.as_bytes().to_vec()),
        });
        self.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ObjGetAttr,
            arity: 2,
            source: self.sp(),
        });
        self.t_store(res);
        self.fb.jump(blk_end);
        // else: raise NameError — directly emitted (class allocator + raise
        // packet intrinsic), NOT via a builtins-dict helper lookup, so the
        // miss path stays self-sufficient even when the prelude is narrowed
        // (TEST-PY3-NARROW, route D of the 2026-12-11 research report).
        self.fb.switch_to(blk_fail);
        let name_t = self.str_const(name);
        let disp = self.str_const(&format!("name '{name}' is not defined"));
        let alloc_idx = self.prog.intrinsics.class_allocs[&CID_NAME_ERROR];
        let unit = self.temp_alloc();
        self.fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Null,
        });
        self.t_store(unit);
        self.t_load(unit);
        self.t_load(unit);
        self.fb.emit(InstructionV2::CallDirect {
            function: alloc_idx,
        });
        let exc = self.temp_alloc();
        self.t_store(exc);
        let _ = self.emit_intrinsic("__ut_raise_packet", &[exc, disp]);
        self.temp_free(exc);
        self.temp_free(unit);
        self.temp_free(name_t);
        self.temp_free(disp);
        self.fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Null,
        });
        self.t_store(res);
        self.fb.jump(blk_end);
        self.fb.switch_to(blk_end);
        res
    }

    /// Fetches an attribute from the builtins module object (runtime helper or class).
    fn emit_builtin_fetch(&mut self, name: &str) -> Temp {
        let t = self.temp_alloc();
        self.emit_cell_read(2);
        self.fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Str(name.as_bytes().to_vec()),
        });
        self.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ObjGetAttr,
            arity: 2,
            source: self.sp(),
        });
        self.t_store(t);
        t
    }

    /// Calls an IR intrinsic directly with DynValue arguments.
    fn emit_intrinsic(&mut self, name: &str, args: &[Temp]) -> Temp {
        let &(idx, _) = self
            .prog
            .intrinsics
            .funcs
            .get(name)
            .unwrap_or_else(|| panic!("missing IR intrinsic: {name}"));
        for a in args {
            self.t_load(*a);
        }
        self.fb.emit(InstructionV2::CallDirect { function: idx });
        let t = self.temp_alloc();
        self.t_store(t);
        t
    }

    /// Calls a Python-level runtime helper (DynVal::Func) with positional args.
    fn emit_helper_call(&mut self, name: &str, args: &[Temp]) -> Temp {
        if std::env::var("PY3_TRACE_HELPERS").is_ok() {
            let msg = self.str_const(&format!("CALL {name}\n"));
            let _ = self.emit_intrinsic("__ut_stderr", &[msg]);
        }
        let f = self.emit_builtin_fetch(name);
        let args_t = self.temp_alloc();
        for a in args {
            self.t_load(*a);
        }
        self.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeList,
            arity: args.len(),
            source: self.sp(),
        });
        self.t_store(args_t);
        let kw_t = self.temp_alloc();
        self.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeDict,
            arity: 0,
            source: self.sp(),
        });
        self.t_store(kw_t);
        let res = self.temp_alloc();
        self.t_load(f);
        self.t_load(args_t);
        self.t_load(kw_t);
        self.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::CallDyn,
            arity: 2,
            source: self.sp(),
        });
        self.t_store(res);
        self.temp_free(f);
        self.temp_free(args_t);
        self.temp_free(kw_t);
        res
    }
}

// --- builtins_module ---
const BUILTINS_MODULE: &str = "builtins";

// ============================================================================
// Program-level plans
// ============================================================================

pub struct LowerModule<'a> {
    pub id: String,
    pub file: String,
    pub is_pkg: bool,
    pub ast: &'a PyModule,
}

#[derive(Debug, Clone, Default)]
struct ParamLayout {
    posonly: usize,
    pos_names: Vec<String>,
    n_defaults: usize,
    kwonly_names: Vec<String>,
    has_vararg: bool,
    has_kwarg: bool,
    has_defaults: bool,
    has_kw_defaults: bool,
    canonical: Vec<String>,
    simple: bool,
}

#[derive(Debug, Clone, Default)]
struct ScopeInfo {
    captured: Vec<String>,
    cell_index: BTreeMap<String, usize>,
    n_cells: usize,
    globals: BTreeSet<String>,
    params: ParamLayout,
}

#[derive(Debug)]
enum FnBody<'a> {
    Def(&'a FunctionDef),
    Lambda(&'a Arguments, &'a Expr),
    GenExp(&'a Expr, &'a [Comprehension]),
}

#[derive(Debug)]
struct FnSite<'a> {
    ir_name: String,
    module_idx: usize,
    parent: Option<usize>,
    body: FnBody<'a>,
    is_generator: bool,
    span: Span,
    enclosing_class: Option<String>,
    scope: ScopeInfo,
    fn_index: usize,
    step_index: usize,
}

#[derive(Debug)]
struct ClassSite {
    cid: u32,
    alloc_index: usize,
}

/// Read-only program view shared across per-function emitters.
struct ProgView {
    types: PyIrTypes,
    ptr_ptr_dyn: TypeId,
    packet_ty: TypeId,
    env3_ptr_ty: TypeId,
    intrinsics: IntrinsicTable,
    /// (parent_site|-1, module_idx, name, span_start) -> site idx for `def` statements.
    def_site: BTreeMap<(i64, usize, String, usize), usize>,
    /// (parent_site|-1, module_idx, span_start, kind 0=lambda/1=genexp) -> site idx.
    anon_site: BTreeMap<(i64, usize, usize, u8), usize>,
    site_env: Vec<(usize, usize, usize, bool)>, // (fn_index, step_index, n_cells, is_generator)
    site_env_ptr_ty: Vec<TypeId>,
    site_captured: Vec<Vec<String>>,
    site_param_flags: Vec<(bool, bool)>, // (has_defaults, has_kw_defaults)
    site_cells: Vec<BTreeMap<String, usize>>,
    site_params: Vec<ParamLayout>,
    class_alloc: BTreeMap<(usize, usize), (u32, usize)>,
    module_ids: Vec<String>,
    module_is_pkg: Vec<bool>,
}

impl ProgView {
    fn site_cell_index(&self, site_idx: usize, name: &str) -> usize {
        self.site_cells[site_idx][name]
    }

    fn site_params(&self, site_idx: usize) -> &ParamLayout {
        &self.site_params[site_idx]
    }
}

// ============================================================================
// Scope analysis helpers
// ============================================================================

fn collect_target_names(e: &Expr, out: &mut BTreeSet<String>) {
    match &e.kind {
        ExprKind::Name(n) => {
            out.insert(n.clone());
        }
        ExprKind::Tuple(elts) | ExprKind::List(elts) => {
            for x in elts {
                collect_target_names(x, out);
            }
        }
        ExprKind::Starred(inner) => collect_target_names(inner, out),
        _ => {}
    }
}

struct FuncFacts {
    assigned: BTreeSet<String>,
    reads: BTreeSet<String>,
    globals: BTreeSet<String>,
    nonlocals: BTreeSet<String>,
}

impl FuncFacts {
    fn new() -> Self {
        Self {
            assigned: BTreeSet::new(),
            reads: BTreeSet::new(),
            globals: BTreeSet::new(),
            nonlocals: BTreeSet::new(),
        }
    }
}

// --- collect_expr_reads_fn ---
fn collect_expr_reads(e: &Expr, out: &mut BTreeSet<String>) {
    match &e.kind {
        ExprKind::Name(n) => {
            out.insert(n.clone());
        }
        ExprKind::BoolOp { values, .. } => {
            for v in values {
                collect_expr_reads(v, out);
            }
        }
        ExprKind::NamedExpr { value, .. } => collect_expr_reads(value, out),
        ExprKind::BinOp { left, right, .. } => {
            collect_expr_reads(left, out);
            collect_expr_reads(right, out);
        }
        ExprKind::UnaryOp { operand, .. } => collect_expr_reads(operand, out),
        ExprKind::Lambda { .. } => {}
        ExprKind::IfExp { test, body, orelse } => {
            collect_expr_reads(test, out);
            collect_expr_reads(body, out);
            collect_expr_reads(orelse, out);
        }
        ExprKind::Dict { keys, values } => {
            for k in keys.iter().flatten() {
                collect_expr_reads(k, out);
            }
            for v in values {
                collect_expr_reads(v, out);
            }
        }
        ExprKind::Set(elts) | ExprKind::List(elts) | ExprKind::Tuple(elts) => {
            for x in elts {
                collect_expr_reads(x, out);
            }
        }
        ExprKind::ListComp { elt, generators }
        | ExprKind::SetComp { elt, generators }
        | ExprKind::GeneratorExp { elt, generators } => {
            for g in generators {
                collect_expr_reads(&g.iter, out);
                for c in &g.ifs {
                    collect_expr_reads(c, out);
                }
                collect_target_names(&g.target, out);
            }
            collect_expr_reads(elt, out);
        }
        ExprKind::DictComp {
            key,
            value,
            generators,
        } => {
            for g in generators {
                collect_expr_reads(&g.iter, out);
                for c in &g.ifs {
                    collect_expr_reads(c, out);
                }
                collect_target_names(&g.target, out);
            }
            collect_expr_reads(key, out);
            collect_expr_reads(value, out);
        }
        ExprKind::Yield(inner) => {
            if let Some(x) = inner {
                collect_expr_reads(x, out);
            }
        }
        ExprKind::YieldFrom(inner) => collect_expr_reads(inner, out),
        ExprKind::Compare {
            left, comparators, ..
        } => {
            collect_expr_reads(left, out);
            for c in comparators {
                collect_expr_reads(c, out);
            }
        }
        ExprKind::Call {
            func,
            args,
            keywords,
        } => {
            collect_expr_reads(func, out);
            for a in args {
                collect_expr_reads(a, out);
            }
            for k in keywords {
                collect_expr_reads(&k.value, out);
            }
        }
        ExprKind::JoinedStr(parts) => {
            for p in parts {
                if let FStringPart::FormattedValue {
                    expr, format_spec, ..
                } = p
                {
                    collect_expr_reads(expr, out);
                    if let Some(spec) = format_spec {
                        for sp in spec {
                            if let FStringPart::FormattedValue { expr, .. } = sp {
                                collect_expr_reads(expr, out);
                            }
                        }
                    }
                }
            }
        }
        ExprKind::Constant(_) => {}
        ExprKind::Attribute { value, .. } => collect_expr_reads(value, out),
        ExprKind::Subscript { value, slice } => {
            collect_expr_reads(value, out);
            collect_expr_reads(slice, out);
        }
        ExprKind::Slice { lower, upper, step } => {
            for x in [lower, upper, step].into_iter().flatten() {
                collect_expr_reads(x, out);
            }
        }
        ExprKind::Starred(inner) => collect_expr_reads(inner, out),
    }
}

// --- collect_stmt_facts_fn ---
fn collect_stmt_facts(stmts: &[Stmt], facts: &mut FuncFacts, in_class_body: bool) {
    for s in stmts {
        match &s.kind {
            StmtKind::FunctionDef(fd) => {
                if !in_class_body {
                    facts.assigned.insert(fd.name.clone());
                }
                // Decorators and defaults evaluate in the CURRENT scope.
                for d in &fd.decorators {
                    collect_expr_reads(d, &mut facts.reads);
                }
                for d in &fd.args.defaults {
                    collect_expr_reads(d, &mut facts.reads);
                }
                for d in fd.args.kw_defaults.iter().flatten() {
                    collect_expr_reads(d, &mut facts.reads);
                }
                // Nested function body has its own scope: skip.
            }
            StmtKind::ClassDef(cd) => {
                if !in_class_body {
                    facts.assigned.insert(cd.name.clone());
                }
                for d in &cd.decorators {
                    collect_expr_reads(d, &mut facts.reads);
                }
                for b in &cd.bases {
                    collect_expr_reads(b, &mut facts.reads);
                }
                for k in &cd.keywords {
                    collect_expr_reads(&k.value, &mut facts.reads);
                }
                // Class body reads count as enclosing reads (they execute eagerly here),
                // but class-body assignments land in the class namespace, not locals.
                collect_stmt_facts(&cd.body, facts, true);
            }
            StmtKind::Assign { targets, value } => {
                collect_expr_reads(value, &mut facts.reads);
                for t in targets {
                    if !in_class_body {
                        collect_target_names(t, &mut facts.assigned);
                    }
                    collect_expr_reads(t, &mut facts.reads);
                }
            }
            StmtKind::AugAssign { target, value, .. } => {
                collect_expr_reads(value, &mut facts.reads);
                collect_expr_reads(target, &mut facts.reads);
                if !in_class_body {
                    collect_target_names(target, &mut facts.assigned);
                }
            }
            StmtKind::AnnAssign {
                target,
                annotation: _,
                value,
            } => {
                if let Some(v) = value {
                    collect_expr_reads(v, &mut facts.reads);
                }
                if !in_class_body {
                    collect_target_names(target, &mut facts.assigned);
                }
            }
            StmtKind::TypeAlias { name, value, .. } => {
                if !in_class_body {
                    facts.assigned.insert(name.clone());
                }
                collect_expr_reads(value, &mut facts.reads);
            }
            StmtKind::For {
                target,
                iter,
                body,
                orelse,
            } => {
                collect_expr_reads(iter, &mut facts.reads);
                if !in_class_body {
                    collect_target_names(target, &mut facts.assigned);
                }
                collect_stmt_facts(body, facts, in_class_body);
                collect_stmt_facts(orelse, facts, in_class_body);
            }
            StmtKind::While { test, body, orelse } => {
                collect_expr_reads(test, &mut facts.reads);
                collect_stmt_facts(body, facts, in_class_body);
                collect_stmt_facts(orelse, facts, in_class_body);
            }
            StmtKind::If { test, body, orelse } => {
                collect_expr_reads(test, &mut facts.reads);
                collect_stmt_facts(body, facts, in_class_body);
                collect_stmt_facts(orelse, facts, in_class_body);
            }
            StmtKind::With { items, body } => {
                for it in items {
                    collect_expr_reads(&it.context_expr, &mut facts.reads);
                    if !in_class_body {
                        if let Some(v) = &it.optional_vars {
                            collect_target_names(v, &mut facts.assigned);
                        }
                    }
                }
                collect_stmt_facts(body, facts, in_class_body);
            }
            StmtKind::Try {
                body,
                handlers,
                orelse,
                finalbody,
            } => {
                collect_stmt_facts(body, facts, in_class_body);
                for h in handlers {
                    if let Some(t) = &h.typ {
                        collect_expr_reads(t, &mut facts.reads);
                    }
                    if !in_class_body {
                        if let Some((n, _)) = &h.name {
                            facts.assigned.insert(n.clone());
                        }
                    }
                    collect_stmt_facts(&h.body, facts, in_class_body);
                }
                collect_stmt_facts(orelse, facts, in_class_body);
                collect_stmt_facts(finalbody, facts, in_class_body);
            }
            StmtKind::Raise { exc, cause } => {
                if let Some(e) = exc {
                    collect_expr_reads(e, &mut facts.reads);
                }
                if let Some(c) = cause {
                    collect_expr_reads(c, &mut facts.reads);
                }
            }
            StmtKind::Assert { test, msg } => {
                collect_expr_reads(test, &mut facts.reads);
                if let Some(m) = msg {
                    collect_expr_reads(m, &mut facts.reads);
                }
            }
            StmtKind::Import(aliases) => {
                if !in_class_body {
                    for a in aliases {
                        if a.name != "__future__" {
                            facts.assigned.insert(
                                a.asname.clone().unwrap_or_else(|| {
                                    a.name.split('.').next().unwrap().to_owned()
                                }),
                            );
                        }
                    }
                }
            }
            StmtKind::ImportFrom {
                level: _,
                module,
                names,
            } => {
                if !in_class_body && module.as_deref() != Some("__future__") {
                    for a in names {
                        if a.name != "*" {
                            facts
                                .assigned
                                .insert(a.asname.clone().unwrap_or_else(|| a.name.clone()));
                        }
                    }
                }
            }
            StmtKind::Global(names) => {
                for (n, _) in names {
                    facts.globals.insert(n.clone());
                }
            }
            StmtKind::Nonlocal(names) => {
                for (n, _) in names {
                    facts.nonlocals.insert(n.clone());
                }
            }
            StmtKind::Delete(targets) => {
                for t in targets {
                    collect_expr_reads(t, &mut facts.reads);
                }
            }
            StmtKind::Return(Some(e)) | StmtKind::Expr(e) => {
                collect_expr_reads(e, &mut facts.reads);
            }
            StmtKind::Return(None) | StmtKind::Pass | StmtKind::Break | StmtKind::Continue => {}
        }
    }
}

// --- discover_class_sites_fn ---
fn discover_class_sites(
    stmts: &[Stmt],
    module_idx: usize,
    counter: &mut usize,
    next_cid: &mut u32,
    out: &mut BTreeMap<(usize, usize), ClassSite>,
) {
    for s in stmts {
        match &s.kind {
            StmtKind::ClassDef(cd) => {
                let cid = *next_cid;
                *next_cid += 1;
                *counter += 1;
                out.insert(
                    (module_idx, cd.name_span.start),
                    ClassSite {
                        cid,
                        alloc_index: 0,
                    },
                );
                discover_class_sites(&cd.body, module_idx, counter, next_cid, out);
            }
            StmtKind::FunctionDef(fd) => {
                discover_class_sites(&fd.body, module_idx, counter, next_cid, out);
            }
            StmtKind::For { body, orelse, .. } | StmtKind::While { body, orelse, .. } => {
                discover_class_sites(body, module_idx, counter, next_cid, out);
                discover_class_sites(orelse, module_idx, counter, next_cid, out);
            }
            StmtKind::If { body, orelse, .. } => {
                discover_class_sites(body, module_idx, counter, next_cid, out);
                discover_class_sites(orelse, module_idx, counter, next_cid, out);
            }
            StmtKind::With { body, .. } => {
                discover_class_sites(body, module_idx, counter, next_cid, out);
            }
            StmtKind::Try {
                body,
                handlers,
                orelse,
                finalbody,
            } => {
                discover_class_sites(body, module_idx, counter, next_cid, out);
                for h in handlers {
                    discover_class_sites(&h.body, module_idx, counter, next_cid, out);
                }
                discover_class_sites(orelse, module_idx, counter, next_cid, out);
                discover_class_sites(finalbody, module_idx, counter, next_cid, out);
            }
            _ => {}
        }
    }
}

// ============================================================================
// Scope analysis
// ============================================================================

/// Per-site raw scope facts: (locals, declared globals, own free-variable candidates).
type SiteFacts = (BTreeSet<String>, BTreeSet<String>, BTreeSet<String>);

fn analyze_site_facts(site: &FnSite<'_>) -> SiteFacts {
    let mut facts = FuncFacts::new();
    match &site.body {
        FnBody::Def(fd) => {
            collect_stmt_facts(&fd.body, &mut facts, false);
        }
        FnBody::Lambda(_, body) => {
            collect_expr_reads(body, &mut facts.reads);
        }
        FnBody::GenExp(elt, generators) => {
            for g in generators.iter() {
                collect_expr_reads(&g.iter, &mut facts.reads);
                for c in &g.ifs {
                    collect_expr_reads(c, &mut facts.reads);
                }
                collect_target_names(&g.target, &mut facts.assigned);
            }
            collect_expr_reads(elt, &mut facts.reads);
        }
    }
    for g in &facts.globals {
        facts.assigned.remove(g);
    }
    for n in &facts.nonlocals {
        facts.assigned.remove(n);
    }
    let mut locals: BTreeSet<String> = facts.assigned.clone();
    let params = param_layout_of(site);
    for p in &params.canonical {
        locals.insert(p.clone());
    }
    let own_free: BTreeSet<String> = facts
        .reads
        .iter()
        .chain(facts.nonlocals.iter())
        .filter(|n| !locals.contains(*n) && !facts.globals.contains(*n))
        .cloned()
        .collect();
    (locals, facts.globals, own_free)
}

fn param_layout_of(site: &FnSite<'_>) -> ParamLayout {
    let mut params = ParamLayout::default();
    match &site.body {
        FnBody::Def(fd) => build_param_layout(&fd.args, &mut params),
        FnBody::Lambda(args, _) => build_param_layout(args, &mut params),
        FnBody::GenExp(..) => {}
    }
    params
}

fn finalize_site_scope(
    sites: &[FnSite<'_>],
    idx: usize,
    facts_per_site: &[SiteFacts],
    free_sets: &[BTreeSet<String>],
    final_captured: &[Vec<String>],
) -> ScopeInfo {
    let site = &sites[idx];
    let (locals, globals, _) = &facts_per_site[idx];
    let params = param_layout_of(site);
    let mut scope = ScopeInfo {
        globals: globals.clone(),
        params: params.clone(),
        ..ScopeInfo::default()
    };
    // Resolve free names against ancestor FINAL cell layouts (nearest scope wins).
    if site.parent.is_some() {
        let mut resolved: BTreeSet<String> = BTreeSet::new();
        let mut remaining = free_sets[idx].clone();
        let mut cur = site.parent;
        while let Some(pidx) = cur {
            let (plocals, _, _) = &facts_per_site[pidx];
            let pcells = &final_captured[pidx];
            let mut next_remaining = BTreeSet::new();
            for name in &remaining {
                if plocals.contains(name) || pcells.contains(name) {
                    resolved.insert(name.clone());
                } else {
                    next_remaining.insert(name.clone());
                }
            }
            remaining = next_remaining;
            cur = sites[pidx].parent;
        }
        scope.captured = resolved.into_iter().collect();
    }
    // Cell layout: [globals, registry, builtins, (defs), (kwdefs), captured..., params..., locals...]
    let mut idx_counter = 3usize;
    if params.has_defaults {
        idx_counter += 1;
    }
    if params.has_kw_defaults {
        idx_counter += 1;
    }
    for name in &scope.captured {
        scope.cell_index.insert(name.clone(), idx_counter);
        idx_counter += 1;
    }
    let param_set: BTreeSet<String> = params.canonical.iter().cloned().collect();
    for name in &params.canonical {
        scope.cell_index.insert(name.clone(), idx_counter);
        idx_counter += 1;
    }
    let mut other_locals: Vec<String> = locals
        .iter()
        .filter(|n| !param_set.contains(*n) && !scope.captured.contains(*n))
        .cloned()
        .collect();
    other_locals.sort();
    for name in other_locals {
        scope.cell_index.insert(name, idx_counter);
        idx_counter += 1;
    }
    if site.is_generator {
        idx_counter += GEN_TEMP_CELLS;
    }
    scope.n_cells = idx_counter;
    scope
}

const GEN_TEMP_CELLS: usize = 48;

fn build_param_layout(args: &Arguments, out: &mut ParamLayout) {
    out.posonly = args.posonlyargs.len();
    out.pos_names = args.all_positional().map(|a| a.name.clone()).collect();
    out.n_defaults = args.defaults.len();
    out.kwonly_names = args.kwonlyargs.iter().map(|a| a.name.clone()).collect();
    out.has_vararg = args.vararg.is_some();
    out.has_kwarg = args.kwarg.is_some();
    out.has_defaults = !args.defaults.is_empty();
    out.has_kw_defaults = args.kw_defaults.iter().any(Option::is_some);
    out.canonical = out.pos_names.clone();
    if let Some(v) = &args.vararg {
        out.canonical.push(v.name.clone());
    }
    out.canonical.extend(out.kwonly_names.iter().cloned());
    if let Some(k) = &args.kwarg {
        out.canonical.push(k.name.clone());
    }
    out.simple = out.n_defaults == 0
        && out.kwonly_names.is_empty()
        && !out.has_vararg
        && !out.has_kwarg
        && out.posonly == 0;
}

// ============================================================================
// Emission context
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Temp {
    Ir(usize),
    Cell(usize),
}

struct GenState {
    gen_local: usize,
    args_local: usize,
    next_yield: usize,
    resume_blocks: Vec<usize>,
    temp_next: usize,
    temp_free: Vec<usize>,
}

struct FnCtx<'a> {
    prog: &'a ProgView,
    fb: FnBuilder,
    types: PyIrTypes,
    ptr_ptr_dyn: TypeId,
    packet_ty: TypeId,
    env_local: usize,
    env_ptr_ty: TypeId,
    env_n_cells: usize,
    cell_index: BTreeMap<String, usize>,
    globals: BTreeSet<String>,
    class_mode: Option<Temp>,
    enclosing_class: Option<String>,
    self_name: Option<String>,
    module_idx: usize,
    site_key: i64,
    loop_stack: Vec<(usize, usize, usize)>,
    finally_stack: Vec<&'a [Stmt]>,
    gstate: Option<GenState>,
    cur_file: String,
    cur_span: Span,
}

impl<'a> FnCtx<'a> {
    fn sp(&self) -> SourceSpan {
        SourceSpan {
            file: self.cur_file.clone(),
            start: self.cur_span.start,
            end: self.cur_span.end,
        }
    }

    fn null_const(&mut self) -> Temp {
        let t = self.temp_alloc();
        self.fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Null,
        });
        self.t_store(t);
        t
    }

    fn str_const(&mut self, s: &str) -> Temp {
        let t = self.temp_alloc();
        self.fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Str(s.as_bytes().to_vec()),
        });
        self.t_store(t);
        t
    }

    fn int_const(&mut self, v: i64) -> Temp {
        let t = self.temp_alloc();
        self.fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::BigInt(v.to_string()),
        });
        self.t_store(t);
        t
    }
}

// --- discover_sites_in_expr_fn ---
#[allow(clippy::too_many_arguments)]
fn discover_sites_in_expr<'a>(
    e: &'a Expr,
    module_idx: usize,
    parent: Option<usize>,
    prefix: &str,
    class_ctx: Option<&str>,
    lambda_n: &mut usize,
    genexp_n: &mut usize,
    sites: &mut Vec<FnSite<'a>>,
) {
    match &e.kind {
        ExprKind::Lambda { args, body } => {
            let ir_name = format!("{prefix}<lambda{lambda_n}>");
            *lambda_n += 1;
            let idx = sites.len();
            sites.push(FnSite {
                ir_name: ir_name.clone(),
                module_idx,
                parent,
                body: FnBody::Lambda(args, body),
                is_generator: false,
                span: e.span.clone(),
                enclosing_class: class_ctx.map(str::to_owned),
                scope: ScopeInfo::default(),
                fn_index: 0,
                step_index: 0,
            });
            let child_prefix = format!("{ir_name}.");
            discover_sites_in_expr(
                body,
                module_idx,
                Some(idx),
                &child_prefix,
                None,
                &mut 0,
                &mut 0,
                sites,
            );
        }
        ExprKind::GeneratorExp { elt, generators } => {
            let ir_name = format!("{prefix}<genexp{genexp_n}>");
            *genexp_n += 1;
            let idx = sites.len();
            sites.push(FnSite {
                ir_name: ir_name.clone(),
                module_idx,
                parent,
                body: FnBody::GenExp(elt, generators),
                is_generator: true,
                span: e.span.clone(),
                enclosing_class: class_ctx.map(str::to_owned),
                scope: ScopeInfo::default(),
                fn_index: 0,
                step_index: 0,
            });
            let child_prefix = format!("{ir_name}.");
            discover_sites_in_expr(
                elt,
                module_idx,
                Some(idx),
                &child_prefix,
                None,
                &mut 0,
                &mut 0,
                sites,
            );
        }
        ExprKind::BoolOp { values, .. } => {
            for v in values {
                discover_sites_in_expr(
                    v, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
                );
            }
        }
        ExprKind::NamedExpr { value, .. } => discover_sites_in_expr(
            value, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
        ),
        ExprKind::BinOp { left, right, .. } => {
            discover_sites_in_expr(
                left, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
            );
            discover_sites_in_expr(
                right, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
            );
        }
        ExprKind::UnaryOp { operand, .. } => discover_sites_in_expr(
            operand, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
        ),
        ExprKind::IfExp { test, body, orelse } => {
            discover_sites_in_expr(
                test, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
            );
            discover_sites_in_expr(
                body, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
            );
            discover_sites_in_expr(
                orelse, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
            );
        }
        ExprKind::Dict { keys, values } => {
            for k in keys.iter().flatten() {
                discover_sites_in_expr(
                    k, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
                );
            }
            for v in values {
                discover_sites_in_expr(
                    v, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
                );
            }
        }
        ExprKind::Set(elts) | ExprKind::List(elts) | ExprKind::Tuple(elts) => {
            for x in elts {
                discover_sites_in_expr(
                    x, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
                );
            }
        }
        ExprKind::ListComp { elt, generators } | ExprKind::SetComp { elt, generators } => {
            discover_sites_in_expr(
                elt, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
            );
            for g in generators {
                discover_sites_in_expr(
                    &g.iter, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
                );
                for c in &g.ifs {
                    discover_sites_in_expr(
                        c, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
                    );
                }
            }
        }
        ExprKind::DictComp {
            key,
            value,
            generators,
        } => {
            discover_sites_in_expr(
                key, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
            );
            discover_sites_in_expr(
                value, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
            );
            for g in generators {
                discover_sites_in_expr(
                    &g.iter, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
                );
                for c in &g.ifs {
                    discover_sites_in_expr(
                        c, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
                    );
                }
            }
        }
        ExprKind::Yield(Some(x)) | ExprKind::YieldFrom(x) => discover_sites_in_expr(
            x, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
        ),
        ExprKind::Yield(None) => {}
        ExprKind::Compare {
            left, comparators, ..
        } => {
            discover_sites_in_expr(
                left, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
            );
            for c in comparators {
                discover_sites_in_expr(
                    c, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
                );
            }
        }
        ExprKind::Call {
            func,
            args,
            keywords,
        } => {
            discover_sites_in_expr(
                func, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
            );
            for a in args {
                discover_sites_in_expr(
                    a, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
                );
            }
            for k in keywords {
                discover_sites_in_expr(
                    &k.value, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
                );
            }
        }
        ExprKind::JoinedStr(parts) => {
            for p in parts {
                if let FStringPart::FormattedValue {
                    expr, format_spec, ..
                } = p
                {
                    discover_sites_in_expr(
                        expr, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
                    );
                    if let Some(spec) = format_spec {
                        for sp in spec {
                            if let FStringPart::FormattedValue { expr, .. } = sp {
                                discover_sites_in_expr(
                                    expr, module_idx, parent, prefix, class_ctx, lambda_n,
                                    genexp_n, sites,
                                );
                            }
                        }
                    }
                }
            }
        }
        ExprKind::Attribute { value, .. } => discover_sites_in_expr(
            value, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
        ),
        ExprKind::Subscript { value, slice } => {
            discover_sites_in_expr(
                value, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
            );
            discover_sites_in_expr(
                slice, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
            );
        }
        ExprKind::Slice { lower, upper, step } => {
            for x in [lower, upper, step].into_iter().flatten() {
                discover_sites_in_expr(
                    x, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
                );
            }
        }
        ExprKind::Starred(inner) => discover_sites_in_expr(
            inner, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
        ),
        ExprKind::Constant(_) | ExprKind::Name(_) => {}
    }
}

// --- discover_sites_in_stmts_fn ---
// ============================================================================
// Site discovery
// ============================================================================

fn discover_sites_in_stmts<'a>(
    stmts: &'a [Stmt],
    module_idx: usize,
    parent: Option<usize>,
    prefix: &str,
    class_ctx: Option<&str>,
    sites: &mut Vec<FnSite<'a>>,
) {
    let mut lambda_n = 0usize;
    let mut genexp_n = 0usize;
    for s in stmts {
        discover_sites_in_stmt(
            s,
            module_idx,
            parent,
            prefix,
            class_ctx,
            &mut lambda_n,
            &mut genexp_n,
            sites,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn discover_sites_in_stmt<'a>(
    s: &'a Stmt,
    module_idx: usize,
    parent: Option<usize>,
    prefix: &str,
    class_ctx: Option<&str>,
    lambda_n: &mut usize,
    genexp_n: &mut usize,
    sites: &mut Vec<FnSite<'a>>,
) {
    match &s.kind {
        StmtKind::FunctionDef(fd) => {
            let ir_name = format!("{prefix}{}", fd.name);
            let idx = sites.len();
            sites.push(FnSite {
                ir_name: ir_name.clone(),
                module_idx,
                parent,
                body: FnBody::Def(fd),
                is_generator: stmts_contain_yield(&fd.body),
                span: fd.name_span.clone(),
                enclosing_class: class_ctx.map(str::to_owned),
                scope: ScopeInfo::default(),
                fn_index: 0,
                step_index: 0,
            });
            let child_prefix = format!("{ir_name}.");
            discover_sites_in_stmts(&fd.body, module_idx, Some(idx), &child_prefix, None, sites);
        }
        StmtKind::ClassDef(cd) => {
            let class_prefix = format!("{prefix}{}.", cd.name);
            discover_sites_in_stmts(
                &cd.body,
                module_idx,
                parent,
                &class_prefix,
                Some(cd.name.as_str()),
                sites,
            );
        }
        StmtKind::For {
            body,
            orelse,
            iter,
            target,
        } => {
            discover_sites_in_expr(
                iter, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
            );
            discover_sites_in_expr(
                target, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
            );
            discover_sites_in_stmts(body, module_idx, parent, prefix, class_ctx, sites);
            discover_sites_in_stmts(orelse, module_idx, parent, prefix, class_ctx, sites);
        }
        StmtKind::While { test, body, orelse } => {
            discover_sites_in_expr(
                test, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
            );
            discover_sites_in_stmts(body, module_idx, parent, prefix, class_ctx, sites);
            discover_sites_in_stmts(orelse, module_idx, parent, prefix, class_ctx, sites);
        }
        StmtKind::If { test, body, orelse } => {
            discover_sites_in_expr(
                test, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
            );
            discover_sites_in_stmts(body, module_idx, parent, prefix, class_ctx, sites);
            discover_sites_in_stmts(orelse, module_idx, parent, prefix, class_ctx, sites);
        }
        StmtKind::With { items, body } => {
            for it in items {
                discover_sites_in_expr(
                    &it.context_expr,
                    module_idx,
                    parent,
                    prefix,
                    class_ctx,
                    lambda_n,
                    genexp_n,
                    sites,
                );
            }
            discover_sites_in_stmts(body, module_idx, parent, prefix, class_ctx, sites);
        }
        StmtKind::Try {
            body,
            handlers,
            orelse,
            finalbody,
        } => {
            discover_sites_in_stmts(body, module_idx, parent, prefix, class_ctx, sites);
            for h in handlers {
                if let Some(t) = &h.typ {
                    discover_sites_in_expr(
                        t, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
                    );
                }
                discover_sites_in_stmts(&h.body, module_idx, parent, prefix, class_ctx, sites);
            }
            discover_sites_in_stmts(orelse, module_idx, parent, prefix, class_ctx, sites);
            discover_sites_in_stmts(finalbody, module_idx, parent, prefix, class_ctx, sites);
        }
        StmtKind::Assign { targets, value } => {
            discover_sites_in_expr(
                value, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
            );
            for t in targets {
                discover_sites_in_expr(
                    t, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
                );
            }
        }
        StmtKind::AugAssign { target, value, .. } => {
            discover_sites_in_expr(
                value, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
            );
            discover_sites_in_expr(
                target, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
            );
        }
        StmtKind::AnnAssign { target, value, .. } => {
            if let Some(v) = value {
                discover_sites_in_expr(
                    v, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
                );
            }
            discover_sites_in_expr(
                target, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
            );
        }
        StmtKind::TypeAlias { value, .. } => {
            discover_sites_in_expr(
                value, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
            );
        }
        StmtKind::Raise { exc, cause } => {
            if let Some(e) = exc {
                discover_sites_in_expr(
                    e, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
                );
            }
            if let Some(c) = cause {
                discover_sites_in_expr(
                    c, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
                );
            }
        }
        StmtKind::Assert { test, msg } => {
            discover_sites_in_expr(
                test, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
            );
            if let Some(m) = msg {
                discover_sites_in_expr(
                    m, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
                );
            }
        }
        StmtKind::Return(Some(e)) | StmtKind::Expr(e) => {
            discover_sites_in_expr(
                e, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
            );
        }
        StmtKind::Delete(targets) => {
            for t in targets {
                discover_sites_in_expr(
                    t, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
                );
            }
        }
        _ => {}
    }
}

// --- emit_aug_assign ---
impl<'a> FnCtx<'a> {
    fn emit_aug_assign(&mut self, target: &'a Expr, op: BinOp, value: &'a Expr) {
        match &target.kind {
            ExprKind::Name(n) => {
                let cur = self.emit_name_read(n);
                let v = self.emit_expr(value);
                let res = self.emit_aug_fast(op, cur, v);
                self.emit_name_store(n, res);
                self.temp_free(res);
                self.temp_free(v);
                self.temp_free(cur);
            }
            ExprKind::Attribute {
                value: obj, attr, ..
            } => {
                let o = self.emit_expr(obj);
                let name = self.str_const(attr);
                let cur = self.emit_fast_call("__ut_fast_getattr", &[o, name]);
                let v = self.emit_expr(value);
                let res = self.emit_helper_call(aug_helper(op), &[cur, v]);
                let r = self.emit_fast_call("__ut_fast_setattr", &[o, name, res]);
                self.temp_free(r);
                self.temp_free(res);
                self.temp_free(v);
                self.temp_free(cur);
                self.temp_free(name);
                self.temp_free(o);
            }
            ExprKind::Subscript { value: obj, slice } => {
                let o = self.emit_expr(obj);
                let key = self.emit_subscript_key(slice);
                let cur = self.emit_fast_call("__ut_fast_getitem", &[o, key]);
                let v = self.emit_expr(value);
                let res = self.emit_aug_fast(op, cur, v);
                let r = self.emit_fast_call("__ut_fast_setitem", &[o, key, res]);
                self.temp_free(r);
                self.temp_free(res);
                self.temp_free(v);
                self.temp_free(cur);
                self.temp_free(key);
                self.temp_free(o);
            }
            _ => {}
        }
    }

    /// Fast-path binary operator via the shared `__ut_fast_*` IR helper functions
    /// (raw VM op when both operands are non-objects, else dunder-aware fallback).
    fn emit_binop_fast(&mut self, op: BinOp, l: Temp, r: Temp) -> Temp {
        if op == BinOp::MatMult {
            return self.emit_helper_call("__utiny_matmul", &[l, r]);
        }
        let name = match op {
            BinOp::Add => "__ut_fast_add",
            BinOp::Sub => "__ut_fast_sub",
            BinOp::Mult => "__ut_fast_mul",
            BinOp::Div => "__ut_fast_truediv",
            BinOp::FloorDiv => "__ut_fast_floordiv",
            BinOp::Mod => "__ut_fast_mod",
            BinOp::Pow => "__ut_fast_pow",
            BinOp::LShift => "__ut_fast_shl",
            BinOp::RShift => "__ut_fast_shr",
            BinOp::BitOr => "__ut_fast_bitor",
            BinOp::BitXor => "__ut_fast_bitxor",
            BinOp::BitAnd => "__ut_fast_bitand",
            BinOp::MatMult => unreachable!(),
        };
        self.emit_fast_call(name, &[l, r])
    }

    /// Fast augmented assignment operator: `__ut_fast_iadd` for `+`, else the shared
    /// `__ut_fast_*` op helper.
    fn emit_aug_fast(&mut self, op: BinOp, l: Temp, r: Temp) -> Temp {
        if op == BinOp::Add {
            return self.emit_fast_call("__ut_fast_iadd", &[l, r]);
        }
        self.emit_binop_fast(op, l, r)
    }

    /// Calls a shared `__ut_fast_*` helper: `(v1, v2, builtins_module) -> DynValue`.
    fn emit_fast_call(&mut self, name: &str, args: &[Temp]) -> Temp {
        let &(idx, _) = self
            .prog
            .intrinsics
            .funcs
            .get(name)
            .unwrap_or_else(|| panic!("missing fast helper: {name}"));
        for a in args {
            self.t_load(*a);
        }
        self.emit_cell_read(2);
        self.fb.emit(InstructionV2::CallDirect { function: idx });
        let res = self.temp_alloc();
        self.t_store(res);
        res
    }

    /// Fast-path subscript via the shared `__ut_fast_getitem` IR helper.
    fn emit_getitem_fast(&mut self, obj: Temp, key: Temp) -> Temp {
        self.emit_fast_call("__ut_fast_getitem", &[obj, key])
    }

    #[allow(dead_code)]
    fn emit_getitem_fast_guard(
        &mut self,
        obj: Temp,
        key: Temp,
        res: Temp,
        slow_blk: usize,
        end_blk: usize,
    ) {
        // key must be bool or int (tag 1 or 2), else slow.
        self.t_load(key);
        self.fb.emit(InstructionV2::DynUnaryAt {
            op: DynUnaryOp::TypeTag,
            source: self.sp(),
        });
        let ktag = self.fb.alloc_local(self.types.i32_ty);
        self.fb.emit(InstructionV2::StoreLocal(ktag));
        let key_int = self.fb.new_block();
        let key_bool = self.fb.new_block();
        let check_obj = self.fb.new_block();
        self.fb.emit(InstructionV2::LoadLocal(ktag));
        self.fb.emit(InstructionV2::ConstInt {
            ty: self.types.i32_ty,
            bits: 2,
        });
        self.fb.emit(InstructionV2::CompareAt {
            ty: self.types.i32_ty,
            op: CompareOpV2::Eq,
            source: self.sp(),
        });
        self.fb.branch(key_int, key_bool);
        self.fb.switch_to(key_bool);
        self.fb.emit(InstructionV2::LoadLocal(ktag));
        self.fb.emit(InstructionV2::ConstInt {
            ty: self.types.i32_ty,
            bits: 1,
        });
        self.fb.emit(InstructionV2::CompareAt {
            ty: self.types.i32_ty,
            op: CompareOpV2::Eq,
            source: self.sp(),
        });
        self.fb.branch(check_obj, slow_blk);
        self.fb.switch_to(key_int);
        self.fb.jump(check_obj);
        self.fb.switch_to(check_obj);
        // obj tag dispatch: dict (9) or sequence (5..8), else slow.
        self.t_load(obj);
        self.fb.emit(InstructionV2::DynUnaryAt {
            op: DynUnaryOp::TypeTag,
            source: self.sp(),
        });
        let otag = self.fb.alloc_local(self.types.i32_ty);
        self.fb.emit(InstructionV2::StoreLocal(otag));
        let dict_blk = self.fb.new_block();
        let not_dict = self.fb.new_block();
        self.fb.emit(InstructionV2::LoadLocal(otag));
        self.fb.emit(InstructionV2::ConstInt {
            ty: self.types.i32_ty,
            bits: 9,
        });
        self.fb.emit(InstructionV2::CompareAt {
            ty: self.types.i32_ty,
            op: CompareOpV2::Eq,
            source: self.sp(),
        });
        self.fb.branch(dict_blk, not_dict);
        // ---- dict fast path
        self.fb.switch_to(dict_blk);
        let dict_hit = self.fb.new_block();
        self.t_load(key);
        self.t_load(obj);
        self.fb.emit(InstructionV2::DynBinaryAt {
            op: DynBinaryOp::Contains,
            source: self.sp(),
        });
        self.fb.branch(dict_hit, slow_blk);
        self.fb.switch_to(dict_hit);
        self.t_load(obj);
        self.t_load(key);
        self.fb.emit(InstructionV2::DynBinaryAt {
            op: DynBinaryOp::GetItem,
            source: self.sp(),
        });
        self.t_store(res);
        self.fb.jump(end_blk);
        // ---- sequence fast path: otag in {5,6,7,8}
        self.fb.switch_to(not_dict);
        let seq_ok = self.fb.new_block();
        let mut nxt = not_dict;
        for tag in [5_i64, 6, 7, 8] {
            let eq_blk = self.fb.new_block();
            self.fb.switch_to(nxt);
            nxt = self.fb.new_block();
            self.fb.emit(InstructionV2::LoadLocal(otag));
            self.fb.emit(InstructionV2::ConstInt {
                ty: self.types.i32_ty,
                bits: tag as u64,
            });
            self.fb.emit(InstructionV2::CompareAt {
                ty: self.types.i32_ty,
                op: CompareOpV2::Eq,
                source: self.sp(),
            });
            self.fb.branch(eq_blk, nxt);
            self.fb.switch_to(eq_blk);
            self.fb.jump(seq_ok);
        }
        self.fb.switch_to(nxt);
        self.fb.jump(slow_blk);
        self.fb.switch_to(seq_ok);
        // bounds: j = key; if j < 0: j += len; if j < 0 or j >= len: slow
        let j = Temp::Ir(self.fb.alloc_dyn_temp());
        let len_t = Temp::Ir(self.fb.alloc_dyn_temp());
        self.t_load(obj);
        self.fb.emit(InstructionV2::DynUnaryAt {
            op: DynUnaryOp::Len,
            source: self.sp(),
        });
        self.fb.emit(InstructionV2::DynBox {
            from_ty: self.types.i64_ty,
        });
        self.t_store(len_t);
        self.t_load(key);
        self.t_store(j);
        let neg_blk = self.fb.new_block();
        let nonneg = self.fb.new_block();
        self.t_load(j);
        self.fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::BigInt("0".to_owned()),
        });
        self.fb.emit(InstructionV2::DynBinaryAt {
            op: DynBinaryOp::Lt,
            source: self.sp(),
        });
        self.fb.branch(neg_blk, nonneg);
        self.fb.switch_to(neg_blk);
        self.t_load(j);
        self.t_load(len_t);
        self.fb.emit(InstructionV2::DynBinaryAt {
            op: DynBinaryOp::Add,
            source: self.sp(),
        });
        self.t_store(j);
        self.fb.jump(nonneg);
        self.fb.switch_to(nonneg);
        let lo_ok = self.fb.new_block();
        self.t_load(j);
        self.fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::BigInt("0".to_owned()),
        });
        self.fb.emit(InstructionV2::DynBinaryAt {
            op: DynBinaryOp::Lt,
            source: self.sp(),
        });
        self.fb.branch(slow_blk, lo_ok);
        self.fb.switch_to(lo_ok);
        let get_blk = self.fb.new_block();
        self.t_load(j);
        self.t_load(len_t);
        self.fb.emit(InstructionV2::DynBinaryAt {
            op: DynBinaryOp::Ge,
            source: self.sp(),
        });
        self.fb.branch(slow_blk, get_blk);
        self.fb.switch_to(get_blk);
        self.t_load(obj);
        self.t_load(j);
        self.fb.emit(InstructionV2::DynBinaryAt {
            op: DynBinaryOp::GetItem,
            source: self.sp(),
        });
        self.t_store(res);
        self.fb.jump(end_blk);
    }
}

// --- emit_class_def ---
impl<'a> FnCtx<'a> {
    fn emit_class_def(&mut self, cd: &'a ClassDef) {
        let (cid, alloc_idx) = self.prog.class_alloc[&(self.module_idx, cd.name_span.start)];
        let mut base_vals = Vec::new();
        for b in &cd.bases {
            base_vals.push(self.emit_expr(b));
        }
        let bases = self.temp_alloc();
        for bv in &base_vals {
            self.t_load(*bv);
        }
        self.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeList,
            arity: base_vals.len(),
            source: self.sp(),
        });
        self.t_store(bases);
        for bv in base_vals {
            self.temp_free(bv);
        }
        let ns = self.temp_alloc();
        self.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeDict,
            arity: 0,
            source: self.sp(),
        });
        self.t_store(ns);
        // Fresh `__annotations__` dict for dataclass/typing introspection.
        self.t_load(ns);
        self.fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Str(b"__annotations__".to_vec()),
        });
        self.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeDict,
            arity: 0,
            source: self.sp(),
        });
        self.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::SetItem,
            arity: 3,
            source: self.sp(),
        });
        let prev_mode = self.class_mode.replace(ns);
        self.emit_stmts(&cd.body);
        self.class_mode = prev_mode;
        let name_t = self.str_const(&cd.name);
        let cid_t = self.int_const(i64::from(cid));
        let alloc_val = self.temp_alloc();
        self.fb.emit(InstructionV2::ConstFunc {
            ty: self.types.fn_plain_ty,
            function: alloc_idx,
        });
        self.fb.emit(InstructionV2::DynBox {
            from_ty: self.types.fn_plain_ty,
        });
        self.t_store(alloc_val);
        let mut cls =
            self.emit_helper_call("__utiny_make_class", &[name_t, cid_t, alloc_val, bases, ns]);
        self.temp_free(name_t);
        self.temp_free(cid_t);
        self.temp_free(alloc_val);
        self.temp_free(bases);
        self.temp_free(ns);
        for deco in cd.decorators.iter().rev() {
            let d = self.emit_expr(deco);
            let args = self.temp_alloc();
            self.t_load(cls);
            self.fb.emit(InstructionV2::DynContainerAt {
                op: DynContainerOp::MakeList,
                arity: 1,
                source: self.sp(),
            });
            self.t_store(args);
            let kw = self.temp_alloc();
            self.fb.emit(InstructionV2::DynContainerAt {
                op: DynContainerOp::MakeDict,
                arity: 0,
                source: self.sp(),
            });
            self.t_store(kw);
            let nc = self.emit_py_call(d, args, kw);
            self.temp_free(d);
            self.temp_free(args);
            self.temp_free(kw);
            self.temp_free(cls);
            cls = nc;
        }
        self.emit_name_store(&cd.name, cls);
        self.temp_free(cls);
    }

    fn emit_make_closure(&mut self, site_idx: usize, args: Option<&'a Arguments>) -> Temp {
        let (fn_index, _, n_cells, _) = self.prog.site_env[site_idx];
        let child_env_ty = self.prog.site_env_ptr_ty[site_idx];
        let child_env = self.fb.alloc_local(child_env_ty);
        self.fb.emit(InstructionV2::HeapAllocAt {
            ptr_ty: child_env_ty,
            count_on_stack: false,
            source: self.sp(),
        });
        self.fb.emit(InstructionV2::StoreLocal(child_env));
        // Copy the three fixed cells (globals, registry, builtins).
        for slot in 0..3usize {
            self.emit_copy_cell_ptr(child_env, child_env_ty, slot, slot);
        }
        // Copy captured cells by name.
        let captured = self.prog.site_captured[site_idx].clone();
        for name in &captured {
            let dst_slot = self.prog.site_cell_index(site_idx, name);
            let src_slot = *self
                .cell_index
                .get(name)
                .unwrap_or_else(|| panic!("capture {name} missing in site {site_idx} env"));
            self.emit_copy_cell_ptr(child_env, child_env_ty, dst_slot, src_slot);
        }
        // Defaults cells.
        let (has_defaults, has_kw_defaults) = self.prog.site_param_flags[site_idx];
        if has_defaults {
            let mut def_temps = Vec::new();
            if let Some(a) = args {
                for d in &a.defaults {
                    def_temps.push(self.emit_expr(d));
                }
            }
            let tup = self.temp_alloc();
            for t in &def_temps {
                self.t_load(*t);
            }
            self.fb.emit(InstructionV2::DynContainerAt {
                op: DynContainerOp::MakeTuple,
                arity: def_temps.len(),
                source: self.sp(),
            });
            self.t_store(tup);
            for t in def_temps {
                self.temp_free(t);
            }
            self.emit_store_value_cell_into(child_env, child_env_ty, 3, tup);
            self.temp_free(tup);
        }
        if has_kw_defaults {
            let kwdefs_slot = if has_defaults { 4 } else { 3 };
            let kwonly_count = args.map(|a| a.kwonlyargs.len()).unwrap_or(0);
            let mut def_temps = Vec::new();
            if let Some(a) = args {
                for d in &a.kw_defaults {
                    match d {
                        Some(e) => def_temps.push(self.emit_expr(e)),
                        None => {
                            let t = self.emit_builtin_fetch("_NO_KWDEF");
                            def_temps.push(t);
                        }
                    }
                }
            }
            let tup = self.temp_alloc();
            for t in &def_temps {
                self.t_load(*t);
            }
            self.fb.emit(InstructionV2::DynContainerAt {
                op: DynContainerOp::MakeTuple,
                arity: kwonly_count,
                source: self.sp(),
            });
            self.t_store(tup);
            for t in def_temps {
                self.temp_free(t);
            }
            self.emit_store_value_cell_into(child_env, child_env_ty, kwdefs_slot, tup);
            self.temp_free(tup);
        }
        let closure = self.temp_alloc();
        self.fb.emit(InstructionV2::LoadLocal(child_env));
        self.fb.emit(InstructionV2::MakeClosure {
            func_ty: self.types.fn_closure_ty,
            function: fn_index,
            env_ptr_ty: Some(child_env_ty),
        });
        self.fb.emit(InstructionV2::DynBox {
            from_ty: self.types.fn_closure_ty,
        });
        self.t_store(closure);
        let _ = n_cells;
        closure
    }

    /// Copies the cell *pointer* from this env's `src_slot` into another env's `dst_slot`.
    fn emit_copy_cell_ptr(
        &mut self,
        dst_env: usize,
        dst_ty: TypeId,
        dst_slot: usize,
        src_slot: usize,
    ) {
        self.fb.emit(InstructionV2::LoadLocal(dst_env));
        self.fb.emit(InstructionV2::FieldPtr {
            ptr_ty: dst_ty,
            field_idx: dst_slot,
            out_ptr_ty: self.ptr_ptr_dyn,
        });
        self.fb.emit(InstructionV2::LoadLocal(self.env_local));
        self.fb.emit(InstructionV2::FieldPtr {
            ptr_ty: self.env_ptr_ty,
            field_idx: src_slot,
            out_ptr_ty: self.ptr_ptr_dyn,
        });
        self.fb.emit(InstructionV2::LoadPtrAt {
            ptr_ty: self.ptr_ptr_dyn,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
        self.fb.emit(InstructionV2::StorePtrAt {
            ptr_ty: self.ptr_ptr_dyn,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
    }

    /// Creates a fresh cell holding `value` and installs it into another env's slot.
    fn emit_store_value_cell_into(
        &mut self,
        dst_env: usize,
        dst_ty: TypeId,
        dst_slot: usize,
        value: Temp,
    ) {
        self.t_load(value);
        let cp = self.emit_new_cell_from_stack();
        self.fb.emit(InstructionV2::LoadLocal(dst_env));
        self.fb.emit(InstructionV2::FieldPtr {
            ptr_ty: dst_ty,
            field_idx: dst_slot,
            out_ptr_ty: self.ptr_ptr_dyn,
        });
        self.fb.emit(InstructionV2::LoadLocal(cp));
        self.fb.emit(InstructionV2::StorePtrAt {
            ptr_ty: self.ptr_ptr_dyn,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
    }
}

// --- emit_expr ---
impl<'a> FnCtx<'a> {
    // ========================================================================
    // Expression lowering
    // ========================================================================
    fn emit_expr(&mut self, e: &'a Expr) -> Temp {
        self.cur_span = e.span.clone();
        match &e.kind {
            ExprKind::Constant(c) => self.emit_constant(c),
            ExprKind::Name(n) => self.emit_name_read(n),
            ExprKind::BinOp { left, op, right } => {
                let l = self.emit_expr(left);
                let r = self.emit_expr(right);
                let res = self.emit_binop_fast(*op, l, r);
                self.temp_free(l);
                self.temp_free(r);
                res
            }
            ExprKind::UnaryOp { op, operand } => {
                let v = self.emit_expr(operand);
                let res = match op {
                    UnaryOp::Not => {
                        let b = self.emit_truthy_local(v);
                        let t = self.temp_alloc();
                        self.fb.emit(InstructionV2::LoadLocal(b));
                        self.fb.emit(InstructionV2::Not);
                        self.fb.emit(InstructionV2::DynBox {
                            from_ty: self.types.bool_ty,
                        });
                        self.t_store(t);
                        t
                    }
                    UnaryOp::Invert => self.emit_helper_call("__utiny_bitnot", &[v]),
                    UnaryOp::USub => self.emit_helper_call("__utiny_neg", &[v]),
                    UnaryOp::UAdd => self.emit_helper_call("__utiny_pos", &[v]),
                };
                self.temp_free(v);
                res
            }
            ExprKind::BoolOp { op, values } => {
                let res = self.emit_expr(&values[0]);
                let end_blk = self.fb.new_block();
                for v in &values[1..] {
                    let b = self.emit_truthy_local(res);
                    let cont_blk = self.fb.new_block();
                    self.fb.emit(InstructionV2::LoadLocal(b));
                    match op {
                        super::ast::BoolOp::And => self.fb.branch(cont_blk, end_blk),
                        super::ast::BoolOp::Or => self.fb.branch(end_blk, cont_blk),
                    }
                    self.fb.switch_to(cont_blk);
                    let nv = self.emit_expr(v);
                    self.t_load(nv);
                    self.t_store(res);
                    self.temp_free(nv);
                }
                self.fb.jump(end_blk);
                self.fb.switch_to(end_blk);
                res
            }
            ExprKind::Compare {
                left,
                ops,
                comparators,
            } => {
                let mut l = self.emit_expr(left);
                let res = self.temp_alloc();
                let end_blk = self.fb.new_block();
                let n = ops.len();
                for (i, (op, comp)) in ops.iter().zip(comparators.iter()).enumerate() {
                    let r = self.emit_expr(comp);
                    let cmp = self.emit_compare(*op, l, r);
                    if i + 1 < n {
                        let b = self.emit_truthy_local(cmp);
                        self.temp_free(cmp);
                        let cont_blk = self.fb.new_block();
                        let false_blk = self.fb.new_block();
                        self.fb.emit(InstructionV2::LoadLocal(b));
                        self.fb.branch(cont_blk, false_blk);
                        self.fb.switch_to(false_blk);
                        self.fb.emit(InstructionV2::DynConst {
                            lit: DynLiteral::Bool(false),
                        });
                        self.t_store(res);
                        self.fb.jump(end_blk);
                        self.fb.switch_to(cont_blk);
                        l = r;
                    } else {
                        self.t_load(cmp);
                        self.t_store(res);
                        self.temp_free(cmp);
                        self.temp_free(r);
                        self.fb.jump(end_blk);
                    }
                }
                self.fb.switch_to(end_blk);
                res
            }
            ExprKind::IfExp { test, body, orelse } => {
                let t = self.emit_expr(test);
                let b = self.emit_truthy_local(t);
                self.temp_free(t);
                let res = self.temp_alloc();
                let then_blk = self.fb.new_block();
                let else_blk = self.fb.new_block();
                let end_blk = self.fb.new_block();
                self.fb.emit(InstructionV2::LoadLocal(b));
                self.fb.branch(then_blk, else_blk);
                self.fb.switch_to(then_blk);
                let v1 = self.emit_expr(body);
                self.t_load(v1);
                self.t_store(res);
                self.temp_free(v1);
                self.fb.jump(end_blk);
                self.fb.switch_to(else_blk);
                let v2 = self.emit_expr(orelse);
                self.t_load(v2);
                self.t_store(res);
                self.temp_free(v2);
                self.fb.jump(end_blk);
                self.fb.switch_to(end_blk);
                res
            }
            ExprKind::Call {
                func,
                args,
                keywords,
            } => self.emit_call(func, args, keywords),
            ExprKind::Attribute { value, attr, .. } => {
                let obj = self.emit_expr(value);
                let name = self.str_const(attr);
                let res = self.emit_fast_call("__ut_fast_getattr", &[obj, name]);
                self.temp_free(name);
                self.temp_free(obj);
                res
            }
            ExprKind::Subscript { value, slice } => {
                let obj = self.emit_expr(value);
                let key = self.emit_subscript_key(slice);
                let res = self.emit_getitem_fast(obj, key);
                self.temp_free(key);
                self.temp_free(obj);
                res
            }
            ExprKind::List(elts) => self.emit_list_display(elts),
            ExprKind::Tuple(elts) => self.emit_tuple_display(elts),
            ExprKind::Set(elts) => self.emit_set_display(elts),
            ExprKind::Dict { keys, values } => self.emit_dict_display(keys, values),
            ExprKind::ListComp { elt, generators } => self.emit_list_comp(elt, generators),
            ExprKind::SetComp { elt, generators } => self.emit_set_comp(elt, generators),
            ExprKind::DictComp {
                key,
                value,
                generators,
            } => self.emit_dict_comp(key, value, generators),
            ExprKind::GeneratorExp { .. } => self.emit_generator_exp(e),
            ExprKind::Lambda { .. } => {
                let site_idx =
                    self.prog.anon_site[&(self.site_key, self.module_idx, e.span.start, 0)];
                self.emit_make_closure(site_idx, None)
            }
            ExprKind::NamedExpr { target, value, .. } => {
                let v = self.emit_expr(value);
                self.emit_name_store(target, v);
                v
            }
            ExprKind::JoinedStr(parts) => self.emit_joined_str(parts),
            ExprKind::Yield(inner) => {
                if self.gstate.is_none() {
                    return self.null_const();
                }
                let v = match inner {
                    Some(x) => self.emit_expr(x),
                    None => self.null_const(),
                };
                self.emit_yield_value(v)
            }
            ExprKind::YieldFrom(inner) => {
                if self.gstate.is_none() {
                    return self.null_const();
                }
                self.emit_yield_from(inner);
                self.null_const()
            }
            ExprKind::Slice { .. } => self.emit_subscript_key(e),
            ExprKind::Starred(inner) => self.emit_expr(inner),
        }
    }
}

// --- containers ---
impl<'a> FnCtx<'a> {
    fn emit_tuple_display(&mut self, elts: &'a [Expr]) -> Temp {
        if elts.iter().any(|x| matches!(x.kind, ExprKind::Starred(_))) {
            let lst = self.emit_list_display(elts);
            let res = self.emit_intrinsic("__ut_list_to_tuple", &[lst]);
            self.temp_free(lst);
            res
        } else {
            let mut vs = Vec::new();
            for elt in elts {
                vs.push(self.emit_expr(elt));
            }
            let res = self.temp_alloc();
            for v in &vs {
                self.t_load(*v);
            }
            self.fb.emit(InstructionV2::DynContainerAt {
                op: DynContainerOp::MakeTuple,
                arity: vs.len(),
                source: self.sp(),
            });
            self.t_store(res);
            for v in vs {
                self.temp_free(v);
            }
            res
        }
    }

    fn emit_set_display(&mut self, elts: &'a [Expr]) -> Temp {
        if elts.iter().any(|x| matches!(x.kind, ExprKind::Starred(_))) {
            let lst = self.emit_list_display(elts);
            let set_cls = self.emit_global_read("set");
            let args = self.temp_alloc();
            self.t_load(lst);
            self.fb.emit(InstructionV2::DynContainerAt {
                op: DynContainerOp::MakeList,
                arity: 1,
                source: self.sp(),
            });
            self.t_store(args);
            let kw = self.temp_alloc();
            self.fb.emit(InstructionV2::DynContainerAt {
                op: DynContainerOp::MakeDict,
                arity: 0,
                source: self.sp(),
            });
            self.t_store(kw);
            let res = self.emit_py_call(set_cls, args, kw);
            self.temp_free(lst);
            self.temp_free(set_cls);
            self.temp_free(args);
            self.temp_free(kw);
            res
        } else {
            let mut vs = Vec::new();
            for elt in elts {
                vs.push(self.emit_expr(elt));
            }
            let res = self.temp_alloc();
            for v in &vs {
                self.t_load(*v);
            }
            self.fb.emit(InstructionV2::DynContainerAt {
                op: DynContainerOp::MakeSet,
                arity: vs.len(),
                source: self.sp(),
            });
            self.t_store(res);
            for v in vs {
                self.temp_free(v);
            }
            res
        }
    }

    fn emit_dict_display(&mut self, keys: &'a [Option<Expr>], values: &'a [Expr]) -> Temp {
        let res = self.temp_alloc();
        self.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeDict,
            arity: 0,
            source: self.sp(),
        });
        self.t_store(res);
        for (k, v) in keys.iter().zip(values.iter()) {
            let val = self.emit_expr(v);
            match k {
                None => {
                    self.t_load(res);
                    self.t_load(val);
                    self.fb.emit(InstructionV2::DynContainerAt {
                        op: DynContainerOp::DictUpdate,
                        arity: 2,
                        source: self.sp(),
                    });
                }
                Some(ke) => {
                    let key = self.emit_expr(ke);
                    self.t_load(res);
                    self.t_load(key);
                    self.t_load(val);
                    self.fb.emit(InstructionV2::DynContainerAt {
                        op: DynContainerOp::SetItem,
                        arity: 3,
                        source: self.sp(),
                    });
                    self.temp_free(key);
                }
            }
            self.temp_free(val);
        }
        res
    }

    fn emit_list_comp(&mut self, elt: &'a Expr, generators: &'a [Comprehension]) -> Temp {
        let acc = self.temp_alloc();
        self.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeList,
            arity: 0,
            source: self.sp(),
        });
        self.t_store(acc);
        self.emit_comp_loop(
            generators,
            0,
            &|this, acc| {
                let v = this.emit_expr(elt);
                this.t_load(acc);
                this.t_load(v);
                this.fb.emit(InstructionV2::DynContainerAt {
                    op: DynContainerOp::ListPush,
                    arity: 2,
                    source: this.sp(),
                });
                this.temp_free(v);
            },
            acc,
        );
        acc
    }

    fn emit_set_comp(&mut self, elt: &'a Expr, generators: &'a [Comprehension]) -> Temp {
        let acc = self.temp_alloc();
        self.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeSet,
            arity: 0,
            source: self.sp(),
        });
        self.t_store(acc);
        self.emit_comp_loop(
            generators,
            0,
            &|this, acc| {
                let v = this.emit_expr(elt);
                this.t_load(acc);
                this.t_load(v);
                this.fb.emit(InstructionV2::DynContainerAt {
                    op: DynContainerOp::SetAdd,
                    arity: 2,
                    source: this.sp(),
                });
                this.temp_free(v);
            },
            acc,
        );
        acc
    }

    fn emit_dict_comp(
        &mut self,
        key: &'a Expr,
        value: &'a Expr,
        generators: &'a [Comprehension],
    ) -> Temp {
        let acc = self.temp_alloc();
        self.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeDict,
            arity: 0,
            source: self.sp(),
        });
        self.t_store(acc);
        self.emit_comp_loop(
            generators,
            0,
            &|this, acc| {
                let k = this.emit_expr(key);
                let v = this.emit_expr(value);
                this.t_load(acc);
                this.t_load(k);
                this.t_load(v);
                this.fb.emit(InstructionV2::DynContainerAt {
                    op: DynContainerOp::SetItem,
                    arity: 3,
                    source: this.sp(),
                });
                this.temp_free(k);
                this.temp_free(v);
            },
            acc,
        );
        acc
    }

    fn emit_generator_exp(&mut self, e: &'a Expr) -> Temp {
        let site_idx = self.prog.anon_site[&(self.site_key, self.module_idx, e.span.start, 1)];
        let closure = self.emit_make_closure(site_idx, None);
        let args = self.temp_alloc();
        self.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeList,
            arity: 0,
            source: self.sp(),
        });
        self.t_store(args);
        let kw = self.temp_alloc();
        self.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeDict,
            arity: 0,
            source: self.sp(),
        });
        self.t_store(kw);
        let gen_obj = self.emit_py_call(closure, args, kw);
        self.temp_free(closure);
        self.temp_free(args);
        self.temp_free(kw);
        gen_obj
    }
}

// --- emit_for_loop ---
impl<'a> FnCtx<'a> {
    fn emit_for_loop(
        &mut self,
        target: &'a Expr,
        iter: &'a Expr,
        body: &'a [Stmt],
        orelse: &'a [Stmt],
    ) {
        let it_val = self.emit_expr(iter);
        let it = self.emit_helper_call("__utiny_iter", &[it_val]);
        self.temp_free(it_val);
        // Fast path: materialized sequence iterators (cid 31) iterate exception-free via
        // `__py_seq_next`; generators/custom iterators use the StopIteration protocol.
        let seq_loop = self.fb.new_block();
        let exc_loop = self.fb.new_block();
        let end_blk = self.fb.new_block();
        self.t_load(it);
        self.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ObjClassId,
            arity: 1,
            source: self.sp(),
        });
        self.fb.emit(InstructionV2::ConstInt {
            ty: self.types.i64_ty,
            bits: 31,
        });
        self.fb.emit(InstructionV2::CompareAt {
            ty: self.types.i64_ty,
            op: CompareOpV2::Eq,
            source: self.sp(),
        });
        self.fb.branch(seq_loop, exc_loop);
        self.fb.switch_to(seq_loop);
        self.emit_seq_for_loop(target, body, orelse, it, end_blk);
        self.fb.switch_to(exc_loop);
        self.emit_exc_for_loop(target, body, orelse, it, end_blk);
        self.fb.switch_to(end_blk);
        self.temp_free(it);
    }

    fn emit_seq_for_loop(
        &mut self,
        target: &'a Expr,
        body: &'a [Stmt],
        orelse: &'a [Stmt],
        it: Temp,
        end_blk: usize,
    ) {
        let loop_blk = self.fb.new_block();
        let body_blk = self.fb.new_block();
        let else_blk = self.fb.new_block();
        self.fb.jump(loop_blk);
        self.fb.switch_to(loop_blk);
        let v = self.emit_helper_call("__py_seq_next", &[it]);
        let missing = self.emit_builtin_fetch("_MISSING");
        self.t_load(v);
        self.t_load(missing);
        self.fb.emit(InstructionV2::DynBinaryAt {
            op: DynBinaryOp::Is,
            source: self.sp(),
        });
        self.temp_free(missing);
        self.fb.branch(else_blk, body_blk);
        self.fb.switch_to(body_blk);
        self.emit_assign_target(target, v);
        self.temp_free(v);
        let fdepth = self.finally_stack.len();
        self.loop_stack.push((end_blk, loop_blk, fdepth));
        self.emit_stmts(body);
        self.loop_stack.pop();
        self.fb.jump(loop_blk);
        self.fb.switch_to(else_blk);
        self.emit_stmts(orelse);
        self.fb.jump(end_blk);
    }

    fn emit_exc_for_loop(
        &mut self,
        target: &'a Expr,
        body: &'a [Stmt],
        orelse: &'a [Stmt],
        it: Temp,
        end_blk: usize,
    ) {
        let loop_blk = self.fb.new_block();
        let exc_blk = self.fb.new_block();
        let else_blk = self.fb.new_block();
        let rethrow_blk = self.fb.new_block();
        self.fb.jump(loop_blk);
        self.fb.switch_to(loop_blk);
        self.fb.emit(InstructionV2::TryPush {
            catch_block: exc_blk,
            exc_ty: self.packet_ty,
        });
        let v = self.emit_helper_call("__utiny_next", &[it]);
        self.fb.emit(InstructionV2::TryPop);
        self.emit_assign_target(target, v);
        self.temp_free(v);
        let fdepth = self.finally_stack.len();
        self.loop_stack.push((end_blk, loop_blk, fdepth));
        self.emit_stmts(body);
        self.loop_stack.pop();
        self.fb.jump(loop_blk);
        // Exception dispatch: StopIteration -> else, anything else -> rethrow.
        self.fb.switch_to(exc_blk);
        let exc = self.temp_alloc();
        self.fb.emit(InstructionV2::CatchValue {
            exc_ty: self.packet_ty,
        });
        self.fb.emit(InstructionV2::ProjectField {
            ty: self.packet_ty,
            field_idx: 0,
        });
        self.t_store(exc);
        self.emit_stop_iteration_check(exc, else_blk, rethrow_blk);
        self.temp_free(exc);
        self.fb.switch_to(rethrow_blk);
        self.fb.emit(InstructionV2::RethrowAt { source: self.sp() });
        self.fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Null,
        });
        self.fb.ret(1);
        self.fb.switch_to(else_blk);
        self.emit_stmts(orelse);
        self.fb.jump(end_blk);
    }

    fn emit_with(&mut self, items: &'a [super::ast::WithItem], body: &'a [Stmt]) {
        if items.is_empty() {
            self.emit_stmts(body);
            return;
        }
        let item = &items[0];
        let mgr = self.emit_expr(&item.context_expr);
        let exit_name = self.str_const("__exit__");
        let exit_fn = self.emit_helper_call("__utiny_getattr", &[mgr, exit_name]);
        self.temp_free(exit_name);
        let enter_name = self.str_const("__enter__");
        let enter_fn = self.emit_helper_call("__utiny_getattr", &[mgr, enter_name]);
        self.temp_free(enter_name);
        let empty_args = self.temp_alloc();
        self.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeList,
            arity: 0,
            source: self.sp(),
        });
        self.t_store(empty_args);
        let empty_kw = self.temp_alloc();
        self.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeDict,
            arity: 0,
            source: self.sp(),
        });
        self.t_store(empty_kw);
        let entered = self.emit_py_call(enter_fn, empty_args, empty_kw);
        self.temp_free(enter_fn);
        if let Some(vars) = &item.optional_vars {
            self.emit_assign_target(vars, entered);
        }
        self.temp_free(entered);
        // try: body / except: exit(...) maybe suppress
        let catch_blk = self.fb.new_block();
        let suppress_blk = self.fb.new_block();
        let rethrow_blk = self.fb.new_block();
        let end_blk = self.fb.new_block();
        self.fb.emit(InstructionV2::TryPush {
            catch_block: catch_blk,
            exc_ty: self.packet_ty,
        });
        self.emit_with(&items[1..], body);
        self.fb.emit(InstructionV2::TryPop);
        // Normal exit: __exit__(None, None, None)
        let none1 = self.null_const();
        let none2 = self.null_const();
        let none3 = self.null_const();
        let exit_args = self.temp_alloc();
        self.t_load(none1);
        self.t_load(none2);
        self.t_load(none3);
        self.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeList,
            arity: 3,
            source: self.sp(),
        });
        self.t_store(exit_args);
        let r = self.emit_py_call(exit_fn, exit_args, empty_kw);
        self.temp_free(r);
        self.temp_free(exit_args);
        self.temp_free(none1);
        self.temp_free(none2);
        self.temp_free(none3);
        self.fb.jump(end_blk);
        // Exception path
        self.fb.switch_to(catch_blk);
        let exc = self.temp_alloc();
        self.fb.emit(InstructionV2::CatchValue {
            exc_ty: self.packet_ty,
        });
        self.fb.emit(InstructionV2::ProjectField {
            ty: self.packet_ty,
            field_idx: 0,
        });
        self.t_store(exc);
        let exc_cls = self.emit_helper_call("__utiny_type_of", &[exc]);
        let arg_list = self.temp_alloc();
        self.t_load(exc_cls);
        self.t_load(exc);
        let tb_null = self.null_const();
        self.t_load(tb_null);
        self.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeList,
            arity: 3,
            source: self.sp(),
        });
        self.t_store(arg_list);
        let kw = self.temp_alloc();
        self.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeDict,
            arity: 0,
            source: self.sp(),
        });
        self.t_store(kw);
        let suppress = self.emit_py_call(exit_fn, arg_list, kw);
        let b = self.emit_truthy_local(suppress);
        self.fb.emit(InstructionV2::LoadLocal(b));
        self.fb.branch(suppress_blk, rethrow_blk);
        self.fb.switch_to(suppress_blk);
        self.fb.jump(end_blk);
        self.fb.switch_to(rethrow_blk);
        self.fb.emit(InstructionV2::RethrowAt { source: self.sp() });
        self.fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Null,
        });
        self.fb.ret(1);
        self.fb.switch_to(end_blk);
        self.temp_free(tb_null);
        self.temp_free(arg_list);
        self.temp_free(kw);
        self.temp_free(suppress);
        self.temp_free(exc_cls);
        self.temp_free(exc);
        self.temp_free(empty_args);
        self.temp_free(empty_kw);
        self.temp_free(exit_fn);
        self.temp_free(mgr);
    }
}

// --- emit_fresh_frame_env_fn ---
/// Builds a fresh per-call frame env: aliases the prefix (globals/registry/builtins/
/// defaults/captured) from the closure-provided env in `src_local` (usually param 0)
/// and installs fresh cells for all own locals. Returns the new env's IR local slot.
fn emit_fresh_frame_env<'a>(
    ctx: &mut FnCtx<'a>,
    prog: &'a ProgView,
    site_idx: usize,
    src_local: usize,
) -> usize {
    let n_cells = ctx.env_n_cells;
    let frame = ctx.fb.alloc_local(ctx.env_ptr_ty);
    ctx.fb.emit(InstructionV2::HeapAllocAt {
        ptr_ty: ctx.env_ptr_ty,
        count_on_stack: false,
        source: ctx.sp(),
    });
    ctx.fb.emit(InstructionV2::StoreLocal(frame));
    let prefix = local_cells_start(prog, site_idx);
    for slot in 0..prefix {
        // frame[slot] = closure_env[slot] (aliased cell pointer)
        ctx.fb.emit(InstructionV2::LoadLocal(frame));
        ctx.fb.emit(InstructionV2::FieldPtr {
            ptr_ty: ctx.env_ptr_ty,
            field_idx: slot,
            out_ptr_ty: ctx.ptr_ptr_dyn,
        });
        ctx.fb.emit(InstructionV2::LoadLocal(src_local));
        ctx.fb.emit(InstructionV2::FieldPtr {
            ptr_ty: ctx.env_ptr_ty,
            field_idx: slot,
            out_ptr_ty: ctx.ptr_ptr_dyn,
        });
        ctx.fb.emit(InstructionV2::LoadPtrAt {
            ptr_ty: ctx.ptr_ptr_dyn,
            volatile: false,
            atomic: false,
            source: ctx.sp(),
        });
        ctx.fb.emit(InstructionV2::StorePtrAt {
            ptr_ty: ctx.ptr_ptr_dyn,
            volatile: false,
            atomic: false,
            source: ctx.sp(),
        });
    }
    let old_env = ctx.env_local;
    ctx.env_local = frame;
    emit_alloc_cell_range(ctx, prefix, n_cells);
    ctx.env_local = old_env;
    frame
}

/// First env slot after the fixed + defaults + captured region (start of own locals).
fn local_cells_start(prog: &ProgView, site_idx: usize) -> usize {
    let (has_defaults, has_kw_defaults) = prog.site_param_flags[site_idx];
    3 + usize::from(has_defaults)
        + usize::from(has_kw_defaults)
        + prog.site_captured[site_idx].len()
}

fn emit_param_binding<'a>(
    ctx: &mut FnCtx<'a>,
    prog: &'a ProgView,
    site_idx: usize,
    site: &FnSite<'a>,
) {
    let params = &site.scope.params;
    if params.canonical.is_empty() {
        return;
    }
    let npos = params.pos_names.len();
    if params.simple {
        // Fast path: exact positional match with no kwargs; else full binding.
        let fast_blk = ctx.fb.new_block();
        let full_blk = ctx.fb.new_block();
        let end_blk = ctx.fb.new_block();
        ctx.fb.emit(InstructionV2::LoadLocal(1));
        ctx.fb.emit(InstructionV2::DynUnaryAt {
            op: DynUnaryOp::Len,
            source: ctx.sp(),
        });
        ctx.fb.emit(InstructionV2::ConstInt {
            ty: ctx.types.i64_ty,
            bits: npos as u64,
        });
        ctx.fb.emit(InstructionV2::CompareAt {
            ty: ctx.types.i64_ty,
            op: CompareOpV2::Eq,
            source: ctx.sp(),
        });
        ctx.fb.branch(fast_blk, full_blk);
        ctx.fb.switch_to(fast_blk);
        ctx.fb.emit(InstructionV2::LoadLocal(2));
        ctx.fb.emit(InstructionV2::DynUnaryAt {
            op: DynUnaryOp::Len,
            source: ctx.sp(),
        });
        ctx.fb.emit(InstructionV2::ConstInt {
            ty: ctx.types.i64_ty,
            bits: 0,
        });
        ctx.fb.emit(InstructionV2::CompareAt {
            ty: ctx.types.i64_ty,
            op: CompareOpV2::Eq,
            source: ctx.sp(),
        });
        let really_fast = ctx.fb.new_block();
        ctx.fb.branch(really_fast, full_blk);
        ctx.fb.switch_to(really_fast);
        for (i, name) in params.pos_names.iter().enumerate() {
            let slot = ctx.cell_index[name];
            ctx.fb.emit(InstructionV2::LoadLocal(1));
            ctx.fb.emit(InstructionV2::DynConst {
                lit: DynLiteral::BigInt(i.to_string()),
            });
            ctx.fb.emit(InstructionV2::DynBinaryAt {
                op: DynBinaryOp::GetItem,
                source: ctx.sp(),
            });
            ctx.emit_cell_write_from_stack(slot);
        }
        ctx.fb.jump(end_blk);
        ctx.fb.switch_to(full_blk);
        emit_full_bind(ctx, prog, site_idx);
        ctx.fb.jump(end_blk);
        ctx.fb.switch_to(end_blk);
    } else {
        emit_full_bind(ctx, prog, site_idx);
    }
}

fn emit_full_bind<'a>(ctx: &mut FnCtx<'a>, prog: &'a ProgView, site_idx: usize) {
    // Native fast path (covers the overwhelmingly common `kwargs == {}` case):
    // fill positionals (defaults for the missing suffix), pack `*args`, fill
    // keyword-only params from their defaults, and use an empty `**kwargs` dict.
    // Only actual keyword-argument calls fall back to the `__py_bind_args` helper.
    let native_blk = ctx.fb.new_block();
    let full_blk = ctx.fb.new_block();
    let end_blk = ctx.fb.new_block();
    ctx.fb.emit(InstructionV2::LoadLocal(2));
    ctx.fb.emit(InstructionV2::DynUnaryAt {
        op: DynUnaryOp::Len,
        source: ctx.sp(),
    });
    ctx.fb.emit(InstructionV2::ConstInt {
        ty: ctx.types.i64_ty,
        bits: 0,
    });
    ctx.fb.emit(InstructionV2::CompareAt {
        ty: ctx.types.i64_ty,
        op: CompareOpV2::Eq,
        source: ctx.sp(),
    });
    ctx.fb.branch(native_blk, full_blk);
    ctx.fb.switch_to(native_blk);
    emit_native_bind(ctx, prog, site_idx);
    ctx.fb.jump(end_blk);
    ctx.fb.switch_to(full_blk);
    emit_helper_bind(ctx, prog, site_idx);
    ctx.fb.jump(end_blk);
    ctx.fb.switch_to(end_blk);
}

// --- emit_helper_bind_fn ---
/// Full signature-descriptor binding via the `__py_bind_args` runtime helper.
fn emit_helper_bind<'a>(ctx: &mut FnCtx<'a>, prog: &'a ProgView, site_idx: usize) {
    let (has_defaults, has_kw_defaults) = prog.site_param_flags[site_idx];
    let scope_params = &prog.site_params(site_idx);
    let posonly_t = ctx.int_const(scope_params.posonly as i64);
    let pnames = ctx.temp_alloc();
    for name in &scope_params.pos_names {
        let s = ctx.str_const(name);
        ctx.t_load(s);
        ctx.temp_free(s);
    }
    ctx.fb.emit(InstructionV2::DynContainerAt {
        op: DynContainerOp::MakeTuple,
        arity: scope_params.pos_names.len(),
        source: ctx.sp(),
    });
    ctx.t_store(pnames);
    let defs = ctx.temp_alloc();
    if has_defaults {
        ctx.emit_cell_read(3);
    } else {
        ctx.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeTuple,
            arity: 0,
            source: ctx.sp(),
        });
    }
    ctx.t_store(defs);
    let kwnames = ctx.temp_alloc();
    for name in &scope_params.kwonly_names {
        let s = ctx.str_const(name);
        ctx.t_load(s);
        ctx.temp_free(s);
    }
    ctx.fb.emit(InstructionV2::DynContainerAt {
        op: DynContainerOp::MakeTuple,
        arity: scope_params.kwonly_names.len(),
        source: ctx.sp(),
    });
    ctx.t_store(kwnames);
    let kwdefs = ctx.temp_alloc();
    if has_kw_defaults {
        let slot = if has_defaults { 4 } else { 3 };
        ctx.emit_cell_read(slot);
    } else {
        ctx.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeTuple,
            arity: 0,
            source: ctx.sp(),
        });
    }
    ctx.t_store(kwdefs);
    let has_va = ctx.bool_const(scope_params.has_vararg);
    let has_kw = ctx.bool_const(scope_params.has_kwarg);
    let sig = ctx.temp_alloc();
    ctx.t_load(posonly_t);
    ctx.t_load(pnames);
    ctx.t_load(defs);
    ctx.t_load(kwnames);
    ctx.t_load(kwdefs);
    ctx.t_load(has_va);
    ctx.t_load(has_kw);
    ctx.fb.emit(InstructionV2::DynContainerAt {
        op: DynContainerOp::MakeTuple,
        arity: 7,
        source: ctx.sp(),
    });
    ctx.t_store(sig);
    let args_t = ctx.temp_alloc();
    ctx.fb.emit(InstructionV2::LoadLocal(1));
    ctx.t_store(args_t);
    let kwargs_t = ctx.temp_alloc();
    ctx.fb.emit(InstructionV2::LoadLocal(2));
    ctx.t_store(kwargs_t);
    let bound = ctx.emit_helper_call("__py_bind_args", &[sig, args_t, kwargs_t]);
    for (i, name) in scope_params.canonical.iter().enumerate() {
        let slot = ctx.cell_index[name];
        ctx.t_load(bound);
        ctx.fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::BigInt(i.to_string()),
        });
        ctx.fb.emit(InstructionV2::DynBinaryAt {
            op: DynBinaryOp::GetItem,
            source: ctx.sp(),
        });
        ctx.emit_cell_write_from_stack(slot);
    }
    ctx.temp_free(posonly_t);
    ctx.temp_free(bound);
    ctx.temp_free(sig);
    ctx.temp_free(args_t);
    ctx.temp_free(kwargs_t);
    ctx.temp_free(pnames);
    ctx.temp_free(defs);
    ctx.temp_free(kwnames);
    ctx.temp_free(kwdefs);
    ctx.temp_free(has_va);
    ctx.temp_free(has_kw);
}

// ============================================================================
// Module init & main bootstrap emission
// ============================================================================

fn emit_modinit<'a>(
    prog: &'a ProgView,
    functions: &mut [FunctionIrV2],
    modules: &[LowerModule<'a>],
    module_idx: usize,
    fn_idx: usize,
    ir_name: &str,
) {
    let module = &modules[module_idx];
    let d = prog.types.dyn_ty;
    // Env layout: [globals, registry, builtins] (3 cells; type interned in the program table).
    let env3_ptr_ty = prog.env3_ptr_ty;
    let fb = FnBuilder::new(ir_name, vec![d, d], vec![d], d);
    let mut ctx = FnCtx {
        prog,
        fb,
        types: prog.types,
        ptr_ptr_dyn: prog.ptr_ptr_dyn,
        packet_ty: prog.packet_ty,
        env_local: 0,
        env_ptr_ty: env3_ptr_ty,
        env_n_cells: 3,
        cell_index: BTreeMap::new(),
        globals: BTreeSet::new(),
        class_mode: None,
        enclosing_class: None,
        self_name: None,
        module_idx,
        site_key: -1,
        loop_stack: Vec::new(),
        finally_stack: Vec::new(),
        gstate: None,
        cur_file: module.file.clone(),
        cur_span: 0..0,
    };
    let env_local = ctx.fb.alloc_local(env3_ptr_ty);
    ctx.env_local = env_local;
    ctx.fb.emit(InstructionV2::HeapAllocAt {
        ptr_ty: env3_ptr_ty,
        count_on_stack: false,
        source: ctx.sp(),
    });
    ctx.fb.emit(InstructionV2::StoreLocal(env_local));
    // Slot 0: globals cell = module object (param 0)
    ctx.fb.emit(InstructionV2::LoadLocal(0));
    emit_env_init_slot(&mut ctx, env3_ptr_ty, 0);
    // Slot 1: registry cell = registry dict (param 1)
    ctx.fb.emit(InstructionV2::LoadLocal(1));
    emit_env_init_slot(&mut ctx, env3_ptr_ty, 1);
    // Slot 2: builtins cell = registry["builtins"]
    ctx.fb.emit(InstructionV2::LoadLocal(1));
    ctx.fb.emit(InstructionV2::DynConst {
        lit: DynLiteral::Str(BUILTINS_MODULE.as_bytes().to_vec()),
    });
    ctx.fb.emit(InstructionV2::DynBinaryAt {
        op: DynBinaryOp::GetItem,
        source: ctx.sp(),
    });
    emit_env_init_slot(&mut ctx, env3_ptr_ty, 2);
    // Module body.
    ctx.emit_stmts(&module.ast.body);
    // Package linking: register this module as an attribute on its parent package
    // (skipped gracefully when the parent package is not part of this build).
    if let Some((parent, leaf)) = module.id.rsplit_once('.') {
        let has_parent = ctx.temp_alloc();
        ctx.fb.emit(InstructionV2::LoadLocal(1));
        ctx.fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Str(parent.as_bytes().to_vec()),
        });
        ctx.fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Null,
        });
        ctx.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::DictGetDefault,
            arity: 3,
            source: ctx.sp(),
        });
        ctx.t_store(has_parent);
        let skip_blk = ctx.fb.new_block();
        let link_blk = ctx.fb.new_block();
        ctx.t_load(has_parent);
        ctx.fb.emit(InstructionV2::DynUnaryAt {
            op: DynUnaryOp::Truthy,
            source: ctx.sp(),
        });
        ctx.fb.branch(link_blk, skip_blk);
        ctx.fb.switch_to(link_blk);
        ctx.t_load(has_parent);
        ctx.fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Str(leaf.as_bytes().to_vec()),
        });
        ctx.fb.emit(InstructionV2::LoadLocal(0));
        ctx.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ObjSetAttr,
            arity: 3,
            source: ctx.sp(),
        });
        ctx.fb.jump(skip_blk);
        ctx.fb.switch_to(skip_blk);
        ctx.temp_free(has_parent);
    }
    ctx.fb.emit(InstructionV2::DynConst {
        lit: DynLiteral::Null,
    });
    ctx.fb.ret(1);
    functions[fn_idx] = ctx.fb.finish();
}

/// Expects a DynValue on the stack; creates a cell holding it and installs the
/// cell pointer into the current env's `slot`.
fn emit_env_init_slot(ctx: &mut FnCtx<'_>, env_ptr_ty: TypeId, slot: usize) {
    let cp = ctx.emit_new_cell_from_stack();
    ctx.fb.emit(InstructionV2::LoadLocal(ctx.env_local));
    ctx.fb.emit(InstructionV2::FieldPtr {
        ptr_ty: env_ptr_ty,
        field_idx: slot,
        out_ptr_ty: ctx.ptr_ptr_dyn,
    });
    ctx.fb.emit(InstructionV2::LoadLocal(cp));
    ctx.fb.emit(InstructionV2::StorePtrAt {
        ptr_ty: ctx.ptr_ptr_dyn,
        volatile: false,
        atomic: false,
        source: ctx.sp(),
    });
}

// --- emit_joined_str ---
impl<'a> FnCtx<'a> {
    fn emit_joined_str(&mut self, parts: &'a [FStringPart]) -> Temp {
        let mut acc: Option<Temp> = None;
        for p in parts {
            let piece = match p {
                FStringPart::Literal(s) => self.str_const(s),
                FStringPart::FormattedValue {
                    expr,
                    conversion,
                    format_spec,
                } => {
                    let v = self.emit_expr(expr);
                    match (conversion, format_spec) {
                        (None, None) => {
                            let r = self.emit_helper_call("__utiny_to_str", &[v]);
                            self.temp_free(v);
                            r
                        }
                        (Some('r'), None) | (Some('a'), None) => {
                            let r = self.emit_helper_call("__utiny_repr", &[v]);
                            self.temp_free(v);
                            r
                        }
                        (Some('s'), None) => {
                            let r = self.emit_helper_call("__utiny_to_str", &[v]);
                            self.temp_free(v);
                            r
                        }
                        (_, Some(spec_parts)) => {
                            let spec = self.emit_joined_str(spec_parts);
                            let conv_v = match conversion {
                                Some('r') | Some('a') => {
                                    self.emit_helper_call("__utiny_repr", &[v])
                                }
                                _ => v,
                            };
                            let fmt_fn = self.emit_global_read("format");
                            let fargs = self.temp_alloc();
                            self.t_load(conv_v);
                            self.t_load(spec);
                            self.fb.emit(InstructionV2::DynContainerAt {
                                op: DynContainerOp::MakeList,
                                arity: 2,
                                source: self.sp(),
                            });
                            self.t_store(fargs);
                            let fkw = self.temp_alloc();
                            self.fb.emit(InstructionV2::DynContainerAt {
                                op: DynContainerOp::MakeDict,
                                arity: 0,
                                source: self.sp(),
                            });
                            self.t_store(fkw);
                            let r = self.emit_py_call(fmt_fn, fargs, fkw);
                            self.temp_free(fmt_fn);
                            self.temp_free(fargs);
                            self.temp_free(fkw);
                            self.temp_free(spec);
                            if conversion.is_some() {
                                self.temp_free(conv_v);
                            } else {
                                self.temp_free(v);
                            }
                            r
                        }
                        (Some(_), None) => {
                            let r = self.emit_helper_call("__utiny_to_str", &[v]);
                            self.temp_free(v);
                            r
                        }
                    }
                }
            };
            acc = Some(match acc {
                None => piece,
                Some(prev) => {
                    let t = self.temp_alloc();
                    self.t_load(prev);
                    self.t_load(piece);
                    self.fb.emit(InstructionV2::DynBinaryAt {
                        op: DynBinaryOp::Add,
                        source: self.sp(),
                    });
                    self.t_store(t);
                    self.temp_free(prev);
                    self.temp_free(piece);
                    t
                }
            });
        }
        acc.unwrap_or_else(|| self.str_const(""))
    }

    fn emit_comp_loop(
        &mut self,
        generators: &'a [Comprehension],
        idx: usize,
        body: &dyn Fn(&mut Self, Temp),
        acc: Temp,
    ) {
        if idx == generators.len() {
            body(self, acc);
            return;
        }
        let g = &generators[idx];
        let it_val = self.emit_expr(&g.iter);
        let it = self.emit_helper_call("__utiny_iter", &[it_val]);
        self.temp_free(it_val);
        let loop_blk = self.fb.new_block();
        let exc_blk = self.fb.new_block();
        let done_blk = self.fb.new_block();
        let rethrow_blk = self.fb.new_block();
        self.fb.jump(loop_blk);
        self.fb.switch_to(loop_blk);
        self.fb.emit(InstructionV2::TryPush {
            catch_block: exc_blk,
            exc_ty: self.packet_ty,
        });
        let v = self.emit_helper_call("__utiny_next", &[it]);
        self.fb.emit(InstructionV2::TryPop);
        self.emit_assign_target(&g.target, v);
        self.temp_free(v);
        let mut proceed = true;
        for cond in &g.ifs {
            let c = self.emit_expr(cond);
            let b = self.emit_truthy_local(c);
            self.temp_free(c);
            let cont_blk = self.fb.new_block();
            self.fb.emit(InstructionV2::LoadLocal(b));
            self.fb.branch(cont_blk, loop_blk);
            self.fb.switch_to(cont_blk);
            let _ = proceed;
            proceed = true;
        }
        self.emit_comp_loop(generators, idx + 1, body, acc);
        self.fb.jump(loop_blk);
        self.fb.switch_to(exc_blk);
        let exc = self.temp_alloc();
        self.fb.emit(InstructionV2::CatchValue {
            exc_ty: self.packet_ty,
        });
        self.fb.emit(InstructionV2::ProjectField {
            ty: self.packet_ty,
            field_idx: 0,
        });
        self.t_store(exc);
        self.emit_stop_iteration_check(exc, done_blk, rethrow_blk);
        self.temp_free(exc);
        self.fb.switch_to(rethrow_blk);
        self.fb.emit(InstructionV2::RethrowAt { source: self.sp() });
        self.fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Null,
        });
        self.fb.ret(1);
        self.fb.switch_to(done_blk);
        self.temp_free(it);
    }

    fn emit_yield_value(&mut self, v: Temp) -> Temp {
        let k = {
            let Some(g) = &mut self.gstate else {
                return v;
            };
            let k = g.next_yield;
            g.next_yield += 1;
            k
        };
        self.emit_set_gen_state((k + 1) as i64);
        self.t_load(v);
        self.fb.ret(1);
        self.temp_free(v);
        let rb = self.fb.new_block();
        if let Some(g) = &mut self.gstate {
            g.resume_blocks.push(rb);
        }
        self.fb.switch_to(rb);
        let res = self.temp_alloc();
        let args_local = self.gstate.as_ref().map(|g| g.args_local).unwrap_or(1);
        self.fb.emit(InstructionV2::LoadLocal(args_local));
        self.fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::BigInt("1".to_owned()),
        });
        self.fb.emit(InstructionV2::DynBinaryAt {
            op: DynBinaryOp::GetItem,
            source: self.sp(),
        });
        self.t_store(res);
        res
    }

    fn emit_yield_from(&mut self, inner: &'a Expr) {
        let it_val = self.emit_expr(inner);
        let it = self.emit_helper_call("__utiny_iter", &[it_val]);
        self.temp_free(it_val);
        let loop_blk = self.fb.new_block();
        let exc_blk = self.fb.new_block();
        let done_blk = self.fb.new_block();
        let rethrow_blk = self.fb.new_block();
        self.fb.jump(loop_blk);
        self.fb.switch_to(loop_blk);
        self.fb.emit(InstructionV2::TryPush {
            catch_block: exc_blk,
            exc_ty: self.packet_ty,
        });
        let v = self.emit_helper_call("__utiny_next", &[it]);
        self.fb.emit(InstructionV2::TryPop);
        let yr = self.emit_yield_value(v);
        self.temp_free(yr);
        self.fb.jump(loop_blk);
        self.fb.switch_to(exc_blk);
        let exc = self.temp_alloc();
        self.fb.emit(InstructionV2::CatchValue {
            exc_ty: self.packet_ty,
        });
        self.fb.emit(InstructionV2::ProjectField {
            ty: self.packet_ty,
            field_idx: 0,
        });
        self.t_store(exc);
        self.emit_stop_iteration_check(exc, done_blk, rethrow_blk);
        self.temp_free(exc);
        self.fb.switch_to(rethrow_blk);
        self.fb.emit(InstructionV2::RethrowAt { source: self.sp() });
        self.fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Null,
        });
        self.fb.ret(1);
        self.fb.switch_to(done_blk);
        self.temp_free(it);
    }

    fn emit_function_def(&mut self, fd: &'a FunctionDef) {
        let site_idx = self.prog.def_site[&(
            self.site_key,
            self.module_idx,
            fd.name.clone(),
            fd.name_span.start,
        )];
        let mut closure = self.emit_make_closure(site_idx, Some(&fd.args));
        for deco in fd.decorators.iter().rev() {
            let d = self.emit_expr(deco);
            let args = self.temp_alloc();
            self.t_load(closure);
            self.fb.emit(InstructionV2::DynContainerAt {
                op: DynContainerOp::MakeList,
                arity: 1,
                source: self.sp(),
            });
            self.t_store(args);
            let kw = self.temp_alloc();
            self.fb.emit(InstructionV2::DynContainerAt {
                op: DynContainerOp::MakeDict,
                arity: 0,
                source: self.sp(),
            });
            self.t_store(kw);
            let nc = self.emit_py_call(d, args, kw);
            self.temp_free(d);
            self.temp_free(args);
            self.temp_free(kw);
            self.temp_free(closure);
            closure = nc;
        }
        self.emit_name_store(&fd.name, closure);
        self.temp_free(closure);
    }
}

// --- emit_list_display ---
impl<'a> FnCtx<'a> {
    fn emit_list_display(&mut self, elts: &'a [Expr]) -> Temp {
        let res = self.temp_alloc();
        self.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeList,
            arity: 0,
            source: self.sp(),
        });
        self.t_store(res);
        for elt in elts {
            let v = self.emit_expr(elt);
            if matches!(elt.kind, ExprKind::Starred(_)) {
                self.t_load(res);
                self.t_load(v);
                self.fb.emit(InstructionV2::DynContainerAt {
                    op: DynContainerOp::ListExtend,
                    arity: 2,
                    source: self.sp(),
                });
            } else {
                self.t_load(res);
                self.t_load(v);
                self.fb.emit(InstructionV2::DynContainerAt {
                    op: DynContainerOp::ListPush,
                    arity: 2,
                    source: self.sp(),
                });
            }
            self.temp_free(v);
        }
        res
    }

    fn emit_constant(&mut self, c: &Constant) -> Temp {
        let t = self.temp_alloc();
        match c {
            Constant::None => self.fb.emit(InstructionV2::DynConst {
                lit: DynLiteral::Null,
            }),
            Constant::Bool(b) => self.fb.emit(InstructionV2::DynConst {
                lit: DynLiteral::Bool(*b),
            }),
            Constant::Int(dec) => self.fb.emit(InstructionV2::DynConst {
                lit: DynLiteral::BigInt(dec.clone()),
            }),
            Constant::Float(f) => self.fb.emit(InstructionV2::DynConst {
                lit: DynLiteral::Float(f.to_bits()),
            }),
            Constant::Complex(re, im) => self.fb.emit(InstructionV2::DynConst {
                lit: DynLiteral::Complex {
                    re_bits: re.to_bits(),
                    im_bits: im.to_bits(),
                },
            }),
            Constant::Str(s) => self.fb.emit(InstructionV2::DynConst {
                lit: DynLiteral::Str(s.as_bytes().to_vec()),
            }),
            Constant::Bytes(b) => self.fb.emit(InstructionV2::DynConst {
                lit: DynLiteral::Bytes(b.clone()),
            }),
            Constant::Ellipsis => {
                self.temp_free(t);
                return self.emit_intrinsic("__ut_new_ellipsis", &[]);
            }
        }
        self.t_store(t);
        t
    }

    fn emit_compare(&mut self, op: CmpOp, l: Temp, r: Temp) -> Temp {
        match op {
            CmpOp::Is | CmpOp::IsNot => {
                let t = self.temp_alloc();
                self.t_load(l);
                self.t_load(r);
                self.fb.emit(InstructionV2::DynBinaryAt {
                    op: DynBinaryOp::Is,
                    source: self.sp(),
                });
                if op == CmpOp::IsNot {
                    self.fb.emit(InstructionV2::Not);
                }
                self.fb.emit(InstructionV2::DynBox {
                    from_ty: self.types.bool_ty,
                });
                self.t_store(t);
                t
            }
            CmpOp::In => self.emit_helper_call("__utiny_contains", &[r, l]),
            CmpOp::NotIn => {
                let c = self.emit_helper_call("__utiny_contains", &[r, l]);
                let b = self.emit_truthy_local(c);
                self.temp_free(c);
                let t = self.temp_alloc();
                self.fb.emit(InstructionV2::LoadLocal(b));
                self.fb.emit(InstructionV2::Not);
                self.fb.emit(InstructionV2::DynBox {
                    from_ty: self.types.bool_ty,
                });
                self.t_store(t);
                t
            }
            _ => self.emit_fast_call(fast_cmp_helper(op), &[l, r]),
        }
    }

    fn emit_call(
        &mut self,
        func: &'a Expr,
        args: &'a [Expr],
        keywords: &'a [super::ast::Keyword],
    ) -> Temp {
        // Compiler intrinsic fast path: `__utiny_*` names bound directly to IR intrinsics.
        if let ExprKind::Name(n) = &func.kind {
            if let Some(ir_name) = intrinsic_binding(n) {
                if keywords.is_empty()
                    && !args.iter().any(|a| matches!(a.kind, ExprKind::Starred(_)))
                {
                    let mut temps = Vec::new();
                    for a in args {
                        temps.push(self.emit_expr(a));
                    }
                    let res = self.emit_intrinsic(ir_name, &temps);
                    for t in temps {
                        self.temp_free(t);
                    }
                    return res;
                }
            }
            if n == "super" && args.is_empty() && keywords.is_empty() {
                if let (Some(cls_name), Some(self_name)) =
                    (self.enclosing_class.clone(), self.self_name.clone())
                {
                    let cls = self.emit_name_read(&cls_name);
                    let this = self.emit_name_read(&self_name);
                    let res = self.emit_intrinsic("__ut_make_super", &[cls, this]);
                    self.temp_free(cls);
                    self.temp_free(this);
                    return res;
                }
            }
        }
        // Method-call fast path: `obj.attr(args...)` resolves + calls inline via
        // the shared `__ut_fast_call_method` IR helper (no bound-method alloc).
        if let ExprKind::Attribute { value, attr, .. } = &func.kind {
            let obj = self.emit_expr(value);
            let name_t = self.str_const(attr);
            let (args_t, kw_t) = self.emit_call_args(args, keywords);
            let res = self.emit_fast_call("__ut_fast_call_method", &[obj, name_t, args_t, kw_t]);
            self.temp_free(obj);
            self.temp_free(name_t);
            self.temp_free(args_t);
            self.temp_free(kw_t);
            return res;
        }
        let f = self.emit_expr(func);
        let (args_t, kw_t) = self.emit_call_args(args, keywords);
        let res = self.emit_py_call(f, args_t, kw_t);
        self.temp_free(f);
        self.temp_free(args_t);
        self.temp_free(kw_t);
        res
    }

    /// Builds the positional-args list and keyword-args dict for a call.
    fn emit_call_args(
        &mut self,
        args: &'a [Expr],
        keywords: &'a [super::ast::Keyword],
    ) -> (Temp, Temp) {
        let args_t = self.temp_alloc();
        self.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeList,
            arity: 0,
            source: self.sp(),
        });
        self.t_store(args_t);
        for a in args {
            let v = self.emit_expr(a);
            if matches!(a.kind, ExprKind::Starred(_)) {
                self.t_load(args_t);
                self.t_load(v);
                self.fb.emit(InstructionV2::DynContainerAt {
                    op: DynContainerOp::ListExtend,
                    arity: 2,
                    source: self.sp(),
                });
            } else {
                self.t_load(args_t);
                self.t_load(v);
                self.fb.emit(InstructionV2::DynContainerAt {
                    op: DynContainerOp::ListPush,
                    arity: 2,
                    source: self.sp(),
                });
            }
            self.temp_free(v);
        }
        let kw_t = self.temp_alloc();
        self.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeDict,
            arity: 0,
            source: self.sp(),
        });
        self.t_store(kw_t);
        for k in keywords {
            let v = self.emit_expr(&k.value);
            match &k.name {
                Some(name) => {
                    self.t_load(kw_t);
                    self.fb.emit(InstructionV2::DynConst {
                        lit: DynLiteral::Str(name.as_bytes().to_vec()),
                    });
                    self.t_load(v);
                    self.fb.emit(InstructionV2::DynContainerAt {
                        op: DynContainerOp::SetItem,
                        arity: 3,
                        source: self.sp(),
                    });
                }
                None => {
                    self.t_load(kw_t);
                    self.t_load(v);
                    self.fb.emit(InstructionV2::DynContainerAt {
                        op: DynContainerOp::DictUpdate,
                        arity: 2,
                        source: self.sp(),
                    });
                }
            }
            self.temp_free(v);
        }
        (args_t, kw_t)
    }
}

// --- emit_main_fn ---
fn emit_main(
    prog: &ProgView,
    modules: &[LowerModule<'_>],
    modinit_indices: &BTreeMap<String, usize>,
    entry_idx: usize,
) -> FunctionIrV2 {
    let d = prog.types.dyn_ty;
    let sp = rt_span();
    let mut fb = FnBuilder::new("main", Vec::new(), Vec::new(), d);
    let reg = fb.alloc_local(d);
    let bmod = fb.alloc_local(d);
    let creg = fb.alloc_local(d);
    let n2c = fb.alloc_local(d);
    let tmp = fb.alloc_local(d);
    let tmp2 = fb.alloc_local(d);
    // Module registry.
    fb.emit(InstructionV2::DynContainerAt {
        op: DynContainerOp::MakeDict,
        arity: 0,
        source: sp.clone(),
    });
    fb.emit(InstructionV2::StoreLocal(reg));
    // Builtins module object.
    fb.emit(InstructionV2::DynContainerAt {
        op: DynContainerOp::MakeObject {
            class_id: CID_MODULE,
        },
        arity: 0,
        source: sp.clone(),
    });
    fb.emit(InstructionV2::StoreLocal(bmod));
    {
        let (obj, key, val_src) = (
            bmod,
            "__name__",
            DynLiteral::Str(BUILTINS_MODULE.as_bytes().to_vec()),
        );
        fb.emit(InstructionV2::LoadLocal(obj));
        fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Str(key.as_bytes().to_vec()),
        });
        fb.emit(InstructionV2::DynConst { lit: val_src });
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ObjSetAttr,
            arity: 3,
            source: sp.clone(),
        });
    }
    // registry["builtins"] = builtins module
    fb.emit(InstructionV2::LoadLocal(reg));
    fb.emit(InstructionV2::DynConst {
        lit: DynLiteral::Str(BUILTINS_MODULE.as_bytes().to_vec()),
    });
    fb.emit(InstructionV2::LoadLocal(bmod));
    fb.emit(InstructionV2::DynContainerAt {
        op: DynContainerOp::SetItem,
        arity: 3,
        source: sp.clone(),
    });
    // Class registries.
    fb.emit(InstructionV2::DynContainerAt {
        op: DynContainerOp::MakeDict,
        arity: 0,
        source: sp.clone(),
    });
    fb.emit(InstructionV2::StoreLocal(creg));
    fb.emit(InstructionV2::LoadLocal(bmod));
    fb.emit(InstructionV2::DynConst {
        lit: DynLiteral::Str(b"_class_registry".to_vec()),
    });
    fb.emit(InstructionV2::LoadLocal(creg));
    fb.emit(InstructionV2::DynContainerAt {
        op: DynContainerOp::ObjSetAttr,
        arity: 3,
        source: sp.clone(),
    });
    fb.emit(InstructionV2::DynContainerAt {
        op: DynContainerOp::MakeDict,
        arity: 0,
        source: sp.clone(),
    });
    fb.emit(InstructionV2::StoreLocal(n2c));
    fb.emit(InstructionV2::LoadLocal(bmod));
    fb.emit(InstructionV2::DynConst {
        lit: DynLiteral::Str(b"_name2cls".to_vec()),
    });
    fb.emit(InstructionV2::LoadLocal(n2c));
    fb.emit(InstructionV2::DynContainerAt {
        op: DynContainerOp::ObjSetAttr,
        arity: 3,
        source: sp.clone(),
    });
    // Create all built-in class objects in dependency order.
    emit_builtin_classes(&mut fb, prog, &sp, creg, n2c, bmod);
    // NotImplemented / Ellipsis singletons as builtins attrs.
    for (attr, idx_name) in [
        ("NotImplemented", "__ut_new_not_impl"),
        ("Ellipsis", "__ut_new_ellipsis"),
    ] {
        let (idx, _) = prog.intrinsics.funcs[idx_name];
        fb.emit(InstructionV2::LoadLocal(bmod));
        fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Str(attr.as_bytes().to_vec()),
        });
        fb.emit(InstructionV2::CallDirect { function: idx });
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ObjSetAttr,
            arity: 3,
            source: sp.clone(),
        });
    }
    // Phase 1: create and register every module object upfront so package linking and
    // `from parent import child` resolution never observe a missing package object.
    let mut module_obj_locals: Vec<usize> = Vec::new();
    for (i, m) in modules.iter().enumerate() {
        let obj_l = if m.id == BUILTINS_MODULE {
            bmod
        } else {
            let l = fb.alloc_local(d);
            fb.emit(InstructionV2::DynContainerAt {
                op: DynContainerOp::MakeObject {
                    class_id: CID_MODULE,
                },
                arity: 0,
                source: sp.clone(),
            });
            fb.emit(InstructionV2::StoreLocal(l));
            let display = if i == entry_idx {
                "__main__"
            } else {
                m.id.as_str()
            };
            fb.emit(InstructionV2::LoadLocal(l));
            fb.emit(InstructionV2::DynConst {
                lit: DynLiteral::Str(b"__name__".to_vec()),
            });
            fb.emit(InstructionV2::DynConst {
                lit: DynLiteral::Str(display.as_bytes().to_vec()),
            });
            fb.emit(InstructionV2::DynContainerAt {
                op: DynContainerOp::ObjSetAttr,
                arity: 3,
                source: sp.clone(),
            });
            fb.emit(InstructionV2::LoadLocal(reg));
            fb.emit(InstructionV2::DynConst {
                lit: DynLiteral::Str(m.id.as_bytes().to_vec()),
            });
            fb.emit(InstructionV2::LoadLocal(l));
            fb.emit(InstructionV2::DynContainerAt {
                op: DynContainerOp::SetItem,
                arity: 3,
                source: sp.clone(),
            });
            l
        };
        module_obj_locals.push(obj_l);
    }
    // Phase 2: run module initializers in dependency order.
    for (i, m) in modules.iter().enumerate() {
        let init_idx = modinit_indices[&m.id];
        fb.emit(InstructionV2::LoadLocal(module_obj_locals[i]));
        fb.emit(InstructionV2::LoadLocal(reg));
        fb.emit(InstructionV2::CallDirect { function: init_idx });
        fb.emit(InstructionV2::Drop);
    }
    let _ = tmp;
    let _ = tmp2;
    fb.ret(0);
    fb.finish()
}

// --- builtin_classes ---
/// Create every built-in class object in dependency order and register it in the
/// class registries, the name-to-class map, and the builtins module.
fn emit_builtin_classes(
    fb: &mut FnBuilder,
    prog: &ProgView,
    sp: &SourceSpan,
    creg: usize,
    n2c: usize,
    bmod: usize,
) {
    let d = fb.dyn_ty;
    let mut cls_locals: BTreeMap<u32, usize> = BTreeMap::new();
    let mut mro_map: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    for &(cid, _name, bases) in BUILTIN_CLASSES {
        let mut mro = vec![cid];
        if let Some(b0) = bases.first() {
            if let Some(parent_mro) = mro_map.get(b0) {
                mro.extend(parent_mro.iter().copied());
            }
        }
        mro_map.insert(cid, mro);
    }
    for &(cid, name, bases) in BUILTIN_CLASSES {
        let cls_l = fb.alloc_local(d);
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeObject { class_id: CID_TYPE },
            arity: 0,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::StoreLocal(cls_l));
        // __name__
        fb.emit(InstructionV2::LoadLocal(cls_l));
        fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Str(b"__name__".to_vec()),
        });
        fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Str(name.as_bytes().to_vec()),
        });
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ObjSetAttr,
            arity: 3,
            source: sp.clone(),
        });
        // __cid__
        fb.emit(InstructionV2::LoadLocal(cls_l));
        fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Str(b"__cid__".to_vec()),
        });
        fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::BigInt(cid.to_string()),
        });
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ObjSetAttr,
            arity: 3,
            source: sp.clone(),
        });
        // __alloc__
        let alloc_idx = prog.intrinsics.class_allocs[&cid];
        fb.emit(InstructionV2::LoadLocal(cls_l));
        fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Str(b"__alloc__".to_vec()),
        });
        fb.emit(InstructionV2::ConstFunc {
            ty: prog.types.fn_plain_ty,
            function: alloc_idx,
        });
        fb.emit(InstructionV2::DynBox {
            from_ty: prog.types.fn_plain_ty,
        });
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ObjSetAttr,
            arity: 3,
            source: sp.clone(),
        });
        // __bases__ = tuple of base class objects
        fb.emit(InstructionV2::LoadLocal(cls_l));
        fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Str(b"__bases__".to_vec()),
        });
        for b in bases {
            fb.emit(InstructionV2::LoadLocal(cls_locals[b]));
        }
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeTuple,
            arity: bases.len(),
            source: sp.clone(),
        });
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ObjSetAttr,
            arity: 3,
            source: sp.clone(),
        });
        // __mro__ = list of class objects
        fb.emit(InstructionV2::LoadLocal(cls_l));
        fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Str(b"__mro__".to_vec()),
        });
        let mro_cids = mro_map[&cid].clone();
        for mcid in &mro_cids {
            if *mcid == cid {
                fb.emit(InstructionV2::LoadLocal(cls_l));
            } else {
                fb.emit(InstructionV2::LoadLocal(cls_locals[mcid]));
            }
        }
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeList,
            arity: mro_cids.len(),
            source: sp.clone(),
        });
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ObjSetAttr,
            arity: 3,
            source: sp.clone(),
        });
        // registries + builtins module binding
        fb.emit(InstructionV2::LoadLocal(creg));
        fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::BigInt(cid.to_string()),
        });
        fb.emit(InstructionV2::LoadLocal(cls_l));
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::SetItem,
            arity: 3,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::LoadLocal(n2c));
        fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Str(name.as_bytes().to_vec()),
        });
        fb.emit(InstructionV2::LoadLocal(cls_l));
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::SetItem,
            arity: 3,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::LoadLocal(bmod));
        fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Str(name.as_bytes().to_vec()),
        });
        fb.emit(InstructionV2::LoadLocal(cls_l));
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ObjSetAttr,
            arity: 3,
            source: sp.clone(),
        });
        cls_locals.insert(cid, cls_l);
    }
}

// --- emit_native_bind_fn ---
/// Native positional/vararg/keyword-only-default binding for `kwargs == {}`.
fn emit_native_bind<'a>(ctx: &mut FnCtx<'a>, prog: &'a ProgView, site_idx: usize) {
    let (has_defaults, has_kw_defaults) = prog.site_param_flags[site_idx];
    let scope_params = &prog.site_params(site_idx);
    let npos = scope_params.pos_names.len();
    let ndefs = scope_params.n_defaults;
    // pos params: arg value when present, else default, else fall back to helper path.
    for (i, name) in scope_params.pos_names.iter().enumerate() {
        let slot = ctx.cell_index[name];
        if i + ndefs >= npos || i < npos - ndefs {
            // Definitely bound by position when nargs <= i only for i < npos - ndefs;
            // emit a runtime check: if i < nargs use args[i] else use default/slow.
            let use_arg = ctx.fb.new_block();
            let use_def = ctx.fb.new_block();
            let done = ctx.fb.new_block();
            ctx.fb.emit(InstructionV2::LoadLocal(1));
            ctx.fb.emit(InstructionV2::DynUnaryAt {
                op: DynUnaryOp::Len,
                source: ctx.sp(),
            });
            ctx.fb.emit(InstructionV2::ConstInt {
                ty: ctx.types.i64_ty,
                bits: i as u64,
            });
            ctx.fb.emit(InstructionV2::CompareAt {
                ty: ctx.types.i64_ty,
                op: CompareOpV2::Gt,
                source: ctx.sp(),
            });
            ctx.fb.branch(use_arg, use_def);
            ctx.fb.switch_to(use_arg);
            ctx.fb.emit(InstructionV2::LoadLocal(1));
            ctx.fb.emit(InstructionV2::DynConst {
                lit: DynLiteral::BigInt(i.to_string()),
            });
            ctx.fb.emit(InstructionV2::DynBinaryAt {
                op: DynBinaryOp::GetItem,
                source: ctx.sp(),
            });
            ctx.emit_cell_write_from_stack(slot);
            ctx.fb.jump(done);
            ctx.fb.switch_to(use_def);
            if i + ndefs >= npos {
                // default from the defs tuple cell (slot 3)
                let di = i + ndefs - npos;
                ctx.emit_cell_read(3);
                ctx.fb.emit(InstructionV2::DynConst {
                    lit: DynLiteral::BigInt(di.to_string()),
                });
                ctx.fb.emit(InstructionV2::DynBinaryAt {
                    op: DynBinaryOp::GetItem,
                    source: ctx.sp(),
                });
                ctx.emit_cell_write_from_stack(slot);
                ctx.fb.jump(done);
            } else {
                // Missing required positional: raise a proper TypeError (never returns at runtime).
                let nm = ctx.str_const(name);
                let r = ctx.emit_helper_call("__py_missing_arg", &[nm]);
                ctx.temp_free(r);
                ctx.temp_free(nm);
                ctx.fb.jump(done);
            }
            ctx.fb.switch_to(done);
        } else {
            // Required positional: runtime check nargs > i else helper path.
            let use_arg = ctx.fb.new_block();
            let use_slow = ctx.fb.new_block();
            let done = ctx.fb.new_block();
            ctx.fb.emit(InstructionV2::LoadLocal(1));
            ctx.fb.emit(InstructionV2::DynUnaryAt {
                op: DynUnaryOp::Len,
                source: ctx.sp(),
            });
            ctx.fb.emit(InstructionV2::ConstInt {
                ty: ctx.types.i64_ty,
                bits: i as u64,
            });
            ctx.fb.emit(InstructionV2::CompareAt {
                ty: ctx.types.i64_ty,
                op: CompareOpV2::Gt,
                source: ctx.sp(),
            });
            ctx.fb.branch(use_arg, use_slow);
            ctx.fb.switch_to(use_arg);
            ctx.fb.emit(InstructionV2::LoadLocal(1));
            ctx.fb.emit(InstructionV2::DynConst {
                lit: DynLiteral::BigInt(i.to_string()),
            });
            ctx.fb.emit(InstructionV2::DynBinaryAt {
                op: DynBinaryOp::GetItem,
                source: ctx.sp(),
            });
            ctx.emit_cell_write_from_stack(slot);
            ctx.fb.jump(done);
            ctx.fb.switch_to(use_slow);
            let nm = ctx.str_const(name);
            let r = ctx.emit_helper_call("__py_missing_arg", &[nm]);
            ctx.temp_free(r);
            ctx.temp_free(nm);
            ctx.fb.jump(done);
            ctx.fb.switch_to(done);
        }
    }
    // *args = tuple(args[npos:]) or empty tuple.
    if scope_params.has_vararg {
        let slot = ctx.cell_index[&scope_params.canonical[npos]];
        let extra = ctx.temp_alloc();
        ctx.fb.emit(InstructionV2::LoadLocal(1));
        ctx.fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::BigInt(npos.to_string()),
        });
        ctx.fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Null,
        });
        ctx.fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Null,
        });
        ctx.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::SliceGet,
            arity: 4,
            source: ctx.sp(),
        });
        let tup = ctx.temp_alloc();
        ctx.t_store(extra);
        let t2 = ctx.emit_intrinsic("__ut_list_to_tuple", &[extra]);
        ctx.t_load(t2);
        ctx.t_store(tup);
        ctx.temp_free(t2);
        ctx.temp_free(extra);
        ctx.t_load(tup);
        ctx.emit_cell_write_from_stack(slot);
        ctx.temp_free(tup);
    }
    // keyword-only params: default from kwdefs tuple when kwargs is empty.
    for (ki, name) in scope_params.kwonly_names.iter().enumerate() {
        let slot = ctx.cell_index[name];
        if has_kw_defaults {
            let kwdefs_slot = if has_defaults { 4 } else { 3 };
            let kd = ctx.temp_alloc();
            ctx.emit_cell_read(kwdefs_slot);
            ctx.fb.emit(InstructionV2::DynConst {
                lit: DynLiteral::BigInt(ki.to_string()),
            });
            ctx.fb.emit(InstructionV2::DynBinaryAt {
                op: DynBinaryOp::GetItem,
                source: ctx.sp(),
            });
            ctx.t_store(kd);
            // If the kwdef marker is _NO_KWDEF (required kwonly), raise a proper error.
            let marker = ctx.emit_builtin_fetch("_NO_KWDEF");
            let slow = ctx.fb.new_block();
            let done = ctx.fb.new_block();
            ctx.t_load(kd);
            ctx.t_load(marker);
            ctx.fb.emit(InstructionV2::DynBinaryAt {
                op: DynBinaryOp::Is,
                source: ctx.sp(),
            });
            ctx.fb.branch(slow, done);
            ctx.fb.switch_to(slow);
            let nm = ctx.str_const(name);
            let r = ctx.emit_helper_call("__py_missing_arg", &[nm]);
            ctx.temp_free(r);
            ctx.temp_free(nm);
            ctx.fb.jump(done);
            ctx.fb.switch_to(done);
            ctx.t_load(kd);
            ctx.emit_cell_write_from_stack(slot);
            ctx.temp_free(marker);
            ctx.temp_free(kd);
        } else {
            let nm = ctx.str_const(name);
            let r = ctx.emit_helper_call("__py_missing_arg", &[nm]);
            ctx.temp_free(r);
            ctx.temp_free(nm);
        }
    }
    // **kwargs = empty dict.
    if scope_params.has_kwarg {
        let slot = ctx.cell_index[&scope_params.canonical[scope_params.canonical.len() - 1]];
        ctx.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeDict,
            arity: 0,
            source: ctx.sp(),
        });
        ctx.emit_cell_write_from_stack(slot);
    }
}

// --- emit_py_call ---
impl<'a> FnCtx<'a> {
    /// Calls an arbitrary callable with prebuilt args list and kwargs dict (fast path for fns).
    fn emit_py_call(&mut self, f: Temp, args_t: Temp, kw_t: Temp) -> Temp {
        let res = self.temp_alloc();
        let blk_fast = self.fb.new_block();
        let blk_slow = self.fb.new_block();
        let blk_end = self.fb.new_block();
        self.t_load(f);
        self.fb.emit(InstructionV2::DynUnaryAt {
            op: DynUnaryOp::TypeTag,
            source: self.sp(),
        });
        self.fb.emit(InstructionV2::ConstInt {
            ty: self.types.i32_ty,
            bits: 12,
        });
        self.fb.emit(InstructionV2::CompareAt {
            ty: self.types.i32_ty,
            op: CompareOpV2::Eq,
            source: self.sp(),
        });
        self.fb.branch(blk_fast, blk_slow);
        self.fb.switch_to(blk_fast);
        self.t_load(f);
        self.t_load(args_t);
        self.t_load(kw_t);
        self.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::CallDyn,
            arity: 2,
            source: self.sp(),
        });
        self.t_store(res);
        self.fb.jump(blk_end);
        self.fb.switch_to(blk_slow);
        let helper_args = self.temp_alloc();
        self.t_load(f);
        self.t_load(args_t);
        self.t_load(kw_t);
        self.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeList,
            arity: 3,
            source: self.sp(),
        });
        self.t_store(helper_args);
        let empty_kw = self.temp_alloc();
        self.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeDict,
            arity: 0,
            source: self.sp(),
        });
        self.t_store(empty_kw);
        let hf = self.emit_builtin_fetch("__utiny_call");
        self.t_load(hf);
        self.t_load(helper_args);
        self.t_load(empty_kw);
        self.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::CallDyn,
            arity: 2,
            source: self.sp(),
        });
        self.t_store(res);
        self.temp_free(helper_args);
        self.temp_free(empty_kw);
        self.temp_free(hf);
        self.fb.jump(blk_end);
        self.fb.switch_to(blk_end);
        res
    }

    /// Truthy-tests a DynValue temp into a fresh bool-typed local (fast inline for non-objects).
    fn emit_truthy_local(&mut self, t: Temp) -> usize {
        let out = self.fb.alloc_local(self.types.bool_ty);
        let blk_obj = self.fb.new_block();
        let blk_prim = self.fb.new_block();
        let blk_end = self.fb.new_block();
        self.t_load(t);
        self.fb.emit(InstructionV2::DynUnaryAt {
            op: DynUnaryOp::TypeTag,
            source: self.sp(),
        });
        self.fb.emit(InstructionV2::ConstInt {
            ty: self.types.i32_ty,
            bits: 11,
        });
        self.fb.emit(InstructionV2::CompareAt {
            ty: self.types.i32_ty,
            op: CompareOpV2::Eq,
            source: self.sp(),
        });
        self.fb.branch(blk_obj, blk_prim);
        self.fb.switch_to(blk_prim);
        self.t_load(t);
        self.fb.emit(InstructionV2::DynUnaryAt {
            op: DynUnaryOp::Truthy,
            source: self.sp(),
        });
        self.fb.emit(InstructionV2::StoreLocal(out));
        self.fb.jump(blk_end);
        self.fb.switch_to(blk_obj);
        let res = self.emit_helper_call("__utiny_truthy", &[t]);
        self.t_load(res);
        self.fb.emit(InstructionV2::DynUnboxAt {
            to_ty: self.types.bool_ty,
            source: self.sp(),
        });
        self.fb.emit(InstructionV2::StoreLocal(out));
        self.temp_free(res);
        self.fb.jump(blk_end);
        self.fb.switch_to(blk_end);
        out
    }

    fn emit_name_read(&mut self, name: &str) -> Temp {
        if let Some(ns) = self.class_mode {
            // Class namespace first, then the ENCLOSING function's cells (CPython class
            // bodies read closure variables), then module globals/builtins.
            if let Some(&slot) = self.cell_index.get(name) {
                if !self.globals.contains(name) {
                    let res = self.temp_alloc();
                    let blk_get = self.fb.new_block();
                    let blk_cell = self.fb.new_block();
                    let blk_end = self.fb.new_block();
                    self.fb.emit(InstructionV2::DynConst {
                        lit: DynLiteral::Str(name.as_bytes().to_vec()),
                    });
                    self.t_load(ns);
                    self.fb.emit(InstructionV2::DynBinaryAt {
                        op: DynBinaryOp::Contains,
                        source: self.sp(),
                    });
                    self.fb.branch(blk_get, blk_cell);
                    self.fb.switch_to(blk_get);
                    self.t_load(ns);
                    self.fb.emit(InstructionV2::DynConst {
                        lit: DynLiteral::Str(name.as_bytes().to_vec()),
                    });
                    self.fb.emit(InstructionV2::DynBinaryAt {
                        op: DynBinaryOp::GetItem,
                        source: self.sp(),
                    });
                    self.t_store(res);
                    self.fb.jump(blk_end);
                    self.fb.switch_to(blk_cell);
                    self.emit_cell_read(slot);
                    self.t_store(res);
                    self.fb.jump(blk_end);
                    self.fb.switch_to(blk_end);
                    return res;
                }
            }
            let res = self.temp_alloc();
            let blk_get = self.fb.new_block();
            let blk_glob = self.fb.new_block();
            let blk_end = self.fb.new_block();
            self.fb.emit(InstructionV2::DynConst {
                lit: DynLiteral::Str(name.as_bytes().to_vec()),
            });
            self.t_load(ns);
            self.fb.emit(InstructionV2::DynBinaryAt {
                op: DynBinaryOp::Contains,
                source: self.sp(),
            });
            self.fb.branch(blk_get, blk_glob);
            self.fb.switch_to(blk_get);
            self.t_load(ns);
            self.fb.emit(InstructionV2::DynConst {
                lit: DynLiteral::Str(name.as_bytes().to_vec()),
            });
            self.fb.emit(InstructionV2::DynBinaryAt {
                op: DynBinaryOp::GetItem,
                source: self.sp(),
            });
            self.t_store(res);
            self.fb.jump(blk_end);
            self.fb.switch_to(blk_glob);
            let g = self.emit_global_read(name);
            self.t_load(g);
            self.t_store(res);
            self.temp_free(g);
            self.fb.jump(blk_end);
            self.fb.switch_to(blk_end);
            return res;
        }
        if let Some(&slot) = self.cell_index.get(name) {
            if !self.globals.contains(name) {
                let t = self.temp_alloc();
                self.emit_cell_read(slot);
                self.t_store(t);
                return t;
            }
        }
        self.emit_global_read(name)
    }

    fn emit_name_store(&mut self, name: &str, value: Temp) {
        if let Some(ns) = self.class_mode {
            self.t_load(ns);
            self.fb.emit(InstructionV2::DynConst {
                lit: DynLiteral::Str(name.as_bytes().to_vec()),
            });
            self.t_load(value);
            self.fb.emit(InstructionV2::DynContainerAt {
                op: DynContainerOp::SetItem,
                arity: 3,
                source: self.sp(),
            });
            return;
        }
        if let Some(&slot) = self.cell_index.get(name) {
            if !self.globals.contains(name) {
                self.t_load(value);
                self.emit_cell_write_from_stack(slot);
                return;
            }
        }
        // Module or declared-global store: setattr on the module object.
        self.emit_cell_read(0);
        self.fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Str(name.as_bytes().to_vec()),
        });
        self.t_load(value);
        self.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ObjSetAttr,
            arity: 3,
            source: self.sp(),
        });
    }

    // ========================================================================
    // Statement lowering
    // ========================================================================
    fn emit_stmts(&mut self, stmts: &'a [Stmt]) {
        for s in stmts {
            self.emit_stmt(s);
        }
    }

    fn emit_pending_finallies(&mut self, from_depth: usize) {
        let suites: Vec<&'a [Stmt]> = self.finally_stack[from_depth..].to_vec();
        for suite in suites.into_iter().rev() {
            self.emit_stmts(suite);
        }
    }
}

// --- emit_site_fn ---
fn emit_site<'a>(
    prog: &'a ProgView,
    functions: &mut [FunctionIrV2],
    modules: &[LowerModule<'a>],
    site_idx: usize,
    site: &FnSite<'a>,
) {
    let module = &modules[site.module_idx];
    let env_ptr_ty = prog.site_env_ptr_ty[site_idx];
    let is_gen = site.is_generator;
    if is_gen {
        // Factory: bind args into the shared env, allocate hidden temp cells, wrap the step fn.
        let mut ctx = make_ctx(
            prog,
            site.ir_name.clone(),
            &module.file,
            site.module_idx,
            site_idx as i64,
            env_ptr_ty,
            site.scope.cell_index.clone(),
            site.scope.globals.clone(),
            site.scope.n_cells,
        );
        // Fresh per-call frame env (locals persist in it for the generator's lifetime).
        let frame = emit_fresh_frame_env(&mut ctx, prog, site_idx, 0);
        ctx.env_local = frame;
        emit_param_binding(&mut ctx, prog, site_idx, site);
        // Create the step closure and the generator object (env = the per-call frame env).
        let frame_env_local = ctx.env_local;
        ctx.fb.emit(InstructionV2::LoadLocal(frame_env_local));
        ctx.fb.emit(InstructionV2::MakeClosure {
            func_ty: ctx.types.fn_closure_ty,
            function: site.step_index,
            env_ptr_ty: Some(env_ptr_ty),
        });
        ctx.fb.emit(InstructionV2::DynBox {
            from_ty: ctx.types.fn_closure_ty,
        });
        let cl = ctx.temp_alloc();
        ctx.t_store(cl);
        let gen_obj = ctx.emit_intrinsic("__ut_make_generator", &[cl]);
        ctx.t_load(gen_obj);
        ctx.fb.ret(1);
        functions[site.fn_index] = ctx.fb.finish();
        // Step function.
        let mut step = make_ctx(
            prog,
            format!("{}$step", site.ir_name),
            &module.file,
            site.module_idx,
            site_idx as i64,
            env_ptr_ty,
            site.scope.cell_index.clone(),
            site.scope.globals.clone(),
            site.scope.n_cells,
        );
        step.enclosing_class = site.enclosing_class.clone();
        step.self_name = site
            .scope
            .params
            .pos_names
            .first()
            .filter(|_| site.enclosing_class.is_some())
            .cloned();
        let gen_local = step.fb.alloc_local(step.types.dyn_ty);
        let body_blk = step.fb.new_block();
        step.fb.switch_to(body_blk);
        step.gstate = Some(GenState {
            gen_local,
            args_local: 1,
            next_yield: 0,
            resume_blocks: Vec::new(),
            temp_next: site.scope.n_cells - GEN_TEMP_CELLS,
            temp_free: Vec::new(),
        });
        match &site.body {
            FnBody::Def(fd) => step.emit_stmts(&fd.body),
            FnBody::GenExp(elt, generators) => {
                emit_genexp_body(&mut step, elt, generators, 0);
            }
            FnBody::Lambda(..) => unreachable!("lambdas are never generators"),
        }
        step.emit_set_gen_state(-1);
        step.emit_raise_stop_iteration();
        // Dispatch prologue in block 1.
        let (next_yield, resume_blocks) = {
            let g = step.gstate.as_ref().expect("gen state");
            (g.next_yield, g.resume_blocks.clone())
        };
        step.fb.switch_to(1);
        step.fb.emit(InstructionV2::LoadLocal(1));
        step.fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::BigInt("0".to_owned()),
        });
        step.fb.emit(InstructionV2::DynBinaryAt {
            op: DynBinaryOp::GetItem,
            source: step.sp(),
        });
        step.fb.emit(InstructionV2::StoreLocal(gen_local));
        let state_local = step.fb.alloc_local(step.types.i64_ty);
        step.fb.emit(InstructionV2::LoadLocal(gen_local));
        step.fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Str(b"__state__".to_vec()),
        });
        step.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ObjGetAttr,
            arity: 2,
            source: step.sp(),
        });
        step.fb.emit(InstructionV2::DynUnboxAt {
            to_ty: step.types.i64_ty,
            source: step.sp(),
        });
        step.fb.emit(InstructionV2::StoreLocal(state_local));
        let finish_blk = step.fb.new_block();
        for (k, rb) in resume_blocks.iter().enumerate().take(next_yield) {
            let cont = step.fb.new_block();
            step.fb.emit(InstructionV2::LoadLocal(state_local));
            step.fb.emit(InstructionV2::ConstInt {
                ty: step.types.i64_ty,
                bits: (k + 1) as u64,
            });
            step.fb.emit(InstructionV2::CompareAt {
                ty: step.types.i64_ty,
                op: CompareOpV2::Eq,
                source: step.sp(),
            });
            step.fb.branch(*rb, cont);
            step.fb.switch_to(cont);
        }
        step.fb.emit(InstructionV2::LoadLocal(state_local));
        step.fb.emit(InstructionV2::ConstInt {
            ty: step.types.i64_ty,
            bits: (-1_i64) as u64,
        });
        step.fb.emit(InstructionV2::CompareAt {
            ty: step.types.i64_ty,
            op: CompareOpV2::Eq,
            source: step.sp(),
        });
        step.fb.branch(finish_blk, body_blk);
        step.fb.switch_to(finish_blk);
        step.emit_raise_stop_iteration();
        functions[site.step_index] = step.fb.finish();
        return;
    }
    // Regular function or lambda.
    let mut ctx = make_ctx(
        prog,
        site.ir_name.clone(),
        &module.file,
        site.module_idx,
        site_idx as i64,
        env_ptr_ty,
        site.scope.cell_index.clone(),
        site.scope.globals.clone(),
        site.scope.n_cells,
    );
    ctx.enclosing_class = site.enclosing_class.clone();
    ctx.self_name = site
        .scope
        .params
        .pos_names
        .first()
        .filter(|_| site.enclosing_class.is_some())
        .cloned();
    // Fresh per-call frame env so recursive/re-entrant calls get independent locals.
    let frame = emit_fresh_frame_env(&mut ctx, prog, site_idx, 0);
    ctx.env_local = frame;
    emit_param_binding(&mut ctx, prog, site_idx, site);
    match &site.body {
        FnBody::Def(fd) => {
            ctx.emit_stmts(&fd.body);
            ctx.fb.emit(InstructionV2::DynConst {
                lit: DynLiteral::Null,
            });
            ctx.fb.ret(1);
        }
        FnBody::Lambda(_, body) => {
            let v = ctx.emit_expr(body);
            ctx.t_load(v);
            ctx.fb.ret(1);
            ctx.temp_free(v);
        }
        FnBody::GenExp(..) => unreachable!("genexp handled as generator"),
    }
    functions[site.fn_index] = ctx.fb.finish();
}

fn emit_genexp_body<'a>(
    ctx: &mut FnCtx<'a>,
    elt: &'a Expr,
    generators: &'a [Comprehension],
    idx: usize,
) {
    if idx == generators.len() {
        let v = ctx.emit_expr(elt);
        let y = ctx.emit_yield_value(v);
        ctx.temp_free(y);
        return;
    }
    let g = &generators[idx];
    let it_val = ctx.emit_expr(&g.iter);
    let it = ctx.emit_helper_call("__utiny_iter", &[it_val]);
    ctx.temp_free(it_val);
    let loop_blk = ctx.fb.new_block();
    let exc_blk = ctx.fb.new_block();
    let done_blk = ctx.fb.new_block();
    let rethrow_blk = ctx.fb.new_block();
    ctx.fb.jump(loop_blk);
    ctx.fb.switch_to(loop_blk);
    ctx.fb.emit(InstructionV2::TryPush {
        catch_block: exc_blk,
        exc_ty: ctx.packet_ty,
    });
    let v = ctx.emit_helper_call("__utiny_next", &[it]);
    ctx.fb.emit(InstructionV2::TryPop);
    ctx.emit_assign_target(&g.target, v);
    ctx.temp_free(v);
    for cond in &g.ifs {
        let c = ctx.emit_expr(cond);
        let b = ctx.emit_truthy_local(c);
        ctx.temp_free(c);
        let cont_blk = ctx.fb.new_block();
        ctx.fb.emit(InstructionV2::LoadLocal(b));
        ctx.fb.branch(cont_blk, loop_blk);
        ctx.fb.switch_to(cont_blk);
    }
    emit_genexp_body(ctx, elt, generators, idx + 1);
    ctx.fb.jump(loop_blk);
    ctx.fb.switch_to(exc_blk);
    let exc = ctx.temp_alloc();
    ctx.fb.emit(InstructionV2::CatchValue {
        exc_ty: ctx.packet_ty,
    });
    ctx.fb.emit(InstructionV2::ProjectField {
        ty: ctx.packet_ty,
        field_idx: 0,
    });
    ctx.t_store(exc);
    ctx.emit_stop_iteration_check(exc, done_blk, rethrow_blk);
    ctx.temp_free(exc);
    ctx.fb.switch_to(rethrow_blk);
    ctx.fb.emit(InstructionV2::RethrowAt { source: ctx.sp() });
    ctx.fb.emit(InstructionV2::DynConst {
        lit: DynLiteral::Null,
    });
    ctx.fb.ret(1);
    ctx.fb.switch_to(done_blk);
    ctx.temp_free(it);
}

/// Allocates fresh heap cells (initialized to `None`) for every env slot in
/// `[from_slot, to_slot)`; used to install a function's own local cells at prologue.
fn emit_alloc_cell_range<'a>(ctx: &mut FnCtx<'a>, from_slot: usize, to_slot: usize) {
    for slot in from_slot..to_slot {
        ctx.fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Null,
        });
        let cp = ctx.emit_new_cell_from_stack();
        ctx.fb.emit(InstructionV2::LoadLocal(ctx.env_local));
        ctx.fb.emit(InstructionV2::FieldPtr {
            ptr_ty: ctx.env_ptr_ty,
            field_idx: slot,
            out_ptr_ty: ctx.ptr_ptr_dyn,
        });
        ctx.fb.emit(InstructionV2::LoadLocal(cp));
        ctx.fb.emit(InstructionV2::StorePtrAt {
            ptr_ty: ctx.ptr_ptr_dyn,
            volatile: false,
            atomic: false,
            source: ctx.sp(),
        });
    }
}

// --- emit_stmt ---
impl<'a> FnCtx<'a> {
    fn emit_stmt(&mut self, s: &'a Stmt) {
        self.cur_span = s.span.clone();
        match &s.kind {
            StmtKind::Pass => {}
            StmtKind::Expr(e) => {
                if matches!(e.kind, ExprKind::Constant(Constant::Str(_))) {
                    return; // docstring: skip evaluation
                }
                let t = self.emit_expr(e);
                self.temp_free(t);
            }
            StmtKind::Return(value) => {
                let v = match value {
                    Some(e) => self.emit_expr(e),
                    None => self.null_const(),
                };
                if self.gstate.is_some() {
                    self.temp_free(v);
                    self.emit_pending_finallies(0);
                    self.emit_set_gen_state(-1);
                    self.emit_raise_stop_iteration();
                } else {
                    self.emit_pending_finallies(0);
                    self.t_load(v);
                    self.fb.ret(1);
                    self.temp_free(v);
                }
                let dead = self.fb.new_block();
                self.fb.switch_to(dead);
                self.fb.emit(InstructionV2::DynConst {
                    lit: DynLiteral::Null,
                });
                self.fb.ret(1);
            }
            StmtKind::Assign { targets, value } => {
                let v = self.emit_expr(value);
                for t in targets {
                    self.emit_assign_target(t, v);
                }
                self.temp_free(v);
            }
            StmtKind::AugAssign { target, op, value } => {
                self.emit_aug_assign(target, *op, value);
            }
            StmtKind::AnnAssign {
                target,
                annotation,
                value,
            } => {
                if let Some(ns) = self.class_mode {
                    // Record the annotation into the class `__annotations__` dict.
                    let ann_val = self.emit_expr(annotation);
                    self.t_load(ns);
                    self.fb.emit(InstructionV2::DynConst {
                        lit: DynLiteral::Str(b"__annotations__".to_vec()),
                    });
                    self.fb.emit(InstructionV2::DynBinaryAt {
                        op: DynBinaryOp::GetItem,
                        source: self.sp(),
                    });
                    let ann_dict = self.temp_alloc();
                    self.t_store(ann_dict);
                    self.t_load(ann_dict);
                    if let ExprKind::Name(n) = &target.kind {
                        self.fb.emit(InstructionV2::DynConst {
                            lit: DynLiteral::Str(n.as_bytes().to_vec()),
                        });
                        self.t_load(ann_val);
                        self.fb.emit(InstructionV2::DynContainerAt {
                            op: DynContainerOp::SetItem,
                            arity: 3,
                            source: self.sp(),
                        });
                    }
                    self.temp_free(ann_dict);
                    self.temp_free(ann_val);
                }
                if let Some(v) = value {
                    let val = self.emit_expr(v);
                    self.emit_assign_target(target, val);
                    self.temp_free(val);
                }
            }
            StmtKind::TypeAlias { name, value, .. } => {
                let v = self.emit_expr(value);
                self.emit_name_store(name, v);
                self.temp_free(v);
            }
            StmtKind::If { test, body, orelse } => {
                if is_type_checking_guard(test) {
                    // `if TYPE_CHECKING:` blocks are compile-time only: never executed.
                    return;
                }
                let t = self.emit_expr(test);
                let b = self.emit_truthy_local(t);
                self.temp_free(t);
                let then_blk = self.fb.new_block();
                let else_blk = self.fb.new_block();
                let end_blk = self.fb.new_block();
                self.fb.emit(InstructionV2::LoadLocal(b));
                self.fb.branch(then_blk, else_blk);
                self.fb.switch_to(then_blk);
                self.emit_stmts(body);
                self.fb.jump(end_blk);
                self.fb.switch_to(else_blk);
                self.emit_stmts(orelse);
                self.fb.jump(end_blk);
                self.fb.switch_to(end_blk);
            }
            StmtKind::While { test, body, orelse } => {
                let cond_blk = self.fb.new_block();
                let body_blk = self.fb.new_block();
                let else_blk = self.fb.new_block();
                let end_blk = self.fb.new_block();
                self.fb.jump(cond_blk);
                self.fb.switch_to(cond_blk);
                let t = self.emit_expr(test);
                let b = self.emit_truthy_local(t);
                self.temp_free(t);
                self.fb.emit(InstructionV2::LoadLocal(b));
                self.fb.branch(body_blk, else_blk);
                self.fb.switch_to(body_blk);
                let fdepth = self.finally_stack.len();
                self.loop_stack.push((end_blk, cond_blk, fdepth));
                self.emit_stmts(body);
                self.loop_stack.pop();
                self.fb.jump(cond_blk);
                self.fb.switch_to(else_blk);
                self.emit_stmts(orelse);
                self.fb.jump(end_blk);
                self.fb.switch_to(end_blk);
            }
            StmtKind::For {
                target,
                iter,
                body,
                orelse,
            } => {
                self.emit_for_loop(target, iter, body, orelse);
            }
            StmtKind::Break => {
                let Some((brk, _, fdepth)) = self.loop_stack.last().copied() else {
                    return;
                };
                self.emit_pending_finallies(fdepth);
                self.fb.jump(brk);
                let dead = self.fb.new_block();
                self.fb.switch_to(dead);
                self.fb.emit(InstructionV2::DynConst {
                    lit: DynLiteral::Null,
                });
                self.fb.ret(1);
            }
            StmtKind::Continue => {
                let Some((_, cont, fdepth)) = self.loop_stack.last().copied() else {
                    return;
                };
                self.emit_pending_finallies(fdepth);
                self.fb.jump(cont);
                let dead = self.fb.new_block();
                self.fb.switch_to(dead);
                self.fb.emit(InstructionV2::DynConst {
                    lit: DynLiteral::Null,
                });
                self.fb.ret(1);
            }
            StmtKind::FunctionDef(fd) => {
                self.emit_function_def(fd);
            }
            StmtKind::ClassDef(cd) => {
                self.emit_class_def(cd);
            }
            StmtKind::With { items, body } => {
                self.emit_with(items, body);
            }
            StmtKind::Try {
                body,
                handlers,
                orelse,
                finalbody,
            } => {
                self.emit_try(body, handlers, orelse, finalbody);
            }
            StmtKind::Raise { exc, cause } => match exc {
                Some(e) => {
                    let x = self.emit_expr(e);
                    if let Some(c) = cause {
                        let cv = self.emit_expr(c);
                        let name = self.str_const("__cause__");
                        let r = self.emit_helper_call("__utiny_setattr", &[x, name, cv]);
                        self.temp_free(r);
                        self.temp_free(name);
                        self.temp_free(cv);
                    }
                    let r = self.emit_helper_call("__utiny_raise", &[x]);
                    self.temp_free(r);
                    self.temp_free(x);
                    self.fb.emit(InstructionV2::DynConst {
                        lit: DynLiteral::Null,
                    });
                    self.fb.ret(1);
                    let dead = self.fb.new_block();
                    self.fb.switch_to(dead);
                    self.fb.emit(InstructionV2::DynConst {
                        lit: DynLiteral::Null,
                    });
                    self.fb.ret(1);
                    self.fb.emit(InstructionV2::DynConst {
                        lit: DynLiteral::Null,
                    });
                    self.fb.ret(1);
                }
                None => {
                    self.emit_pending_finallies(0);
                    self.fb.emit(InstructionV2::RethrowAt { source: self.sp() });
                    self.fb.emit(InstructionV2::DynConst {
                        lit: DynLiteral::Null,
                    });
                    self.fb.ret(1);
                    let dead = self.fb.new_block();
                    self.fb.switch_to(dead);
                    self.fb.emit(InstructionV2::DynConst {
                        lit: DynLiteral::Null,
                    });
                    self.fb.ret(1);
                }
            },
            StmtKind::Assert { test, msg } => {
                let t = self.emit_expr(test);
                let b = self.emit_truthy_local(t);
                self.temp_free(t);
                let ok_blk = self.fb.new_block();
                let fail_blk = self.fb.new_block();
                self.fb.emit(InstructionV2::LoadLocal(b));
                self.fb.branch(ok_blk, fail_blk);
                self.fb.switch_to(fail_blk);
                let m = match msg {
                    Some(e) => self.emit_expr(e),
                    None => self.null_const(),
                };
                let cls = self.emit_global_read("AssertionError");
                let args = self.temp_alloc();
                self.t_load(m);
                self.fb.emit(InstructionV2::DynContainerAt {
                    op: DynContainerOp::MakeList,
                    arity: 1,
                    source: self.sp(),
                });
                self.t_store(args);
                let kw = self.temp_alloc();
                self.fb.emit(InstructionV2::DynContainerAt {
                    op: DynContainerOp::MakeDict,
                    arity: 0,
                    source: self.sp(),
                });
                self.t_store(kw);
                let inst = self.emit_py_call(cls, args, kw);
                let r = self.emit_helper_call("__utiny_raise", &[inst]);
                self.temp_free(r);
                self.temp_free(inst);
                self.temp_free(cls);
                self.temp_free(args);
                self.temp_free(kw);
                self.temp_free(m);
                self.fb.jump(ok_blk);
                self.fb.switch_to(ok_blk);
            }
            StmtKind::Import(aliases) => self.emit_import(aliases),
            StmtKind::ImportFrom {
                level,
                module,
                names,
            } => self.emit_import_from(*level, module.as_deref(), names),
            StmtKind::Global(_) | StmtKind::Nonlocal(_) => {}
            StmtKind::Delete(targets) => self.emit_delete(targets),
        }
    }
}

// --- delete_stmt ---
impl<'a> FnCtx<'a> {
    fn emit_delete(&mut self, targets: &'a [Expr]) {
        for t in targets {
            match &t.kind {
                ExprKind::Name(n) => {
                    let v = self.null_const();
                    self.emit_name_store(n, v);
                    self.temp_free(v);
                }
                ExprKind::Attribute { value, attr, .. } => {
                    let obj = self.emit_expr(value);
                    let name = self.str_const(attr);
                    let r = self.emit_helper_call("__utiny_delattr", &[obj, name]);
                    self.temp_free(r);
                    self.temp_free(name);
                    self.temp_free(obj);
                }
                ExprKind::Subscript { value, slice } => {
                    let obj = self.emit_expr(value);
                    let key = self.emit_subscript_key(slice);
                    let r = self.emit_helper_call("__utiny_delitem", &[obj, key]);
                    self.temp_free(r);
                    self.temp_free(key);
                    self.temp_free(obj);
                }
                ExprKind::Tuple(elts) | ExprKind::List(elts) => {
                    for e in elts {
                        let v = self.emit_expr(e);
                        self.temp_free(v);
                    }
                }
                _ => {}
            }
        }
    }
}

// --- import_stmt ---
impl<'a> FnCtx<'a> {
    fn emit_import(&mut self, aliases: &'a [Alias]) {
        for a in aliases {
            if a.name == "__future__" {
                continue;
            }
            let (key, bind) = match &a.asname {
                Some(asn) => (a.name.clone(), asn.clone()),
                None => {
                    let root = a.name.split('.').next().unwrap().to_owned();
                    (root.clone(), root)
                }
            };
            let reg = self.temp_alloc();
            self.emit_cell_read(1);
            self.t_store(reg);
            self.t_load(reg);
            self.fb.emit(InstructionV2::DynConst {
                lit: DynLiteral::Str(key.as_bytes().to_vec()),
            });
            self.fb.emit(InstructionV2::DynBinaryAt {
                op: DynBinaryOp::GetItem,
                source: self.sp(),
            });
            let v = self.temp_alloc();
            self.t_store(v);
            self.emit_name_store(&bind, v);
            self.temp_free(v);
            self.temp_free(reg);
        }
    }

    fn emit_import_from(&mut self, level: usize, module: Option<&str>, names: &'a [Alias]) {
        if level == 0 && module == Some("__future__") {
            return;
        }
        let module_id = self.prog.module_ids[self.module_idx].clone();
        let is_pkg = self.prog.module_is_pkg[self.module_idx];
        let Some(target) = resolve_relative_module(&module_id, is_pkg, level, module) else {
            return; // checker already reported the error
        };
        let reg = self.temp_alloc();
        self.emit_cell_read(1);
        self.t_store(reg);
        self.t_load(reg);
        self.fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Str(target.as_bytes().to_vec()),
        });
        self.fb.emit(InstructionV2::DynBinaryAt {
            op: DynBinaryOp::GetItem,
            source: self.sp(),
        });
        let modobj = self.temp_alloc();
        self.t_store(modobj);
        self.temp_free(reg);
        for a in names {
            if a.name == "*" {
                let dst = self.temp_alloc();
                self.emit_cell_read(0);
                self.t_store(dst);
                let r = self.emit_helper_call("__py_import_star", &[modobj, dst]);
                self.temp_free(r);
                self.temp_free(dst);
                continue;
            }
            self.t_load(modobj);
            self.fb.emit(InstructionV2::DynConst {
                lit: DynLiteral::Str(a.name.as_bytes().to_vec()),
            });
            self.fb.emit(InstructionV2::DynContainerAt {
                op: DynContainerOp::ObjGetAttr,
                arity: 2,
                source: self.sp(),
            });
            let v = self.temp_alloc();
            self.t_store(v);
            let bind = a.asname.clone().unwrap_or_else(|| a.name.clone());
            self.emit_name_store(&bind, v);
            self.temp_free(v);
        }
        self.temp_free(modobj);
    }
}

// --- emit_subscript_key ---
impl<'a> FnCtx<'a> {
    fn emit_subscript_key(&mut self, slice: &'a Expr) -> Temp {
        if let ExprKind::Slice { lower, upper, step } = &slice.kind {
            let lo = match lower {
                Some(e) => self.emit_expr(e),
                None => self.null_const(),
            };
            let hi = match upper {
                Some(e) => self.emit_expr(e),
                None => self.null_const(),
            };
            let st = match step {
                Some(e) => self.emit_expr(e),
                None => self.null_const(),
            };
            let t = self.emit_intrinsic("__ut_make_slice", &[lo, hi, st]);
            self.temp_free(lo);
            self.temp_free(hi);
            self.temp_free(st);
            t
        } else {
            self.emit_expr(slice)
        }
    }

    fn emit_set_gen_state(&mut self, state: i64) {
        let Some(g) = &self.gstate else { return };
        let gen_local = g.gen_local;
        self.fb.emit(InstructionV2::LoadLocal(gen_local));
        self.fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Str(b"__state__".to_vec()),
        });
        self.fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::BigInt(state.to_string()),
        });
        self.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ObjSetAttr,
            arity: 3,
            source: self.sp(),
        });
    }

    fn emit_raise_stop_iteration(&mut self) {
        let cls = self.emit_global_read("StopIteration");
        let empty_args = self.temp_alloc();
        self.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeList,
            arity: 0,
            source: self.sp(),
        });
        self.t_store(empty_args);
        let empty_kw = self.temp_alloc();
        self.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeDict,
            arity: 0,
            source: self.sp(),
        });
        self.t_store(empty_kw);
        let inst = self.emit_py_call(cls, empty_args, empty_kw);
        let r = self.emit_helper_call("__utiny_raise", &[inst]);
        self.temp_free(r);
        self.temp_free(inst);
        self.temp_free(cls);
        self.temp_free(empty_args);
        self.temp_free(empty_kw);
        self.fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Null,
        });
        self.fb.ret(1);
    }
}

// --- emit_try ---
impl<'a> FnCtx<'a> {
    fn emit_try(
        &mut self,
        body: &'a [Stmt],
        handlers: &'a [super::ast::ExceptHandler],
        orelse: &'a [Stmt],
        finalbody: &'a [Stmt],
    ) {
        // Inside a generator, a `try` region that spans a `yield` cannot use VM exception
        // handlers (suspension destroys the frame and its handler stack, so the resume
        // path would underflow). Fall back to linear lowering: body runs without a VM
        // handler, `else`/`finally` execute on the normal path; exceptions propagate.
        let spans_yield = self.gstate.is_some()
            && (stmts_contain_yield(body)
                || stmts_contain_yield(orelse)
                || stmts_contain_yield(finalbody)
                || handlers.iter().any(|h| stmts_contain_yield(&h.body)));
        if spans_yield {
            self.emit_stmts(body);
            self.emit_stmts(orelse);
            self.emit_stmts(finalbody);
            return;
        }
        let has_finally = !finalbody.is_empty();
        let catch_blk = self.fb.new_block();
        let end_blk = self.fb.new_block();
        self.fb.emit(InstructionV2::TryPush {
            catch_block: catch_blk,
            exc_ty: self.packet_ty,
        });
        if has_finally {
            self.finally_stack.push(finalbody);
        }
        self.emit_stmts(body);
        self.fb.emit(InstructionV2::TryPop);
        self.emit_stmts(orelse);
        if has_finally {
            self.emit_stmts(finalbody);
            self.finally_stack.pop();
        }
        self.fb.jump(end_blk);
        // Catch path
        self.fb.switch_to(catch_blk);
        let catch2_blk = if has_finally {
            let b = self.fb.new_block();
            self.fb.emit(InstructionV2::TryPush {
                catch_block: b,
                exc_ty: self.packet_ty,
            });
            Some(b)
        } else {
            None
        };
        let exc = self.temp_alloc();
        self.fb.emit(InstructionV2::CatchValue {
            exc_ty: self.packet_ty,
        });
        self.fb.emit(InstructionV2::ProjectField {
            ty: self.packet_ty,
            field_idx: 0,
        });
        self.t_store(exc);
        let after_handlers = self.fb.new_block();
        let rethrow_blk = self.fb.new_block();
        for h in handlers {
            let next_blk = self.fb.new_block();
            match &h.typ {
                None => {
                    // Bare except: matches everything.
                    self.emit_except_binding(h, exc);
                    self.emit_stmts(&h.body);
                    self.emit_except_cleanup(h);
                    self.fb.jump(after_handlers);
                    self.fb.switch_to(next_blk);
                }
                Some(typ) => {
                    let match_blk = self.fb.new_block();
                    let cls = self.emit_expr(typ);
                    let m = self.emit_helper_call("__utiny_isinstance", &[exc, cls]);
                    let b = self.emit_truthy_local(m);
                    self.temp_free(m);
                    self.temp_free(cls);
                    self.fb.emit(InstructionV2::LoadLocal(b));
                    self.fb.branch(match_blk, next_blk);
                    self.fb.switch_to(match_blk);
                    self.emit_except_binding(h, exc);
                    self.emit_stmts(&h.body);
                    self.emit_except_cleanup(h);
                    self.fb.jump(after_handlers);
                    self.fb.switch_to(next_blk);
                }
            }
        }
        self.fb.jump(rethrow_blk);
        self.fb.switch_to(after_handlers);
        if has_finally {
            self.fb.emit(InstructionV2::TryPop);
            self.emit_stmts(finalbody);
        }
        self.fb.jump(end_blk);
        // No handler matched: finally, then rethrow.
        self.fb.switch_to(rethrow_blk);
        if has_finally {
            self.emit_stmts(finalbody);
        }
        self.fb.emit(InstructionV2::RethrowAt { source: self.sp() });
        self.fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Null,
        });
        self.fb.ret(1);
        // Exception raised while handling: finally, then propagate.
        if let Some(b2) = catch2_blk {
            self.fb.switch_to(b2);
            self.emit_stmts(finalbody);
            self.fb.emit(InstructionV2::RethrowAt { source: self.sp() });
            self.fb.emit(InstructionV2::DynConst {
                lit: DynLiteral::Null,
            });
            self.fb.ret(1);
        }
        self.fb.switch_to(end_blk);
        self.temp_free(exc);
    }

    fn emit_except_binding(&mut self, h: &'a super::ast::ExceptHandler, exc: Temp) {
        if let Some((name, _)) = &h.name {
            self.emit_name_store(name, exc);
        }
    }

    /// Emits the StopIteration check for iteration protocol handlers: fast IR class-id
    /// comparison (covers the built-in StopIteration and keeps `__utiny_isinstance` off
    /// the loop-exhaustion path, which would otherwise recurse through its own iteration).
    fn emit_stop_iteration_check(&mut self, exc: Temp, matched_blk: usize, other_blk: usize) {
        let cls = self.emit_builtin_fetch("StopIteration");
        let slow_blk = self.fb.new_block();
        // Fast path: ObjClassId(exc) == CID_STOP_ITERATION (10) -> matched.
        self.t_load(exc);
        self.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ObjClassId,
            arity: 1,
            source: self.sp(),
        });
        self.fb.emit(InstructionV2::ConstInt {
            ty: self.types.i64_ty,
            bits: 10,
        });
        self.fb.emit(InstructionV2::CompareAt {
            ty: self.types.i64_ty,
            op: CompareOpV2::Eq,
            source: self.sp(),
        });
        self.fb.branch(matched_blk, slow_blk);
        self.fb.switch_to(slow_blk);
        let m = self.emit_helper_call("__utiny_isinstance", &[exc, cls]);
        let b = self.emit_truthy_local(m);
        self.temp_free(m);
        self.temp_free(cls);
        self.fb.emit(InstructionV2::LoadLocal(b));
        self.fb.branch(matched_blk, other_blk);
    }

    fn emit_except_cleanup(&mut self, h: &'a super::ast::ExceptHandler) {
        // CPython deletes the bound exception name at handler exit.
        if let Some((name, _)) = &h.name {
            let v = self.null_const();
            self.emit_name_store(name, v);
            self.temp_free(v);
        }
    }

    fn emit_assign_target(&mut self, target: &'a Expr, value: Temp) {
        match &target.kind {
            ExprKind::Name(n) => {
                self.emit_name_store(n, value);
            }
            ExprKind::Attribute {
                value: obj, attr, ..
            } => {
                let o = self.emit_expr(obj);
                let name = self.str_const(attr);
                let r = self.emit_fast_call("__ut_fast_setattr", &[o, name, value]);
                self.temp_free(r);
                self.temp_free(name);
                self.temp_free(o);
            }
            ExprKind::Subscript { value: obj, slice } => {
                let o = self.emit_expr(obj);
                let key = self.emit_subscript_key(slice);
                let r = self.emit_fast_call("__ut_fast_setitem", &[o, key, value]);
                self.temp_free(r);
                self.temp_free(key);
                self.temp_free(o);
            }
            ExprKind::Tuple(elts) | ExprKind::List(elts) => {
                let n_star = elts
                    .iter()
                    .filter(|e| matches!(e.kind, ExprKind::Starred(_)))
                    .count();
                let has_star = n_star > 0;
                let star_pos = elts
                    .iter()
                    .position(|e| matches!(e.kind, ExprKind::Starred(_)))
                    .unwrap_or(usize::MAX);
                let before = if has_star { star_pos } else { elts.len() };
                let after = if has_star {
                    elts.len() - star_pos - 1
                } else {
                    0
                };
                let b = self.int_const(before as i64);
                let hs = self.bool_const(has_star);
                let a = self.int_const(after as i64);
                let unpacked = self.emit_helper_call("__py_unpack", &[value, b, hs, a]);
                self.temp_free(b);
                self.temp_free(hs);
                self.temp_free(a);
                for (i, elt) in elts.iter().enumerate() {
                    let item = self.temp_alloc();
                    self.t_load(unpacked);
                    self.fb.emit(InstructionV2::DynConst {
                        lit: DynLiteral::BigInt(i.to_string()),
                    });
                    self.fb.emit(InstructionV2::DynBinaryAt {
                        op: DynBinaryOp::GetItem,
                        source: self.sp(),
                    });
                    self.t_store(item);
                    match &elt.kind {
                        ExprKind::Starred(inner) => self.emit_assign_target(inner, item),
                        _ => self.emit_assign_target(elt, item),
                    }
                    self.temp_free(item);
                }
                self.temp_free(unpacked);
            }
            ExprKind::Starred(inner) => {
                self.emit_assign_target(inner, value);
            }
            _ => {}
        }
    }
}

// --- intrinsic_binding_fn ---
/// Maps Python-level `__utiny_*` compiler intrinsic names (used by the virtual stdlib and the
/// `__py_rt` layer) to the low-level `__ut_*` IR intrinsic function names registered by
/// [`emit_all_intrinsics`]. Names absent from this table resolve as ordinary globals.
fn intrinsic_binding(name: &str) -> Option<&'static str> {
    Some(match name {
        "__utiny_write_stdout" => "__ut_stdout",
        "__utiny_write_stderr" => "__ut_stderr",
        "__utiny_type_tag" => "__ut_type_tag",
        "__utiny_raw_len" => "__ut_dyn_len",
        "__utiny_raw_tostr" => "__ut_dyn_str",
        "__utiny_raw_repr" => "__ut_dyn_repr",
        "__utiny_raw_truthy" => "__ut_dyn_truthy",
        "__utiny_obj_class_id" => "__ut_obj_cid",
        "__utiny_obj_attrs" => "__ut_obj_attrs",
        "__utiny_obj_hasattr" => "__ut_obj_hasattr",
        "__utiny_obj_getattr" => "__ut_obj_getattr",
        "__utiny_obj_setattr" => "__ut_obj_setattr",
        "__utiny_obj_set_raw" => "__ut_obj_setattr",
        "__utiny_obj_delattr" => "__ut_obj_delattr",
        "__utiny_call_dyn" => "__ut_call_dyn",
        "__utiny_raw_getitem" => "__ut_raw_getitem",
        "__utiny_raw_contains" => "__ut_raw_contains",
        "__utiny_raw_eq" => "__ut_raw_eq",
        "__utiny_raw_ne" => "__ut_raw_ne",
        "__utiny_raw_lt" => "__ut_raw_lt",
        "__utiny_raw_le" => "__ut_raw_le",
        "__utiny_raw_gt" => "__ut_raw_gt",
        "__utiny_raw_ge" => "__ut_raw_ge",
        "__utiny_raw_is" => "__ut_raw_is",
        "__utiny_raw_add" => "__ut_raw_add",
        "__utiny_raw_sub" => "__ut_raw_sub",
        "__utiny_raw_mul" => "__ut_raw_mul",
        "__utiny_raw_truediv" => "__ut_raw_truediv",
        "__utiny_raw_floordiv" => "__ut_raw_floordiv",
        "__utiny_raw_mod" => "__ut_raw_mod",
        "__utiny_raw_pow" => "__ut_raw_pow",
        "__utiny_raw_bitand" => "__ut_raw_bitand",
        "__utiny_raw_bitor" => "__ut_raw_bitor",
        "__utiny_raw_bitxor" => "__ut_raw_bitxor",
        "__utiny_raw_shl" => "__ut_raw_shl",
        "__utiny_raw_shr" => "__ut_raw_shr",
        "__utiny_raw_neg" => "__ut_raw_neg",
        "__utiny_raw_pos" => "__ut_raw_pos",
        "__utiny_raw_bitnot" => "__ut_raw_bitnot",
        "__utiny_list_push" => "__ut_list_push",
        "__utiny_list_pop" => "__ut_list_pop",
        "__utiny_list_extend" => "__ut_list_extend",
        "__utiny_list_insert" => "__ut_list_insert",
        "__utiny_list_remove" => "__ut_list_remove",
        "__utiny_list_reverse" => "__ut_list_reverse",
        "__utiny_list_to_tuple" => "__ut_list_to_tuple",
        "__utiny_dict_keys" => "__ut_dict_keys",
        "__utiny_dict_values" => "__ut_dict_values",
        "__utiny_dict_items" => "__ut_dict_items",
        "__utiny_dict_get" => "__ut_dict_get",
        "__utiny_dict_pop" => "__ut_dict_pop",
        "__utiny_dict_update" => "__ut_dict_update",
        "__utiny_set_add" => "__ut_set_add",
        "__utiny_set_discard" => "__ut_set_discard",
        "__utiny_set_union" => "__ut_set_union",
        "__utiny_set_inter" => "__ut_set_inter",
        "__utiny_set_diff" => "__ut_set_diff",
        "__utiny_raw_slice_get" => "__ut_slice_get",
        "__utiny_raw_slice_set" => "__ut_slice_set",
        "__utiny_raw_setitem" => "__ut_set_item",
        "__utiny_raw_delitem" => "__ut_del_item",
        "__utiny_make_empty_set" => "__ut_make_empty_set",
        "__utiny_make_plain_object" => "__ut_make_plain_object",
        "__utiny_make_property" => "__ut_make_property",
        "__utiny_make_staticmethod" => "__ut_make_staticmethod",
        "__utiny_make_classmethod" => "__ut_make_classmethod",
        "__utiny_make_super" => "__ut_make_super",
        "__utiny_make_bound_method" => "__ut_make_bound_method",
        "__utiny_make_seq_iter" => "__ut_make_seq_iter",
        "__utiny_make_generator" => "__ut_make_generator",
        "__utiny_make_slice" => "__ut_make_slice",
        "__utiny_make_class_obj" => "__ut_make_class_obj",
        "__utiny_new_ellipsis" => "__ut_new_ellipsis",
        "__utiny_new_not_impl" => "__ut_new_not_impl",
        "__utiny_sentinel" => "__ut_make_plain_object",
        "__utiny_math_sqrt" => "__ut_math_sqrt",
        "__utiny_math_floor" => "__ut_math_floor",
        "__utiny_math_ceil" => "__ut_math_ceil",
        "__utiny_math_trunc" => "__ut_math_trunc",
        "__utiny_math_round" => "__ut_math_round",
        "__utiny_math_fabs" => "__ut_math_fabs",
        "__utiny_math_sin" => "__ut_math_sin",
        "__utiny_math_cos" => "__ut_math_cos",
        "__utiny_math_tan" => "__ut_math_tan",
        "__utiny_math_log" => "__ut_math_log",
        "__utiny_math_exp" => "__ut_math_exp",
        "__utiny_math_pow" => "__ut_math_pow",
        "__utiny_math_fmod" => "__ut_math_fmod",
        "__utiny_math_atan2" => "__ut_math_atan2",
        "__utiny_format_f64_prec" => "__ut_format_f64_prec",
        "__utiny_ord" => "__ut_ord",
        "__utiny_chr" => "__ut_chr",
        "__utiny_parse_f64" => "__ut_parse_f64",
        "__utiny_int_to_float" => "__ut_float_from_num",
        "__utiny_float_to_int" => "__ut_int_from_float",
        "__utiny_complex_make" => "__ut_complex_make",
        "__utiny_complex_real" => "__ut_complex_real",
        "__utiny_complex_imag" => "__ut_complex_imag",
        "__utiny_bytes_to_str" => "__ut_bytes_to_str",
        "__utiny_str_to_byte_list" => "__ut_str_to_byte_list",
        "__utiny_byte_table" => "__ut_byte_table",
        "__utiny_raise_packet" => "__ut_raise_packet",
        _ => return None,
    })
}

fn binop_helper(op: BinOp) -> &'static str {
    match op {
        BinOp::Add => "__utiny_add",
        BinOp::Sub => "__utiny_sub",
        BinOp::Mult => "__utiny_mul",
        BinOp::MatMult => "__utiny_matmul",
        BinOp::Div => "__utiny_truediv",
        BinOp::FloorDiv => "__utiny_floordiv",
        BinOp::Mod => "__utiny_mod",
        BinOp::Pow => "__utiny_pow",
        BinOp::LShift => "__utiny_shl",
        BinOp::RShift => "__utiny_shr",
        BinOp::BitOr => "__utiny_bitor",
        BinOp::BitXor => "__utiny_bitxor",
        BinOp::BitAnd => "__utiny_bitand",
    }
}

fn aug_helper(op: BinOp) -> &'static str {
    if op == BinOp::Add {
        "__utiny_iadd"
    } else {
        binop_helper(op)
    }
}

fn fast_cmp_helper(op: CmpOp) -> &'static str {
    match op {
        CmpOp::Eq => "__ut_fast_eq",
        CmpOp::NotEq => "__ut_fast_ne",
        CmpOp::Lt => "__ut_fast_lt",
        CmpOp::LtE => "__ut_fast_le",
        CmpOp::Gt => "__ut_fast_gt",
        CmpOp::GtE => "__ut_fast_ge",
        _ => "__ut_fast_eq",
    }
}

// ============================================================================
// Function site emission
// ============================================================================

// The context bundles every per-site emission input; a params struct would
// only rename the same nine values.
#[allow(clippy::too_many_arguments)]
fn make_ctx<'a>(
    prog: &'a ProgView,
    name: impl Into<String>,
    module_file: &str,
    module_idx: usize,
    site_key: i64,
    env_ptr_ty: TypeId,
    cell_index: BTreeMap<String, usize>,
    globals: BTreeSet<String>,
    env_n_cells: usize,
) -> FnCtx<'a> {
    let fb = FnBuilder::new(
        name,
        vec![env_ptr_ty, prog.types.dyn_ty, prog.types.dyn_ty],
        vec![prog.types.dyn_ty],
        prog.types.dyn_ty,
    );
    FnCtx {
        prog,
        fb,
        types: prog.types,
        ptr_ptr_dyn: prog.ptr_ptr_dyn,
        packet_ty: prog.packet_ty,
        env_local: 0,
        env_ptr_ty,
        env_n_cells,
        cell_index,
        globals,
        class_mode: None,
        enclosing_class: None,
        self_name: None,
        module_idx,
        site_key,
        loop_stack: Vec::new(),
        finally_stack: Vec::new(),
        gstate: None,
        cur_file: module_file.to_owned(),
        cur_span: 0..0,
    }
}

// --- lower_program_fn ---
// ============================================================================
// Lowering entry point
// ============================================================================

pub fn lower_program(
    builtins_ast: &PyModule,
    stdlib: &[LowerModule<'_>],
    user: &[LowerModule<'_>],
    entry: &str,
    target: &str,
    snapshot_id: &str,
) -> ProgramIrV2 {
    // 1. Assemble the full module list: builtins, stdlib (init order), user (topo, entry last).
    let mut modules: Vec<LowerModule<'_>> = Vec::new();
    modules.push(LowerModule {
        id: BUILTINS_MODULE.to_owned(),
        file: "<builtins>".to_owned(),
        is_pkg: false,
        ast: builtins_ast,
    });
    modules.extend(stdlib.iter().map(|m| LowerModule {
        id: m.id.clone(),
        file: m.file.clone(),
        is_pkg: m.is_pkg,
        ast: m.ast,
    }));
    modules.extend(user.iter().map(|m| LowerModule {
        id: m.id.clone(),
        file: m.file.clone(),
        is_pkg: m.is_pkg,
        ast: m.ast,
    }));

    let mut table = TypeTable::new_v2();
    let types = PyIrTypes::new(&mut table);
    let packet_ty = types.exc_packet_ty;
    let mut functions: Vec<FunctionIrV2> = Vec::new();
    // Reserve slot 0 for `main`.
    functions.push(FunctionIrV2 {
        name: "main".to_owned(),
        params: Vec::new(),
        results: Vec::new(),
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: Vec::new(),
            terminator: TerminatorV2::Return { count: 0 },
        }],
    });
    let intrinsics = emit_all_intrinsics(&types, &mut functions);

    // 2. Discover function & class sites across all modules (deterministic order).
    let mut sites: Vec<FnSite<'_>> = Vec::new();
    let mut class_sites: BTreeMap<(usize, usize), ClassSite> = BTreeMap::new();
    let mut next_cid = CID_FIRST_USER_CLASS;
    for (midx, m) in modules.iter().enumerate() {
        let prefix = format!("{}:", m.id);
        discover_sites_in_stmts(&m.ast.body, midx, None, &prefix, None, &mut sites);
        let mut class_counter = 0usize;
        discover_class_sites(
            &m.ast.body,
            midx,
            &mut class_counter,
            &mut next_cid,
            &mut class_sites,
        );
    }

    // 2b. Make all IR function names unique (e.g. a property getter and its setter
    // share the Python method name within one class scope).
    {
        let mut seen: BTreeMap<String, usize> = BTreeMap::new();
        for site in &mut sites {
            let count = seen.entry(site.ir_name.clone()).or_insert(0);
            if *count > 0 {
                site.ir_name = format!("{}#{}", site.ir_name, *count);
            }
            *count += 1;
        }
    }

    // 3. Scope analysis: per-site locals + free variables with child-to-parent propagation.
    let mut facts_per_site = Vec::with_capacity(sites.len());
    for site in &sites {
        facts_per_site.push(analyze_site_facts(site));
    }
    // Propagate free variables upward: a name free in a child and bound in the parent
    // is captured by the child; a name free in a child but NOT bound in the parent
    // becomes free in the parent as well (so it can be captured further up).
    let mut free_sets: Vec<BTreeSet<String>> = vec![BTreeSet::new(); sites.len()];
    for idx in (0..sites.len()).rev() {
        let (locals, globals, own_free) = &facts_per_site[idx];
        let mut free: BTreeSet<String> = own_free.clone();
        for cidx in 0..sites.len() {
            if sites[cidx].parent == Some(idx) {
                for name in &free_sets[cidx] {
                    if !locals.contains(name) && !globals.contains(name) {
                        free.insert(name.clone());
                    }
                }
            }
        }
        free_sets[idx] = free;
    }
    // Resolve captures against ancestor cells and build final scopes (parents first).
    let mut final_captured: Vec<Vec<String>> = vec![Vec::new(); sites.len()];
    for idx in 0..sites.len() {
        let scope = finalize_site_scope(&sites, idx, &facts_per_site, &free_sets, &final_captured);
        final_captured[idx] = scope.captured.clone();
        sites[idx].scope = scope;
    }

    // 4. Emit user-class allocators (deterministic cid order).
    let mut ordered_class_sites: Vec<(&(usize, usize), &ClassSite)> = class_sites.iter().collect();
    ordered_class_sites.sort_by_key(|(_, cs)| cs.cid);
    let mut alloc_indices: BTreeMap<u32, usize> = BTreeMap::new();
    for (_, cs) in ordered_class_sites {
        let idx = emit_class_allocator(&types, &mut functions, cs.cid);
        alloc_indices.insert(cs.cid, idx);
    }
    for cs in class_sites.values_mut() {
        cs.alloc_index = alloc_indices[&cs.cid];
    }

    // 5. Assign IR function indices to sites (factories), generator steps, and module inits.
    let mut next_fn = functions.len();
    for site in sites.iter_mut() {
        site.fn_index = next_fn;
        next_fn += 1;
        if site.is_generator {
            site.step_index = next_fn;
            next_fn += 1;
        }
    }
    let modinit_base = next_fn;

    // Pre-size the function vector so per-site indexed stores land in place.
    let placeholder_fn = FunctionIrV2 {
        name: "__py_pending".to_owned(),
        params: Vec::new(),
        results: Vec::new(),
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: Vec::new(),
            terminator: TerminatorV2::Return { count: 0 },
        }],
    };
    functions.resize(modinit_base + modules.len(), placeholder_fn);

    // 6. Build the shared read-only program view (interning env struct types).
    let ptr_ptr_dyn = table.intern(TypeKind::Pointer {
        target: types.ptr_dyn_ty,
        qualifiers: Default::default(),
        allow_arithmetic: false,
    });
    let mut def_site = BTreeMap::new();
    let mut anon_site = BTreeMap::new();
    let mut site_env = Vec::with_capacity(sites.len());
    let mut site_env_ptr_ty = Vec::with_capacity(sites.len());
    let mut site_captured = Vec::with_capacity(sites.len());
    let mut site_param_flags = Vec::with_capacity(sites.len());
    let mut site_cells = Vec::with_capacity(sites.len());
    let mut site_params = Vec::with_capacity(sites.len());
    for (idx, site) in sites.iter().enumerate() {
        let parent_key = site.parent.map(|p| p as i64).unwrap_or(-1);
        match &site.body {
            FnBody::Def(fd) => {
                def_site.insert(
                    (
                        parent_key,
                        site.module_idx,
                        fd.name.clone(),
                        fd.name_span.start,
                    ),
                    idx,
                );
            }
            FnBody::Lambda(..) => {
                anon_site.insert((parent_key, site.module_idx, site.span.start, 0_u8), idx);
            }
            FnBody::GenExp(..) => {
                anon_site.insert((parent_key, site.module_idx, site.span.start, 1_u8), idx);
            }
        }
        site_env.push((
            site.fn_index,
            site.step_index,
            site.scope.n_cells,
            site.is_generator,
        ));
        site_env_ptr_ty.push(PyIrTypes::env_ptr_ty(&mut table, site.scope.n_cells));
        site_captured.push(site.scope.captured.clone());
        site_param_flags.push((
            site.scope.params.has_defaults,
            site.scope.params.has_kw_defaults,
        ));
        site_cells.push(site.scope.cell_index.clone());
        site_params.push(site.scope.params.clone());
    }
    let class_alloc: BTreeMap<(usize, usize), (u32, usize)> = class_sites
        .iter()
        .map(|(k, cs)| (*k, (cs.cid, cs.alloc_index)))
        .collect();
    let module_ids: Vec<String> = modules.iter().map(|m| m.id.clone()).collect();
    let module_is_pkg: Vec<bool> = modules.iter().map(|m| m.is_pkg).collect();
    let env3_ptr_ty = PyIrTypes::env_ptr_ty(&mut table, 3);
    let prog = ProgView {
        types,
        ptr_ptr_dyn,
        packet_ty,
        env3_ptr_ty,
        intrinsics,
        def_site,
        anon_site,
        site_env,
        site_env_ptr_ty,
        site_captured,
        site_param_flags,
        site_cells,
        site_params,
        class_alloc,
        module_ids,
        module_is_pkg,
    };

    // 7. Emit all function bodies.
    for (idx, site) in sites.iter().enumerate() {
        emit_site(&prog, &mut functions, &modules, idx, site);
    }

    // 8. Emit module init functions.
    let mut modinit_indices: BTreeMap<String, usize> = BTreeMap::new();
    for (i, m) in modules.iter().enumerate() {
        let fn_idx = modinit_base + i;
        let ir_name = modinit_name(&m.id);
        emit_modinit(&prog, &mut functions, &modules, i, fn_idx, &ir_name);
        modinit_indices.insert(m.id.clone(), fn_idx);
    }

    // 9. Emit the `main` bootstrap.
    let entry_idx = modules
        .iter()
        .position(|m| m.id == entry)
        .unwrap_or(modules.len() - 1);
    let main_fn = emit_main(&prog, &modules, &modinit_indices, entry_idx);
    functions[0] = main_fn;

    // 10. Drop runtime functions unreachable from `main` (TEST-PY3-DCE): the
    // embedded `py_core_rt.py` + intrinsic family is far larger than any single
    // program needs, and every call edge is a `CallDirect`/`MakeClosure`
    // function index, so a plain closure renumber is exact.
    let type_table_digest = table.digest();
    let aggregate_layout_digest = table.aggregate_layout_digest();
    let mut program = ProgramIrV2 {
        target: target.to_owned(),
        snapshot_id: snapshot_id.to_owned(),
        data_model_version: utiny_base::numerics::DATA_MODEL_VERSION.to_owned(),
        type_rules_version: utiny_base::numerics::TYPE_RULES_VERSION.to_owned(),
        numeric_semantics_version: utiny_base::numerics::NUMERIC_SEMANTICS_VERSION.to_owned(),
        type_table_digest,
        aggregate_layout_digest,
        type_table: table,
        functions,
        itables: Vec::new(),
        extern_imports: Vec::new(),
        exports: Default::default(),
    };
    prune_unreachable_functions(&mut program);
    program
}

fn modinit_name(module_id: &str) -> String {
    format!("__py_mod_{}", module_id.replace(['.', '-'], "_"))
}

// --- prune_unreachable_fn ---
// Post-lowering reachability pruning (`TEST-PY3-DCE`).
//
// A `py3/0.1` program embeds the whole `py_core_rt.py` runtime and the full
// intrinsic family even when a minimal program only calls a handful of them.
// Everything in the IR is only ever invoked through `CallDirect { function }`
// or `MakeClosure { function }`, so a plain closure over those edges from the
// `main` slot (index 0) is exact. Unreachable functions are dropped and the
// remaining function indices are renumbered, shrinking verify/serialization
// cost without touching runtime semantics.

fn referenced_functions(functions: &[FunctionIrV2], idx: usize) -> Vec<usize> {
    let mut targets = Vec::new();
    for block in &functions[idx].blocks {
        for inst in &block.instructions {
            match inst {
                InstructionV2::CallDirect { function } => targets.push(*function),
                InstructionV2::MakeClosure { function, .. } => targets.push(*function),
                InstructionV2::ConstFunc { function, .. } => targets.push(*function),
                _ => {}
            }
        }
    }
    targets
}

/// Drop functions unreachable from `main` (slot 0) and renumber the surviving
/// function indices in place. Order of the survivors is preserved, so the
/// module init / user function layout stays deterministic.
fn prune_unreachable_functions(program: &mut ProgramIrV2) {
    let total = program.functions.len();
    let mut reachable = vec![false; total];
    let mut worklist = vec![0usize];
    reachable[0] = true;
    while let Some(idx) = worklist.pop() {
        for target in referenced_functions(&program.functions, idx) {
            if !reachable[target] {
                reachable[target] = true;
                worklist.push(target);
            }
        }
    }
    if reachable.iter().all(|kept| *kept) {
        return;
    }
    let mut remap = vec![usize::MAX; total];
    let mut kept = Vec::new();
    for (idx, function) in program.functions.drain(..).enumerate() {
        if reachable[idx] {
            remap[idx] = kept.len();
            kept.push(function);
        }
    }
    for function in &mut kept {
        for block in &mut function.blocks {
            for inst in &mut block.instructions {
                match inst {
                    InstructionV2::CallDirect { function: target } => {
                        *target = remap[*target];
                    }
                    InstructionV2::MakeClosure {
                        function: target, ..
                    } => {
                        *target = remap[*target];
                    }
                    InstructionV2::ConstFunc {
                        function: target, ..
                    } => {
                        *target = remap[*target];
                    }
                    _ => {}
                }
            }
        }
    }
    program.functions = kept;
}
