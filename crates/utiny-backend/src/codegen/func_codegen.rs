use super::*;

// ============================================================================
// Per-function codegen
// ============================================================================

pub(super) struct FuncCodegen<'e, 'a> {
    pub(super) em: &'e mut Emitter<'a>,
    pub(super) ir: &'e ProgramIrV2,
    pub(super) fn_idx: usize,
    pub(super) dbg_scope: Option<usize>,
    pub(super) cur_dbg: Option<usize>,
    pub(super) has_defer_frame: bool,
    pub(super) needs_cleanup_frame: bool,
    pub(super) cleanup_marker_slot: Option<String>,
    pub(super) ctx: TyLower<'a>,
    pub(super) vstack: Vec<(TypeId, String)>,
    pub(super) locals: Vec<Option<(TypeId, String)>>,
    /// SSA value name -> IR function index for fn values (ConstFunc / MakeClosure),
    /// propagated through StoreLocal/LoadLocal so `DynBox` recovers the index.
    pub(super) fn_val_to_idx: std::collections::BTreeMap<String, usize>,
    pub(super) fn_slot_to_idx: std::collections::BTreeMap<usize, usize>,
    pub(super) vcounter: usize,
    pub(super) trap_counter: usize,
    pub(super) out: String,
}

impl<'e, 'a> FuncCodegen<'e, 'a> {
    pub(super) fn v(&mut self) -> String {
        let n = self.vcounter;
        self.vcounter += 1;
        format!("%v{n}")
    }

    pub(super) fn line(&mut self, text: impl AsRef<str>) {
        match self.cur_dbg {
            Some(node) => {
                let _ = writeln!(self.out, "  {}, !dbg !{node}", text.as_ref());
            }
            None => {
                let _ = writeln!(self.out, "  {}", text.as_ref());
            }
        }
    }

    pub(super) fn pop(&mut self) -> DiagnosticResult<(TypeId, String)> {
        self.vstack.pop().ok_or_else(|| {
            native_codegen_error(
                "E-NATIVE-STACK-UNDERFLOW",
                "operand stack underflow",
                "internal compiler invariant violated; verified IR must keep a balanced stack",
            )
        })
    }

    pub(super) fn push(&mut self, ty: TypeId, val: String) {
        self.vstack.push((ty, val));
    }

    pub(super) fn llvm_ty(&mut self, ty: TypeId) -> DiagnosticResult<String> {
        self.ctx.ty(ty)
    }

    // ------------------------------------------------------------- helpers

    /// Emits a conditional trap: `%cond` true → continue, false → call trap + unreachable.
    pub(super) fn guard(&mut self, cond: String, trap_fn: &'static str) {
        let n = self.trap_counter;
        self.trap_counter += 1;
        self.em.rt(trap_fn);
        self.em
            .decl(format!("declare void @{trap_fn}() cold noreturn"));
        self.line(format!("br i1 {cond}, label %cont{n}, label %trap{n}"));
        let _ = writeln!(self.out, "trap{n}:");
        self.line(format!("call void @{trap_fn}()"));
        self.line("unreachable");
        let _ = writeln!(self.out, "cont{n}:");
    }

    pub(super) fn null_guard(&mut self, ptr: &str) {
        let c = self.v();
        self.line(format!("{c} = icmp ne ptr {ptr}, null"));
        self.guard(c, "utiny_rt_trap_null");
    }

    pub(super) fn spill(&mut self, ty: TypeId, val: &str) -> DiagnosticResult<String> {
        let llvm_ty = self.ctx.ty(ty)?;
        let align = self.ctx.align_of(ty);
        let slot = self.v();
        self.line(format!("{slot} = alloca {llvm_ty}, align {align}"));
        self.line(format!("store {llvm_ty} {val}, ptr {slot}, align {align}"));
        Ok(slot)
    }

    pub(super) fn gep_byte_offset(&mut self, base: &str, offset: u64) -> String {
        let r = self.v();
        self.line(format!("{r} = getelementptr i8, ptr {base}, i64 {offset}"));
        r
    }

    pub(super) fn canon_nan(&mut self, val: &str, width: FloatWidth) -> String {
        let ft = match width {
            FloatWidth::F32 => "float",
            FloatWidth::F64 => "double",
        };
        let c = self.v();
        self.line(format!("{c} = fcmp uno {ft} {val}, {val}"));
        let r = self.v();
        let nan_bits = match width {
            FloatWidth::F32 => 0x7FC0_0000_u64,
            FloatWidth::F64 => 0x7FF8_0000_0000_0000_u64,
        };
        self.line(format!(
            "{r} = select i1 {c}, {ft} {nan_const}, {ft} {val}",
            nan_const = float_hex_const(width, nan_bits)
        ));
        r
    }
}
