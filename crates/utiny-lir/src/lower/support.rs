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
    /// R2-01 rework: named GlobalCell storage shared inside one lowered
    /// function. The module-global expansion replays const init segments
    /// ahead of the prologue, so the prologue reference and every replayed
    /// reference must resolve to the same slot register.
    pub(super) cells: BTreeMap<String, Reg>,
    /// N-01b (AC-NATIVE-12): names whose GlobalCell references lower to
    /// `CellAddr` (one module-level shared object per name) instead of a
    /// per-function alloca copy.
    pub(super) mutable_cells: BTreeSet<String>,
    /// Aggregate function result carried through a hidden sret pointer in
    /// LIR register 0 (the function's LIR result list is empty).
    pub(super) sret: Option<TypeId>,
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
            Diagnostic::ir_invalid(
                "E-LIR-STACK-UNDERFLOW",
                "lower",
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
    Diagnostic::ir_invalid(
        "E-LIR-UNSUPPORTED-TYPE",
        "lower",
        msg,
        "the lowering covers bool, integers, floats, complex, strings, slices, maps, channels, interfaces, pointers, functions, arrays, structs, unions, tagged enums and dynamic values; enum, Rc and RefCell values do not lower yet",
    )
}

pub(super) fn unsupported_inst(msg: impl Into<String>) -> Box<Diagnostic> {
    Diagnostic::ir_invalid(
        "E-LIR-UNSUPPORTED-INST",
        "lower",
        msg,
        "the lowering covers constants, dyn boxes, locals, aggregates, tagged enums, slices, strings, maps, fields, wrappers, allocation, pointer memory, int/float/complex ops, comparisons, casts, calls, closures, interfaces, channels, spawn, select, defer and exceptions; instructions without a lowering rule (today the Rc/RefCell family and a few special forms) fail here",
    )
}

pub(super) fn invalid(code: &str, msg: impl Into<String>) -> Box<Diagnostic> {
    if code.starts_with("E-LIR-") {
        Diagnostic::ir_invalid(code, "lower", msg, "")
    } else {
        Diagnostic::project_config(code, msg, "")
    }
}

pub(super) fn inst_name(inst: &InstructionV2) -> String {
    format!("{inst:?}")
        .chars()
        .take_while(|c| c.is_alphanumeric())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// ADR audit fix G: diagnostics emitted by the HIR→LIR lowering stage must
    /// carry the midend `lower` stage and the `ir_invalid` category, not the
    /// project-input stage.
    #[test]
    fn test_unsupported_diagnostics_carry_lower_stage() {
        let d = unsupported_type("type X is not yet lowerable to LIR");
        assert_eq!(d.stage, "lower");
        assert_eq!(d.category, "ir_invalid");
        let d = unsupported_inst("instruction Foo is not yet lowerable to LIR");
        assert_eq!(d.stage, "lower");
        assert_eq!(d.category, "ir_invalid");
    }

    /// ADR audit fix F: the emitted help text must stop claiming that
    /// string/slice/map/... land later -- they lower today.
    #[test]
    fn test_unsupported_help_text_matches_current_coverage() {
        let stale = "land with the Go and polyglot lowering";
        let type_help = unsupported_type("x").help.join(" ");
        assert!(!type_help.contains(stale), "stale type help: {type_help}");
        assert!(type_help.contains("Rc") && type_help.contains("RefCell"));
        let inst_help = unsupported_inst("x").help.join(" ");
        assert!(!inst_help.contains(stale), "stale inst help: {inst_help}");
        assert!(inst_help.contains("slice") || inst_help.contains("Slice"));
    }

    /// ADR audit fix G: `E-LIR-*` codes routed through `invalid` get the
    /// midend stage; non-LIR codes keep their project-input classification.
    #[test]
    fn test_invalid_routes_lir_codes_to_lower_stage() {
        let d = invalid("E-LIR-ENTRY", "entry block missing");
        assert_eq!(d.stage, "lower");
        assert_eq!(d.category, "ir_invalid");
        let d = invalid("E-IR-TYPE", "expected a slice type");
        assert_eq!(d.stage, "project_input");
        assert_eq!(d.category, "project_config");
    }
}
