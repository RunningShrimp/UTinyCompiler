use super::*;

use utiny_frontends_common::DepthGuard;

impl Expr {
    pub(super) fn is_poisoned(&self) -> bool {
        matches!(self.kind, ExprKind::Error { .. })
            || self.ty.as_ref().is_some_and(GoType::is_poisoned)
    }

    pub(super) fn poison_info(&self) -> (Option<String>, bool) {
        match &self.kind {
            ExprKind::Error {
                root_fp,
                cascade_recorded,
            } => (root_fp.clone(), *cascade_recorded),
            _ => (None, false),
        }
    }

    pub(super) fn error_expr(
        span: Range<usize>,
        root_fp: Option<String>,
        cascade_recorded: bool,
    ) -> Self {
        Self {
            span,
            ty: Some(GoType::Error),
            multi: Vec::new(),
            kind: ExprKind::Error {
                root_fp,
                cascade_recorded,
            },
        }
    }

    pub(super) fn concrete_ty(&self) -> GoType {
        match &self.ty {
            Some(t) => t.clone(),
            None => match &self.kind {
                ExprKind::Const(c) => c.default_go_type(),
                _ => GoType::Unit,
            },
        }
    }

    pub(super) fn can_branch(&self) -> bool {
        match &self.kind {
            ExprKind::Binary {
                op: BinOp::And | BinOp::Or,
                ..
            } => true,
            ExprKind::Binary { left, right, .. }
            | ExprKind::Index {
                base: left,
                index: right,
                ..
            }
            | ExprKind::SliceIndex {
                base: left,
                index: right,
                ..
            }
            | ExprKind::StringIndex {
                base: left,
                index: right,
            }
            | ExprKind::BuiltinCopy {
                dst: left,
                src: right,
                ..
            } => left.can_branch() || right.can_branch(),
            ExprKind::Unary { operand, .. }
            | ExprKind::Convert { inner: operand, .. }
            | ExprKind::BuiltinReal(operand)
            | ExprKind::BuiltinImag(operand)
            | ExprKind::BuiltinLen(operand)
            | ExprKind::BuiltinCap(operand) => operand.can_branch(),
            ExprKind::BuiltinMinMax { .. } => true,
            ExprKind::AddrOf(operand)
            | ExprKind::Deref(operand)
            | ExprKind::PtrField {
                base_ptr: operand, ..
            }
            | ExprKind::Field { base: operand, .. } => operand.can_branch(),
            ExprKind::SliceSub {
                base,
                low,
                high,
                max,
                ..
            } => {
                base.can_branch()
                    || low.as_ref().is_some_and(|e| e.can_branch())
                    || high.as_ref().is_some_and(|e| e.can_branch())
                    || max.as_ref().is_some_and(|e| e.can_branch())
            }
            ExprKind::StringSub { base, low, high } => {
                base.can_branch()
                    || low.as_ref().is_some_and(|e| e.can_branch())
                    || high.as_ref().is_some_and(|e| e.can_branch())
            }
            ExprKind::BuiltinMakeSlice { len, cap, .. } => {
                len.can_branch() || cap.as_ref().is_some_and(|e| e.can_branch())
            }
            ExprKind::BuiltinAppend { slice, elems, .. } => {
                slice.can_branch() || elems.iter().any(Expr::can_branch)
            }
            ExprKind::BuiltinComplex(a, b) => a.can_branch() || b.can_branch(),
            ExprKind::ArrayLit { elems, .. } | ExprKind::SliceLit { elems, .. } => {
                elems.iter().any(Expr::can_branch)
            }
            ExprKind::StructLit { fields, .. } => fields.iter().flatten().any(Expr::can_branch),
            ExprKind::MapLit { entries, .. } => entries
                .iter()
                .any(|(k, v)| k.can_branch() || v.can_branch()),
            ExprKind::MapIndex { base, key, .. } => base.can_branch() || key.can_branch(),
            ExprKind::TypeAssert { base, .. } | ExprKind::ChanRecv { chan: base, .. } => {
                base.can_branch()
            }
            ExprKind::ChanMake { cap, .. } => cap.as_ref().is_some_and(|e| e.can_branch()),
            ExprKind::Call { args, .. }
            | ExprKind::CallDirectTyped { args, .. }
            | ExprKind::StdlibIntrinsic { args, .. } => args.iter().any(Expr::can_branch),
            ExprKind::CallIndirect { callee, args, .. } => {
                callee.can_branch() || args.iter().any(Expr::can_branch)
            }
            ExprKind::CallMethod { receiver, args, .. }
            | ExprKind::CallInterface { receiver, args, .. } => {
                receiver.can_branch() || args.iter().any(Expr::can_branch)
            }
            _ => false,
        }
    }
}

