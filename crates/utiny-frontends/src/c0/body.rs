use std::collections::BTreeMap;
use std::ops::Range;

use utiny_core::diagnostic::{RelatedSpan, SourceSpan};
use utiny_ir::{
    BlockIr, CompareOp, FunctionIr, I32Op, Instruction, Overflow, Terminator, ValueType,
};

use super::{BinaryOp, C0Result, Expr, FunctionDecl, Statement, Visibility, source_type_error};
use crate::facts::{AnalysisFacts, EntityKind};

pub(super) struct Symbols<'a> {
    pub(super) indices: &'a BTreeMap<String, usize>,
    pub(super) signatures: &'a Visibility,
    pub(super) spans: &'a BTreeMap<String, SourceSpan>,
}

pub(super) fn lower(
    definition: &FunctionDecl,
    symbols: &Symbols<'_>,
    emit_ir: bool,
    mut facts: Option<&mut AnalysisFacts>,
) -> C0Result<Option<FunctionIr>> {
    if let Some(facts) = facts.as_deref_mut() {
        for param in &definition.params {
            facts.declare(
                &param.name,
                &definition.file,
                &param.span,
                EntityKind::Parameter(ValueType::I32),
            );
        }
    }
    let params: BTreeMap<_, _> = definition
        .params
        .iter()
        .enumerate()
        .map(|(slot, param)| {
            (
                param.name.as_str(),
                Local {
                    slot,
                    declaration: &param.span,
                    initialized: true,
                },
            )
        })
        .collect();
    let mut lowerer = Lowerer {
        file: &definition.file,
        function: &definition.signature.name,
        facts,
        result: definition.signature.return_type,
        symbols,
        scopes: vec![params],
        loops: Vec::new(),
        next_slot: definition.params.len(),
        blocks: Vec::new(),
        current: None,
    };
    if emit_ir {
        lowerer.current = Some(lowerer.new_block());
    }
    let body = definition.body.as_ref().expect("definition has body");
    if !lowerer.sequence(body)? && lowerer.result == ValueType::I32 && !definition.is_entry() {
        return Err(lowerer.error(
            definition.span.clone(),
            "E-C0-RETURN",
            "an int function must return a value on every path",
            "return.paths",
        ));
    }
    if definition.is_entry() {
        lowerer.emit(Instruction::ConstI32(0));
    }
    lowerer.end(Terminator::Return);
    Ok(emit_ir.then(|| FunctionIr {
        name: definition.signature.name.clone(),
        params: definition.signature.params.clone(),
        return_type: definition.signature.return_type,
        entry: 0,
        blocks: lowerer.blocks,
    }))
}

#[derive(Clone, Copy)]
struct Local<'a> {
    slot: usize,
    declaration: &'a Range<usize>,
    initialized: bool,
}

struct Loop {
    next: Option<usize>,
    breaks: Vec<usize>,
    has_break: bool,
}

struct Lowerer<'a, 'facts> {
    file: &'a str,
    function: &'a str,
    facts: Option<&'facts mut AnalysisFacts>,
    result: ValueType,
    symbols: &'a Symbols<'a>,
    scopes: Vec<BTreeMap<&'a str, Local<'a>>>,
    loops: Vec<Loop>,
    next_slot: usize,
    blocks: Vec<BlockIr>,
    current: Option<usize>,
}

