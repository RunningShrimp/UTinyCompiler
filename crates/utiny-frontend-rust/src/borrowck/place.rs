use super::*;

/// A place identifies a local variable plus an optional field projection path.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Place {
    pub root: usize,
    pub path: Vec<String>,
}

impl Place {
    pub(super) fn root_only(root: usize) -> Self {
        Self {
            root,
            path: Vec::new(),
        }
    }

    pub(super) fn overlaps(&self, other: &Place) -> bool {
        if self.root != other.root {
            return false;
        }
        let min = self.path.len().min(other.path.len());
        self.path[..min] == other.path[..min]
    }

    pub(super) fn display(&self, locals: &[LocalDecl]) -> String {
        let mut s = locals
            .get(self.root)
            .map(|l| l.name.clone())
            .unwrap_or_else(|| format!("_{}", self.root));
        for p in &self.path {
            s.push('.');
            s.push_str(p);
        }
        s
    }
}

#[derive(Debug, Clone)]
pub(super) struct LocalDecl {
    pub(super) name: String,
    pub(super) ty: Ty,
    pub(super) mutable: bool,
    pub(super) decl_span: SourceSpan,
}

#[derive(Debug, Clone)]
pub(super) struct Loan {
    pub(super) place: Place,
    pub(super) mutable: bool,
    pub(super) borrow_span: SourceSpan,
    /// Last use position (traversal index) of the reference holding this loan.
    pub(super) last_use: usize,
    pub(super) last_use_span: SourceSpan,
}

#[derive(Debug, Clone)]
pub(super) struct MovedPart {
    pub(super) path: Vec<String>,
    pub(super) move_span: SourceSpan,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum RefOrigin {
    Local(usize),
    Param(usize),
    Static,
    Unknown,
}

#[derive(Debug, Clone, Default)]
pub(super) struct FlowState {
    /// Moved-out places per local (empty path = whole variable).
    pub(super) moved: BTreeMap<usize, Vec<MovedPart>>,
    /// Active loans per holder local (the reference variable).
    pub(super) loans: BTreeMap<usize, Vec<Loan>>,
    /// Reference origin per local.
    pub(super) origins: BTreeMap<usize, RefOrigin>,
}

impl FlowState {
    pub(super) fn merge_branches(a: &FlowState, b: &FlowState) -> FlowState {
        // Union of moves (a value is moved if moved on any reaching path).
        let mut out = a.clone();
        for (k, v) in &b.moved {
            let entry = out.moved.entry(*k).or_default();
            for m in v {
                if !entry.iter().any(|x| x.path == m.path) {
                    entry.push(m.clone());
                }
            }
        }
        out
    }
}

/// Per-function borrow checker.
pub struct BorrowCk<'a> {
    pub(super) prog: &'a CheckedCrate,
    bag: &'a mut DiagnosticBag,
    pub(super) fdef: &'a FnDef,
    pub(super) locals: Vec<LocalDecl>,
    pub(super) scopes: Vec<BTreeMap<String, usize>>,
    pub(super) state: FlowState,
    /// Precomputed last read position per local.
    pub(super) last_read: BTreeMap<usize, usize>,
    pos: usize,
    emitted: BTreeSet<(String, String, usize, usize)>,
    pub(super) ret_ty: Ty,
    pub(super) loop_reenter: bool,
}

impl<'a> BorrowCk<'a> {
    pub fn new(prog: &'a CheckedCrate, bag: &'a mut DiagnosticBag, fn_id: usize) -> Self {
        let fdef = &prog.fns[fn_id];
        Self {
            prog,
            bag,
            fdef,
            locals: Vec::new(),
            scopes: vec![BTreeMap::new()],
            state: FlowState::default(),
            last_read: BTreeMap::new(),
            pos: 0,
            emitted: BTreeSet::new(),
            ret_ty: fdef.ret_ty.clone(),
            loop_reenter: false,
        }
    }

