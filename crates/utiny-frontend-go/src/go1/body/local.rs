use super::*;

#[derive(Clone)]
pub(super) struct Local {
    pub(super) slot: usize,
    pub(super) ty: GoType,
    pub(super) is_heap_cell: bool,
    pub(super) is_param: bool,
    pub(super) is_named_result: bool,
    pub(super) declaration: Range<usize>,
    pub(super) poison_root: Option<String>,
    pub(super) read_count: usize,
    pub(super) definitely_nil: bool,
    pub(super) nil_assign_span: Option<Range<usize>>,
    pub(super) definitely_closed: bool,
    pub(super) close_span: Option<Range<usize>>,
}

impl Local {
    pub(super) fn param(
        slot: usize,
        ty: GoType,
        is_heap_cell: bool,
        declaration: Range<usize>,
    ) -> Self {
        Self {
            slot,
            ty,
            is_heap_cell,
            is_param: true,
            is_named_result: false,
            declaration,
            poison_root: None,
            read_count: 0,
            definitely_nil: false,
            nil_assign_span: None,
            definitely_closed: false,
            close_span: None,
        }
    }

    pub(super) fn named_result(slot: usize, ty: GoType, declaration: Range<usize>) -> Self {
        Self {
            slot,
            ty,
            is_heap_cell: false,
            is_param: false,
            is_named_result: true,
            declaration,
            poison_root: None,
            read_count: 1,
            definitely_nil: false,
            nil_assign_span: None,
            definitely_closed: false,
            close_span: None,
        }
    }

    pub(super) fn variable(
        slot: usize,
        ty: GoType,
        is_heap_cell: bool,
        declaration: Range<usize>,
        definitely_nil: bool,
        nil_assign_span: Option<Range<usize>>,
    ) -> Self {
        Self {
            slot,
            ty,
            is_heap_cell,
            is_param: false,
            is_named_result: false,
            declaration,
            poison_root: None,
            read_count: 0,
            definitely_nil,
            nil_assign_span,
            definitely_closed: false,
            close_span: None,
        }
    }

    pub(super) fn poisoned(
        slot: usize,
        declaration: Range<usize>,
        poison_root: Option<String>,
    ) -> Self {
        Self {
            slot,
            ty: GoType::Error,
            is_heap_cell: false,
            is_param: false,
            is_named_result: false,
            declaration,
            poison_root,
            read_count: 1,
            definitely_nil: false,
            nil_assign_span: None,
            definitely_closed: false,
            close_span: None,
        }
    }
}

pub(super) struct LoopCtx {
    pub(super) continue_block: Option<usize>,
    pub(super) breaks: Vec<usize>,
    pub(super) has_break: bool,
    pub(super) label: Option<String>,
}

#[derive(Clone)]
pub(super) struct Expr {
    pub(super) span: Range<usize>,
    pub(super) ty: Option<GoType>,
    pub(super) multi: Vec<GoType>,
    pub(super) kind: ExprKind,
}

pub(super) type ClosureEnvSpec = (usize, GoType, Vec<(usize, GoType)>);
