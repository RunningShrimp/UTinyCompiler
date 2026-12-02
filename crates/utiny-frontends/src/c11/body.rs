use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use utiny_core::diagnostic::{RelatedSpan, SourceSpan};
use utiny_ir::v2::inst::{
    BlockIrV2, CastMode, CompareOpV2, ComplexOp, FloatOp, FunctionIrV2, InstructionV2, IntOp,
    OverflowMode, TerminatorV2,
};
use utiny_ir::v2::types::Qualifiers;

use crate::facts::{AnalysisFacts, EntityKind};

use super::{
    C11Result, C11Type, C11TypeEnv, FunctionDecl, Signature, Token, TokenKind, c11_error,
    c11_types_compatible, is_type_specifier_start, parse_c11_float_literal, parse_c11_int_literal,
    parse_declarator, parse_pointer_stars, parse_type_specifier_with_quals,
};

pub(super) struct Symbols<'a> {
    pub(super) indices: &'a BTreeMap<String, usize>,
    pub(super) signatures: &'a BTreeMap<String, Signature>,
    pub(super) spans: &'a BTreeMap<String, SourceSpan>,
}

fn collect_addressed_names(tokens: &[Token]) -> BTreeSet<String> {
    let mut set = BTreeSet::new();
    for i in 0..tokens.len() {
        if matches!(tokens[i].kind, TokenKind::Symbol(ref s) if s == "&") {
            let mut j = i + 1;
            while matches!(tokens.get(j), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "(")
            {
                j += 1;
            }
            if let Some(Token {
                kind: TokenKind::Ident(name),
                ..
            }) = tokens.get(j)
            {
                set.insert(name.clone());
            }
        }
    }
    set
}

pub(super) fn lower(
    def: &FunctionDecl,
    symbols: &Symbols<'_>,
    env: &mut C11TypeEnv,
    emit_ir: bool,
    mut facts: Option<&mut AnalysisFacts>,
) -> C11Result<Option<FunctionIrV2>> {
    if let Some(facts) = facts.as_deref_mut() {
        for param in &def.params {
            facts.declare(
                &param.name,
                &def.file,
                &param.span,
                EntityKind::ParameterV2(env.display_name(&param.ty)),
            );
        }
    }
    let body_tokens = def.body.as_deref().expect("definition has body");
    let source_len = body_tokens.last().map_or(0, |t| t.span.end);
    let addressed = collect_addressed_names(body_tokens);

    let mut initial_scope = BTreeMap::new();
    for (slot, param) in def.params.iter().enumerate() {
        initial_scope.insert(
            param.name.clone(),
            Local {
                slot,
                ty: param.ty.clone(),
                quals: param.quals,
                is_stack_cell: false,
                declaration: param.span.clone(),
            },
        );
    }

    let mut lowerer = BodyLowerer {
        tokens: body_tokens,
        index: 0,
        source_len,
        file: &def.file,
        function: &def.signature.name,
        return_type: def.signature.return_type.clone(),
        visible: &def.visible,
        symbols,
        env,
        facts,
        emit_ir,
        addressed,
        scopes: vec![initial_scope],
        loops: Vec::new(),
        next_slot: def.params.len(),
        blocks: Vec::new(),
        current: None,
    };
    if emit_ir {
        lowerer.current = Some(lowerer.new_block());
    }
    let terminates = lowerer.parse_block(false)?;
    if !terminates && lowerer.return_type != C11Type::Void && !def.is_entry() {
        let mut err = c11_error(
            &def.file,
            def.span.clone(),
            "E-C11-RETURN",
            "type_check",
            "non-void function must return a value on every path",
        );
        err.constraint_id = Some("return.paths".to_owned());
        return Err(err);
    }
    if def.is_entry() && lowerer.current.is_some() {
        let i32_id = lowerer.env.table.i32_id();
        lowerer.emit(InstructionV2::ConstInt {
            ty: i32_id,
            bits: 0,
        });
        lowerer.end(TerminatorV2::Return { count: 1 });
    } else if lowerer.current.is_some() {
        lowerer.end(TerminatorV2::Return { count: 0 });
    }

    let blocks = lowerer.blocks;
    let params = def
        .signature
        .params
        .iter()
        .map(|t| env.intern_ir(t))
        .collect();
    let results = if def.signature.return_type == C11Type::Void {
        Vec::new()
    } else {
        vec![env.intern_ir(&def.signature.return_type)]
    };

    Ok(emit_ir.then(|| FunctionIrV2 {
        name: def.signature.name.clone(),
        params,
        results,
        entry: 0,
        blocks,
    }))
}

#[derive(Clone)]
struct Local {
    slot: usize,
    ty: C11Type,
    quals: Qualifiers,
    is_stack_cell: bool,
    declaration: Range<usize>,
}

struct LoopCtx {
    continue_block: Option<usize>,
    breaks: Vec<usize>,
    has_break: bool,
}

#[derive(Debug, Clone)]
enum InitItem {
    Expr(Expr),
    List(Vec<(Option<String>, InitItem)>, Range<usize>),
}

#[derive(Debug, Clone)]
enum Expr {
    IntLit(C11Type, u64, Range<usize>),
    FloatLit(C11Type, u64, bool, Range<usize>),
    Null(Range<usize>),
    Var(String, Range<usize>),
    Field(Box<Expr>, String, Range<usize>),
    Arrow(Box<Expr>, String, Range<usize>),
    Index(Box<Expr>, Box<Expr>, Range<usize>),
    SizeofType(C11Type, Range<usize>),
    AlignofType(C11Type, Range<usize>),
    Cast(C11Type, Box<Expr>, Range<usize>),
    AddrOf(Box<Expr>, Range<usize>),
    Deref(Box<Expr>, Range<usize>),
    Unary(UnaryOp, Box<Expr>, Range<usize>),
    Binary(BinOp, Box<Expr>, Box<Expr>, Range<usize>),
    Ternary(Box<Expr>, Box<Expr>, Box<Expr>, Range<usize>),
    Assign(Box<Expr>, Option<BinOp>, Box<Expr>, Range<usize>),
    Call(Box<Expr>, Vec<Expr>, Range<usize>),
}

#[derive(Debug, Clone, Copy)]
enum UnaryOp {
    Plus,
    Neg,
    Not,
    BitNot,
    Real,
    Imag,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Shl,
    Shr,
    BitAnd,
    BitXor,
    BitOr,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
}

impl Expr {
    fn span(&self) -> Range<usize> {
        match self {
            Self::IntLit(_, _, s)
            | Self::FloatLit(_, _, _, s)
            | Self::Null(s)
            | Self::Var(_, s)
            | Self::Field(_, _, s)
            | Self::Arrow(_, _, s)
            | Self::Index(_, _, s)
            | Self::SizeofType(_, s)
            | Self::AlignofType(_, s)
            | Self::Cast(_, _, s)
            | Self::AddrOf(_, s)
            | Self::Deref(_, s)
            | Self::Unary(_, _, s)
            | Self::Binary(_, _, _, s)
            | Self::Ternary(_, _, _, s)
            | Self::Assign(_, _, _, s)
            | Self::Call(_, _, s) => s.clone(),
        }
    }

    fn can_branch(&self) -> bool {
        match self {
            Self::Binary(BinOp::And | BinOp::Or, _, _, _) | Self::Ternary(..) => true,
            Self::Unary(_, e, _)
            | Self::Cast(_, e, _)
            | Self::Field(e, _, _)
            | Self::Arrow(e, _, _)
            | Self::AddrOf(e, _)
            | Self::Deref(e, _) => e.can_branch(),
            Self::Assign(l, _, r, _) | Self::Index(l, r, _) | Self::Binary(_, l, r, _) => {
                l.can_branch() || r.can_branch()
            }
            Self::Call(callee, args, _) => callee.can_branch() || args.iter().any(Expr::can_branch),
            _ => false,
        }
    }

    fn const_int_value(&self, env: &C11TypeEnv) -> Option<i128> {
        match self {
            Self::IntLit(ty, bits, _) => {
                let (w, signed) = ty.int_info(env)?;
                Some(if signed {
                    i128::from(utiny_core::numerics::sign_extend(*bits, w.bits()))
                } else {
                    i128::from(*bits)
                })
            }
            Self::Unary(UnaryOp::Neg, inner, _) => Some(-inner.const_int_value(env)?),
            Self::Unary(UnaryOp::Plus, inner, _) => inner.const_int_value(env),
            Self::Var(name, _) => env.enum_consts.get(name).map(|(_, v)| *v),
            _ => None,
        }
    }
}

#[derive(Clone)]
enum LvalueStep {
    Field(C11Type, usize),
    UnionField(C11Type, usize, Range<usize>),
    Index(C11Type, usize, Range<usize>),
}

struct BodyLowerer<'a, 'facts> {
    tokens: &'a [Token],
    index: usize,
    source_len: usize,
    file: &'a str,
    function: &'a str,
    return_type: C11Type,
    visible: &'a BTreeMap<String, Signature>,
    symbols: &'a Symbols<'a>,
    env: &'a mut C11TypeEnv,
    facts: Option<&'facts mut AnalysisFacts>,
    emit_ir: bool,
    addressed: BTreeSet<String>,
    scopes: Vec<BTreeMap<String, Local>>,
    loops: Vec<LoopCtx>,
    next_slot: usize,
    blocks: Vec<BlockIrV2>,
    current: Option<usize>,
}

