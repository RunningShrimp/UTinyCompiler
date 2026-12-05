use super::*;

pub(super) struct FnBuilder {
    pub(super) blocks: Vec<BlockIrV2>,
    sealed_blocks: Vec<bool>,
    cur: usize,
    locals: Vec<TypeId>,
    pub(super) ret_ty: CppType,
    vars: Vec<BTreeMap<String, usize>>, // name -> local slot holding *T
    var_tys: Vec<BTreeMap<String, CppType>>,
    pub(super) scope_depth: usize,
    pub(super) loop_stack: Vec<LoopCtx>,
    pub(super) ret_count: usize,
    pub(super) exc_local: Option<usize>,
}

impl FnBuilder {
    pub(super) fn new(params: Vec<TypeId>, ret_count: usize) -> Self {
        Self {
            blocks: vec![BlockIrV2 {
                instructions: Vec::new(),
                terminator: TerminatorV2::Return { count: 0 },
            }],
            sealed_blocks: vec![false],
            cur: 0,
            ret_ty: CppType::Void,
            locals: params,
            vars: vec![BTreeMap::new()],
            var_tys: vec![BTreeMap::new()],
            scope_depth: 0,
            loop_stack: Vec::new(),
            ret_count,
            exc_local: None,
        }
    }

    pub(super) fn emit(&mut self, inst: InstructionV2) {
        self.blocks[self.cur].instructions.push(inst);
    }

    pub(super) fn sealed(&self) -> bool {
        self.sealed_blocks[self.cur]
    }

    pub(super) fn seal(&mut self, term: TerminatorV2) {
        let cur = self.cur;
        self.blocks[cur].terminator = term;
        self.sealed_blocks[cur] = true;
    }

    pub(super) fn new_block(&mut self) -> usize {
        self.blocks.push(BlockIrV2 {
            instructions: Vec::new(),
            terminator: TerminatorV2::Return { count: 0 },
        });
        self.sealed_blocks.push(false);
        self.blocks.len() - 1
    }

    pub(super) fn goto(&mut self, idx: usize) {
        self.cur = idx;
    }

    pub(super) fn alloc_local(&mut self, ty: TypeId) -> usize {
        self.locals.push(ty);
        self.locals.len() - 1
    }

    pub(super) fn push_scope(&mut self) {
        self.vars.push(BTreeMap::new());
        self.var_tys.push(BTreeMap::new());
    }

    pub(super) fn pop_scope(&mut self) {
        self.vars.pop();
        self.var_tys.pop();
    }

    pub(super) fn declare(&mut self, name: &str, slot: usize, ty: &CppType) {
        self.vars
            .last_mut()
            .expect("scope")
            .insert(name.to_owned(), slot);
        self.var_tys
            .last_mut()
            .expect("scope")
            .insert(name.to_owned(), ty.clone());
    }

    pub(super) fn lookup(&self, name: &str) -> Option<(usize, &CppType)> {
        for (vs, ts) in self.vars.iter().rev().zip(self.var_tys.iter().rev()) {
            if let Some(s) = vs.get(name) {
                return Some((*s, ts.get(name).expect("ty")));
            }
        }
        None
    }
}
