use super::*;

impl<'e, 'a> FuncCodegen<'e, 'a> {
    // ------------------------------------------------------ DynValue lowering

    /// `DynBox { from_ty }`: box the popped static value into a `utiny_dyn_t*`
    /// (`box_vm_value` parity). DynValue inputs pass through unchanged.
    pub(super) fn emit_dyn_box(&mut self, from_ty: TypeId) -> DiagnosticResult<()> {
        let dyn_ty = self.dyn_ty()?;
        let resolved = self.ctx.resolved(from_ty);
        let kind = self.ctx.kind(resolved)?.clone();
        let (_, val) = self.pop()?;
        let r = self.v();
        match &kind {
            TypeKind::DynValue => {
                // already boxed: identity
                self.push(dyn_ty, val);
                return Ok(());
            }
            TypeKind::Bool => {
                self.rt_str_fn("utiny_dyn_bool", "ptr", &["i32"]);
                let e = self.v();
                self.line(format!("{e} = zext i1 {val} to i32"));
                self.line(format!("{r} = call ptr @utiny_dyn_bool(i32 {e})"));
            }
            TypeKind::Int { width, signed } => {
                // sign/zero-extend to i64 then box as bigint.
                let ext = if *width == IntWidth::I64 {
                    val.clone()
                } else {
                    let e = self.v();
                    let op = if *signed { "sext" } else { "zext" };
                    self.line(format!("{e} = {op} i{} {val} to i64", width.bits()));
                    e
                };
                self.rt_str_fn("utiny_dyn_int_i64", "ptr", &["i64"]);
                self.line(format!("{r} = call ptr @utiny_dyn_int_i64(i64 {ext})"));
            }
            TypeKind::Enum { .. } => {
                let (bits, signed) = self.ctx.int_bits_signed(resolved)?;
                let ext = if bits == 64 {
                    val.clone()
                } else {
                    let e = self.v();
                    let op = if signed { "sext" } else { "zext" };
                    self.line(format!("{e} = {op} i{bits} {val} to i64"));
                    e
                };
                self.rt_str_fn("utiny_dyn_int_i64", "ptr", &["i64"]);
                self.line(format!("{r} = call ptr @utiny_dyn_int_i64(i64 {ext})"));
            }
            TypeKind::Float { width } => {
                // widen f32 -> f64 bits (VM `box_vm_value` canonicalizes to f64)
                let bits64 = self.v();
                match width {
                    FloatWidth::F32 => {
                        let w = self.v();
                        self.line(format!("{w} = fpext float {val} to double"));
                        self.line(format!("{bits64} = bitcast double {w} to i64"));
                    }
                    FloatWidth::F64 => {
                        self.line(format!("{bits64} = bitcast double {val} to i64"));
                    }
                }
                self.rt_str_fn("utiny_dyn_float_bits", "ptr", &["i64"]);
                self.line(format!(
                    "{r} = call ptr @utiny_dyn_float_bits(i64 {bits64})"
                ));
            }
            TypeKind::Complex { elem } => {
                // {re, im} -> widen to f64 pair bits
                let cx_llvm = self.llvm_ty(resolved)?;
                let re = self.v();
                self.line(format!("{re} = extractvalue {cx_llvm} {val}, 0"));
                let im = self.v();
                self.line(format!("{im} = extractvalue {cx_llvm} {val}, 1"));
                let (re64, im64) = match elem {
                    FloatWidth::F32 => {
                        let a = self.v();
                        self.line(format!("{a} = fpext float {re} to double"));
                        let b = self.v();
                        self.line(format!("{b} = fpext float {im} to double"));
                        (a, b)
                    }
                    FloatWidth::F64 => (re, im),
                };
                let rb = self.v();
                self.line(format!("{rb} = bitcast double {re64} to i64"));
                let ib = self.v();
                self.line(format!("{ib} = bitcast double {im64} to i64"));
                self.rt_str_fn("utiny_dyn_complex_bits", "ptr", &["i64", "i64"]);
                self.line(format!(
                    "{r} = call ptr @utiny_dyn_complex_bits(i64 {rb}, i64 {ib})"
                ));
            }
            TypeKind::String => {
                // {ptr, i64} -> utiny_dyn_str(data, len)
                let dp = self.v();
                self.line(format!("{dp} = extractvalue {{ptr, i64}} {val}, 0"));
                let ln = self.v();
                self.line(format!("{ln} = extractvalue {{ptr, i64}} {val}, 1"));
                self.rt_str_fn("utiny_dyn_str", "ptr", &["ptr", "i64"]);
                self.line(format!("{r} = call ptr @utiny_dyn_str(ptr {dp}, i64 {ln})"));
            }
            TypeKind::Func { is_closure, .. } => {
                self.rt_str_fn("utiny_dyn_func", "ptr", &["i32", "ptr", "i32"]);
                // Recover the compile-time fn index recorded when the fn value was
                // created (ConstFunc / MakeClosure, propagated via locals).
                let idx = self.fn_val_to_idx.get(&val).copied().ok_or_else(|| {
                    native_codegen_error(
                        "E-NATIVE-UNSUPPORTED-INST",
                        format!("dynamic call target `{val}` is not a module-local function"),
                        "only functions defined in this program can be boxed for dynamic calls",
                    )
                })? as u32;
                // Only functions actually boxed as DynValue need a CallDyn dispatch case.
                self.em.dyn_call_fns.insert(idx as usize);
                if *is_closure {
                    // {ptr fn, ptr env} aggregate: env is the runtime second field.
                    let ep = self.v();
                    self.line(format!("{ep} = extractvalue {{ptr, ptr}} {val}, 1"));
                    self.line(format!(
                        "{r} = call ptr @utiny_dyn_func(i32 {idx}, ptr {ep}, i32 1)"
                    ));
                } else {
                    self.line(format!(
                        "{r} = call ptr @utiny_dyn_func(i32 {idx}, ptr null, i32 0)"
                    ));
                }
            }
            TypeKind::Unit => {
                // `None`/`NoneType` boxes to the Null dynamic value.
                self.rt_str_fn("utiny_dyn_null", "ptr", &[]);
                self.line(format!("{r} = call ptr @utiny_dyn_null()"));
            }
            _ => {
                return Err(native_codegen_error(
                    "E-NATIVE-UNSUPPORTED-TYPE",
                    format!(
                        "DynBox from static type {kind:?} is not yet supported by native lowering"
                    ),
                    "supported: bool/int/enum/float/complex/string/func/unit/dyn (containers via DynContainer)",
                ));
            }
        }
        self.push(dyn_ty, r);
        Ok(())
    }