impl<'a> BodyLowerer<'a, '_> {
    fn peek(&self) -> Option<&'a Token> {
        self.tokens.get(self.index)
    }

    fn current_span(&self) -> Range<usize> {
        self.peek()
            .map(|t| t.span.clone())
            .unwrap_or(self.source_len..self.source_len)
    }

    fn peek_sym(&self, sym: &str) -> bool {
        matches!(self.peek(), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == sym)
    }

    fn consume_sym(&mut self, sym: &str) -> bool {
        if self.peek_sym(sym) {
            self.index += 1;
            true
        } else {
            false
        }
    }

    fn expect_sym(&mut self, sym: &str) -> C11Result<Range<usize>> {
        if let Some(Token {
            kind: TokenKind::Symbol(s),
            span,
        }) = self.peek()
        {
            if s == sym {
                self.index += 1;
                return Ok(span.clone());
            }
        }
        Err(c11_error(
            self.file,
            self.current_span(),
            "E-C11-SYNTAX",
            "parse",
            format!("expected symbol {sym}"),
        ))
    }

    fn consume_kw(&mut self, kw: &str) -> bool {
        if matches!(self.peek(), Some(Token { kind: TokenKind::Keyword(k), .. }) if k == kw) {
            self.index += 1;
            true
        } else {
            false
        }
    }

    fn expect_ident(&mut self) -> C11Result<(String, Range<usize>)> {
        if let Some(Token {
            kind: TokenKind::Ident(name),
            span,
        }) = self.peek()
        {
            self.index += 1;
            return Ok((name.clone(), span.clone()));
        }
        Err(c11_error(
            self.file,
            self.current_span(),
            "E-C11-SYNTAX",
            "parse",
            "expected identifier",
        ))
    }

    fn parse_block(&mut self, push_scope: bool) -> C11Result<bool> {
        self.expect_sym("{")?;
        if push_scope {
            self.scopes.push(BTreeMap::new());
            self.emit(InstructionV2::ScopeEnter);
        }
        let mut terminates = false;
        while !self.consume_sym("}") {
            if self.consume_sym(";") {
                continue;
            }
            if is_type_specifier_start(self.peek(), self.env) {
                self.parse_local_decl()?;
                self.expect_sym(";")?;
                terminates = false;
            } else {
                terminates = self.parse_statement()?;
            }
        }
        if push_scope {
            self.emit(InstructionV2::ScopeExit);
            self.scopes.pop();
        }
        Ok(terminates)
    }

    fn parse_local_decl(&mut self) -> C11Result<()> {
        let (base_ty, base_quals) = parse_type_specifier_with_quals(
            self.tokens,
            &mut self.index,
            self.file,
            self.source_len,
            self.env,
        )?;
        loop {
            let saved = self.index;
            let (ty_stars, star_quals) = parse_pointer_stars(
                base_ty.clone(),
                base_quals,
                self.tokens,
                &mut self.index,
                self.file,
                self.env,
            )?;
            let is_vla_candidate = matches!(
                (self.tokens.get(self.index), self.tokens.get(self.index + 1)),
                (
                    Some(Token { kind: TokenKind::Ident(_), .. }),
                    Some(Token { kind: TokenKind::Symbol(s), .. })
                ) if s == "["
            );
            if is_vla_candidate {
                let (name, span) = self.expect_ident()?;
                self.expect_sym("[")?;
                let len_expr = self.parse_expr()?;
                self.expect_sym("]")?;
                if len_expr.const_int_value(self.env).is_some() {
                    self.index = saved;
                } else {
                    if star_quals.is_atomic {
                        return Err(c11_error(
                            self.file,
                            span,
                            "E-TYPE-ATOMIC-INVALID",
                            "type_check",
                            "'_Atomic' qualifier cannot be applied to a VLA",
                        ));
                    }
                    let len_ty = self.lower_expr(&len_expr)?;
                    if !len_ty.is_integer() {
                        return Err(c11_error(
                            self.file,
                            len_expr.span(),
                            "E-TYPE-ARRAY-LENGTH",
                            "type_check",
                            "VLA length must have integer type",
                        ));
                    }
                    let vla_ty = C11Type::Vla(Box::new(ty_stars));
                    let ptr_ir = self.env.intern_ir(&vla_ty);
                    let slot = self.alloc_slot(&vla_ty, span.clone())?;
                    self.emit(InstructionV2::StackAllocAt {
                        ptr_ty: ptr_ir,
                        count_on_stack: true,
                        readonly: false,
                        source: self.span(&span),
                    });
                    self.emit(InstructionV2::StoreLocal(slot));
                    self.register_local(name, slot, vla_ty, star_quals, false, span)?;
                    if !self.consume_sym(",") {
                        break;
                    }
                    continue;
                }
            } else {
                self.index = saved;
            }

            let (name, ty, quals, span) = parse_declarator(
                base_ty.clone(),
                base_quals,
                self.tokens,
                &mut self.index,
                self.file,
                self.source_len,
                self.env,
            )?;
            if ty == C11Type::Void {
                return Err(c11_error(
                    self.file,
                    span,
                    "E-TYPE-INCOMPLETE",
                    "type_check",
                    "variable cannot have incomplete type void",
                ));
            }
            if let Some(prev) = self.scopes.last().and_then(|s| s.get(&name)) {
                let mut err = c11_error(
                    self.file,
                    span,
                    "E-C11-DECLARATION",
                    "type_check",
                    format!("duplicate declaration of {name}"),
                );
                err.related.push(RelatedSpan {
                    file: self.file.to_owned(),
                    start: prev.declaration.start,
                    end: prev.declaration.end,
                    label: "previous declaration".to_owned(),
                });
                return Err(err);
            }

            let needs_cell = self.addressed.contains(&name) || matches!(ty, C11Type::Union(_));
            if needs_cell {
                let cell_ptr_ty = C11Type::Pointer {
                    target: Box::new(ty.clone()),
                    quals: Qualifiers::default(),
                };
                let cell_ptr_ir = self.env.intern_ir(&cell_ptr_ty);
                let slot = self.alloc_slot(&cell_ptr_ty, span.clone())?;
                self.emit(InstructionV2::StackAllocAt {
                    ptr_ty: cell_ptr_ir,
                    count_on_stack: false,
                    readonly: false,
                    source: self.span(&span),
                });
                self.emit(InstructionV2::StoreLocal(slot));
                if self.consume_sym("=") {
                    let init = self.parse_initializer()?;
                    self.emit(InstructionV2::LoadLocal(slot));
                    self.lower_initializer(&init, &ty, &span)?;
                    self.emit(InstructionV2::StorePtrAt {
                        ptr_ty: cell_ptr_ir,
                        volatile: quals.is_volatile,
                        atomic: quals.is_atomic,
                        source: self.span(&span),
                    });
                }
                if quals.is_const {
                    self.emit(InstructionV2::LoadLocal(slot));
                    self.emit(InstructionV2::MarkReadonly {
                        ptr_ty: cell_ptr_ir,
                    });
                }
                self.register_local(name, slot, ty, quals, true, span)?;
            } else {
                let slot = self.alloc_slot(&ty, span.clone())?;
                if self.consume_sym("=") {
                    let init = self.parse_initializer()?;
                    self.lower_initializer(&init, &ty, &span)?;
                } else {
                    let ir_ty = self.env.intern_ir(&ty);
                    self.emit(InstructionV2::ZeroInit(ir_ty));
                }
                self.emit(InstructionV2::StoreLocal(slot));
                self.register_local(name, slot, ty, quals, false, span)?;
            }
            if !self.consume_sym(",") {
                break;
            }
        }
        Ok(())
    }

    fn register_local(
        &mut self,
        name: String,
        slot: usize,
        ty: C11Type,
        quals: Qualifiers,
        is_stack_cell: bool,
        span: Range<usize>,
    ) -> C11Result<()> {
        if let Some(facts) = self.facts.as_deref_mut() {
            facts.declare(
                &name,
                self.file,
                &span,
                EntityKind::LocalV2(self.env.display_name(&ty)),
            );
        }
        self.scopes.last_mut().expect("scope").insert(
            name,
            Local {
                slot,
                ty,
                quals,
                is_stack_cell,
                declaration: span,
            },
        );
        Ok(())
    }

    fn parse_initializer(&mut self) -> C11Result<InitItem> {
        if self.peek_sym("{") {
            let start = self.expect_sym("{")?.start;
            let mut items = Vec::new();
            while !self.peek_sym("}") {
                let designator = if self.consume_sym(".") {
                    let (fname, _) = self.expect_ident()?;
                    self.expect_sym("=")?;
                    Some(fname)
                } else {
                    None
                };
                let val = self.parse_initializer()?;
                items.push((designator, val));
                if !self.consume_sym(",") {
                    break;
                }
            }
            let end = self.expect_sym("}")?.end;
            Ok(InitItem::List(items, start..end))
        } else {
            Ok(InitItem::Expr(self.parse_expr_no_comma()?))
        }
    }

    fn lower_initializer(
        &mut self,
        init: &InitItem,
        expected: &C11Type,
        span: &Range<usize>,
    ) -> C11Result<()> {
        match (init, expected) {
            (InitItem::Expr(expr), _) => self.lower_expr_converted(expr, expected),
            (InitItem::List(items, lspan), C11Type::Array(elem_ty, len)) => {
                if (items.len() as u64) > *len {
                    return Err(c11_error(
                        self.file,
                        lspan.clone(),
                        "E-TYPE-ARRAY-INIT",
                        "type_check",
                        format!(
                            "too many initializers ({}) for array of length {len}",
                            items.len()
                        ),
                    ));
                }
                let arr_ir = self.env.intern_ir(expected);
                let elem_ir = self.env.intern_ir(elem_ty);
                for (desig, item) in items {
                    if desig.is_some() {
                        return Err(c11_error(
                            self.file,
                            lspan.clone(),
                            "E-TYPE-ARRAY-INIT",
                            "type_check",
                            "field designator cannot initialize an array",
                        ));
                    }
                    self.lower_initializer(item, elem_ty, lspan)?;
                }
                for _ in (items.len() as u64)..*len {
                    self.emit(InstructionV2::ZeroInit(elem_ir));
                }
                self.emit(InstructionV2::MakeArray {
                    ty: arr_ir,
                    len: *len,
                });
                Ok(())
            }
            (InitItem::List(items, lspan), C11Type::Struct(sid)) => {
                let sdef = self.env.structs[*sid].clone();
                let mut field_inits: Vec<Option<&InitItem>> = vec![None; sdef.fields.len()];
                let mut cursor = 0_usize;
                for (desig, item) in items {
                    let target_idx = if let Some(fname) = desig {
                        let Some(idx) = sdef.fields.iter().position(|f| f.name == *fname) else {
                            return Err(c11_error(
                                self.file,
                                lspan.clone(),
                                "E-TYPE-UNKNOWN-FIELD",
                                "type_check",
                                format!("struct {} has no field {fname}", sdef.name),
                            ));
                        };
                        cursor = idx + 1;
                        idx
                    } else {
                        if cursor >= sdef.fields.len() {
                            return Err(c11_error(
                                self.file,
                                lspan.clone(),
                                "E-TYPE-STRUCT-INIT",
                                "type_check",
                                format!("too many initializers for struct {}", sdef.name),
                            ));
                        }
                        let idx = cursor;
                        cursor += 1;
                        idx
                    };
                    field_inits[target_idx] = Some(item);
                }
                for (fdef, opt_init) in sdef.fields.iter().zip(field_inits) {
                    if let Some(item) = opt_init {
                        self.lower_initializer(item, &fdef.ty, lspan)?;
                    } else {
                        let fir = self.env.intern_ir(&fdef.ty);
                        self.emit(InstructionV2::ZeroInit(fir));
                    }
                }
                self.emit(InstructionV2::MakeStruct { ty: sdef.ir_id });
                Ok(())
            }
            (InitItem::List(items, lspan), C11Type::Union(uid)) => {
                let udef = self.env.unions[*uid].clone();
                if items.is_empty() {
                    self.emit(InstructionV2::ZeroInit(udef.ir_id));
                    return Ok(());
                }
                if items.len() > 1 {
                    return Err(c11_error(
                        self.file,
                        lspan.clone(),
                        "E-TYPE-UNION-INIT",
                        "type_check",
                        "union initializer may initialize only one member",
                    ));
                }
                let (desig, item) = &items[0];
                let fidx = if let Some(fname) = desig {
                    udef.fields
                        .iter()
                        .position(|(n, _)| n == fname)
                        .ok_or_else(|| {
                            c11_error(
                                self.file,
                                lspan.clone(),
                                "E-TYPE-UNKNOWN-FIELD",
                                "type_check",
                                format!("union {} has no field {fname}", udef.name),
                            )
                        })?
                } else {
                    0
                };
                self.lower_initializer(item, &udef.fields[fidx].1, lspan)?;
                self.emit(InstructionV2::MakeUnion {
                    ty: udef.ir_id,
                    field_idx: fidx,
                });
                Ok(())
            }
            (InitItem::List(items, lspan), scalar) => {
                if items.len() != 1 || items[0].0.is_some() {
                    return Err(c11_error(
                        self.file,
                        span.clone(),
                        "E-TYPE-ASSIGN",
                        "type_check",
                        "scalar initializer list must contain a single expression",
                    ));
                }
                self.lower_initializer(&items[0].1, scalar, lspan)
            }
        }
    }

    fn parse_statement(&mut self) -> C11Result<bool> {
        if self.peek_sym("{") {
            return self.parse_block(true);
        }
        if self.consume_sym(";") {
            return Ok(false);
        }
        if self.consume_kw("if") {
            self.expect_sym("(")?;
            let cond = self.parse_expr()?;
            self.expect_sym(")")?;
            self.lower_condition(&cond)?;
            let (yes, no) = self.branch();
            self.current = yes;
            let then_term = self.parse_statement()?;
            let then_exit = self.current;
            self.current = no;
            let else_term = if self.consume_kw("else") {
                self.parse_statement()?
            } else {
                false
            };
            self.current = match (then_exit, self.current) {
                (Some(y), Some(n)) => {
                    let join = self.new_block();
                    self.blocks[y].terminator = TerminatorV2::Jump { target: join };
                    self.blocks[n].terminator = TerminatorV2::Jump { target: join };
                    Some(join)
                }
                (y, n) => y.or(n),
            };
            return Ok(then_term && else_term);
        }
        if self.consume_kw("while") {
            self.expect_sym("(")?;
            let cond = self.parse_expr()?;
            self.expect_sym(")")?;
            let head = self.new_reachable_block();
            self.jump(head);
            self.current = head;
            self.lower_condition(&cond)?;
            let (body_blk, mut exit) = self.branch();
            self.loops.push(LoopCtx {
                continue_block: head,
                breaks: Vec::new(),
                has_break: false,
            });
            self.current = body_blk;
            self.parse_statement()?;
            self.jump(head);
            let ctx = self.loops.pop().expect("loop ctx");
            if !ctx.breaks.is_empty() {
                let target = *exit.get_or_insert_with(|| self.new_block());
                for b in ctx.breaks {
                    self.blocks[b].terminator = TerminatorV2::Jump { target };
                }
            }
            self.current = exit;
            return Ok(false);
        }
        if self.consume_kw("for") {
            self.scopes.push(BTreeMap::new());
            self.emit(InstructionV2::ScopeEnter);
            self.expect_sym("(")?;
            if !self.peek_sym(";") {
                if is_type_specifier_start(self.peek(), self.env) {
                    self.parse_local_decl()?;
                } else {
                    let init_expr = self.parse_expr()?;
                    let t = self.lower_expr(&init_expr)?;
                    if t != C11Type::Void {
                        self.emit(InstructionV2::Drop);
                    }
                }
            }
            self.expect_sym(";")?;
            let head = self.new_reachable_block();
            self.jump(head);
            self.current = head;
            let cond = if self.peek_sym(";") {
                None
            } else {
                Some(self.parse_expr()?)
            };
            self.expect_sym(";")?;
            let (body_blk, mut exit) = if let Some(ref c) = cond {
                self.lower_condition(c)?;
                self.branch()
            } else {
                (head, None)
            };
            let post_expr = if self.peek_sym(")") {
                None
            } else {
                Some(self.parse_expr()?)
            };
            self.expect_sym(")")?;
            let cont = if let Some(ref pe) = post_expr {
                let post_blk = head.map(|_| self.new_block());
                self.current = post_blk;
                let t = self.lower_expr(pe)?;
                if t != C11Type::Void {
                    self.emit(InstructionV2::Drop);
                }
                self.jump(head);
                post_blk
            } else {
                head
            };
            self.loops.push(LoopCtx {
                continue_block: cont,
                breaks: Vec::new(),
                has_break: false,
            });
            self.current = body_blk;
            self.parse_statement()?;
            self.jump(cont);
            let ctx = self.loops.pop().expect("loop ctx");
            if !ctx.breaks.is_empty() {
                let target = *exit.get_or_insert_with(|| self.new_block());
                for b in ctx.breaks {
                    self.blocks[b].terminator = TerminatorV2::Jump { target };
                }
            }
            self.current = exit;
            self.emit(InstructionV2::ScopeExit);
            self.scopes.pop();
            return Ok(cond.is_none() && !ctx.has_break);
        }
        let span = self.current_span();
        if self.consume_kw("break") {
            self.expect_sym(";")?;
            let Some(ctx) = self.loops.last_mut() else {
                return Err(c11_error(
                    self.file,
                    span,
                    "E-C11-LOOP-CONTROL",
                    "type_check",
                    "break requires an enclosing loop",
                ));
            };
            ctx.has_break = true;
            ctx.breaks.extend(self.current.take());
            return Ok(false);
        }
        if self.consume_kw("continue") {
            self.expect_sym(";")?;
            let Some(ctx) = self.loops.last() else {
                return Err(c11_error(
                    self.file,
                    span,
                    "E-C11-LOOP-CONTROL",
                    "type_check",
                    "continue requires an enclosing loop",
                ));
            };
            let target = ctx.continue_block;
            self.jump(target);
            return Ok(false);
        }
        if self.consume_kw("return") {
            if self.consume_sym(";") {
                if self.return_type != C11Type::Void {
                    return Err(c11_error(
                        self.file,
                        span,
                        "E-TYPE-RETURN",
                        "type_check",
                        "non-void function must return a value",
                    ));
                }
                self.end(TerminatorV2::Return { count: 0 });
                return Ok(true);
            }
            let expr = self.parse_expr()?;
            self.expect_sym(";")?;
            if self.return_type == C11Type::Void {
                return Err(c11_error(
                    self.file,
                    expr.span(),
                    "E-TYPE-RETURN",
                    "type_check",
                    "void function cannot return a value",
                ));
            }
            let val_ty = self.lower_expr(&expr)?;
            let ret_ty = self.return_type.clone();
            self.emit_implicit_convert(&val_ty, &ret_ty, &expr.span())?;
            self.end(TerminatorV2::Return { count: 1 });
            return Ok(true);
        }

        let expr = self.parse_expr()?;
        self.expect_sym(";")?;
        let ty = self.lower_expr(&expr)?;
        if ty != C11Type::Void {
            self.emit(InstructionV2::Drop);
        }
        Ok(false)
    }

    fn parse_expr(&mut self) -> C11Result<Expr> {
        self.parse_expr_no_comma()
    }

    fn parse_expr_no_comma(&mut self) -> C11Result<Expr> {
        self.parse_assign()
    }

    fn parse_assign(&mut self) -> C11Result<Expr> {
        let lhs = self.parse_ternary()?;
        let op = match self.peek() {
            Some(Token {
                kind: TokenKind::Symbol(s),
                ..
            }) => match s.as_str() {
                "=" => Some(None),
                "+=" => Some(Some(BinOp::Add)),
                "-=" => Some(Some(BinOp::Sub)),
                "*=" => Some(Some(BinOp::Mul)),
                "/=" => Some(Some(BinOp::Div)),
                "%=" => Some(Some(BinOp::Rem)),
                "<<=" => Some(Some(BinOp::Shl)),
                ">>=" => Some(Some(BinOp::Shr)),
                "&=" => Some(Some(BinOp::BitAnd)),
                "^=" => Some(Some(BinOp::BitXor)),
                "|=" => Some(Some(BinOp::BitOr)),
                _ => None,
            },
            _ => None,
        };
        if let Some(compound) = op {
            self.index += 1;
            let rhs = self.parse_assign()?;
            let span = lhs.span().start..rhs.span().end;
            return Ok(Expr::Assign(Box::new(lhs), compound, Box::new(rhs), span));
        }
        Ok(lhs)
    }

    fn parse_ternary(&mut self) -> C11Result<Expr> {
        let cond = self.parse_binary(1)?;
        if self.consume_sym("?") {
            let yes = self.parse_expr()?;
            self.expect_sym(":")?;
            let no = self.parse_ternary()?;
            let span = cond.span().start..no.span().end;
            return Ok(Expr::Ternary(
                Box::new(cond),
                Box::new(yes),
                Box::new(no),
                span,
            ));
        }
        Ok(cond)
    }

    fn parse_binary(&mut self, min_prec: u8) -> C11Result<Expr> {
        let mut left = self.parse_unary()?;
        while let Some(Token {
            kind: TokenKind::Symbol(s),
            ..
        }) = self.peek()
        {
            let Some((op, prec)) = binary_op(s) else {
                break;
            };
            if prec < min_prec {
                break;
            }
            self.index += 1;
            let right = self.parse_binary(prec + 1)?;
            let span = left.span().start..right.span().end;
            left = Expr::Binary(op, Box::new(left), Box::new(right), span);
        }
        Ok(left)
    }

    fn parse_unary(&mut self) -> C11Result<Expr> {
        let span = self.current_span();
        if self.consume_kw("sizeof") {
            self.expect_sym("(")?;
            let (ty, q) = parse_type_specifier_with_quals(
                self.tokens,
                &mut self.index,
                self.file,
                self.source_len,
                self.env,
            )?;
            let (ty, _) =
                parse_pointer_stars(ty, q, self.tokens, &mut self.index, self.file, self.env)?;
            let end = self.expect_sym(")")?.end;
            return Ok(Expr::SizeofType(ty, span.start..end));
        }
        if self.consume_kw("_Alignof") {
            self.expect_sym("(")?;
            let (ty, q) = parse_type_specifier_with_quals(
                self.tokens,
                &mut self.index,
                self.file,
                self.source_len,
                self.env,
            )?;
            let (ty, _) =
                parse_pointer_stars(ty, q, self.tokens, &mut self.index, self.file, self.env)?;
            let end = self.expect_sym(")")?.end;
            return Ok(Expr::AlignofType(ty, span.start..end));
        }
        if self.consume_kw("__real__") {
            let operand = self.parse_unary()?;
            let end = operand.span().end;
            return Ok(Expr::Unary(
                UnaryOp::Real,
                Box::new(operand),
                span.start..end,
            ));
        }
        if self.consume_kw("__imag__") {
            let operand = self.parse_unary()?;
            let end = operand.span().end;
            return Ok(Expr::Unary(
                UnaryOp::Imag,
                Box::new(operand),
                span.start..end,
            ));
        }
        if self.peek_sym("(") && is_type_specifier_start(self.tokens.get(self.index + 1), self.env)
        {
            self.index += 1;
            let (ty, q) = parse_type_specifier_with_quals(
                self.tokens,
                &mut self.index,
                self.file,
                self.source_len,
                self.env,
            )?;
            let (ty, _) =
                parse_pointer_stars(ty, q, self.tokens, &mut self.index, self.file, self.env)?;
            self.expect_sym(")")?;
            let operand = self.parse_unary()?;
            let end = operand.span().end;
            return Ok(Expr::Cast(ty, Box::new(operand), span.start..end));
        }
        if self.consume_sym("&") {
            let e = self.parse_unary()?;
            let end = e.span().end;
            return Ok(Expr::AddrOf(Box::new(e), span.start..end));
        }
        if self.consume_sym("*") {
            let e = self.parse_unary()?;
            let end = e.span().end;
            return Ok(Expr::Deref(Box::new(e), span.start..end));
        }
        if self.consume_sym("+") {
            let e = self.parse_unary()?;
            let end = e.span().end;
            return Ok(Expr::Unary(UnaryOp::Plus, Box::new(e), span.start..end));
        }
        if self.consume_sym("-") {
            let e = self.parse_unary()?;
            let end = e.span().end;
            return Ok(Expr::Unary(UnaryOp::Neg, Box::new(e), span.start..end));
        }
        if self.consume_sym("!") {
            let e = self.parse_unary()?;
            let end = e.span().end;
            return Ok(Expr::Unary(UnaryOp::Not, Box::new(e), span.start..end));
        }
        if self.consume_sym("~") {
            let e = self.parse_unary()?;
            let end = e.span().end;
            return Ok(Expr::Unary(UnaryOp::BitNot, Box::new(e), span.start..end));
        }
        self.parse_postfix()
    }

    fn parse_postfix(&mut self) -> C11Result<Expr> {
        let mut expr = self.parse_primary()?;
        loop {
            if self.consume_sym(".") {
                let (field, fspan) = self.expect_ident()?;
                let span = expr.span().start..fspan.end;
                expr = Expr::Field(Box::new(expr), field, span);
            } else if self.consume_sym("->") {
                let (field, fspan) = self.expect_ident()?;
                let span = expr.span().start..fspan.end;
                expr = Expr::Arrow(Box::new(expr), field, span);
            } else if self.consume_sym("[") {
                let idx = self.parse_expr()?;
                let end = self.expect_sym("]")?.end;
                let span = expr.span().start..end;
                expr = Expr::Index(Box::new(expr), Box::new(idx), span);
            } else if self.consume_sym("(") {
                let mut args = Vec::new();
                if !self.consume_sym(")") {
                    loop {
                        args.push(self.parse_expr_no_comma()?);
                        if self.consume_sym(")") {
                            break;
                        }
                        self.expect_sym(",")?;
                    }
                }
                let end = self.tokens[self.index - 1].span.end;
                let span = expr.span().start..end;
                expr = Expr::Call(Box::new(expr), args, span);
            } else {
                break;
            }
        }
        Ok(expr)
    }

    fn parse_primary(&mut self) -> C11Result<Expr> {
        let tok = self.peek().ok_or_else(|| {
            c11_error(
                self.file,
                self.current_span(),
                "E-C11-SYNTAX",
                "parse",
                "expected expression",
            )
        })?;
        let span = tok.span.clone();
        match &tok.kind {
            TokenKind::IntLit(text) => {
                let text = text.clone();
                self.index += 1;
                let (ty, bits) = parse_c11_int_literal(&text, self.file, span.clone())?;
                Ok(Expr::IntLit(ty, bits, span))
            }
            TokenKind::FloatLit(text) => {
                let text = text.clone();
                self.index += 1;
                let (ty, bits, imag) = parse_c11_float_literal(&text, self.file, span.clone())?;
                Ok(Expr::FloatLit(ty, bits, imag, span))
            }
            TokenKind::CharLit(val) => {
                let val = *val;
                self.index += 1;
                Ok(Expr::IntLit(C11Type::Int, (val as i64) as u64, span))
            }
            TokenKind::Ident(name) if name == "NULL" => {
                self.index += 1;
                Ok(Expr::Null(span))
            }
            TokenKind::Ident(name) => {
                let name = name.clone();
                self.index += 1;
                Ok(Expr::Var(name, span))
            }
            TokenKind::Symbol(s) if s == "(" => {
                self.index += 1;
                let e = self.parse_expr()?;
                self.expect_sym(")")?;
                Ok(e)
            }
            _ => Err(c11_error(
                self.file,
                span,
                "E-C11-SYNTAX",
                "parse",
                "expected expression",
            )),
        }
    }

    fn lower_addr_of(&mut self, target_expr: &Expr, span: &Range<usize>) -> C11Result<C11Type> {
        match target_expr {
            Expr::Var(name, vspan) => {
                let loc = self.lookup_local(name, vspan)?;
                if let Some(facts) = self.facts.as_deref_mut() {
                    facts.local(self.file, vspan, &loc.declaration);
                }
                if !loc.is_stack_cell {
                    return Err(c11_error(
                        self.file,
                        span.clone(),
                        "E-C11-LVALUE",
                        "type_check",
                        format!("cannot take address of non-addressable local {name}"),
                    ));
                }
                self.emit(InstructionV2::LoadLocal(loc.slot));
                let out_ty = C11Type::Pointer {
                    target: Box::new(loc.ty.clone()),
                    quals: loc.quals,
                };
                let src_ir = self.env.ptr_ir_for(&loc.ty, Qualifiers::default());
                let dst_ir = self.env.intern_ir(&out_ty);
                if src_ir != dst_ir {
                    self.emit(InstructionV2::CastAt {
                        from: src_ir,
                        to: dst_ir,
                        mode: CastMode::PtrToPtr,
                        source: self.span(span),
                    });
                }
                Ok(out_ty)
            }
            Expr::Field(base, fname, fspan) => {
                let base_ptr_ty = self.lower_addr_of(base, fspan)?;
                self.lower_field_ptr_from_ptr(&base_ptr_ty, fname, fspan)
            }
            Expr::Arrow(ptr_expr, fname, fspan) => {
                let ptr_ty = self.lower_expr(ptr_expr)?;
                self.lower_field_ptr_from_ptr(&ptr_ty, fname, fspan)
            }
            Expr::Index(base, idx_expr, ispan) => {
                let (elem_ptr_ty, elem_ptr_ir) = match base.as_ref() {
                    Expr::Var(name, vspan)
                        if self.find_local(name).is_some_and(|l| {
                            matches!(l.ty, C11Type::Array(..)) && l.is_stack_cell
                        }) =>
                    {
                        let loc = self.find_local(name).unwrap();
                        let C11Type::Array(ref elem, len) = loc.ty else {
                            unreachable!()
                        };
                        if let Some(cidx) = idx_expr.const_int_value(self.env) {
                            if cidx < 0 || (cidx as u128) > u128::from(len) {
                                return Err(c11_error(
                                    self.file,
                                    idx_expr.span(),
                                    "E-TYPE-ARRAY-BOUNDS",
                                    "type_check",
                                    format!("index {cidx} out of bounds for length {len}"),
                                ));
                            }
                        }
                        self.emit(InstructionV2::LoadLocal(loc.slot));
                        let arr_ptr_ir = self.env.ptr_ir_for(&loc.ty, Qualifiers::default());
                        let elem_ptr_ty = C11Type::Pointer {
                            target: elem.clone(),
                            quals: loc.quals,
                        };
                        let elem_ptr_ir = self.env.intern_ir(&elem_ptr_ty);
                        self.emit(InstructionV2::CastAt {
                            from: arr_ptr_ir,
                            to: elem_ptr_ir,
                            mode: CastMode::PtrToPtr,
                            source: self.span(vspan),
                        });
                        (elem_ptr_ty, elem_ptr_ir)
                    }
                    _ => {
                        let bty = self.lower_expr(base)?;
                        match bty {
                            C11Type::Pointer { target, quals } => {
                                let pty = C11Type::Pointer { target, quals };
                                let pir = self.env.intern_ir(&pty);
                                (pty, pir)
                            }
                            C11Type::Vla(elem) => {
                                let pty = C11Type::Pointer {
                                    target: elem,
                                    quals: Qualifiers::default(),
                                };
                                let pir = self.env.intern_ir(&pty);
                                (pty, pir)
                            }
                            _ => {
                                return Err(c11_error(
                                    self.file,
                                    ispan.clone(),
                                    "E-TYPE-INDEX",
                                    "type_check",
                                    "cannot take address of non-addressable subscript",
                                ));
                            }
                        }
                    }
                };
                let idx_ty = self.lower_expr(idx_expr)?;
                if !idx_ty.is_integer() {
                    return Err(c11_error(
                        self.file,
                        idx_expr.span(),
                        "E-TYPE-INDEX",
                        "type_check",
                        "array index must be integer",
                    ));
                }
                self.emit(InstructionV2::PtrAddAt {
                    ptr_ty: elem_ptr_ir,
                    source: self.span(&idx_expr.span()),
                });
                Ok(elem_ptr_ty)
            }
            Expr::Deref(inner, _) => self.lower_expr(inner),
            _ => Err(c11_error(
                self.file,
                span.clone(),
                "E-C11-LVALUE",
                "type_check",
                "operand of '&' must be an addressable lvalue",
            )),
        }
    }

    fn lower_field_ptr_from_ptr(
        &mut self,
        ptr_ty: &C11Type,
        fname: &str,
        span: &Range<usize>,
    ) -> C11Result<C11Type> {
        let C11Type::Pointer { target, quals } = ptr_ty else {
            return Err(c11_error(
                self.file,
                span.clone(),
                "E-TYPE-UNKNOWN-FIELD",
                "type_check",
                "arrow operator '->' requires pointer to struct or union",
            ));
        };
        let ptr_ir = self.env.intern_ir(ptr_ty);
        match target.as_ref() {
            C11Type::Struct(sid) => {
                let sdef = &self.env.structs[*sid];
                let Some((fidx, fdef)) = sdef
                    .fields
                    .iter()
                    .enumerate()
                    .find(|(_, f)| f.name == fname)
                else {
                    return Err(c11_error(
                        self.file,
                        span.clone(),
                        "E-TYPE-UNKNOWN-FIELD",
                        "type_check",
                        format!("struct {} has no field {fname}", sdef.name),
                    ));
                };
                if fdef.bitfield.is_some() {
                    return Err(c11_error(
                        self.file,
                        span.clone(),
                        "E-TYPE-BITFIELD",
                        "type_check",
                        "cannot take address of a bit-field",
                    ));
                }
                let fty = fdef.ty.clone();
                let out_ptr_ty = C11Type::Pointer {
                    target: Box::new(fty),
                    quals: *quals,
                };
                let out_ptr_ir = self.env.intern_ir(&out_ptr_ty);
                self.emit(InstructionV2::FieldPtr {
                    ptr_ty: ptr_ir,
                    field_idx: fidx,
                    out_ptr_ty: out_ptr_ir,
                });
                Ok(out_ptr_ty)
            }
            C11Type::Union(uid) => {
                let udef = &self.env.unions[*uid];
                let Some((fidx, (_, fty))) = udef
                    .fields
                    .iter()
                    .enumerate()
                    .find(|(_, (n, _))| n == fname)
                else {
                    return Err(c11_error(
                        self.file,
                        span.clone(),
                        "E-TYPE-UNKNOWN-FIELD",
                        "type_check",
                        format!("union {} has no field {fname}", udef.name),
                    ));
                };
                let fty = fty.clone();
                let out_ptr_ty = C11Type::Pointer {
                    target: Box::new(fty),
                    quals: *quals,
                };
                let out_ptr_ir = self.env.intern_ir(&out_ptr_ty);
                self.emit(InstructionV2::FieldPtr {
                    ptr_ty: ptr_ir,
                    field_idx: fidx,
                    out_ptr_ty: out_ptr_ir,
                });
                Ok(out_ptr_ty)
            }
            _ => Err(c11_error(
                self.file,
                span.clone(),
                "E-TYPE-UNKNOWN-FIELD",
                "type_check",
                "member access requires struct or union type",
            )),
        }
    }

    fn lower_expr(&mut self, expr: &Expr) -> C11Result<C11Type> {
        match expr {
            Expr::IntLit(ty, bits, _) => {
                let ir_ty = self.env.intern_ir(ty);
                self.emit(InstructionV2::ConstInt {
                    ty: ir_ty,
                    bits: *bits,
                });
                Ok(ty.clone())
            }
            Expr::FloatLit(ty, bits, is_imag, _) => {
                let ir_ty = self.env.intern_ir(ty);
                if *is_imag {
                    self.emit(InstructionV2::ConstComplex {
                        ty: ir_ty,
                        re_bits: 0,
                        im_bits: *bits,
                    });
                } else {
                    self.emit(InstructionV2::ConstFloat {
                        ty: ir_ty,
                        bits: *bits,
                    });
                }
                Ok(ty.clone())
            }
            Expr::Null(_) => {
                let void_ptr = C11Type::Pointer {
                    target: Box::new(C11Type::Void),
                    quals: Qualifiers::default(),
                };
                let ir = self.env.intern_ir(&void_ptr);
                self.emit(InstructionV2::ConstNull(ir));
                Ok(void_ptr)
            }
            Expr::SizeofType(ty, span) => {
                let Some((sz, _)) = self.env.size_and_align(ty) else {
                    return Err(c11_error(
                        self.file,
                        span.clone(),
                        "E-TYPE-INCOMPLETE",
                        "type_check",
                        "cannot apply sizeof to incomplete type",
                    ));
                };
                let u64_id = self.env.table.u64_id();
                self.emit(InstructionV2::ConstInt {
                    ty: u64_id,
                    bits: sz,
                });
                Ok(C11Type::ULong)
            }
            Expr::AlignofType(ty, span) => {
                let Some((_, al)) = self.env.size_and_align(ty) else {
                    return Err(c11_error(
                        self.file,
                        span.clone(),
                        "E-TYPE-INCOMPLETE",
                        "type_check",
                        "cannot apply _Alignof to incomplete type",
                    ));
                };
                let u64_id = self.env.table.u64_id();
                self.emit(InstructionV2::ConstInt {
                    ty: u64_id,
                    bits: al,
                });
                Ok(C11Type::ULong)
            }
            Expr::Var(name, span) => {
                if let Some(local) = self.find_local(name) {
                    if let Some(facts) = self.facts.as_deref_mut() {
                        facts.local(self.file, span, &local.declaration);
                    }
                    if local.is_stack_cell {
                        self.emit(InstructionV2::LoadLocal(local.slot));
                        let ptr_ir = self.env.ptr_ir_for(&local.ty, Qualifiers::default());
                        self.emit(InstructionV2::LoadPtrAt {
                            ptr_ty: ptr_ir,
                            volatile: local.quals.is_volatile,
                            atomic: local.quals.is_atomic,
                            source: self.span(span),
                        });
                    } else {
                        self.emit(InstructionV2::LoadLocal(local.slot));
                    }
                    return Ok(local.ty);
                }
                if let Some((ty, val)) = self.env.enum_consts.get(name).cloned() {
                    let ir_ty = self.env.intern_ir(&ty);
                    self.emit(InstructionV2::ConstInt {
                        ty: ir_ty,
                        bits: val as u64,
                    });
                    return Ok(ty);
                }
                if let Some(sig) = self.visible.get(name) {
                    if let Some(&fidx) = self.symbols.indices.get(name) {
                        let fptr = C11Type::FuncPtr {
                            params: sig.params.clone(),
                            return_type: Box::new(sig.return_type.clone()),
                        };
                        let ir_ty = self.env.intern_ir(&fptr);
                        self.emit(InstructionV2::ConstFunc {
                            ty: ir_ty,
                            function: fidx,
                        });
                        return Ok(fptr);
                    }
                }
                Err(c11_error(
                    self.file,
                    span.clone(),
                    "E-C11-DECLARATION",
                    "type_check",
                    format!("unknown identifier {name}"),
                ))
            }
            Expr::AddrOf(inner, span) => self.lower_addr_of(inner, span),
            Expr::Deref(inner, span) => {
                let pty = self.lower_expr(inner)?;
                match pty {
                    C11Type::Pointer { ref target, quals } => {
                        if **target == C11Type::Void {
                            return Err(c11_error(
                                self.file,
                                span.clone(),
                                "E-TYPE-INCOMPLETE",
                                "type_check",
                                "cannot dereference void*",
                            ));
                        }
                        let ptr_ir = self.env.intern_ir(&pty);
                        self.emit(InstructionV2::LoadPtrAt {
                            ptr_ty: ptr_ir,
                            volatile: quals.is_volatile,
                            atomic: quals.is_atomic,
                            source: self.span(span),
                        });
                        Ok((**target).clone())
                    }
                    C11Type::FuncPtr { .. } => Ok(pty),
                    _ => Err(c11_error(
                        self.file,
                        span.clone(),
                        "E-TYPE-OPERATOR",
                        "type_check",
                        "cannot dereference non-pointer type",
                    )),
                }
            }
            Expr::Arrow(_, _, span) => {
                let fptr_ty = self.lower_addr_of(expr, span)?;
                let C11Type::Pointer {
                    ref target, quals, ..
                } = fptr_ty
                else {
                    unreachable!()
                };
                let fptr_ir = self.env.intern_ir(&fptr_ty);
                self.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: fptr_ir,
                    volatile: quals.is_volatile,
                    atomic: quals.is_atomic,
                    source: self.span(span),
                });
                Ok((**target).clone())
            }
            Expr::Field(base, fname, span) => {
                if let Expr::Var(vname, _) = base.as_ref() {
                    if let Some(loc) = self.find_local(vname) {
                        if loc.is_stack_cell && matches!(loc.ty, C11Type::Union(_)) {
                            let fptr_ty = self.lower_addr_of(expr, span)?;
                            let C11Type::Pointer { ref target, .. } = fptr_ty else {
                                unreachable!()
                            };
                            let fptr_ir = self.env.intern_ir(&fptr_ty);
                            self.emit(InstructionV2::LoadPtrAt {
                                ptr_ty: fptr_ir,
                                volatile: false,
                                atomic: false,
                                source: self.span(span),
                            });
                            return Ok((**target).clone());
                        }
                    }
                }
                let base_ty = self.lower_expr(base)?;
                match base_ty {
                    C11Type::Struct(sid) => {
                        let sdef = &self.env.structs[sid];
                        let Some((fidx, fdef)) = sdef
                            .fields
                            .iter()
                            .enumerate()
                            .find(|(_, f)| f.name == *fname)
                        else {
                            return Err(c11_error(
                                self.file,
                                span.clone(),
                                "E-TYPE-UNKNOWN-FIELD",
                                "type_check",
                                format!("struct {} has no field {fname}", sdef.name),
                            ));
                        };
                        let ir_ty = sdef.ir_id;
                        let fty = fdef.ty.clone();
                        self.emit(InstructionV2::ProjectField {
                            ty: ir_ty,
                            field_idx: fidx,
                        });
                        Ok(fty)
                    }
                    C11Type::Union(uid) => {
                        let udef = &self.env.unions[uid];
                        let Some((fidx, (_, fty))) = udef
                            .fields
                            .iter()
                            .enumerate()
                            .find(|(_, (n, _))| n == fname)
                        else {
                            return Err(c11_error(
                                self.file,
                                span.clone(),
                                "E-TYPE-UNKNOWN-FIELD",
                                "type_check",
                                format!("union {} has no field {fname}", udef.name),
                            ));
                        };
                        let ir_ty = udef.ir_id;
                        let fty = fty.clone();
                        self.emit(InstructionV2::ReadUnionFieldAt {
                            ty: ir_ty,
                            field_idx: fidx,
                            source: self.span(span),
                        });
                        Ok(fty)
                    }
                    _ => Err(c11_error(
                        self.file,
                        span.clone(),
                        "E-TYPE-UNKNOWN-FIELD",
                        "type_check",
                        format!("cannot access field {fname} on non-struct/union type"),
                    )),
                }
            }
            Expr::Index(base, idx_expr, span) => {
                let is_vla_or_ptr = if let Expr::Var(name, _) = base.as_ref() {
                    self.find_local(name)
                        .is_some_and(|l| matches!(l.ty, C11Type::Pointer { .. } | C11Type::Vla(_)))
                } else {
                    false
                };
                if is_vla_or_ptr {
                    let elem_ptr = self.lower_addr_of(expr, span)?;
                    let C11Type::Pointer {
                        ref target, quals, ..
                    } = elem_ptr
                    else {
                        unreachable!()
                    };
                    let ptr_ir = self.env.intern_ir(&elem_ptr);
                    self.emit(InstructionV2::LoadPtrAt {
                        ptr_ty: ptr_ir,
                        volatile: quals.is_volatile,
                        atomic: quals.is_atomic,
                        source: self.span(span),
                    });
                    return Ok((**target).clone());
                }

                let base_ty = self.lower_expr(base)?;
                match base_ty.clone() {
                    C11Type::Array(elem_ty, len) => {
                        if let Some(cidx) = idx_expr.const_int_value(self.env) {
                            if cidx < 0 || (cidx as u128) >= u128::from(len) {
                                return Err(c11_error(
                                    self.file,
                                    idx_expr.span(),
                                    "E-TYPE-ARRAY-BOUNDS",
                                    "type_check",
                                    format!(
                                        "constant index {cidx} out of bounds for array length {len}"
                                    ),
                                ));
                            }
                        }
                        let idx_ty = self.lower_expr(idx_expr)?;
                        if !idx_ty.is_integer() {
                            return Err(c11_error(
                                self.file,
                                idx_expr.span(),
                                "E-TYPE-INDEX",
                                "type_check",
                                "array index must have integer type",
                            ));
                        }
                        if matches!(idx_ty, C11Type::Enum(_)) {
                            let under = self.env.unwrap_enum(&idx_ty).clone();
                            self.emit_unwrap_enum(&idx_ty, &under);
                        }
                        let arr_ir = self.env.intern_ir(&base_ty);
                        self.emit(InstructionV2::IndexArrayAt {
                            ty: arr_ir,
                            source: self.span(&idx_expr.span()),
                        });
                        Ok(*elem_ty)
                    }
                    C11Type::Pointer { target, quals } => {
                        if *target == C11Type::Void {
                            return Err(c11_error(
                                self.file,
                                span.clone(),
                                "E-TYPE-PTR-ARITH",
                                "type_check",
                                "cannot subscript void*",
                            ));
                        }
                        let ptr_ir = self.env.intern_ir(&base_ty);
                        let idx_ty = self.lower_expr(idx_expr)?;
                        if !idx_ty.is_integer() {
                            return Err(c11_error(
                                self.file,
                                idx_expr.span(),
                                "E-TYPE-INDEX",
                                "type_check",
                                "pointer subscript index must be integer",
                            ));
                        }
                        self.emit(InstructionV2::PtrAddAt {
                            ptr_ty: ptr_ir,
                            source: self.span(&idx_expr.span()),
                        });
                        self.emit(InstructionV2::LoadPtrAt {
                            ptr_ty: ptr_ir,
                            volatile: quals.is_volatile,
                            atomic: quals.is_atomic,
                            source: self.span(span),
                        });
                        Ok(*target)
                    }
                    _ => Err(c11_error(
                        self.file,
                        span.clone(),
                        "E-TYPE-INDEX",
                        "type_check",
                        "subscript requires an array or pointer operand",
                    )),
                }
            }
            Expr::Cast(target, inner, span) => {
                let src_ty = self.lower_expr(inner)?;
                if *target == C11Type::Void {
                    if src_ty != C11Type::Void {
                        self.emit(InstructionV2::Drop);
                    }
                    return Ok(C11Type::Void);
                }
                if src_ty == C11Type::Void {
                    return Err(c11_error(
                        self.file,
                        span.clone(),
                        "E-TYPE-CONVERSION",
                        "type_check",
                        "cannot convert void expression to scalar type",
                    ));
                }
                self.emit_explicit_cast(&src_ty, target, span)?;
                Ok(target.clone())
            }
            Expr::Unary(op, inner, span) => self.lower_unary(*op, inner, span),
            Expr::Binary(BinOp::And, l, r, span) => self.lower_logical(l, r, false, span),
            Expr::Binary(BinOp::Or, l, r, span) => self.lower_logical(l, r, true, span),
            Expr::Binary(op, l, r, span) => self.lower_binary(*op, l, r, span),
            Expr::Ternary(cond, yes, no, span) => self.lower_ternary(cond, yes, no, span),
            Expr::Assign(lhs, compound, rhs, span) => {
                self.lower_assignment(lhs, *compound, rhs, span)
            }
            Expr::Call(callee, args, span) => self.lower_call(callee, args, span),
        }
    }

    fn lower_assignment(
        &mut self,
        lhs: &Expr,
        compound: Option<BinOp>,
        rhs: &Expr,
        span: &Range<usize>,
    ) -> C11Result<C11Type> {
        let use_mem_store = match lhs {
            Expr::Deref(..) | Expr::Arrow(..) => true,
            Expr::Var(name, _) => self.find_local(name).is_some_and(|l| l.is_stack_cell),
            Expr::Field(base, _, _) | Expr::Index(base, _, _) => self.lvalue_root_uses_memory(base),
            _ => false,
        };

        if use_mem_store {
            let ptr_ty = self.lower_addr_of(lhs, span)?;
            let C11Type::Pointer {
                ref target, quals, ..
            } = ptr_ty
            else {
                unreachable!()
            };
            if quals.is_const {
                return Err(c11_error(
                    self.file,
                    lhs.span(),
                    "E-TYPE-CONST-ASSIGN",
                    "type_check",
                    "cannot assign to const-qualified lvalue",
                ));
            }
            let ptr_ir = self.env.intern_ir(&ptr_ty);
            let ptr_slot = self.alloc_slot(&ptr_ty, lhs.span())?;
            self.emit(InstructionV2::StoreLocal(ptr_slot));

            let leaf_ty = (**target).clone();
            if let Some(op) = compound {
                let res_ty = self.lower_binary(op, lhs, rhs, span)?;
                self.emit_implicit_convert(&res_ty, &leaf_ty, span)?;
            } else {
                let rty = self.lower_expr(rhs)?;
                self.emit_implicit_convert(&rty, &leaf_ty, span)?;
            }
            let val_slot = self.alloc_slot(&leaf_ty, span.clone())?;
            self.emit(InstructionV2::StoreLocal(val_slot));
            self.emit(InstructionV2::LoadLocal(ptr_slot));
            self.emit(InstructionV2::LoadLocal(val_slot));
            self.emit(InstructionV2::StorePtrAt {
                ptr_ty: ptr_ir,
                volatile: quals.is_volatile,
                atomic: quals.is_atomic,
                source: self.span(span),
            });
            self.emit(InstructionV2::LoadLocal(val_slot));
            return Ok(leaf_ty);
        }

        let (root_local, steps, leaf_ty) = self.decompose_value_lvalue(lhs)?;
        if root_local.quals.is_const {
            return Err(c11_error(
                self.file,
                lhs.span(),
                "E-TYPE-CONST-ASSIGN",
                "type_check",
                "cannot assign to const-qualified variable",
            ));
        }
        if let Some(op) = compound {
            let res_ty = self.lower_binary(op, lhs, rhs, span)?;
            self.emit_implicit_convert(&res_ty, &leaf_ty, span)?;
        } else {
            let rty = self.lower_expr(rhs)?;
            self.emit_implicit_convert(&rty, &leaf_ty, span)?;
        }
        let val_slot = self.alloc_slot(&leaf_ty, span.clone())?;
        self.emit(InstructionV2::StoreLocal(val_slot));

        if steps.is_empty() {
            self.emit(InstructionV2::LoadLocal(val_slot));
            self.emit(InstructionV2::StoreLocal(root_local.slot));
            self.emit(InstructionV2::LoadLocal(val_slot));
            return Ok(leaf_ty);
        }

        let mut containers: Vec<usize> = Vec::with_capacity(steps.len());
        self.emit(InstructionV2::LoadLocal(root_local.slot));
        let mut cur_slot = self.alloc_slot(&root_local.ty, span.clone())?;
        self.emit(InstructionV2::StoreLocal(cur_slot));
        containers.push(cur_slot);
        for step in &steps[..steps.len() - 1] {
            self.emit(InstructionV2::LoadLocal(cur_slot));
            let next_ty = match step {
                LvalueStep::Field(sty, fidx) => {
                    let C11Type::Struct(sid) = sty else {
                        unreachable!()
                    };
                    let ir_ty = self.env.structs[*sid].ir_id;
                    let fty = self.env.structs[*sid].fields[*fidx].ty.clone();
                    self.emit(InstructionV2::ProjectField {
                        ty: ir_ty,
                        field_idx: *fidx,
                    });
                    fty
                }
                LvalueStep::UnionField(uty, fidx, uspan) => {
                    let C11Type::Union(uid) = uty else {
                        unreachable!()
                    };
                    let ir_ty = self.env.unions[*uid].ir_id;
                    let fty = self.env.unions[*uid].fields[*fidx].1.clone();
                    self.emit(InstructionV2::ReadUnionFieldAt {
                        ty: ir_ty,
                        field_idx: *fidx,
                        source: self.span(uspan),
                    });
                    fty
                }
                LvalueStep::Index(aty, idx_slot, ispan) => {
                    let C11Type::Array(elem_ty, _) = aty else {
                        unreachable!()
                    };
                    let arr_ir = self.env.intern_ir(aty);
                    self.emit(InstructionV2::LoadLocal(*idx_slot));
                    self.emit(InstructionV2::IndexArrayAt {
                        ty: arr_ir,
                        source: self.span(ispan),
                    });
                    (**elem_ty).clone()
                }
            };
            cur_slot = self.alloc_slot(&next_ty, span.clone())?;
            self.emit(InstructionV2::StoreLocal(cur_slot));
            containers.push(cur_slot);
        }

        let mut updated_slot = val_slot;
        for (container_slot, step) in containers.into_iter().zip(steps).rev() {
            let new_container_ty = match step {
                LvalueStep::Field(sty, fidx) => {
                    let C11Type::Struct(sid) = &sty else {
                        unreachable!()
                    };
                    let ir_ty = self.env.structs[*sid].ir_id;
                    self.emit(InstructionV2::LoadLocal(container_slot));
                    self.emit(InstructionV2::LoadLocal(updated_slot));
                    self.emit(InstructionV2::SetField {
                        ty: ir_ty,
                        field_idx: fidx,
                    });
                    sty
                }
                LvalueStep::UnionField(uty, fidx, uspan) => {
                    let C11Type::Union(uid) = &uty else {
                        unreachable!()
                    };
                    let ir_ty = self.env.unions[*uid].ir_id;
                    self.emit(InstructionV2::LoadLocal(container_slot));
                    self.emit(InstructionV2::LoadLocal(updated_slot));
                    self.emit(InstructionV2::WriteUnionFieldAt {
                        ty: ir_ty,
                        field_idx: fidx,
                        source: self.span(&uspan),
                    });
                    uty
                }
                LvalueStep::Index(aty, idx_slot, ispan) => {
                    let arr_ir = self.env.intern_ir(&aty);
                    self.emit(InstructionV2::LoadLocal(container_slot));
                    self.emit(InstructionV2::LoadLocal(idx_slot));
                    self.emit(InstructionV2::LoadLocal(updated_slot));
                    self.emit(InstructionV2::SetArrayElemAt {
                        ty: arr_ir,
                        source: self.span(&ispan),
                    });
                    aty
                }
            };
            updated_slot = self.alloc_slot(&new_container_ty, span.clone())?;
            self.emit(InstructionV2::StoreLocal(updated_slot));
        }
        self.emit(InstructionV2::LoadLocal(updated_slot));
        self.emit(InstructionV2::StoreLocal(root_local.slot));
        self.emit(InstructionV2::LoadLocal(val_slot));
        Ok(leaf_ty)
    }

    fn lvalue_root_uses_memory(&self, expr: &Expr) -> bool {
        match expr {
            Expr::Deref(..) | Expr::Arrow(..) => true,
            Expr::Var(name, _) => self.find_local(name).is_some_and(|l| {
                l.is_stack_cell || matches!(l.ty, C11Type::Pointer { .. } | C11Type::Vla(_))
            }),
            Expr::Field(b, _, _) | Expr::Index(b, _, _) => self.lvalue_root_uses_memory(b),
            _ => false,
        }
    }

    fn decompose_value_lvalue(
        &mut self,
        expr: &Expr,
    ) -> C11Result<(Local, Vec<LvalueStep>, C11Type)> {
        match expr {
            Expr::Var(name, span) => {
                let loc = self.lookup_local(name, span)?;
                if let Some(facts) = self.facts.as_deref_mut() {
                    facts.local(self.file, span, &loc.declaration);
                }
                let ty = loc.ty.clone();
                Ok((loc, Vec::new(), ty))
            }
            Expr::Field(base, fname, span) => {
                let (root, mut steps, base_ty) = self.decompose_value_lvalue(base)?;
                match base_ty.clone() {
                    C11Type::Struct(sid) => {
                        let sdef = &self.env.structs[sid];
                        let Some((fidx, fdef)) = sdef
                            .fields
                            .iter()
                            .enumerate()
                            .find(|(_, f)| f.name == *fname)
                        else {
                            return Err(c11_error(
                                self.file,
                                span.clone(),
                                "E-TYPE-UNKNOWN-FIELD",
                                "type_check",
                                format!("struct {} has no field {fname}", sdef.name),
                            ));
                        };
                        let fty = fdef.ty.clone();
                        steps.push(LvalueStep::Field(base_ty, fidx));
                        Ok((root, steps, fty))
                    }
                    C11Type::Union(uid) => {
                        let udef = &self.env.unions[uid];
                        let Some((fidx, (_, fty))) = udef
                            .fields
                            .iter()
                            .enumerate()
                            .find(|(_, (n, _))| n == fname)
                        else {
                            return Err(c11_error(
                                self.file,
                                span.clone(),
                                "E-TYPE-UNKNOWN-FIELD",
                                "type_check",
                                format!("union {} has no field {fname}", udef.name),
                            ));
                        };
                        let fty = fty.clone();
                        steps.push(LvalueStep::UnionField(base_ty, fidx, span.clone()));
                        Ok((root, steps, fty))
                    }
                    _ => Err(c11_error(
                        self.file,
                        span.clone(),
                        "E-TYPE-UNKNOWN-FIELD",
                        "type_check",
                        format!("cannot assign field {fname} on non-struct/union"),
                    )),
                }
            }
            Expr::Index(base, idx_expr, span) => {
                let (root, mut steps, base_ty) = self.decompose_value_lvalue(base)?;
                let C11Type::Array(elem_ty, len) = base_ty.clone() else {
                    return Err(c11_error(
                        self.file,
                        span.clone(),
                        "E-TYPE-INDEX",
                        "type_check",
                        "cannot index non-array lvalue",
                    ));
                };
                if let Some(cidx) = idx_expr.const_int_value(self.env) {
                    if cidx < 0 || (cidx as u128) >= u128::from(len) {
                        return Err(c11_error(
                            self.file,
                            idx_expr.span(),
                            "E-TYPE-ARRAY-BOUNDS",
                            "type_check",
                            format!("constant index {cidx} out of bounds for array length {len}"),
                        ));
                    }
                }
                let idx_ty = self.lower_expr(idx_expr)?;
                if !idx_ty.is_integer() {
                    return Err(c11_error(
                        self.file,
                        idx_expr.span(),
                        "E-TYPE-INDEX",
                        "type_check",
                        "array index must be integer",
                    ));
                }
                let stored_idx_ty = if matches!(idx_ty, C11Type::Enum(_)) {
                    let under = self.env.unwrap_enum(&idx_ty).clone();
                    self.emit_unwrap_enum(&idx_ty, &under);
                    under
                } else {
                    idx_ty
                };
                let idx_slot = self.alloc_slot(&stored_idx_ty, idx_expr.span())?;
                self.emit(InstructionV2::StoreLocal(idx_slot));
                steps.push(LvalueStep::Index(base_ty, idx_slot, idx_expr.span()));
                Ok((root, steps, *elem_ty))
            }
            _ => Err(c11_error(
                self.file,
                expr.span(),
                "E-C11-LVALUE",
                "type_check",
                "left-hand side of assignment must be a modifiable lvalue",
            )),
        }
    }

    fn lower_unary(
        &mut self,
        op: UnaryOp,
        inner: &Expr,
        span: &Range<usize>,
    ) -> C11Result<C11Type> {
        let src_ty = self.lower_expr(inner)?;
        match op {
            UnaryOp::Plus => {
                if !src_ty.is_arithmetic() {
                    return Err(c11_error(
                        self.file,
                        span.clone(),
                        "E-TYPE-OPERATOR",
                        "type_check",
                        "unary '+' requires arithmetic operand",
                    ));
                }
                let promoted = if src_ty.is_integer() {
                    src_ty.integer_promotion(self.env)
                } else {
                    src_ty.clone()
                };
                self.emit_implicit_convert(&src_ty, &promoted, span)?;
                Ok(promoted)
            }
            UnaryOp::Neg => {
                if !src_ty.is_arithmetic() {
                    return Err(c11_error(
                        self.file,
                        span.clone(),
                        "E-TYPE-OPERATOR",
                        "type_check",
                        "unary '-' requires arithmetic operand",
                    ));
                }
                let promoted = if src_ty.is_integer() {
                    src_ty.integer_promotion(self.env)
                } else {
                    src_ty.clone()
                };
                self.emit_implicit_convert(&src_ty, &promoted, span)?;
                self.emit_unary_arith(&promoted, IntOp::Neg, FloatOp::Neg, ComplexOp::Neg, span);
                Ok(promoted)
            }
            UnaryOp::BitNot => {
                if !src_ty.is_integer() {
                    return Err(c11_error(
                        self.file,
                        span.clone(),
                        "E-TYPE-OPERATOR",
                        "type_check",
                        "unary '~' requires integer operand",
                    ));
                }
                let promoted = src_ty.integer_promotion(self.env);
                self.emit_implicit_convert(&src_ty, &promoted, span)?;
                let ir_ty = self.env.intern_ir(&promoted);
                let ovf = self.int_overflow(&promoted);
                self.emit(InstructionV2::IntOpAt {
                    ty: ir_ty,
                    op: IntOp::BitNot,
                    overflow: ovf,
                    source: self.span(span),
                });
                Ok(promoted)
            }
            UnaryOp::Not => {
                self.emit_scalar_to_bool(&src_ty, span)?;
                self.emit(InstructionV2::Not);
                let bool_id = self.env.table.bool_id();
                let i32_id = self.env.table.i32_id();
                self.emit(InstructionV2::CastAt {
                    from: bool_id,
                    to: i32_id,
                    mode: CastMode::BoolToInt,
                    source: self.span(span),
                });
                Ok(C11Type::Int)
            }
            UnaryOp::Real | UnaryOp::Imag => {
                if let Some(real_ty) = src_ty.complex_real_type() {
                    let cop = if matches!(op, UnaryOp::Real) {
                        ComplexOp::Real
                    } else {
                        ComplexOp::Imag
                    };
                    let ir_ty = self.env.intern_ir(&src_ty);
                    self.emit(InstructionV2::ComplexOpAt {
                        ty: ir_ty,
                        op: cop,
                        source: self.span(span),
                    });
                    Ok(real_ty)
                } else if src_ty.is_arithmetic() {
                    if matches!(op, UnaryOp::Imag) {
                        self.emit(InstructionV2::Drop);
                        let ir_ty = self.env.intern_ir(&src_ty);
                        self.emit(InstructionV2::ZeroInit(ir_ty));
                    }
                    Ok(src_ty)
                } else {
                    Err(c11_error(
                        self.file,
                        span.clone(),
                        "E-TYPE-OPERATOR",
                        "type_check",
                        "__real__/__imag__ requires arithmetic operand",
                    ))
                }
            }
        }
    }

    fn lower_binary(
        &mut self,
        op: BinOp,
        left: &Expr,
        right: &Expr,
        span: &Range<usize>,
    ) -> C11Result<C11Type> {
        let lty = self.lower_expr(left)?;
        let spilled_left = if self.current.is_some() && right.can_branch() {
            let slot = self.alloc_slot(&lty, left.span())?;
            self.emit(InstructionV2::StoreLocal(slot));
            Some(slot)
        } else {
            None
        };
        let rty = self.lower_expr(right)?;
        let spilled_right = if spilled_left.is_some() {
            let slot = self.alloc_slot(&rty, right.span())?;
            self.emit(InstructionV2::StoreLocal(slot));
            Some(slot)
        } else {
            None
        };

        if matches!(lty, C11Type::Pointer { .. }) || matches!(rty, C11Type::Pointer { .. }) {
            if let (Some(sl), Some(sr)) = (spilled_left, spilled_right) {
                self.emit(InstructionV2::LoadLocal(sl));
                self.emit(InstructionV2::LoadLocal(sr));
            }
            match op {
                BinOp::Add if matches!(lty, C11Type::Pointer { .. }) && rty.is_integer() => {
                    if matches!(&lty, C11Type::Pointer { target, .. } if **target == C11Type::Void)
                    {
                        return Err(c11_error(
                            self.file,
                            span.clone(),
                            "E-TYPE-PTR-ARITH",
                            "type_check",
                            "pointer arithmetic is disallowed on void*",
                        ));
                    }
                    let pir = self.env.intern_ir(&lty);
                    self.emit(InstructionV2::PtrAddAt {
                        ptr_ty: pir,
                        source: self.span(span),
                    });
                    return Ok(lty);
                }
                BinOp::Sub if matches!(lty, C11Type::Pointer { .. }) && rty.is_integer() => {
                    if matches!(&lty, C11Type::Pointer { target, .. } if **target == C11Type::Void)
                    {
                        return Err(c11_error(
                            self.file,
                            span.clone(),
                            "E-TYPE-PTR-ARITH",
                            "type_check",
                            "pointer arithmetic is disallowed on void*",
                        ));
                    }
                    let pir = self.env.intern_ir(&lty);
                    let r_ir = self.env.intern_ir(&rty);
                    let i64_id = self.env.table.i64_id();
                    if r_ir != i64_id {
                        self.emit(InstructionV2::CastAt {
                            from: r_ir,
                            to: i64_id,
                            mode: CastMode::IntToInt,
                            source: self.span(&right.span()),
                        });
                    }
                    self.emit(InstructionV2::IntOpAt {
                        ty: i64_id,
                        op: IntOp::Neg,
                        overflow: OverflowMode::Checked,
                        source: self.span(span),
                    });
                    self.emit(InstructionV2::PtrAddAt {
                        ptr_ty: pir,
                        source: self.span(span),
                    });
                    return Ok(lty);
                }
                BinOp::Sub
                    if matches!(lty, C11Type::Pointer { .. })
                        && matches!(rty, C11Type::Pointer { .. }) =>
                {
                    if matches!(&lty, C11Type::Pointer { target, .. } if **target == C11Type::Void)
                    {
                        return Err(c11_error(
                            self.file,
                            span.clone(),
                            "E-TYPE-PTR-ARITH",
                            "type_check",
                            "cannot subtract void* pointers",
                        ));
                    }
                    let pir = self.env.intern_ir(&lty);
                    let rir = self.env.intern_ir(&rty);
                    if pir != rir {
                        self.emit(InstructionV2::CastAt {
                            from: rir,
                            to: pir,
                            mode: CastMode::PtrToPtr,
                            source: self.span(span),
                        });
                    }
                    self.emit(InstructionV2::PtrDiffAt {
                        ptr_ty: pir,
                        source: self.span(span),
                    });
                    return Ok(C11Type::Long);
                }
                BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                    let pir = self.env.intern_ir(&lty);
                    let rir = self.env.intern_ir(&rty);
                    if pir != rir {
                        self.emit(InstructionV2::CastAt {
                            from: rir,
                            to: pir,
                            mode: CastMode::PtrToPtr,
                            source: self.span(span),
                        });
                    }
                    let cmp = match op {
                        BinOp::Eq => CompareOpV2::Eq,
                        BinOp::Ne => CompareOpV2::Ne,
                        BinOp::Lt => CompareOpV2::Lt,
                        BinOp::Le => CompareOpV2::Le,
                        BinOp::Gt => CompareOpV2::Gt,
                        BinOp::Ge => CompareOpV2::Ge,
                        _ => unreachable!(),
                    };
                    let bool_id = self.env.table.bool_id();
                    let i32_id = self.env.table.i32_id();
                    self.emit(InstructionV2::CompareAt {
                        ty: pir,
                        op: cmp,
                        source: self.span(span),
                    });
                    self.emit(InstructionV2::CastAt {
                        from: bool_id,
                        to: i32_id,
                        mode: CastMode::BoolToInt,
                        source: self.span(span),
                    });
                    return Ok(C11Type::Int);
                }
                _ => {
                    return Err(c11_error(
                        self.file,
                        span.clone(),
                        "E-TYPE-PTR-ARITH",
                        "type_check",
                        "invalid binary operator on pointer operands",
                    ));
                }
            }
        }

        if matches!(op, BinOp::Shl | BinOp::Shr) {
            if !lty.is_integer() || !rty.is_integer() {
                return Err(c11_error(
                    self.file,
                    span.clone(),
                    "E-TYPE-OPERATOR",
                    "type_check",
                    "shift requires integer operands",
                ));
            }
            let pl = lty.integer_promotion(self.env);
            let pr = rty.integer_promotion(self.env);
            let r_tmp = if let Some(sr) = spilled_right {
                sr
            } else {
                let s = self.alloc_slot(&rty, right.span())?;
                self.emit(InstructionV2::StoreLocal(s));
                s
            };
            if let Some(sl) = spilled_left {
                self.emit(InstructionV2::LoadLocal(sl));
            }
            self.emit_implicit_convert(&lty, &pl, &left.span())?;
            self.emit(InstructionV2::LoadLocal(r_tmp));
            self.emit_implicit_convert(&rty, &pr, &right.span())?;
            let ir_ty = self.env.intern_ir(&pl);
            let ovf = self.int_overflow(&pl);
            self.emit(InstructionV2::IntOpAt {
                ty: ir_ty,
                op: if op == BinOp::Shl {
                    IntOp::Shl
                } else {
                    IntOp::Shr
                },
                overflow: ovf,
                source: self.span(span),
            });
            return Ok(pl);
        }

        if matches!(
            op,
            BinOp::Rem | BinOp::BitAnd | BinOp::BitXor | BinOp::BitOr
        ) && (!lty.is_integer() || !rty.is_integer())
        {
            return Err(c11_error(
                self.file,
                span.clone(),
                "E-TYPE-OPERATOR",
                "type_check",
                "operator requires integer operands",
            ));
        }
        if !lty.is_arithmetic() || !rty.is_arithmetic() {
            return Err(c11_error(
                self.file,
                span.clone(),
                "E-TYPE-OPERATOR",
                "type_check",
                "operator requires arithmetic operands",
            ));
        }

        let common = C11Type::usual_arith_conv(&lty, &rty, self.env);
        if matches!(op, BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge) && common.is_complex() {
            return Err(c11_error(
                self.file,
                span.clone(),
                "E-TYPE-OPERATOR",
                "type_check",
                "ordering comparison is not defined on complex numbers",
            ));
        }

        if let (Some(sl), Some(sr)) = (spilled_left, spilled_right) {
            self.emit(InstructionV2::LoadLocal(sl));
            self.emit_implicit_convert(&lty, &common, &left.span())?;
            self.emit(InstructionV2::LoadLocal(sr));
            self.emit_implicit_convert(&rty, &common, &right.span())?;
        } else if lty != common {
            let sr = self.alloc_slot(&rty, right.span())?;
            self.emit(InstructionV2::StoreLocal(sr));
            self.emit_implicit_convert(&lty, &common, &left.span())?;
            self.emit(InstructionV2::LoadLocal(sr));
            self.emit_implicit_convert(&rty, &common, &right.span())?;
        } else {
            self.emit_implicit_convert(&rty, &common, &right.span())?;
        }

        match op {
            BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                let cmp = match op {
                    BinOp::Eq => CompareOpV2::Eq,
                    BinOp::Ne => CompareOpV2::Ne,
                    BinOp::Lt => CompareOpV2::Lt,
                    BinOp::Le => CompareOpV2::Le,
                    BinOp::Gt => CompareOpV2::Gt,
                    BinOp::Ge => CompareOpV2::Ge,
                    _ => unreachable!(),
                };
                let ir_ty = self.env.intern_ir(&common);
                let bool_id = self.env.table.bool_id();
                let i32_id = self.env.table.i32_id();
                self.emit(InstructionV2::CompareAt {
                    ty: ir_ty,
                    op: cmp,
                    source: self.span(span),
                });
                self.emit(InstructionV2::CastAt {
                    from: bool_id,
                    to: i32_id,
                    mode: CastMode::BoolToInt,
                    source: self.span(span),
                });
                Ok(C11Type::Int)
            }
            _ => {
                let ir_ty = self.env.intern_ir(&common);
                if common.is_complex() {
                    let cop = match op {
                        BinOp::Add => ComplexOp::Add,
                        BinOp::Sub => ComplexOp::Sub,
                        BinOp::Mul => ComplexOp::Mul,
                        BinOp::Div => ComplexOp::Div,
                        _ => unreachable!(),
                    };
                    self.emit(InstructionV2::ComplexOpAt {
                        ty: ir_ty,
                        op: cop,
                        source: self.span(span),
                    });
                } else if common.is_real_float() {
                    let fop = match op {
                        BinOp::Add => FloatOp::Add,
                        BinOp::Sub => FloatOp::Sub,
                        BinOp::Mul => FloatOp::Mul,
                        BinOp::Div => FloatOp::Div,
                        _ => unreachable!(),
                    };
                    self.emit(InstructionV2::FloatOpAt {
                        ty: ir_ty,
                        op: fop,
                        source: self.span(span),
                    });
                } else {
                    let iop = match op {
                        BinOp::Add => IntOp::Add,
                        BinOp::Sub => IntOp::Sub,
                        BinOp::Mul => IntOp::Mul,
                        BinOp::Div => IntOp::Div,
                        BinOp::Rem => IntOp::Rem,
                        BinOp::BitAnd => IntOp::BitAnd,
                        BinOp::BitXor => IntOp::BitXor,
                        BinOp::BitOr => IntOp::BitOr,
                        _ => unreachable!(),
                    };
                    let ovf = self.int_overflow(&common);
                    self.emit(InstructionV2::IntOpAt {
                        ty: ir_ty,
                        op: iop,
                        overflow: ovf,
                        source: self.span(span),
                    });
                }
                Ok(common)
            }
        }
    }

    fn lower_logical(
        &mut self,
        left: &Expr,
        right: &Expr,
        short_val: bool,
        span: &Range<usize>,
    ) -> C11Result<C11Type> {
        self.lower_condition(left)?;
        if self.current.is_none() {
            let rty = self.lower_expr(right)?;
            self.emit_scalar_to_bool(&rty, &right.span())?;
            return Ok(C11Type::Int);
        }
        let slot = self.alloc_slot(&C11Type::Int, span.clone())?;
        let (yes, no) = self.branch();
        let (skip, eval) = if short_val { (yes, no) } else { (no, yes) };
        let join = self.new_block();
        let i32_id = self.env.table.i32_id();
        let bool_id = self.env.table.bool_id();
        self.current = skip;
        self.emit(InstructionV2::ConstInt {
            ty: i32_id,
            bits: u64::from(short_val),
        });
        self.emit(InstructionV2::StoreLocal(slot));
        self.jump(Some(join));

        self.current = eval;
        self.lower_condition(right)?;
        self.emit(InstructionV2::CastAt {
            from: bool_id,
            to: i32_id,
            mode: CastMode::BoolToInt,
            source: self.span(&right.span()),
        });
        self.emit(InstructionV2::StoreLocal(slot));
        self.jump(Some(join));

        self.current = Some(join);
        self.emit(InstructionV2::LoadLocal(slot));
        Ok(C11Type::Int)
    }

    fn lower_ternary(
        &mut self,
        cond: &Expr,
        yes_expr: &Expr,
        no_expr: &Expr,
        span: &Range<usize>,
    ) -> C11Result<C11Type> {
        self.lower_condition(cond)?;
        let (yes_blk, no_blk) = self.branch();
        let join = self.current_or_new(yes_blk.or(no_blk));
        self.current = yes_blk;
        let y_ty = self.lower_expr(yes_expr)?;
        let y_slot = if y_ty != C11Type::Void && self.current.is_some() {
            let s = self.alloc_slot(&y_ty, yes_expr.span())?;
            self.emit(InstructionV2::StoreLocal(s));
            Some(s)
        } else {
            None
        };
        let y_end = self.current;

        self.current = no_blk;
        let n_ty = self.lower_expr(no_expr)?;
        let n_slot = if n_ty != C11Type::Void && self.current.is_some() {
            let s = self.alloc_slot(&n_ty, no_expr.span())?;
            self.emit(InstructionV2::StoreLocal(s));
            Some(s)
        } else {
            None
        };
        let n_end = self.current;

        let res_ty = if y_ty == C11Type::Void && n_ty == C11Type::Void {
            C11Type::Void
        } else if y_ty.is_arithmetic() && n_ty.is_arithmetic() {
            C11Type::usual_arith_conv(&y_ty, &n_ty, self.env)
        } else if c11_types_compatible(&y_ty, &n_ty, self.env) {
            y_ty.clone()
        } else {
            return Err(c11_error(
                self.file,
                span.clone(),
                "E-TYPE-OPERATOR",
                "type_check",
                "incompatible branches in ternary expression",
            ));
        };

        if res_ty == C11Type::Void {
            if let Some(yb) = y_end {
                self.current = Some(yb);
                self.jump(join);
            }
            if let Some(nb) = n_end {
                self.current = Some(nb);
                self.jump(join);
            }
            self.current = join;
            return Ok(C11Type::Void);
        }

        let res_slot = self.alloc_slot_at_entry(&res_ty, span.clone())?;
        if let (Some(yb), Some(ys)) = (y_end, y_slot) {
            self.current = Some(yb);
            self.emit(InstructionV2::LoadLocal(ys));
            self.emit_implicit_convert(&y_ty, &res_ty, &yes_expr.span())?;
            self.emit(InstructionV2::StoreLocal(res_slot));
            self.jump(join);
        }
        if let (Some(nb), Some(ns)) = (n_end, n_slot) {
            self.current = Some(nb);
            self.emit(InstructionV2::LoadLocal(ns));
            self.emit_implicit_convert(&n_ty, &res_ty, &no_expr.span())?;
            self.emit(InstructionV2::StoreLocal(res_slot));
            self.jump(join);
        }
        self.current = join;
        self.emit(InstructionV2::LoadLocal(res_slot));
        Ok(res_ty)
    }

    fn lower_call(
        &mut self,
        callee: &Expr,
        args: &[Expr],
        span: &Range<usize>,
    ) -> C11Result<C11Type> {
        if let Expr::Var(name, nspan) = callee {
            if self.find_local(name).is_none() {
                let Some(sig) = self.visible.get(name) else {
                    return Err(c11_error(
                        self.file,
                        nspan.clone(),
                        "E-C11-DECLARATION",
                        "type_check",
                        format!("function {name} is not declared at this point"),
                    ));
                };
                if sig.params.len() != args.len() {
                    let mut err = c11_error(
                        self.file,
                        span.clone(),
                        "E-C11-CALL-TYPE",
                        "type_check",
                        "argument count does not match function declaration",
                    );
                    err.expected = Some(Box::new(sig.params.len().into()));
                    err.actual = Some(Box::new(args.len().into()));
                    if let Some(sp) = self.symbols.spans.get(name) {
                        err.related.push(RelatedSpan {
                            file: sp.file.clone(),
                            start: sp.start,
                            end: sp.end,
                            label: "function declared here".to_owned(),
                        });
                    }
                    return Err(err);
                }
                let Some(&callee_idx) = self.symbols.indices.get(name) else {
                    return Err(c11_error(
                        self.file,
                        span.clone(),
                        "E-C11-UNDEFINED-FUNCTION",
                        "type_check",
                        format!("function {name} has no definition"),
                    ));
                };
                self.lower_call_args(args, &sig.params)?;
                if let Some(facts) = self.facts.as_deref_mut() {
                    facts.call(self.file, nspan, self.function, name);
                }
                self.emit(InstructionV2::CallDirect {
                    function: callee_idx,
                });
                return Ok(sig.return_type.clone());
            }
        }

        let fptr_ty = self.lower_expr(callee)?;
        let C11Type::FuncPtr {
            params,
            return_type,
        } = fptr_ty.clone()
        else {
            return Err(c11_error(
                self.file,
                callee.span(),
                "E-C11-TYPE",
                "type_check",
                "called object is not a function or function pointer",
            ));
        };
        if params.len() != args.len() {
            return Err(c11_error(
                self.file,
                span.clone(),
                "E-C11-CALL-TYPE",
                "type_check",
                "argument count does not match function pointer signature",
            ));
        }
        let fn_slot = self.alloc_slot(&fptr_ty, callee.span())?;
        self.emit(InstructionV2::StoreLocal(fn_slot));
        let mut arg_slots = Vec::with_capacity(args.len());
        for (arg, pty) in args.iter().zip(&params) {
            self.lower_expr_converted(arg, pty)?;
            let s = self.alloc_slot(pty, arg.span())?;
            self.emit(InstructionV2::StoreLocal(s));
            arg_slots.push(s);
        }
        self.emit(InstructionV2::LoadLocal(fn_slot));
        for s in arg_slots {
            self.emit(InstructionV2::LoadLocal(s));
        }
        let func_ir = self.env.intern_ir(&fptr_ty);
        self.emit(InstructionV2::CallIndirectAt {
            func_ty: func_ir,
            source: self.span(span),
        });
        Ok(*return_type)
    }

    fn lower_expr_converted(&mut self, expr: &Expr, expected: &C11Type) -> C11Result<()> {
        if matches!(expected, C11Type::Pointer { .. }) {
            if let Expr::Var(name, vspan) = expr {
                if let Some(loc) = self.find_local(name) {
                    if let C11Type::Array(ref elem, _) = loc.ty {
                        if loc.is_stack_cell {
                            if let Some(facts) = self.facts.as_deref_mut() {
                                facts.local(self.file, vspan, &loc.declaration);
                            }
                            self.emit(InstructionV2::LoadLocal(loc.slot));
                            let arr_ptr_ir = self.env.ptr_ir_for(&loc.ty, Qualifiers::default());
                            let elem_ptr_ty = C11Type::Pointer {
                                target: elem.clone(),
                                quals: loc.quals,
                            };
                            let elem_ptr_ir = self.env.intern_ir(&elem_ptr_ty);
                            self.emit(InstructionV2::CastAt {
                                from: arr_ptr_ir,
                                to: elem_ptr_ir,
                                mode: CastMode::PtrToPtr,
                                source: self.span(vspan),
                            });
                            return self.emit_implicit_convert(&elem_ptr_ty, expected, vspan);
                        }
                    }
                }
            }
        }
        let aty = self.lower_expr(expr)?;
        self.emit_implicit_convert(&aty, expected, &expr.span())
    }

    fn lower_call_args(&mut self, args: &[Expr], param_tys: &[C11Type]) -> C11Result<()> {
        let need_spill = self.current.is_some() && args.iter().skip(1).any(Expr::can_branch);
        if need_spill {
            let mut slots = Vec::with_capacity(args.len());
            for (arg, param_ty) in args.iter().zip(param_tys) {
                self.lower_expr_converted(arg, param_ty)?;
                let slot = self.alloc_slot(param_ty, arg.span())?;
                self.emit(InstructionV2::StoreLocal(slot));
                slots.push(slot);
            }
            for slot in slots {
                self.emit(InstructionV2::LoadLocal(slot));
            }
        } else {
            for (arg, param_ty) in args.iter().zip(param_tys) {
                self.lower_expr_converted(arg, param_ty)?;
            }
        }
        Ok(())
    }

    fn lower_condition(&mut self, expr: &Expr) -> C11Result<()> {
        let ty = self.lower_expr(expr)?;
        self.emit_scalar_to_bool(&ty, &expr.span())
    }

    fn emit_scalar_to_bool(&mut self, from: &C11Type, span: &Range<usize>) -> C11Result<()> {
        if !from.is_scalar() {
            return Err(c11_error(
                self.file,
                span.clone(),
                "E-TYPE-OPERATOR",
                "type_check",
                "non-scalar expression cannot be used as condition",
            ));
        }
        if *from == C11Type::Bool {
            return Ok(());
        }
        let actual_from = if matches!(from, C11Type::Enum(_)) {
            let under = self.env.unwrap_enum(from).clone();
            self.emit_unwrap_enum(from, &under);
            under
        } else {
            from.clone()
        };
        let from_ir = self.env.intern_ir(&actual_from);
        let bool_id = self.env.table.bool_id();
        self.emit(InstructionV2::CastAt {
            from: from_ir,
            to: bool_id,
            mode: CastMode::ScalarToBool,
            source: self.span(span),
        });
        Ok(())
    }

    fn emit_unwrap_enum(&mut self, enum_ty: &C11Type, under: &C11Type) {
        let from_ir = self.env.intern_ir(enum_ty);
        let to_ir = self.env.intern_ir(under);
        self.emit(InstructionV2::UnwrapNamed {
            from: from_ir,
            to: to_ir,
        });
    }

    fn emit_explicit_cast(
        &mut self,
        from: &C11Type,
        to: &C11Type,
        span: &Range<usize>,
    ) -> C11Result<()> {
        if matches!(from, C11Type::Pointer { .. }) && matches!(to, C11Type::Pointer { .. }) {
            let fir = self.env.intern_ir(from);
            let tir = self.env.intern_ir(to);
            if fir != tir {
                self.emit(InstructionV2::CastAt {
                    from: fir,
                    to: tir,
                    mode: CastMode::PtrToPtr,
                    source: self.span(span),
                });
            }
            return Ok(());
        }
        self.emit_implicit_convert(from, to, span)
    }

    fn emit_implicit_convert(
        &mut self,
        from: &C11Type,
        to: &C11Type,
        span: &Range<usize>,
    ) -> C11Result<()> {
        if c11_types_compatible(from, to, self.env) {
            return Ok(());
        }
        if matches!(from, C11Type::Pointer { target, .. } if **target == C11Type::Void) {
            if matches!(to, C11Type::Pointer { .. }) {
                let fir = self.env.intern_ir(from);
                let tir = self.env.intern_ir(to);
                if fir != tir {
                    self.emit(InstructionV2::CastAt {
                        from: fir,
                        to: tir,
                        mode: CastMode::PtrToPtr,
                        source: self.span(span),
                    });
                }
                return Ok(());
            }
            if matches!(to, C11Type::FuncPtr { .. }) {
                self.emit(InstructionV2::Drop);
                let tir = self.env.intern_ir(to);
                self.emit(InstructionV2::ConstNull(tir));
                return Ok(());
            }
        }
        if let (
            C11Type::Pointer {
                target: t1,
                quals: q1,
            },
            C11Type::Pointer {
                target: t2,
                quals: q2,
            },
        ) = (from, to)
        {
            if q1.is_const && !q2.is_const {
                return Err(c11_error(
                    self.file,
                    span.clone(),
                    "E-TYPE-QUALIFIER-DISCARD",
                    "type_check",
                    "implicit conversion discards 'const' qualifier from pointer target",
                ));
            }
            if **t2 == C11Type::Void
                || **t1 == C11Type::Void
                || c11_types_compatible(t1, t2, self.env)
            {
                let fir = self.env.intern_ir(from);
                let tir = self.env.intern_ir(to);
                if fir != tir {
                    self.emit(InstructionV2::CastAt {
                        from: fir,
                        to: tir,
                        mode: CastMode::PtrToPtr,
                        source: self.span(span),
                    });
                }
                return Ok(());
            }
        }

        if !from.is_arithmetic() || !to.is_arithmetic() {
            return Err(c11_error(
                self.file,
                span.clone(),
                "E-TYPE-ASSIGN",
                "type_check",
                format!(
                    "incompatible types: cannot convert {} to {}",
                    self.env.display_name(from),
                    self.env.display_name(to)
                ),
            ));
        }

        let from_unwrapped = if matches!(from, C11Type::Enum(_)) {
            let under = self.env.unwrap_enum(from).clone();
            self.emit_unwrap_enum(from, &under);
            under
        } else {
            from.clone()
        };
        let (to_unwrapped, wrap_enum_back) = if matches!(to, C11Type::Enum(_)) {
            (self.env.unwrap_enum(to).clone(), Some(to.clone()))
        } else {
            (to.clone(), None)
        };

        let from_ir = self.env.intern_ir(&from_unwrapped);
        let to_ir = self.env.intern_ir(&to_unwrapped);
        if from_ir != to_ir {
            let src = self.span(span);
            let i32_id = self.env.table.i32_id();
            if to_unwrapped == C11Type::Bool {
                self.emit(InstructionV2::CastAt {
                    from: from_ir,
                    to: to_ir,
                    mode: CastMode::ScalarToBool,
                    source: src,
                });
            } else if from_unwrapped == C11Type::Bool {
                if to_unwrapped.is_integer() {
                    self.emit(InstructionV2::CastAt {
                        from: from_ir,
                        to: to_ir,
                        mode: CastMode::BoolToInt,
                        source: src,
                    });
                } else if to_unwrapped.is_real_float() {
                    self.emit(InstructionV2::CastAt {
                        from: from_ir,
                        to: i32_id,
                        mode: CastMode::BoolToInt,
                        source: src.clone(),
                    });
                    self.emit(InstructionV2::CastAt {
                        from: i32_id,
                        to: to_ir,
                        mode: CastMode::IntToFloat,
                        source: src,
                    });
                } else {
                    let f_id = self
                        .env
                        .table
                        .float_id(to_unwrapped.float_width().expect("complex"));
                    self.emit(InstructionV2::CastAt {
                        from: from_ir,
                        to: i32_id,
                        mode: CastMode::BoolToInt,
                        source: src.clone(),
                    });
                    self.emit(InstructionV2::CastAt {
                        from: i32_id,
                        to: f_id,
                        mode: CastMode::IntToFloat,
                        source: src.clone(),
                    });
                    self.emit(InstructionV2::CastAt {
                        from: f_id,
                        to: to_ir,
                        mode: CastMode::FloatToComplex,
                        source: src,
                    });
                }
            } else if from_unwrapped.is_integer() && to_unwrapped.is_integer() {
                self.emit(InstructionV2::CastAt {
                    from: from_ir,
                    to: to_ir,
                    mode: CastMode::IntToInt,
                    source: src,
                });
            } else if from_unwrapped.is_integer() && to_unwrapped.is_real_float() {
                self.emit(InstructionV2::CastAt {
                    from: from_ir,
                    to: to_ir,
                    mode: CastMode::IntToFloat,
                    source: src,
                });
            } else if from_unwrapped.is_integer() && to_unwrapped.is_complex() {
                let f_id = self
                    .env
                    .table
                    .float_id(to_unwrapped.float_width().expect("complex"));
                self.emit(InstructionV2::CastAt {
                    from: from_ir,
                    to: f_id,
                    mode: CastMode::IntToFloat,
                    source: src.clone(),
                });
                self.emit(InstructionV2::CastAt {
                    from: f_id,
                    to: to_ir,
                    mode: CastMode::FloatToComplex,
                    source: src,
                });
            } else if from_unwrapped.is_real_float() && to_unwrapped.is_integer() {
                self.emit(InstructionV2::CastAt {
                    from: from_ir,
                    to: to_ir,
                    mode: CastMode::FloatToIntC11,
                    source: src,
                });
            } else if from_unwrapped.is_real_float() && to_unwrapped.is_real_float() {
                self.emit(InstructionV2::CastAt {
                    from: from_ir,
                    to: to_ir,
                    mode: CastMode::FloatToFloat,
                    source: src,
                });
            } else if from_unwrapped.is_real_float() && to_unwrapped.is_complex() {
                self.emit(InstructionV2::CastAt {
                    from: from_ir,
                    to: to_ir,
                    mode: CastMode::FloatToComplex,
                    source: src,
                });
            } else if from_unwrapped.is_complex() && to_unwrapped.is_complex() {
                self.emit(InstructionV2::CastAt {
                    from: from_ir,
                    to: to_ir,
                    mode: CastMode::ComplexToComplex,
                    source: src,
                });
            } else if from_unwrapped.is_complex() && to_unwrapped.is_real_float() {
                let elem_ty = self
                    .env
                    .table
                    .float_id(from_unwrapped.float_width().expect("complex"));
                self.emit(InstructionV2::ComplexOpAt {
                    ty: from_ir,
                    op: ComplexOp::Real,
                    source: src.clone(),
                });
                if elem_ty != to_ir {
                    self.emit(InstructionV2::CastAt {
                        from: elem_ty,
                        to: to_ir,
                        mode: CastMode::FloatToFloat,
                        source: src,
                    });
                }
            } else if from_unwrapped.is_complex() && to_unwrapped.is_integer() {
                let elem_ty = self
                    .env
                    .table
                    .float_id(from_unwrapped.float_width().expect("complex"));
                self.emit(InstructionV2::ComplexOpAt {
                    ty: from_ir,
                    op: ComplexOp::Real,
                    source: src.clone(),
                });
                self.emit(InstructionV2::CastAt {
                    from: elem_ty,
                    to: to_ir,
                    mode: CastMode::FloatToIntC11,
                    source: src,
                });
            }
        }
        if let Some(enum_target) = wrap_enum_back {
            let enum_ir = self.env.intern_ir(&enum_target);
            self.emit(InstructionV2::WrapNamed {
                from: to_ir,
                to: enum_ir,
            });
        }
        Ok(())
    }

    fn emit_unary_arith(
        &mut self,
        ty: &C11Type,
        iop: IntOp,
        fop: FloatOp,
        cop: ComplexOp,
        span: &Range<usize>,
    ) {
        let ir_ty = self.env.intern_ir(ty);
        if ty.is_complex() {
            self.emit(InstructionV2::ComplexOpAt {
                ty: ir_ty,
                op: cop,
                source: self.span(span),
            });
        } else if ty.is_real_float() {
            self.emit(InstructionV2::FloatOpAt {
                ty: ir_ty,
                op: fop,
                source: self.span(span),
            });
        } else {
            let ovf = self.int_overflow(ty);
            self.emit(InstructionV2::IntOpAt {
                ty: ir_ty,
                op: iop,
                overflow: ovf,
                source: self.span(span),
            });
        }
    }

    fn int_overflow(&self, ty: &C11Type) -> OverflowMode {
        if ty.int_info(self.env).is_some_and(|(_, signed)| signed) {
            OverflowMode::Checked
        } else {
            OverflowMode::UnsignedWrap
        }
    }

    fn lookup_local(&self, name: &str, span: &Range<usize>) -> C11Result<Local> {
        self.find_local(name).ok_or_else(|| {
            c11_error(
                self.file,
                span.clone(),
                "E-C11-DECLARATION",
                "type_check",
                format!("unknown local {name}"),
            )
        })
    }

    fn find_local(&self, name: &str) -> Option<Local> {
        self.scopes.iter().rev().find_map(|s| s.get(name).cloned())
    }

    fn alloc_slot(&mut self, ty: &C11Type, span: Range<usize>) -> C11Result<usize> {
        let slot = self.next_slot;
        crate::local_slot_limit(self.file, span, slot)?;
        self.next_slot += 1;
        let ir_ty = self.env.intern_ir(ty);
        self.emit(InstructionV2::Local(slot, ir_ty));
        Ok(slot)
    }

    fn alloc_slot_at_entry(&mut self, ty: &C11Type, span: Range<usize>) -> C11Result<usize> {
        let slot = self.next_slot;
        crate::local_slot_limit(self.file, span, slot)?;
        self.next_slot += 1;
        let ir_ty = self.env.intern_ir(ty);
        if self.emit_ir && !self.blocks.is_empty() {
            self.blocks[0]
                .instructions
                .insert(0, InstructionV2::Local(slot, ir_ty));
        }
        Ok(slot)
    }

    fn span(&self, range: &Range<usize>) -> SourceSpan {
        SourceSpan {
            file: self.file.to_owned(),
            start: range.start,
            end: range.end,
        }
    }

    fn new_block(&mut self) -> usize {
        let idx = self.blocks.len();
        self.blocks.push(BlockIrV2 {
            instructions: Vec::new(),
            terminator: TerminatorV2::Jump { target: idx },
        });
        idx
    }

    fn new_reachable_block(&mut self) -> Option<usize> {
        self.current.map(|_| self.new_block())
    }

    fn current_or_new(&mut self, hint: Option<usize>) -> Option<usize> {
        hint.map(|_| self.new_block())
    }

    fn branch(&mut self) -> (Option<usize>, Option<usize>) {
        if self.current.is_none() {
            return (None, None);
        }
        let if_true = self.new_block();
        let if_false = self.new_block();
        self.end(TerminatorV2::Branch { if_true, if_false });
        (Some(if_true), Some(if_false))
    }

    fn jump(&mut self, target: Option<usize>) {
        if let Some(target) = target {
            self.end(TerminatorV2::Jump { target });
        }
    }

    fn end(&mut self, term: TerminatorV2) {
        if let Some(blk) = self.current.take() {
            self.blocks[blk].terminator = term;
        }
    }

    fn emit(&mut self, inst: InstructionV2) {
        if self.emit_ir {
            if let Some(blk) = self.current {
                self.blocks[blk].instructions.push(inst);
            }
        }
    }
}

fn binary_op(sym: &str) -> Option<(BinOp, u8)> {
    Some(match sym {
        "||" => (BinOp::Or, 1),
        "&&" => (BinOp::And, 2),
        "|" => (BinOp::BitOr, 3),
        "^" => (BinOp::BitXor, 4),
        "&" => (BinOp::BitAnd, 5),
        "==" => (BinOp::Eq, 6),
        "!=" => (BinOp::Ne, 6),
        "<" => (BinOp::Lt, 7),
        "<=" => (BinOp::Le, 7),
        ">" => (BinOp::Gt, 7),
        ">=" => (BinOp::Ge, 7),
        "<<" => (BinOp::Shl, 8),
        ">>" => (BinOp::Shr, 8),
        "+" => (BinOp::Add, 9),
        "-" => (BinOp::Sub, 9),
        "*" => (BinOp::Mul, 10),
        "/" => (BinOp::Div, 10),
        "%" => (BinOp::Rem, 10),
        _ => return None,
    })
}
