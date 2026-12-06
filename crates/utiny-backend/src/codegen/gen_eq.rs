use super::*;

impl<'a> EqGen<'a> {
    /// Returns the SSA name of an `i1` holding `(*ap) == (*bp)` for `ty`.
    pub(super) fn gen_eq(&mut self, ty: TypeId, ap: &str, bp: &str) -> DiagnosticResult<String> {
        let resolved = self.table.unwrap_named(ty);
        let kind = self.kind(resolved)?.clone();
        match &kind {
            TypeKind::Unit => {
                // Unit payloads are always equal.
                let r = self.v();
                self.line(format!("{r} = icmp eq i1 1, 1"));
                Ok(r)
            }
            TypeKind::Bool | TypeKind::Int { .. } | TypeKind::Enum { .. } => {
                let lt = match &kind {
                    TypeKind::Bool => "i1".to_owned(),
                    TypeKind::Int { width, .. } => match width {
                        IntWidth::I8 => "i8".to_owned(),
                        IntWidth::I16 => "i16".to_owned(),
                        IntWidth::I32 => "i32".to_owned(),
                        IntWidth::I64 => "i64".to_owned(),
                    },
                    TypeKind::Enum { .. } => {
                        let (bits, _) = self.int_bits(resolved)?;
                        format!("i{bits}")
                    }
                    _ => unreachable!(),
                };
                let align = self.align_of(resolved);
                let x = self.v();
                self.line(format!("{x} = load {lt}, ptr {ap}, align {align}"));
                let y = self.v();
                self.line(format!("{y} = load {lt}, ptr {bp}, align {align}"));
                let r = self.v();
                self.line(format!("{r} = icmp eq {lt} {x}, {y}"));
                Ok(r)
            }
            TypeKind::Float { width } => {
                let lt = match width {
                    FloatWidth::F32 => "float",
                    FloatWidth::F64 => "double",
                };
                let align = self.align_of(resolved);
                let x = self.v();
                self.line(format!("{x} = load {lt}, ptr {ap}, align {align}"));
                let y = self.v();
                self.line(format!("{y} = load {lt}, ptr {bp}, align {align}"));
                let r = self.v();
                // `fcmp oeq` matches the VM's `eval_f64_cmp(Eq)` (NaN != NaN).
                self.line(format!("{r} = fcmp oeq {lt} {x}, {y}"));
                Ok(r)
            }
            TypeKind::Complex { elem } => {
                let lt = match elem {
                    FloatWidth::F32 => "float",
                    FloatWidth::F64 => "double",
                };
                let align = self.align_of(resolved);
                let esz = match elem {
                    FloatWidth::F32 => 4u64,
                    FloatWidth::F64 => 8u64,
                };
                // Compare re and im components separately, then AND.
                let x0 = self.v();
                self.line(format!("{x0} = load {lt}, ptr {ap}, align {align}"));
                let y0 = self.v();
                self.line(format!("{y0} = load {lt}, ptr {bp}, align {align}"));
                let ap1 = self.v();
                self.line(format!("{ap1} = getelementptr i8, ptr {ap}, i64 {esz}"));
                let bp1 = self.v();
                self.line(format!("{bp1} = getelementptr i8, ptr {bp}, i64 {esz}"));
                let x1 = self.v();
                self.line(format!("{x1} = load {lt}, ptr {ap1}, align {align}"));
                let y1 = self.v();
                self.line(format!("{y1} = load {lt}, ptr {bp1}, align {align}"));
                let re = self.v();
                self.line(format!("{re} = fcmp oeq {lt} {x0}, {y0}"));
                let im = self.v();
                self.line(format!("{im} = fcmp oeq {lt} {x1}, {y1}"));
                let r = self.v();
                self.line(format!("{r} = and i1 {re}, {im}"));
                Ok(r)
            }
            TypeKind::String => {
                // Load both {ptr, i64} and defer to the deterministic byte compare.
                let x = self.v();
                self.line(format!("{x} = load {{ptr, i64}}, ptr {ap}, align 8"));
                let y = self.v();
                self.line(format!("{y} = load {{ptr, i64}}, ptr {bp}, align 8"));
                let c = self.v();
                self.line(format!(
                    "{c} = call i8 @utiny_str_eq({{ptr, i64}} {x}, {{ptr, i64}} {y})"
                ));
                let r = self.v();
                self.line(format!("{r} = icmp ne i8 {c}, 0"));
                Ok(r)
            }
            TypeKind::Pointer { .. }
            | TypeKind::Chan { .. }
            | TypeKind::Rc { .. }
            | TypeKind::RefCell { .. }
            | TypeKind::Map { .. } => {
                // VM identity semantics: equal iff both null (maps) or same handle.
                // Native pointers compare by address; null == null holds.
                let x = self.v();
                self.line(format!("{x} = load ptr, ptr {ap}, align 8"));
                let y = self.v();
                self.line(format!("{y} = load ptr, ptr {bp}, align 8"));
                let r = self.v();
                self.line(format!("{r} = icmp eq ptr {x}, {y}"));
                Ok(r)
            }
            TypeKind::Func { is_closure, .. } => {
                if *is_closure {
                    // Closure {fn, env}: VM `Closure` eq is "both function none".
                    // Native closure payloads compare fn ptr identity.
                    let x = self.v();
                    self.line(format!("{x} = load {{ptr, ptr}}, ptr {ap}, align 8"));
                    let y = self.v();
                    self.line(format!("{y} = load {{ptr, ptr}}, ptr {bp}, align 8"));
                    let xf = self.v();
                    self.line(format!("{xf} = extractvalue {{ptr, ptr}} {x}, 0"));
                    let yf = self.v();
                    self.line(format!("{yf} = extractvalue {{ptr, ptr}} {y}, 0"));
                    let r = self.v();
                    self.line(format!("{r} = icmp eq ptr {xf}, {yf}"));
                    Ok(r)
                } else {
                    let x = self.v();
                    self.line(format!("{x} = load ptr, ptr {ap}, align 8"));
                    let y = self.v();
                    self.line(format!("{y} = load ptr, ptr {bp}, align 8"));
                    let r = self.v();
                    self.line(format!("{r} = icmp eq ptr {x}, {y}"));
                    Ok(r)
                }
            }
            TypeKind::Slice { .. } => {
                // VM `Slice` eq is "both data null". Compare data pointer null-ness.
                let x = self.v();
                self.line(format!("{x} = load {{ptr, i64, i64}}, ptr {ap}, align 8"));
                let y = self.v();
                self.line(format!("{y} = load {{ptr, i64, i64}}, ptr {bp}, align 8"));
                let xp = self.v();
                self.line(format!("{xp} = extractvalue {{ptr, i64, i64}} {x}, 0"));
                let yp = self.v();
                self.line(format!("{yp} = extractvalue {{ptr, i64, i64}} {y}, 0"));
                let xn = self.v();
                self.line(format!("{xn} = icmp eq ptr {xp}, null"));
                let yn = self.v();
                self.line(format!("{yn} = icmp eq ptr {yp}, null"));
                let r = self.v();
                self.line(format!("{r} = and i1 {xn}, {yn}"));
                Ok(r)
            }
            TypeKind::Array { elem, len } => {
                // Element-wise AND fold.
                let elem = *elem;
                let len = *len;
                let esz = self.size_of(elem).max(1);
                let mut acc: Option<String> = None;
                for i in 0..len {
                    let off = i * esz;
                    let eap = self.v();
                    self.line(format!("{eap} = getelementptr i8, ptr {ap}, i64 {off}"));
                    let ebp = self.v();
                    self.line(format!("{ebp} = getelementptr i8, ptr {bp}, i64 {off}"));
                    let e = self.gen_eq(elem, &eap, &ebp)?;
                    acc = Some(match acc {
                        None => e,
                        Some(prev) => {
                            let r = self.v();
                            self.line(format!("{r} = and i1 {prev}, {e}"));
                            r
                        }
                    });
                }
                match acc {
                    Some(r) => Ok(r),
                    None => {
                        // Zero-length arrays are always equal.
                        let r = self.v();
                        self.line(format!("{r} = icmp eq i1 1, 1"));
                        Ok(r)
                    }
                }
            }
            TypeKind::Struct { fields, size, .. } => {
                let fields = fields.clone();
                let size = *size;
                if fields.iter().any(|f| f.bitfield.is_some()) {
                    // Bitfield struct: byte-wise compare of the whole `[size x i8]`.
                    return self.gen_bytes_eq(ap, bp, size);
                }
                let mut acc: Option<String> = None;
                for f in &fields {
                    let eap = self.v();
                    self.line(format!(
                        "{eap} = getelementptr i8, ptr {ap}, i64 {}",
                        f.byte_offset
                    ));
                    let ebp = self.v();
                    self.line(format!(
                        "{ebp} = getelementptr i8, ptr {bp}, i64 {}",
                        f.byte_offset
                    ));
                    let e = self.gen_eq(f.ty, &eap, &ebp)?;
                    acc = Some(match acc {
                        None => e,
                        Some(prev) => {
                            let r = self.v();
                            self.line(format!("{r} = and i1 {prev}, {e}"));
                            r
                        }
                    });
                }
                match acc {
                    Some(r) => Ok(r),
                    None => {
                        let r = self.v();
                        self.line(format!("{r} = icmp eq i1 1, 1"));
                        Ok(r)
                    }
                }
            }
            TypeKind::Union { size, .. } => {
                // Union: conservative byte-wise compare of the whole representation.
                let size = *size;
                self.gen_bytes_eq(ap, bp, size)
            }
            TypeKind::TaggedEnum { .. } => {
                let size = self.size_of(resolved);
                // 1. Compare tags.
                let ta = self.v();
                self.line(format!("{ta} = load i32, ptr {ap}, align 4"));
                let tb = self.v();
                self.line(format!("{tb} = load i32, ptr {bp}, align 4"));
                let tag_eq = self.v();
                self.line(format!("{tag_eq} = icmp eq i32 {ta}, {tb}"));
                // 2. Payload: byte-wise compare of the payload region is the VM's
                //    structural semantics for the active variant. Because the tag is
                //    already equal, both active variants are the same; compare the
                //    packed payload bytes from offset 4 (skipping padding is not
                //    required for determinism since both sides were built by the
                //    same `MakeTaggedEnum` zero-initialised alloca layout).
                let payload_bytes = size.saturating_sub(4);
                if payload_bytes == 0 {
                    return Ok(tag_eq);
                }
                let pay = self.gen_bytes_eq_offset(ap, bp, 4, payload_bytes)?;
                let r = self.v();
                self.line(format!("{r} = and i1 {tag_eq}, {pay}"));
                Ok(r)
            }
            TypeKind::Interface { .. } => {
                // Nested interface payload: recurse via the dispatcher.
                let x = self.v();
                self.line(format!("{x} = load {{ptr, ptr}}, ptr {ap}, align 8"));
                let y = self.v();
                self.line(format!("{y} = load {{ptr, ptr}}, ptr {bp}, align 8"));
                let xd = self.v();
                self.line(format!("{xd} = extractvalue {{ptr, ptr}} {x}, 0"));
                let xp = self.v();
                self.line(format!("{xp} = extractvalue {{ptr, ptr}} {x}, 1"));
                let yd = self.v();
                self.line(format!("{yd} = extractvalue {{ptr, ptr}} {y}, 0"));
                let yp = self.v();
                self.line(format!("{yp} = extractvalue {{ptr, ptr}} {y}, 1"));
                // nil handling: both desc null -> true; exactly one null -> false.
                let xn = self.v();
                self.line(format!("{xn} = icmp eq ptr {xd}, null"));
                let yn = self.v();
                self.line(format!("{yn} = icmp eq ptr {yd}, null"));
                let both_nil = self.v();
                self.line(format!("{both_nil} = and i1 {xn}, {yn}"));
                let one_nil = self.v();
                self.line(format!("{one_nil} = xor i1 {xn}, {yn}"));
                let not_one = self.v();
                self.line(format!("{not_one} = xor i1 {one_nil}, 1"));
                let call = self.v();
                self.line(format!(
                    "{call} = call i1 @utiny_iface_deep_eq(ptr {xd}, ptr {xp}, ptr {yd}, ptr {yp})"
                ));
                let deep = self.v();
                self.line(format!("{deep} = and i1 {not_one}, {call}"));
                let r = self.v();
                self.line(format!("{r} = or i1 {both_nil}, {deep}"));
                Ok(r)
            }
            TypeKind::DynValue => Err(native_codegen_error(
                "E-NATIVE-UNSUPPORTED-TYPE",
                "DynValue interface payload deep equality lands with the DynValue object model",
                "tracked for the DynValue container milestone",
            )),
            TypeKind::Named { .. } => unreachable!("named resolved above"),
        }
    }
}
