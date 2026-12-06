use super::*;

impl<'e, 'a> FuncCodegen<'e, 'a> {
    pub(super) fn emit_const_family(&mut self, inst: &InstructionV2) -> DiagnosticResult<()> {
        match inst {
            InstructionV2::ConstUnit => {}
            InstructionV2::ConstBool(b) => {
                let ty = self.em.table.get(TypeId(1)).map(|_| TypeId(1)).unwrap();
                self.push(ty, if *b { "1".to_owned() } else { "0".to_owned() });
            }
            InstructionV2::ConstInt { ty, bits } => {
                let (w, _) = self.ctx.int_bits_signed(*ty)?;
                let masked = mask_bits(*bits, w);
                self.push(*ty, masked.to_string());
            }
            InstructionV2::ConstFloat { ty, bits } => {
                let _fty = self.llvm_ty(*ty)?;
                let width = match self.ctx.kind(*ty)? {
                    TypeKind::Float { width } => *width,
                    _ => unreachable!(),
                };
                self.push(*ty, float_hex_const(width, *bits));
            }
            InstructionV2::ConstComplex {
                ty,
                re_bits,
                im_bits,
            } => {
                let llvm_ty = self.llvm_ty(*ty)?;
                let width = match self.ctx.kind(*ty)? {
                    TypeKind::Complex { elem } => *elem,
                    _ => unreachable!(),
                };
                let re = float_hex_const(width, *re_bits);
                let im = float_hex_const(width, *im_bits);
                let ft = match width {
                    FloatWidth::F32 => "float",
                    FloatWidth::F64 => "double",
                };
                let a = self.v();
                self.line(format!("{a} = insertvalue {llvm_ty} undef, {ft} {re}, 0"));
                let b = self.v();
                self.line(format!("{b} = insertvalue {llvm_ty} {a}, {ft} {im}, 1"));
                self.push(*ty, b);
            }
            InstructionV2::ConstString(bytes) => {
                let id = self.em.intern_string(bytes);
                let n = bytes.len();
                let gep = self.v();
                self.line(format!(
                    "{gep} = getelementptr [{n} x i8], ptr @\"str{id}\", i64 0, i64 0"
                ));
                let a = self.v();
                self.line(format!(
                    "{a} = insertvalue {{ptr, i64}} undef, ptr {gep}, 0"
                ));
                let b = self.v();
                self.line(format!("{b} = insertvalue {{ptr, i64}} {a}, i64 {n}, 1"));
                let str_ty = self.find_type_id(TypeKind::String)?;
                self.push(str_ty, b);
            }
            InstructionV2::ConstNull(ty) => {
                // LLVM `null` is only valid for pointer-typed values; aggregate
                // nulls (closures, strings, slices) lower to `zeroinitializer`.
                let is_ptr = matches!(
                    self.ctx.kind(*ty)?,
                    TypeKind::Pointer { .. }
                        | TypeKind::Func {
                            is_closure: false,
                            ..
                        }
                );
                self.push(
                    *ty,
                    if is_ptr {
                        "null".to_owned()
                    } else {
                        "zeroinitializer".to_owned()
                    },
                );
            }
            InstructionV2::ConstFunc { ty, function } => {
                // `ConstFunc` with a closure-capable Func TypeId is rejected by
                // `verify_ir_v2`; only plain function pointers reach codegen.
                let name = self.fn_ref_name(*function);
                debug_assert!(matches!(
                    self.em.table.get(self.em.table.unwrap_named(*ty)),
                    Some(TypeKind::Func {
                        is_closure: false,
                        ..
                    })
                ));
                self.fn_val_to_idx.insert(name.clone(), *function);
                self.push(*ty, name.clone());
            }
            InstructionV2::ZeroInit(ty) => {
                let llvm_ty = self.llvm_ty(*ty)?;
                self.push(*ty, "zeroinitializer".to_owned());
                let _ = llvm_ty;
            }
            InstructionV2::Local(..) => {}
            _ => unreachable!("instruction is not part of the const family"),
        }
        Ok(())
    }
}