    /// Recovers the IR function index for a function-pointer SSA value that names a
    /// global function symbol (produced by `ConstFunc`/`MakeClosure`).
    /// `DynConst { lit }`: materialize a constant dynamic value.
    pub(super) fn emit_dyn_const(
        &mut self,
        lit: &utiny_ir::v2::inst::DynLiteral,
    ) -> DiagnosticResult<()> {
        use utiny_ir::v2::inst::DynLiteral as L;
        let dyn_ty = self.dyn_ty()?;
        let r = self.v();
        match lit {
            L::Null => {
                self.rt_str_fn("utiny_dyn_null", "ptr", &[]);
                self.line(format!("{r} = call ptr @utiny_dyn_null()"));
            }
            L::Bool(b) => {
                self.rt_str_fn("utiny_dyn_bool", "ptr", &["i32"]);
                let v = if *b { 1 } else { 0 };
                self.line(format!("{r} = call ptr @utiny_dyn_bool(i32 {v})"));
            }
            L::BigInt(dec) => {
                // intern the decimal literal as a string constant, parse at runtime
                let bytes = dec.as_bytes().to_vec();
                let gid = self.em.intern_string(&bytes);
                self.rt_str_fn("utiny_bigint_parse_decimal_n", "ptr", &["ptr", "i64"]);
                self.rt_str_fn("utiny_dyn_int_bigint", "ptr", &["ptr"]);
                let bp = self.v();
                self.line(format!(
                    "{bp} = getelementptr [{} x i8], ptr @\"str{gid}\", i64 0, i64 0",
                    bytes.len()
                ));
                let bi = self.v();
                self.line(format!(
                    "{bi} = call ptr @utiny_bigint_parse_decimal_n(ptr {bp}, i64 {})",
                    bytes.len()
                ));
                self.line(format!("{r} = call ptr @utiny_dyn_int_bigint(ptr {bi})"));
            }
            L::Float(bits) => {
                self.rt_str_fn("utiny_dyn_float_bits", "ptr", &["i64"]);
                self.line(format!("{r} = call ptr @utiny_dyn_float_bits(i64 {bits})"));
            }
            L::Complex { re_bits, im_bits } => {
                self.rt_str_fn("utiny_dyn_complex_bits", "ptr", &["i64", "i64"]);
                self.line(format!(
                    "{r} = call ptr @utiny_dyn_complex_bits(i64 {re_bits}, i64 {im_bits})"
                ));
            }
            L::Str(b) => {
                let gid = self.em.intern_string(b);
                self.rt_str_fn("utiny_dyn_str", "ptr", &["ptr", "i64"]);
                let dp = self.v();
                self.line(format!(
                    "{dp} = getelementptr [{} x i8], ptr @\"str{gid}\", i64 0, i64 0",
                    b.len()
                ));
                self.line(format!(
                    "{r} = call ptr @utiny_dyn_str(ptr {dp}, i64 {})",
                    b.len()
                ));
            }
            L::Bytes(b) => {
                let gid = self.em.intern_string(b);
                self.rt_str_fn("utiny_dyn_bytes", "ptr", &["ptr", "i64"]);
                let dp = self.v();
                self.line(format!(
                    "{dp} = getelementptr [{} x i8], ptr @\"str{gid}\", i64 0, i64 0",
                    b.len()
                ));
                self.line(format!(
                    "{r} = call ptr @utiny_dyn_bytes(ptr {dp}, i64 {})",
                    b.len()
                ));
            }
        }
        self.push(dyn_ty, r);
        Ok(())
    }
}
