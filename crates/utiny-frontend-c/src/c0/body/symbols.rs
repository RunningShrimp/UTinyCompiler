use super::*;

pub(in super::super) struct Symbols<'a> {
    pub(in super::super) indices: &'a BTreeMap<String, usize>,
    pub(in super::super) signatures: &'a Visibility,
    pub(in super::super) spans: &'a BTreeMap<String, SourceSpan>,
}

pub(in super::super) fn lower(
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
pub(super) struct Local<'a> {
    pub(super) slot: usize,
    pub(super) declaration: &'a Range<usize>,
    pub(super) initialized: bool,
}

pub(super) struct Loop {
    pub(super) next: Option<usize>,
    pub(super) breaks: Vec<usize>,
    pub(super) has_break: bool,
}

pub(super) struct Lowerer<'a, 'facts> {
    pub(super) file: &'a str,
    pub(super) function: &'a str,
    pub(super) facts: Option<&'facts mut AnalysisFacts>,
    result: ValueType,
    pub(super) symbols: &'a Symbols<'a>,
    pub(super) scopes: Vec<BTreeMap<&'a str, Local<'a>>>,
    pub(super) loops: Vec<Loop>,
    pub(super) next_slot: usize,
    pub(super) blocks: Vec<BlockIr>,
    pub(super) current: Option<usize>,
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

    pub(super) fn statement(&mut self, statement: &'a Statement) -> C0Result<bool> {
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
}
