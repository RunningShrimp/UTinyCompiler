use super::*;

#[derive(Debug, Clone, Copy)]
pub(super) struct TypedReg {
    pub(super) reg: Reg,
    pub(super) ty: TypeId,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct Slot {
    pub(super) addr: Reg,
    pub(super) ty: TypeId,
}

pub(super) struct Lowerer<'a> {
    pub(super) table: &'a TypeTable,
    pub(super) functions: &'a [FunctionIrV2],
    pub(super) imports: &'a [ImportFunc],
    pub(super) itables: &'a [ITableDef],
    pub(super) next_reg: u32,
    pub(super) next_block: usize,
    pub(super) blocks: Vec<LirBlock>,
    pub(super) cur_id: usize,
    pub(super) cur: Vec<LirInst>,
    pub(super) cur_span: Option<utiny_core::diagnostic::SourceSpan>,
    pub(super) slots: BTreeMap<usize, Slot>,
    pub(super) traps: BTreeMap<String, usize>,
}

impl Lowerer<'_> {
    pub(super) fn fresh(&mut self) -> Reg {
        let r = Reg(self.next_reg);
        self.next_reg += 1;
        r
    }

    pub(super) fn emit(&mut self, inst: LirInst) {
        self.cur.push(inst);
    }

    pub(super) fn finish_block(&mut self, terminator: LirTerminator) {
        self.blocks.push(LirBlock {
            id: self.cur_id,
            insts: std::mem::take(&mut self.cur),
            terminator,
            source: self.cur_span.take(),
        });
    }

    pub(super) fn trap_block(&mut self, code: &str) -> usize {
        if let Some(&id) = self.traps.get(code) {
            return id;
        }
        let id = self.next_block;
        self.next_block += 1;
        self.blocks.push(LirBlock {
            id,
            insts: Vec::new(),
            terminator: LirTerminator::Trap {
                code: code.to_owned(),
            },
            source: None,
        });
        self.traps.insert(code.to_owned(), id);
        id
    }

    /// Continues in a fresh block only when cond holds; otherwise traps.
    pub(super) fn guard(&mut self, cond: Reg, code: &str) {
        let trap = self.trap_block(code);
        let next = self.next_block;
        self.next_block += 1;
        self.finish_block(LirTerminator::Branch {
            cond,
            if_true: next,
            if_false: trap,
        });
        self.cur_id = next;
    }

    pub(super) fn pop(&self, stack: &mut Vec<TypedReg>, what: &str) -> DiagnosticResult<TypedReg> {
        stack.pop().ok_or_else(|| {
            Diagnostic::project_config(
                "E-LIR-STACK-UNDERFLOW",
                format!("operand stack underflow lowering {what}"),
                "the verified IR must keep a balanced operand stack",
            )
        })
    }

    pub(super) fn slot(&self, slot: usize) -> DiagnosticResult<Slot> {
        self.slots.get(&slot).copied().ok_or_else(|| {
            Diagnostic::project_config(
                "E-IR-LOCAL",
                format!("local slot {slot} is not declared"),
                "",
            )
        })
    }
}

pub(super) fn unsupported_type(msg: impl Into<String>) -> Box<Diagnostic> {
    Diagnostic::project_config(
        "E-LIR-UNSUPPORTED-TYPE",
        msg,
        "string, slice, map, interface, channel, closure, dynamic, Rc/RefCell and tagged-enum values land with the Go and polyglot lowering",
    )
}

pub(super) fn unsupported_inst(msg: impl Into<String>) -> Box<Diagnostic> {
    Diagnostic::project_config(
        "E-LIR-UNSUPPORTED-INST",
        msg,
        "slices, strings, maps, closures, interfaces, channels, goroutines, panic and dynamic values land with the Go and polyglot lowering",
    )
}

pub(super) fn invalid(code: &str, msg: impl Into<String>) -> Box<Diagnostic> {
    Diagnostic::project_config(code, msg, "")
}

pub(super) fn inst_name(inst: &InstructionV2) -> String {
    format!("{inst:?}")
        .chars()
        .take_while(|c| c.is_alphanumeric())
        .collect()
}