pub(super) struct FnLowerer<'a, 'proj, 'facts, 'bag> {
    pub(super) cursor: Cursor<'a>,
    pub(super) definitions: &'proj BTreeMap<String, FunctionDecl<'a>>,
    pub(super) indices: &'proj BTreeMap<String, usize>,
    pub(super) pkg_consts: &'proj BTreeMap<String, ConstDef>,
    pub(super) templates: &'proj GenericTemplates<'a>,
    pub(super) env: &'proj mut GoTypeEnv,
    pub(super) results: &'proj [GoType],
    pub(super) function: &'a str,
    pub(super) facts: Option<&'facts mut AnalysisFacts>,
    pub(super) emit_ir: bool,
    pub(super) escaped: BTreeSet<String>,
    pub(super) captured_in_closure: BTreeSet<String>,
    pub(super) scopes: Vec<BTreeMap<String, Local>>,
    pub(super) local_consts: Vec<BTreeMap<String, ConstDef>>,
    pub(super) loops: Vec<LoopCtx>,
    pub(super) blocks: Vec<BlockIrV2>,
    pub(super) current_block: Option<usize>,
    pub(super) next_slot: usize,
    pub(super) next_select_site: u32,
    pub(super) iota: Option<i64>,
    pub(super) named_results: Vec<String>,
    pub(super) bag: Option<&'bag mut DiagnosticBag>,
    pub(super) recovery_steps: usize,
    pub(super) expr_depth: DepthGuard,
    pub(super) block_depth: DepthGuard,
    pub(super) has_defer: bool,
    pub(super) recover_block: Option<usize>,
    pub(super) in_yield_range: bool,
    pub(super) pending_label: Option<String>,
}

impl<'a> FnLowerer<'a, '_, '_, '_> {
    pub(super) fn in_recovery_mode(&self) -> bool {
        self.bag.is_some()
    }

    pub(super) fn push_diag(&mut self, mut diag: Box<Diagnostic>) -> String {
        let fp = diag
            .fingerprint
            .clone()
            .unwrap_or_else(|| diag.compute_fingerprint().0);
        diag.fingerprint = Some(fp.clone());
        if let Some(bag) = self.bag.as_deref_mut() {
            bag.push_boxed(diag);
        }
        self.emit_ir = false;
        fp
    }

    pub(super) fn push_warning(&mut self, mut diag: Box<Diagnostic>) {
        let fp = diag
            .fingerprint
            .clone()
            .unwrap_or_else(|| diag.compute_fingerprint().0);
        diag.fingerprint = Some(fp);
        if let Some(bag) = self.bag.as_deref_mut() {
            bag.push_boxed(diag);
        }
    }

    pub(super) fn mark_local_read(&mut self, name: &str) {
        if let Some(loc) = self.scopes.iter_mut().rev().find_map(|s| s.get_mut(name)) {
            loc.read_count += 1;
        }
    }

    pub(super) fn mark_slot_read(&mut self, slot: usize) {
        for sc in self.scopes.iter_mut().rev() {
            for loc in sc.values_mut() {
                if loc.slot == slot {
                    loc.read_count += 1;
                    return;
                }
            }
        }
    }

    pub(super) fn set_slot_nil(&mut self, slot: usize, is_nil: bool, span: Option<Range<usize>>) {
        for sc in self.scopes.iter_mut().rev() {
            for loc in sc.values_mut() {
                if loc.slot == slot {
                    loc.definitely_nil = is_nil;
                    loc.nil_assign_span = span;
                    return;
                }
            }
        }
    }

    pub(super) fn set_slot_closed(
        &mut self,
        slot: usize,
        closed: bool,
        span: Option<Range<usize>>,
    ) {
        for sc in self.scopes.iter_mut().rev() {
            for loc in sc.values_mut() {
                if loc.slot == slot {
                    loc.definitely_closed = closed;
                    loc.close_span = span;
                    return;
                }
            }
        }
    }

    pub(super) fn snapshot_nil_closed(&self) -> Vec<BTreeMap<String, (bool, bool)>> {
        self.scopes
            .iter()
            .map(|sc| {
                sc.iter()
                    .map(|(k, v)| (k.clone(), (v.definitely_nil, v.definitely_closed)))
                    .collect()
            })
            .collect()
    }

    pub(super) fn restore_nil_closed(&mut self, snap: &[BTreeMap<String, (bool, bool)>]) {
        for (sc, saved) in self.scopes.iter_mut().zip(snap.iter()) {
            for (k, (dnil, dclosed)) in saved {
                if let Some(loc) = sc.get_mut(k) {
                    loc.definitely_nil = *dnil;
                    loc.definitely_closed = *dclosed;
                }
            }
        }
    }

    pub(super) fn merge_nil_closed(
        &mut self,
        then_snap: &[BTreeMap<String, (bool, bool)>],
        else_snap: &[BTreeMap<String, (bool, bool)>],
        then_term: bool,
        else_term: bool,
    ) {
        for (idx, sc) in self.scopes.iter_mut().enumerate() {
            let (Some(ts), Some(es)) = (then_snap.get(idx), else_snap.get(idx)) else {
                continue;
            };
            for (k, loc) in sc.iter_mut() {
                let (tn, tc) = ts
                    .get(k)
                    .copied()
                    .unwrap_or((loc.definitely_nil, loc.definitely_closed));
                let (en, ec) = es
                    .get(k)
                    .copied()
                    .unwrap_or((loc.definitely_nil, loc.definitely_closed));
                (loc.definitely_nil, loc.definitely_closed) = match (then_term, else_term) {
                    (true, true) => (false, false),
                    (true, false) => (en, ec),
                    (false, true) => (tn, tc),
                    (false, false) => (tn && en, tc && ec),
                };
            }
        }
    }
}
