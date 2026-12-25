//! Test-only SSA LIR interpreter used as a differential oracle against the
//! utiny-vm64-v2 VM for 0.8 Phase 2 P2-2 lowering tests. It is deliberately NOT
//! part of any shipped crate: it exists so VM == LIR can be checked before a
//! native backend consumes LIR (that lands with P2-4).

use std::collections::BTreeMap;

#[path = "lir_interp/iface.rs"]
mod iface;

use utiny_core::numerics::{
    IntFault, IntOverflowPolicy, NumericCmp, NumericFloatOp, NumericIntOp, canonicalize_f32,
    canonicalize_f64, eval_f32_cmp, eval_f32_op, eval_f32_to_f64, eval_f64_cmp, eval_f64_op,
    eval_f64_to_f32, eval_float_to_int_c11, eval_int_cmp, eval_int_op, eval_int_to_f32,
    eval_int_to_f64,
};
use utiny_lir::{
    BinOpKind, CastKind, CmpOpKind, LirFunction, LirIfaceMethod, LirInst, LirTerminator, LirType,
    Reg, UnOpKind,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Val {
    pub ty: LirType,
    pub bits: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub enum InterpError {
    /// Runtime fault (the VM would report a diagnostic here).
    Trap(String),
    /// Structural problem in the LIR or in the interpreter itself.
    Other(String),
}

#[derive(Debug)]
pub struct InterpOutcome {
    pub values: Vec<Val>,
    pub stdout: Vec<u8>,
}

/// One interface handle: the concrete type id, every method that concrete
/// type implements, and the payload value the handle wraps.
#[derive(Debug, Clone)]
struct IfaceVal {
    concrete: u32,
    methods: Vec<LirIfaceMethod>,
    payload: Val,
}

pub struct LirInterp {
    funcs: BTreeMap<String, LirFunction>,
    /// Function names in the order of the lowered program, so a function index
    /// (ConstFunc / closure target) resolves to the right name.
    order: Vec<String>,
    /// Closure handles: (function index, captured environment pointer).
    closures: Vec<(usize, Option<u64>)>,
    /// Interface handles; handle 0 is the nil interface.
    interfaces: Vec<IfaceVal>,
    mem: Vec<u8>,
    sizes: BTreeMap<u64, u64>,
    stdout: Vec<u8>,
    depth: usize,
}

fn bits_of(ty: LirType) -> u32 {
    match ty {
        LirType::Bool => 1,
        LirType::I8 | LirType::U8 => 8,
        LirType::I16 | LirType::U16 => 16,
        LirType::I32 | LirType::U32 | LirType::F32 => 32,
        LirType::I64 | LirType::U64 | LirType::F64 | LirType::Ptr | LirType::Dyn => 64,
        LirType::Slice => 64,
    }
}

fn bytes_of(ty: LirType) -> u64 {
    (bits_of(ty) as u64).div_ceil(8)
}

fn is_signed(ty: LirType) -> bool {
    matches!(ty, LirType::I8 | LirType::I16 | LirType::I32 | LirType::I64)
}

fn is_float(ty: LirType) -> bool {
    matches!(ty, LirType::F32 | LirType::F64)
}

fn mask(ty: LirType, v: u64) -> u64 {
    let b = bits_of(ty);
    if b >= 64 { v } else { v & ((1u64 << b) - 1) }
}

fn sext(ty: LirType, v: u64) -> i64 {
    let b = bits_of(ty);
    let v = mask(ty, v);
    if b >= 64 {
        v as i64
    } else {
        let shift = 64 - b;
        ((v << shift) as i64) >> shift
    }
}

fn numeric_int_op(op: BinOpKind) -> NumericIntOp {
    match op {
        BinOpKind::Add => NumericIntOp::Add,
        BinOpKind::Sub => NumericIntOp::Sub,
        BinOpKind::Mul => NumericIntOp::Mul,
        BinOpKind::Div => NumericIntOp::Div,
        BinOpKind::Rem => NumericIntOp::Rem,
        BinOpKind::And => NumericIntOp::BitAnd,
        BinOpKind::Or => NumericIntOp::BitOr,
        BinOpKind::Xor => NumericIntOp::BitXor,
        BinOpKind::Shl => NumericIntOp::Shl,
        BinOpKind::Shr => NumericIntOp::Shr,
    }
}

/// The VM derives the overflow policy from the operand type and the checked
/// flag (`InstructionV2::IntOpAt`): checked signed arithmetic is C11 checked,
/// unsigned arithmetic is C11 wrap, unchecked signed arithmetic wraps like Go.
fn overflow_policy(ty: LirType, checked: bool) -> IntOverflowPolicy {
    if !is_signed(ty) {
        IntOverflowPolicy::C11UnsignedWrap
    } else if checked {
        IntOverflowPolicy::C11SignedChecked
    } else {
        IntOverflowPolicy::GoWrapping
    }
}

fn int_fault(fault: IntFault) -> InterpError {
    let code = match fault {
        IntFault::DivideByZero => "E-VM-DIVIDE-BY-ZERO",
        IntFault::Overflow => "E-VM-OVERFLOW",
        IntFault::ShiftOverflow => "E-VM-SHIFT-OVERFLOW",
        IntFault::NegativeShift => "E-VM-NEGATIVE-SHIFT",
    };
    InterpError::Trap(code.to_owned())
}

fn numeric_cmp(op: CmpOpKind) -> NumericCmp {
    match op {
        CmpOpKind::Eq => NumericCmp::Eq,
        CmpOpKind::Ne => NumericCmp::Ne,
        CmpOpKind::Lt => NumericCmp::Lt,
        CmpOpKind::Le => NumericCmp::Le,
        CmpOpKind::Gt => NumericCmp::Gt,
        CmpOpKind::Ge => NumericCmp::Ge,
    }
}

impl LirInterp {
    pub fn new(funcs: &[LirFunction]) -> Self {
        Self {
            funcs: funcs.iter().map(|f| (f.name.clone(), f.clone())).collect(),
            order: funcs.iter().map(|f| f.name.clone()).collect(),
            closures: Vec::new(),
            interfaces: Vec::new(),
            // Address 0 stays reserved so it can act as the null pointer.
            mem: vec![0; 8],
            sizes: BTreeMap::new(),
            stdout: Vec::new(),
            depth: 0,
        }
    }

    pub fn run(&mut self, name: &str, args: Vec<Val>) -> Result<InterpOutcome, InterpError> {
        let values = self.call(name, args)?;
        Ok(InterpOutcome {
            values,
            stdout: std::mem::take(&mut self.stdout),
        })
    }

    fn alloc(&mut self, size: u64) -> u64 {
        let addr = (self.mem.len() as u64).div_ceil(8) * 8;
        let size = size.max(1);
        self.mem.resize((addr + size) as usize, 0);
        self.sizes.insert(addr, size);
        addr
    }

    fn read(&self, addr: u64, size: u64) -> Result<u64, InterpError> {
        if addr == 0 {
            return Err(InterpError::Trap("E-VM-NULL-DEREF".to_owned()));
        }
        let end = addr
            .checked_add(size)
            .ok_or_else(|| InterpError::Trap("E-VM-MEMORY".to_owned()))?;
        if end > self.mem.len() as u64 {
            return Err(InterpError::Trap("E-VM-MEMORY".to_owned()));
        }
        let mut v = 0u64;
        for i in 0..size {
            v |= (self.mem[(addr + i) as usize] as u64) << (8 * i);
        }
        Ok(v)
    }

    fn write(&mut self, addr: u64, size: u64, v: u64) -> Result<(), InterpError> {
        if addr == 0 {
            return Err(InterpError::Trap("E-VM-NULL-DEREF".to_owned()));
        }
        let end = addr
            .checked_add(size)
            .ok_or_else(|| InterpError::Trap("E-VM-MEMORY".to_owned()))?;
        if end > self.mem.len() as u64 {
            return Err(InterpError::Trap("E-VM-MEMORY".to_owned()));
        }
        for i in 0..size {
            self.mem[(addr + i) as usize] = ((v >> (8 * i)) & 0xff) as u8;
        }
        Ok(())
    }

    fn reg(regs: &BTreeMap<u32, Val>, r: Reg) -> Result<Val, InterpError> {
        regs.get(&r.0)
            .copied()
            .ok_or_else(|| InterpError::Other(format!("register %{} is not defined", r.0)))
    }

    fn call(&mut self, name: &str, args: Vec<Val>) -> Result<Vec<Val>, InterpError> {
        let f = self
            .funcs
            .get(name)
            .cloned()
            .ok_or_else(|| InterpError::Other(format!("unknown function {name}")))?;
        if f.params.len() != args.len() {
            return Err(InterpError::Other(format!(
                "arity mismatch calling {name}: expected {}, got {}",
                f.params.len(),
                args.len()
            )));
        }
        self.depth += 1;
        if self.depth > 256 {
            self.depth -= 1;
            return Err(InterpError::Trap("E-VM-FRAME-BUDGET".to_owned()));
        }
        let mut regs: BTreeMap<u32, Val> = BTreeMap::new();
        for (i, a) in args.iter().enumerate() {
            regs.insert(i as u32, *a);
        }
        let mut block_id = f.entry;
        let mut prev: Option<usize> = None;
        let result = loop {
            let block = f
                .blocks
                .iter()
                .find(|b| b.id == block_id)
                .ok_or_else(|| InterpError::Other(format!("missing block {block_id}")))?;
            // Phis read the predecessor end state, so resolve them all first.
            let mut pending = Vec::new();
            for inst in &block.insts {
                if let LirInst::Phi { dst, ty, incomings } = inst {
                    let p = prev.ok_or_else(|| {
                        InterpError::Other("phi in a block without predecessor".to_owned())
                    })?;
                    let (_, r) = incomings.iter().find(|(b, _)| *b == p).ok_or_else(|| {
                        InterpError::Other(format!("phi has no incoming for block {p}"))
                    })?;
                    let v = Self::reg(&regs, *r)?;
                    pending.push((
                        *dst,
                        Val {
                            ty: *ty,
                            bits: v.bits,
                        },
                    ));
                }
            }
            for (d, v) in pending {
                regs.insert(d.0, v);
            }
            for inst in &block.insts {
                self.exec(inst, &mut regs)?;
            }
            match &block.terminator {
                LirTerminator::Jump(t) => {
                    prev = Some(block_id);
                    block_id = *t;
                }
                LirTerminator::Branch {
                    cond,
                    if_true,
                    if_false,
                } => {
                    let c = Self::reg(&regs, *cond)?.bits;
                    prev = Some(block_id);
                    block_id = if c != 0 { *if_true } else { *if_false };
                }
                LirTerminator::Return(rs) => {
                    let mut out = Vec::with_capacity(rs.len());
                    for r in rs {
                        out.push(Self::reg(&regs, *r)?);
                    }
                    break out;
                }
                LirTerminator::AsmGoto { .. } => {
                    self.depth -= 1;
                    return Err(InterpError::Other(
                        "asm goto is not executable by the test LIR interpreter (the VM faults E-VM-ASM)"
                            .to_owned(),
                    ));
                }
                LirTerminator::Trap { code } => {
                    self.depth -= 1;
                    return Err(InterpError::Trap(code.clone()));
                }
                LirTerminator::Unreachable => {
                    self.depth -= 1;
                    return Err(InterpError::Other("unreachable terminator".to_owned()));
                }
            }
        };
        self.depth -= 1;
        Ok(result)
    }

    fn exec(&mut self, inst: &LirInst, regs: &mut BTreeMap<u32, Val>) -> Result<(), InterpError> {
        match inst {
            LirInst::Phi { .. } => {}
            // N-01b (AC-NATIVE-12): a mutable module-level cell is shared
            // storage; the interpreter models it as one named slot per cell.
            LirInst::CellAddr { dst, name } => {
                regs.insert(
                    dst.0,
                    Val {
                        ty: LirType::Ptr,
                        bits: name.len() as u64,
                    },
                );
            }
            LirInst::ConstInt { dst, ty, bits } => {
                regs.insert(
                    dst.0,
                    Val {
                        ty: *ty,
                        bits: mask(*ty, *bits),
                    },
                );
            }
            LirInst::ConstBool { dst, value } => {
                regs.insert(
                    dst.0,
                    Val {
                        ty: LirType::Bool,
                        bits: u64::from(*value),
                    },
                );
            }
            LirInst::ConstFloat { dst, ty, bits } => {
                regs.insert(
                    dst.0,
                    Val {
                        ty: *ty,
                        bits: mask(*ty, *bits),
                    },
                );
            }
            LirInst::ConstDyn { .. } => {
                return Err(InterpError::Other(
                    "dynamic-value constants are not supported by the test LIR interpreter"
                        .to_owned(),
                ));
            }
            LirInst::Asm { .. } => {
                return Err(InterpError::Other(
                    "inline assembly is not executable by the test LIR interpreter (the VM faults E-VM-ASM)"
                        .to_owned(),
                ));
            }
            LirInst::ConstFunc { dst, function } => {
                regs.insert(
                    dst.0,
                    Val {
                        ty: LirType::Ptr,
                        bits: *function as u64,
                    },
                );
            }
            LirInst::MakeClosure { dst, function, env } => {
                let env = match env {
                    Some(env) => Some(Self::reg(regs, *env)?.bits),
                    None => None,
                };
                // Handle 0 stays reserved so it can act as a null function value.
                self.closures.push((*function, env));
                regs.insert(
                    dst.0,
                    Val {
                        ty: LirType::Ptr,
                        bits: self.closures.len() as u64,
                    },
                );
            }
            LirInst::DynBox { .. }
            | LirInst::DynUnbox { .. }
            | LirInst::DynUnary { .. }
            | LirInst::DynBinary { .. }
            | LirInst::DynContainer { .. } => {
                return Err(InterpError::Other(
                    "dynamic-value instructions are not supported by the test LIR interpreter"
                        .to_owned(),
                ));
            }
            LirInst::Slice { .. } => {
                return Err(InterpError::Other(
                    "slice instructions are not supported by the test LIR interpreter".to_owned(),
                ));
            }
            LirInst::Map { .. } => {
                return Err(InterpError::Other(
                    "map instructions are not supported by the test LIR interpreter".to_owned(),
                ));
            }
            LirInst::Str { .. } => {
                return Err(InterpError::Other(
                    "string instructions are not supported by the test LIR interpreter".to_owned(),
                ));
            }
            LirInst::Interface { dst, op, args } => self.exec_interface(dst, op, args, regs)?,
            LirInst::Chan { .. } => {
                return Err(InterpError::Other(
                    "channel instructions are not supported by the test LIR interpreter".to_owned(),
                ));
            }
            LirInst::Spawn { .. } => {
                return Err(InterpError::Other(
                    "goroutine spawns are not supported by the test LIR interpreter".to_owned(),
                ));
            }
            LirInst::Select { .. } => {
                return Err(InterpError::Other(
                    "select instructions are not supported by the test LIR interpreter".to_owned(),
                ));
            }
            LirInst::DeferPush { .. } | LirInst::DeferRun => {
                return Err(InterpError::Other(
                    "defer instructions are not supported by the test LIR interpreter".to_owned(),
                ));
            }
            LirInst::Exception { .. } => {
                return Err(InterpError::Other(
                    "exception instructions are not supported by the test LIR interpreter"
                        .to_owned(),
                ));
            }
            LirInst::Alloca { dst, size, count } => {
                let c = Self::reg(regs, *count)?;
                // `StackAllocAt` reads the element count as a signed integer and
                // rejects anything <= 0 (a zero or negative VLA length).
                let c = if is_signed(c.ty) {
                    sext(c.ty, c.bits)
                } else {
                    mask(c.ty, c.bits) as i64
                };
                if c <= 0 {
                    return Err(InterpError::Trap("E-VM-ARRAY-BOUNDS".to_owned()));
                }
                let addr = self.alloc(size.saturating_mul(c as u64));
                regs.insert(
                    dst.0,
                    Val {
                        ty: LirType::Ptr,
                        bits: addr,
                    },
                );
            }
            LirInst::BinOp {
                dst,
                op,
                ty,
                lhs,
                rhs,
                checked,
            } => {
                let l = Self::reg(regs, *lhs)?.bits;
                let r = Self::reg(regs, *rhs)?.bits;
                let bits = self.binop(*op, *ty, l, r, *checked)?;
                regs.insert(dst.0, Val { ty: *ty, bits });
            }
            LirInst::UnOp {
                dst,
                op,
                ty,
                src,
                checked,
            } => {
                let s = Self::reg(regs, *src)?.bits;
                let bits = self.unop(*op, *ty, s, *checked)?;
                regs.insert(dst.0, Val { ty: *ty, bits });
            }
            LirInst::Cmp {
                dst,
                op,
                ty,
                lhs,
                rhs,
            } => {
                let l = Self::reg(regs, *lhs)?.bits;
                let r = Self::reg(regs, *rhs)?.bits;
                let b = self.cmp(*op, *ty, l, r);
                regs.insert(
                    dst.0,
                    Val {
                        ty: LirType::Bool,
                        bits: u64::from(b),
                    },
                );
            }
            LirInst::Cast {
                dst,
                kind,
                from,
                to,
                src,
            } => {
                let s = Self::reg(regs, *src)?.bits;
                let bits = self.cast(*kind, *from, *to, s)?;
                regs.insert(dst.0, Val { ty: *to, bits });
            }
            LirInst::Gep {
                dst,
                base,
                index,
                scale,
            } => {
                let b = Self::reg(regs, *base)?.bits;
                let i = Self::reg(regs, *index)?;
                let i = if is_signed(i.ty) {
                    sext(i.ty, i.bits) as u64
                } else {
                    mask(i.ty, i.bits)
                };
                let addr = b.wrapping_add(i.wrapping_mul(*scale));
                regs.insert(
                    dst.0,
                    Val {
                        ty: LirType::Ptr,
                        bits: addr,
                    },
                );
            }
            LirInst::PtrDiff {
                dst,
                ty,
                lhs,
                rhs,
                scale,
            } => {
                let l = Self::reg(regs, *lhs)?.bits as i64;
                let r = Self::reg(regs, *rhs)?.bits as i64;
                let d = l.wrapping_sub(r);
                let v = if *scale == 0 { 0 } else { d / (*scale as i64) };
                regs.insert(
                    dst.0,
                    Val {
                        ty: *ty,
                        bits: mask(*ty, v as u64),
                    },
                );
            }
            LirInst::Load { dst, ty, addr } => {
                let a = Self::reg(regs, *addr)?.bits;
                let v = self.read(a, bytes_of(*ty))?;
                regs.insert(
                    dst.0,
                    Val {
                        ty: *ty,
                        bits: mask(*ty, v),
                    },
                );
            }
            LirInst::Store { ty, addr, src } => {
                let a = Self::reg(regs, *addr)?.bits;
                let v = Self::reg(regs, *src)?.bits;
                self.write(a, bytes_of(*ty), mask(*ty, v))?;
            }
            LirInst::Call {
                dst,
                ty,
                callee,
                args,
                ..
            } => {
                let mut av = Vec::with_capacity(args.len());
                for r in args {
                    av.push(Self::reg(regs, *r)?);
                }
                let out = self.call_symbol(callee, &av)?;
                if let (Some(d), Some(t)) = (dst, ty) {
                    let v = out.first().copied().ok_or_else(|| {
                        InterpError::Other(format!("call to {callee} produced no value"))
                    })?;
                    regs.insert(
                        d.0,
                        Val {
                            ty: *t,
                            bits: mask(*t, v.bits),
                        },
                    );
                }
            }
            LirInst::CallIndirect {
                dst,
                ty,
                callee,
                args,
                is_closure,
            } => {
                let target = Self::reg(regs, *callee)?.bits;
                let (function, env) = if *is_closure {
                    if target == 0 {
                        return Err(InterpError::Trap("E-VM-NULL-CALL".to_owned()));
                    }
                    *self.closures.get(target as usize - 1).ok_or_else(|| {
                        InterpError::Other(format!("closure handle {target} is not known"))
                    })?
                } else {
                    (target as usize, None)
                };
                let name = self.order.get(function).cloned().ok_or_else(|| {
                    InterpError::Other(format!("function {function} is not known"))
                })?;
                let mut av = Vec::with_capacity(args.len() + usize::from(env.is_some()));
                if let Some(env) = env {
                    av.push(Val {
                        ty: LirType::Ptr,
                        bits: env,
                    });
                }
                for r in args {
                    av.push(Self::reg(regs, *r)?);
                }
                let out = self.call_symbol(&name, &av)?;
                if let (Some(d), Some(t)) = (dst, ty) {
                    let v = out.first().copied().ok_or_else(|| {
                        InterpError::Other(format!("call to {name} produced no value"))
                    })?;
                    regs.insert(
                        d.0,
                        Val {
                            ty: *t,
                            bits: mask(*t, v.bits),
                        },
                    );
                }
            }
            // W13-A (VA-1 D): the test LIR interpreter is a fixed-arity oracle;
            // va_list builtins belong to the native C route.
            LirInst::MarkVariadic
            | LirInst::VaStart { .. }
            | LirInst::VaEnd { .. }
            | LirInst::VaCopy { .. }
            | LirInst::VaArg { .. } => {
                return Err(InterpError::Other(
                    "va_list builtins are not supported by the test LIR interpreter".to_owned(),
                ));
            }
            LirInst::FrameAddr { .. } | LirInst::ReturnAddr { .. } => {
                return Err(InterpError::Other(
                    "address builtins are not supported by the test LIR interpreter".to_owned(),
                ));
            }
        }
        Ok(())
    }

    /// Interface handles live in a side table; see `iface.rs`.
    fn call_symbol(&mut self, name: &str, args: &[Val]) -> Result<Vec<Val>, InterpError> {
        if self.funcs.contains_key(name) {
            return self.call(name, args.to_vec());
        }
        let arg = |i: usize| -> Result<u64, InterpError> {
            args.get(i)
                .map(|v| v.bits)
                .ok_or_else(|| InterpError::Other(format!("{name} is missing argument {i}")))
        };
        match name {
            "putchar" => {
                let b = (arg(0)? & 0xff) as u8;
                self.stdout.push(b);
                Ok(vec![Val {
                    ty: LirType::I32,
                    bits: u64::from(b),
                }])
            }
            "malloc" => {
                let addr = self.alloc(arg(0)?);
                Ok(vec![Val {
                    ty: LirType::Ptr,
                    bits: addr,
                }])
            }
            "realloc" => {
                let old = arg(0)?;
                let n = arg(1)?;
                let new = self.alloc(n);
                if let Some(&old_size) = self.sizes.get(&old) {
                    let n_copy = old_size.min(n);
                    for i in 0..n_copy {
                        let b = self.read(old + i, 1)?;
                        self.write(new + i, 1, b)?;
                    }
                }
                Ok(vec![Val {
                    ty: LirType::Ptr,
                    bits: new,
                }])
            }
            "free" => Ok(Vec::new()),
            "memcpy" => {
                let dst = arg(0)?;
                let src = arg(1)?;
                let n = arg(2)?;
                for i in 0..n {
                    let b = self.read(src + i, 1)?;
                    self.write(dst + i, 1, b)?;
                }
                Ok(vec![Val {
                    ty: LirType::Ptr,
                    bits: dst,
                }])
            }
            "memset" => {
                let dst = arg(0)?;
                let fill = arg(1)? & 0xff;
                let n = arg(2)?;
                for i in 0..n {
                    self.write(dst + i, 1, fill)?;
                }
                Ok(Vec::new())
            }
            "sqrt" | "floor" | "ceil" | "fabs" | "sin" | "cos" | "log" | "exp" | "tan"
            | "round" | "trunc" | "pow" | "fmod" | "atan2" => {
                let a = f64::from_bits(arg(0)?);
                let b = if args.len() > 1 {
                    f64::from_bits(arg(1)?)
                } else {
                    0.0
                };
                let v = match name {
                    "sqrt" => a.sqrt(),
                    "floor" => a.floor(),
                    "ceil" => a.ceil(),
                    "fabs" => a.abs(),
                    "sin" => a.sin(),
                    "cos" => a.cos(),
                    "log" => a.ln(),
                    "exp" => a.exp(),
                    "tan" => a.tan(),
                    "round" => a.round(),
                    "trunc" => a.trunc(),
                    "pow" => a.powf(b),
                    // The VM evaluates fmod as Rust `%` and canonicalizes.
                    "fmod" => a % b,
                    _ => a.atan2(b),
                };
                Ok(vec![Val {
                    ty: LirType::F64,
                    bits: canonicalize_f64(v),
                }])
            }
            other => Err(InterpError::Other(format!("unknown symbol {other}"))),
        }
    }

    fn binop(
        &self,
        op: BinOpKind,
        ty: LirType,
        l: u64,
        r: u64,
        checked: bool,
    ) -> Result<u64, InterpError> {
        if is_float(ty) {
            // Float results are canonicalized exactly like the VM
            // (`eval_f32_op` / `eval_f64_op`): NaN never keeps its payload.
            let v = if ty == LirType::F32 {
                let (a, b) = (f32::from_bits(l as u32), f32::from_bits(r as u32));
                let v = match op {
                    BinOpKind::Add => a + b,
                    BinOpKind::Sub => a - b,
                    BinOpKind::Mul => a * b,
                    BinOpKind::Div => a / b,
                    BinOpKind::Rem => a % b,
                    _ => return Err(InterpError::Other("integer op on float".to_owned())),
                };
                u64::from(canonicalize_f32(v))
            } else {
                let (a, b) = (f64::from_bits(l), f64::from_bits(r));
                let v = match op {
                    BinOpKind::Add => a + b,
                    BinOpKind::Sub => a - b,
                    BinOpKind::Mul => a * b,
                    BinOpKind::Div => a / b,
                    BinOpKind::Rem => a % b,
                    _ => return Err(InterpError::Other("integer op on float".to_owned())),
                };
                canonicalize_f64(v)
            };
            return Ok(v);
        }
        if ty == LirType::Bool {
            let (a, b) = (l & 1, r & 1);
            return Ok(match op {
                BinOpKind::And => a & b,
                BinOpKind::Or => a | b,
                BinOpKind::Xor => a ^ b,
                _ => return Err(InterpError::Other("non-logical op on bool".to_owned())),
            });
        }
        // The VM hands the shift count to numerics sign-extended for signed
        // operand types (`InstructionV2::IntOpAt`).
        let rhs = if matches!(op, BinOpKind::Shl | BinOpKind::Shr) && is_signed(ty) {
            sext(ty, r) as u64
        } else {
            r
        };
        eval_int_op(
            bits_of(ty) as u8,
            is_signed(ty),
            numeric_int_op(op),
            overflow_policy(ty, checked),
            l,
            rhs,
        )
        .map_err(int_fault)
    }

    fn unop(&self, op: UnOpKind, ty: LirType, s: u64, checked: bool) -> Result<u64, InterpError> {
        if is_float(ty) {
            return match (op, ty) {
                (UnOpKind::Neg, LirType::F32) => {
                    Ok(u64::from(eval_f32_op(NumericFloatOp::Neg, s as u32, 0)))
                }
                (UnOpKind::Neg, _) => Ok(eval_f64_op(NumericFloatOp::Neg, s, 0)),
                (UnOpKind::Not, _) => Err(InterpError::Other("bitwise not on float".to_owned())),
            };
        }
        if ty == LirType::Bool {
            return match op {
                UnOpKind::Not => Ok(u64::from(mask(ty, s) == 0)),
                UnOpKind::Neg => Err(InterpError::Other("negate on bool".to_owned())),
            };
        }
        let kind = match op {
            UnOpKind::Neg => NumericIntOp::Neg,
            UnOpKind::Not => NumericIntOp::BitNot,
        };
        eval_int_op(
            bits_of(ty) as u8,
            is_signed(ty),
            kind,
            overflow_policy(ty, checked),
            s,
            0,
        )
        .map_err(int_fault)
    }

    fn cmp(&self, op: CmpOpKind, ty: LirType, l: u64, r: u64) -> bool {
        let op = numeric_cmp(op);
        if ty == LirType::Bool {
            let (a, b) = (l & 1, r & 1);
            return match op {
                NumericCmp::Eq => a == b,
                NumericCmp::Ne => a != b,
                NumericCmp::Lt => a < b,
                NumericCmp::Le => a <= b,
                NumericCmp::Gt => a > b,
                NumericCmp::Ge => a >= b,
            };
        }
        if is_float(ty) {
            return if ty == LirType::F32 {
                eval_f32_cmp(op, l as u32, r as u32)
            } else {
                eval_f64_cmp(op, l, r)
            };
        }
        eval_int_cmp(bits_of(ty) as u8, is_signed(ty), op, l, r)
    }

    fn cast(&self, kind: CastKind, from: LirType, to: LirType, s: u64) -> Result<u64, InterpError> {
        // Integer widening/narrowing stays on `mask`/`sext` (not
        // numerics::eval_int_cast) because `Bool` is a 1-bit operand here.
        match kind {
            CastKind::Trunc | CastKind::Bitcast => Ok(mask(to, s)),
            CastKind::Sext => Ok(mask(to, sext(from, s) as u64)),
            CastKind::Zext => Ok(mask(to, mask(from, s))),
            CastKind::IntToFloat => {
                // The VM's own conversions: an integer reaches f32 with ONE
                // rounding. Going through f64 first gives a different answer
                // for integers above 2^53 (P2-2b-12).
                let (width, signed) = (bits_of(from) as u8, is_signed(from));
                Ok(if to == LirType::F32 {
                    u64::from(eval_int_to_f32(width, signed, s))
                } else {
                    eval_int_to_f64(width, signed, s)
                })
            }
            CastKind::FloatToFloat => Ok(if to == LirType::F32 {
                u64::from(eval_f64_to_f32(s))
            } else {
                eval_f32_to_f64(s as u32)
            }),
            CastKind::FloatToInt => {
                // The VM range-checks the TRUNCATED value and reports
                // E-VM-FLOAT-TO-INT (`eval_float_to_int_c11`).
                let v = if from == LirType::F32 {
                    f64::from(f32::from_bits(s as u32))
                } else {
                    f64::from_bits(s)
                };
                let (width, signed) = match to {
                    LirType::I8 => (8, true),
                    LirType::U8 => (8, false),
                    LirType::I16 => (16, true),
                    LirType::U16 => (16, false),
                    LirType::I32 => (32, true),
                    LirType::U32 => (32, false),
                    LirType::I64 => (64, true),
                    LirType::U64 => (64, false),
                    _ => {
                        return Err(InterpError::Other(format!(
                            "FloatToInt to non-integer type {to:?}"
                        )));
                    }
                };
                eval_float_to_int_c11(v, width, signed)
                    .map_err(|_| InterpError::Trap("E-VM-FLOAT-TO-INT".to_owned()))
            }
        }
    }
}