impl<'a> Lowerer<'a, '_> {
    fn sequence(&mut self, statements: &'a [Statement]) -> C0Result<bool> {
        let mut terminates = false;
        for statement in statements {
            if !matches!(statement, Statement::Empty) {
                terminates = self.statement(statement)?;
            }
        }
        Ok(terminates)
    }

    fn statement(&mut self, statement: &'a Statement) -> C0Result<bool> {
        match statement {
            Statement::Block(statements) => {
                self.scopes.push(BTreeMap::new());
                let terminates = self.sequence(statements)?;
                self.scopes.pop();
                return Ok(terminates);
            }
            Statement::Declare(name, span, value) => {
                let scope = self.scopes.last().expect("active scope");
                if let Some(previous) = scope.get(name.as_str()) {
                    let mut error = self.error(
                        span.clone(),
                        "E-C0-DECLARATION",
                        format!("duplicate declaration of {name}"),
                        "scope.lexical",
                    );
                    error.related.push(related(
                        self.file,
                        previous.declaration,
                        "previous declaration",
                    ));
                    return Err(error);
                }
                let slot = self.slot(span.clone())?;
                let scope = self.scopes.last_mut().expect("active scope");
                scope.insert(
                    name,
                    Local {
                        slot,
                        declaration: span,
                        initialized: false,
                    },
                );
                self.integer(value)?;
                if let Some(facts) = self.facts.as_deref_mut() {
                    facts.declare(name, self.file, span, EntityKind::Local(ValueType::I32));
                }
                self.emit(Instruction::StoreLocal(slot));
                self.scopes
                    .last_mut()
                    .expect("active scope")
                    .get_mut(name.as_str())
                    .expect("declared local")
                    .initialized = true;
            }
            Statement::Assign(name, span, value) => {
                let local = self.require_local(name, span)?;
                if let Some(facts) = self.facts.as_deref_mut() {
                    facts.local(self.file, span, local.declaration);
                }
                self.integer(value)?;
                self.emit(Instruction::StoreLocal(local.slot));
            }
            Statement::If(condition, then, otherwise) => {
                return self.if_statement(condition, then, otherwise.as_deref());
            }
            Statement::Loop {
                init,
                condition,
                post,
                body,
            } => {
                return self.loop_statement(
                    init.as_deref(),
                    condition.as_ref(),
                    post.as_deref(),
                    body,
                );
            }
            Statement::Break(span) | Statement::Continue(span) => {
                let Some(context) = self.loops.last_mut() else {
                    return Err(self.error(
                        span.clone(),
                        "E-C0-LOOP-CONTROL",
                        "loop control requires an enclosing loop",
                        "stmt.loop_control",
                    ));
                };
                if matches!(statement, Statement::Break(_)) {
                    context.has_break = true;
                    context.breaks.extend(self.current.take());
                } else {
                    let next = context.next;
                    self.jump(next);
                }
            }
            Statement::Return(expression) => {
                if let Some(expression) = expression {
                    self.integer(expression)?;
                    if self.result != ValueType::I32 {
                        return Err(source_type_error(
                            self.file,
                            expression.span(),
                            "void function cannot return a value",
                        ));
                    }
                }
                self.end(Terminator::Return);
                return Ok(true);
            }
            Statement::Expression(expr) => {
                if self.expression(expr)? == ValueType::I32 {
                    self.emit(Instruction::Drop);
                }
            }
            Statement::Empty => {}
        }
        Ok(false)
    }

    fn if_statement(
        &mut self,
        condition: &'a Expr,
        then: &'a Statement,
        otherwise: Option<&'a Statement>,
    ) -> C0Result<bool> {
        self.condition(condition)?;
        let (yes, no) = self.branch();
        self.current = yes;
        let then_terminates = self.statement(then)?;
        let then_exit = self.current;
        self.current = no;
        let else_terminates = if let Some(otherwise) = otherwise {
            self.statement(otherwise)?
        } else {
            false
        };
        self.current = match (then_exit, self.current) {
            (Some(yes), Some(no)) => {
                let join = self.new_block();
                self.blocks[yes].terminator = Terminator::Jump { target: join };
                self.blocks[no].terminator = Terminator::Jump { target: join };
                Some(join)
            }
            (yes, no) => yes.or(no),
        };
        Ok(then_terminates && else_terminates)
    }

    fn loop_statement(
        &mut self,
        init: Option<&'a Statement>,
        condition: Option<&'a Expr>,
        post: Option<&'a Statement>,
        body: &'a Statement,
    ) -> C0Result<bool> {
        self.scopes.push(BTreeMap::new());
        if let Some(init) = init {
            self.statement(init)?;
        }
        let head = self.new_reachable_block();
        self.jump(head);
        self.current = head;
        let (body_block, mut exit) = if let Some(condition) = condition {
            self.condition(condition)?;
            self.branch()
        } else {
            (head, None)
        };
        let next = if let Some(post) = post {
            let post_block = head.map(|_| self.new_block());
            self.current = post_block;
            self.statement(post)?;
            self.jump(head);
            post_block
        } else {
            head
        };
        self.loops.push(Loop {
            next,
            breaks: Vec::new(),
            has_break: false,
        });
        self.current = body_block;
        self.statement(body)?;
        self.jump(next);
        let context = self.loops.pop().expect("inside loop");
        if !context.breaks.is_empty() {
            let target = *exit.get_or_insert_with(|| self.new_block());
            for block in context.breaks {
                self.blocks[block].terminator = Terminator::Jump { target };
            }
        }
        self.current = exit;
        self.scopes.pop();
        Ok(condition.is_none() && !context.has_break)
    }

    fn expression(&mut self, expr: &'a Expr) -> C0Result<ValueType> {
        match expr {
            Expr::Number(number, _) => self.emit(Instruction::ConstI32(*number)),
            Expr::Variable(name, span) => {
                let local = self.require_local(name, span)?;
                if !local.initialized {
                    let mut error = self.error(
                        span.clone(),
                        "E-C0-UNINITIALIZED",
                        format!("{name} is read during its initialization"),
                        "decl.local",
                    );
                    error.related.push(related(
                        self.file,
                        local.declaration,
                        "binding being initialized",
                    ));
                    return Err(error);
                }
                if let Some(facts) = self.facts.as_deref_mut() {
                    facts.local(self.file, span, local.declaration);
                }
                self.emit(Instruction::LoadLocal(local.slot));
            }
            Expr::Group(value, _) => return self.expression(value),
            Expr::Positive(value, _) => self.integer(value)?,
            Expr::Unary(op, value, span) => {
                self.integer(value)?;
                self.emit(self.checked(*op, span));
            }
            Expr::Not(value, _) => {
                self.condition(value)?;
                self.boolean_to_integer(0, 1, expr.span())?;
            }
            Expr::Binary(BinaryOp::And, left, right, _) => self.logical(left, right, false)?,
            Expr::Binary(BinaryOp::Or, left, right, _) => self.logical(left, right, true)?,
            Expr::Binary(operator, left, right, span) => {
                self.ordered_integers(&[left, right])?;
                match operator {
                    BinaryOp::Arithmetic(op) => self.emit(self.checked(*op, span)),
                    BinaryOp::Compare(op) => {
                        self.emit(Instruction::Compare(*op));
                        self.boolean_to_integer(1, 0, span.clone())?;
                    }
                    _ => unreachable!("logical expression uses dedicated lowering"),
                }
            }
            Expr::Call(name, args, span, declared) => {
                return self.call(name, args, span, *declared);
            }
        }
        Ok(ValueType::I32)
    }

    fn call(
        &mut self,
        name: &str,
        arguments: &'a [Expr],
        span: &Range<usize>,
        declared: bool,
    ) -> C0Result<ValueType> {
        if self.local(name).is_some() {
            return Err(source_type_error(
                self.file,
                span.clone(),
                "a local int value is not callable",
            ));
        }
        if !declared {
            return Err(self.error(
                span.clone(),
                "E-C0-DECLARATION",
                format!("function {name} is not declared at this point"),
                "decl.function",
            ));
        }
        let signature = &self.symbols.signatures[name];
        if signature.params.len() != arguments.len() {
            let mut error = self.error(
                span.clone(),
                "E-C0-CALL-TYPE",
                "argument count does not match function signature",
                "decl.parameter",
            );
            error.expected = Some(Box::new(signature.params.len().into()));
            error.actual = Some(Box::new(arguments.len().into()));
            self.relate_function(&mut error, name);
            return Err(error);
        }
        let Some(&function) = self.symbols.indices.get(name) else {
            let mut error = self.error(
                span.clone(),
                "E-C0-UNDEFINED-FUNCTION",
                format!("function {name} has no definition"),
                "decl.function",
            );
            self.relate_function(&mut error, name);
            return Err(error);
        };
        let values = arguments.iter().collect::<Vec<_>>();
        self.ordered_integers(&values)?;
        if let Some(facts) = self.facts.as_deref_mut() {
            facts.call(self.file, span, self.function, name);
        }
        self.emit(Instruction::Call { function });
        Ok(signature.return_type)
    }

    fn relate_function(&self, error: &mut super::Diagnostic, name: &str) {
        let span = &self.symbols.spans[name];
        error.related.push(related(
            &span.file,
            &(span.start..span.end),
            "function declared here",
        ));
    }

    fn integer(&mut self, expr: &'a Expr) -> C0Result<()> {
        if self.expression(expr)? != ValueType::I32 {
            return Err(source_type_error(
                self.file,
                expr.span(),
                "expected an int value",
            ));
        }
        Ok(())
    }

    fn ordered_integers(&mut self, values: &[&'a Expr]) -> C0Result<()> {
        // Branch edges require an empty stack. Preserve already evaluated operands in locals.
        if self.current.is_some() && values.iter().skip(1).any(|value| value.can_branch()) {
            let mut slots = Vec::with_capacity(values.len());
            for value in values {
                self.integer(value)?;
                let slot = self.slot(value.span())?;
                self.emit(Instruction::StoreLocal(slot));
                slots.push(slot);
            }
            for slot in slots {
                self.emit(Instruction::LoadLocal(slot));
            }
        } else {
            for value in values {
                self.integer(value)?;
            }
        }
        Ok(())
    }

    fn condition(&mut self, value: &'a Expr) -> C0Result<()> {
        self.integer(value)?;
        self.emit(Instruction::ConstI32(0));
        self.emit(Instruction::Compare(CompareOp::Ne));
        Ok(())
    }

    fn logical(&mut self, left: &'a Expr, right: &'a Expr, short_value: bool) -> C0Result<()> {
        self.condition(left)?;
        if self.current.is_none() {
            return self.integer(right);
        }
        let result = self.slot(left.span())?;
        let (yes, no) = self.branch();
        let (skip, evaluate) = if short_value { (yes, no) } else { (no, yes) };
        let join = self.new_block();
        self.current = skip;
        self.emit(Instruction::ConstI32(i32::from(short_value)));
        self.emit(Instruction::StoreLocal(result));
        self.jump(Some(join));
        self.current = evaluate;
        self.condition(right)?;
        self.boolean_to_integer(1, 0, right.span())?;
        self.emit(Instruction::StoreLocal(result));
        self.jump(Some(join));
        self.current = Some(join);
        self.emit(Instruction::LoadLocal(result));
        Ok(())
    }

    fn boolean_to_integer(
        &mut self,
        yes_value: i32,
        no_value: i32,
        span: Range<usize>,
    ) -> C0Result<()> {
        // Declare the result before branching so both arms initialize the same slot.
        if self.current.is_none() {
            return Ok(());
        }
        let result = self.slot(span)?;
        let (yes, no) = self.branch();
        let join = self.new_block();
        for (block, value) in [(yes, yes_value), (no, no_value)] {
            self.current = block;
            self.emit(Instruction::ConstI32(value));
            self.emit(Instruction::StoreLocal(result));
            self.jump(Some(join));
        }
        self.current = Some(join);
        self.emit(Instruction::LoadLocal(result));
        Ok(())
    }

    fn require_local(&self, name: &str, span: &Range<usize>) -> C0Result<Local<'a>> {
        self.local(name).ok_or_else(|| {
            self.error(
                span.clone(),
                "E-C0-DECLARATION",
                format!("unknown local {name}"),
                "scope.lexical",
            )
        })
    }

    fn local(&self, name: &str) -> Option<Local<'a>> {
        self.scopes
            .iter()
            .rev()
            .find_map(|scope| scope.get(name).copied())
    }

    fn error(
        &self,
        span: Range<usize>,
        code: &str,
        message: impl Into<String>,
        constraint: &str,
    ) -> Box<super::Diagnostic> {
        let mut diagnostic = source_type_error(self.file, span, &message.into());
        diagnostic.code = code.to_owned();
        diagnostic.constraint_id = Some(constraint.to_owned());
        diagnostic
    }

    fn checked(&self, op: I32Op, span: &Range<usize>) -> Instruction {
        Instruction::I32OpAt {
            op,
            overflow: Overflow::Checked,
            source: SourceSpan {
                file: self.file.to_owned(),
                start: span.start,
                end: span.end,
            },
        }
    }

    fn slot(&mut self, span: Range<usize>) -> C0Result<usize> {
        let slot = self.next_slot;
        crate::local_slot_limit(self.file, span, slot)?;
        self.next_slot += 1;
        self.emit(Instruction::Local(slot, ValueType::I32));
        Ok(slot)
    }

    fn new_block(&mut self) -> usize {
        let index = self.blocks.len();
        self.blocks.push(BlockIr {
            instructions: Vec::new(),
            terminator: Terminator::Jump { target: index },
        });
        index
    }

    fn new_reachable_block(&mut self) -> Option<usize> {
        self.current.map(|_| self.new_block())
    }

    fn branch(&mut self) -> (Option<usize>, Option<usize>) {
        if self.current.is_none() {
            return (None, None);
        }
        let if_true = self.new_block();
        let if_false = self.new_block();
        self.end(Terminator::Branch { if_true, if_false });
        (Some(if_true), Some(if_false))
    }

    fn jump(&mut self, target: Option<usize>) {
        if let Some(target) = target {
            self.end(Terminator::Jump { target });
        }
    }

    fn end(&mut self, terminator: Terminator) {
        if let Some(block) = self.current.take() {
            self.blocks[block].terminator = terminator;
        }
    }

    fn emit(&mut self, instruction: Instruction) {
        if let Some(block) = self.current {
            self.blocks[block].instructions.push(instruction);
        }
    }
}

impl Expr {
    fn can_branch(&self) -> bool {
        match self {
            Self::Not(..) => true,
            Self::Binary(operator, left, right, _) => {
                !matches!(operator, BinaryOp::Arithmetic(_))
                    || left.can_branch()
                    || right.can_branch()
            }
            Self::Group(value, _) | Self::Positive(value, _) | Self::Unary(_, value, _) => {
                value.can_branch()
            }
            Self::Call(_, arguments, _, _) => arguments.iter().any(Self::can_branch),
            Self::Number(..) | Self::Variable(..) => false,
        }
    }
}

fn related(file: &str, span: &Range<usize>, label: &str) -> RelatedSpan {
    RelatedSpan {
        file: file.to_owned(),
        start: span.start,
        end: span.end,
        label: label.to_owned(),
    }
}