    pub fn analyze(&mut self) {
        let Some(body) = self.fdef.body.clone() else {
            return;
        };
        // Declare params.
        for (i, name) in self.fdef.param_names.iter().enumerate() {
            let ty = self.fdef.param_tys[i].clone();
            self.declare(
                name,
                ty,
                self.fdef.param_muts[i],
                self.fdef.param_spans[i].clone(),
            );
        }
        // Pass 1: compute last reads.
        self.pos = 0;
        self.scan_reads_block(&body, 2);
        // Pass 2: the real analysis.
        self.pos = 0;
        self.scopes = vec![BTreeMap::new()];
        self.locals.clear();
        for (i, name) in self.fdef.param_names.iter().enumerate() {
            let ty = self.fdef.param_tys[i].clone();
            self.declare(
                name,
                ty,
                self.fdef.param_muts[i],
                self.fdef.param_spans[i].clone(),
            );
        }
        self.state = FlowState::default();
        // Top-level body walk with the return-reference check INSIDE the live scope.
        self.push_scope();
        for stmt in &body.stmts {
            self.check_stmt(stmt);
        }
        if let Some(tail) = &body.tail {
            self.check_expr(tail, Usage::Value);
            // Tail expression return-value lifetime check.
            self.check_returned_ref(tail, &tail.span);
        }
        self.pop_scope();
    }

    // ------------------------------------------------------------------
    // Scopes & locals
    // ------------------------------------------------------------------

    pub(super) fn declare(&mut self, name: &str, ty: Ty, mutable: bool, span: SourceSpan) -> usize {
        let id = self.locals.len();
        self.locals.push(LocalDecl {
            name: name.to_owned(),
            ty,
            mutable,
            decl_span: span,
        });
        if let Some(top) = self.scopes.last_mut() {
            top.insert(name.to_owned(), id);
        }
        id
    }

    pub(super) fn lookup(&self, name: &str) -> Option<usize> {
        for s in self.scopes.iter().rev() {
            if let Some(&id) = s.get(name) {
                return Some(id);
            }
        }
        None
    }

    pub(super) fn push_scope(&mut self) {
        self.scopes.push(BTreeMap::new());
    }

    pub(super) fn pop_scope(&mut self) {
        self.scopes.pop();
    }

    pub(super) fn ty_of(&self, expr: &Expr) -> Ty {
        self.prog
            .expr_types
            .get(&span_key_pub(&expr.span))
            .cloned()
            .unwrap_or(Ty::Infer)
    }

    pub(super) fn emit(&mut self, d: Box<Diagnostic>) {
        let key = match &d.primary {
            Some(p) => (d.code.clone(), p.file.clone(), p.start, p.end),
            None => (d.code.clone(), String::new(), 0, 0),
        };
        if self.emitted.insert(key) {
            self.bag.push_boxed(d);
        }
    }

    // ------------------------------------------------------------------
    // Pass 1: last-read computation (loop bodies scanned twice)
    // ------------------------------------------------------------------

    pub(super) fn tick(&mut self) -> usize {
        self.pos += 1;
        self.pos
    }

    pub(super) fn scan_reads_block(&mut self, block: &Block, loop_floor: usize) {
        for stmt in &block.stmts {
            self.scan_reads_stmt(stmt, loop_floor);
        }
        if let Some(t) = &block.tail {
            self.scan_reads_expr(t, loop_floor);
        }
    }

    fn scan_reads_stmt(&mut self, stmt: &Stmt, loop_floor: usize) {
        match &stmt.kind {
            StmtKind::Let {
                pat,
                init,
                else_block,
                ..
            } => {
                if let Some(e) = init {
                    self.scan_reads_expr(e, loop_floor);
                }
                if let Some(b) = else_block {
                    self.scan_reads_block(b, loop_floor);
                }
                self.declare_pattern_locals(pat);
            }
            StmtKind::Item(_) => {}
            StmtKind::Expr { expr, .. } => self.scan_reads_expr(expr, loop_floor),
        }
    }
}
