use super::*;

impl LocalEffects {
    pub(super) fn write(&mut self, slot: usize, initialized: bool) {
        self.writes.set(slot, true);
        self.initialized.set(slot, initialized);
    }

    fn apply(&self, mut incoming: Slots) -> Slots {
        for (index, word) in incoming.0.iter_mut().enumerate() {
            *word = (*word & !self.writes.0[index]) | self.initialized.0[index];
        }
        incoming
    }
}

pub(super) fn verify_initialization(
    function: &FunctionIr,
    effects: &[LocalEffects],
) -> DiagnosticResult<()> {
    let mut incoming = vec![None; function.blocks.len()];
    let mut parameters = Slots::default();
    for slot in 0..function.params.len() {
        parameters.set(slot, true);
    }
    incoming[function.entry] = Some(parameters);
    let mut work = VecDeque::from([function.entry]);
    // An undiscovered block has no contributing paths. Once reached, its incoming set can
    // only shrink as more predecessors contribute. Parameters are initialized on entry.
    while let Some(block) = work.pop_front() {
        let outgoing = effects[block].apply(incoming[block].expect("queued blocks are reachable"));
        for target in successors(function.blocks[block].terminator) {
            match &mut incoming[target] {
                Some(previous) => {
                    if previous.intersect(outgoing) {
                        work.push_back(target);
                    }
                }
                slot @ None => {
                    *slot = Some(outgoing);
                    work.push_back(target);
                }
            }
        }
    }

    for (block, incoming_slots) in function.blocks.iter().zip(incoming) {
        let Some(mut initialized) = incoming_slots else {
            continue;
        };
        for instruction in &block.instructions {
            match *instruction {
                Instruction::Local(slot, _) => initialized.set(slot, false),
                Instruction::StoreLocal(slot) => initialized.set(slot, true),
                Instruction::LoadLocal(slot) if !initialized.contains(slot) => {
                    return Err(invalid(
                        "E-IR-UNINITIALIZED",
                        "local must be initialized on every path before it is loaded",
                    ));
                }
                _ => {}
            }
        }
    }
    Ok(())
}
