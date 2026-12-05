use super::*;

impl<'a> Lowerer<'a, '_> {
    pub(super) fn checked(&self, op: I32Op, span: &Range<usize>) -> Instruction {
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

    pub(super) fn slot(&mut self, span: Range<usize>) -> C0Result<usize> {
        let slot = self.next_slot;
        utiny_frontend_spi::local_slot_limit(self.file, span, slot)?;
        self.next_slot += 1;
        self.emit(Instruction::Local(slot, ValueType::I32));
        Ok(slot)
    }

    pub(super) fn new_block(&mut self) -> usize {
        let index = self.blocks.len();
        self.blocks.push(BlockIr {
            instructions: Vec::new(),
            terminator: Terminator::Jump { target: index },
        });
        index
    }

    pub(super) fn new_reachable_block(&mut self) -> Option<usize> {
        self.current.map(|_| self.new_block())
    }

    pub(super) fn branch(&mut self) -> (Option<usize>, Option<usize>) {
        if self.current.is_none() {
            return (None, None);
        }
        let if_true = self.new_block();
        let if_false = self.new_block();
        self.end(Terminator::Branch { if_true, if_false });
        (Some(if_true), Some(if_false))
    }

    pub(super) fn jump(&mut self, target: Option<usize>) {
        if let Some(target) = target {
            self.end(Terminator::Jump { target });
        }
    }

    pub(super) fn end(&mut self, terminator: Terminator) {
        if let Some(block) = self.current.take() {
            self.blocks[block].terminator = terminator;
        }
    }

    pub(super) fn emit(&mut self, instruction: Instruction) {
        if let Some(block) = self.current {
            self.blocks[block].instructions.push(instruction);
        }
    }
}

impl Expr {
    pub(super) fn can_branch(&self) -> bool {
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

pub(super) fn related(file: &str, span: &Range<usize>, label: &str) -> RelatedSpan {
    RelatedSpan::new(file, span.start, span.end, label)
}
