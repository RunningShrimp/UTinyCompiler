use super::*;

impl<'p, 'x> FnLower<'p, 'x> {
    /// Builds a `String` value from a format string + args.
    pub(super) fn build_format_string(&mut self, parsed: &[Expr], expr: &Expr) {
        let Some((first, args)) = parsed.split_first() else {
            self.const_string("");
            return;
        };
        let fmt = match &first.kind {
            ExprKind::Lit(LitExpr::Str(s)) => s.clone(),
            _ => {
                // Non-literal: pass through.
                self.lower_expr(first);
                return;
            }
        };
        // Parse the format string into literal pieces and argument slots.
        let mut pieces: Vec<FormatPiece> = Vec::new();
        let mut cur = String::new();
        let bytes = fmt.as_bytes();
        let mut i = 0;
        let mut arg_idx = 0;
        while i < bytes.len() {
            if bytes[i] == b'{' && i + 1 < bytes.len() && bytes[i + 1] == b'{' {
                cur.push('{');
                i += 2;
            } else if bytes[i] == b'}' && i + 1 < bytes.len() && bytes[i + 1] == b'}' {
                cur.push('}');
                i += 2;
            } else if bytes[i] == b'{' {
                let mut j = i + 1;
                let mut debug = false;
                while j < bytes.len() && bytes[j] != b'}' {
                    if bytes[j] == b':' && j + 1 < bytes.len() && bytes[j + 1] == b'?' {
                        debug = true;
                    }
                    j += 1;
                }
                if !cur.is_empty() {
                    pieces.push(FormatPiece::Lit(std::mem::take(&mut cur)));
                }
                pieces.push(FormatPiece::Arg {
                    index: arg_idx,
                    debug,
                });
                arg_idx += 1;
                i = j + 1;
            } else {
                cur.push(bytes[i] as char);
                i += 1;
            }
        }
        if !cur.is_empty() {
            pieces.push(FormatPiece::Lit(cur));
        }
        // Fold pieces into one string via concatenation.
        let acc_slot = self.new_cell_slot(&Ty::String);
        self.alloc_cell(acc_slot);
        self.const_string("");
        self.store_slot(acc_slot);
        for piece in pieces {
            match piece {
                FormatPiece::Lit(s) => {
                    self.load_slot(acc_slot);
                    self.const_string(&s);
                    self.emit(Inst::StringConcatAt {
                        source: expr.span.clone(),
                    });
                    self.store_slot(acc_slot);
                }
                FormatPiece::Arg { index, debug } => {
                    if let Some(arg) = args.get(index) {
                        let aty = self.expr_ty(arg);
                        // Stage the piece in its own cell so the accumulator never sits
                        // on the operand stack across block boundaries.
                        let piece_slot = self.new_cell_slot(&Ty::String);
                        self.alloc_cell(piece_slot);
                        if debug {
                            self.lower_debug_value(arg, &aty, expr);
                        } else {
                            self.lower_display_value(arg, &aty, expr);
                        }
                        self.store_slot(piece_slot);
                        self.load_slot(acc_slot);
                        self.load_slot(piece_slot);
                        self.emit(Inst::StringConcatAt {
                            source: expr.span.clone(),
                        });
                        self.store_slot(acc_slot);
                    }
                }
            }
        }
        // Append newline for *ln macros (handled by caller context via name).
        self.load_slot(acc_slot);
        // Determine newline from the macro name in the expr kind.
        if let ExprKind::MacroCall { name, .. } = &expr.kind {
            if matches!(name.as_str(), "println" | "eprintln") {
                self.const_string("\n");
                self.emit(Inst::StringConcatAt {
                    source: expr.span.clone(),
                });
            }
        }
    }

    /// Converts a Display value to String.
    pub(super) fn lower_display_value(&mut self, arg: &Expr, aty: &Ty, expr: &Expr) {
        // References: dereference thin layers, keeping fat values (`&str`, `&[T]`)
        // which already ARE the display value.
        if matches!(aty, Ty::Ref { .. }) {
            self.lower_expr(arg);
            let mut cur = aty.clone();
            while let Ty::Ref { inner, .. } = &cur {
                if matches!(inner.as_ref(), Ty::Str | Ty::Slice(_) | Ty::Vec(_)) {
                    // Fat reference: the value is already the string/slice.
                    cur = (**inner).clone();
                    break;
                }
                let ptr_ty = self.ptr_ty_id(inner);
                self.emit(Inst::LoadPtrAt {
                    ptr_ty,
                    volatile: false,
                    atomic: false,
                    source: expr.span.clone(),
                });
                cur = (**inner).clone();
            }
            match &cur {
                Ty::Bool | Ty::Char => self.display_value_of(&cur, expr),
                t if t.is_int() || t.is_float() => self.display_value_of(&cur, expr),
                Ty::Str | Ty::String => {}
                Ty::Slice(_) | Ty::Vec(_) => {
                    self.lower_debug_value(arg, &cur, expr);
                }
                _ => {
                    self.emit(Inst::Drop);
                    self.const_string("<value>");
                }
            }
            return;
        }
        let base = peel_ty(aty);
        match &base {
            Ty::Bool => {
                self.lower_expr(arg);
                let true_b = self.new_block();
                let false_b = self.new_block();
                let end_b = self.new_block();
                let slot = self.new_cell_slot(&Ty::String);
                self.alloc_cell(slot);
                self.branch(true_b, false_b);
                self.set_block(true_b);
                self.const_string("true");
                self.store_slot(slot);
                self.jump(end_b);
                self.set_block(false_b);
                self.const_string("false");
                self.store_slot(slot);
                self.jump(end_b);
                self.set_block(end_b);
                self.load_slot(slot);
            }
            Ty::Char => {
                self.lower_expr(arg);
                self.emit(Inst::CastAt {
                    from: self.cx.table.i32_id(),
                    to: self.cx.table.string_id(),
                    mode: CastMode::RuneToString,
                    source: expr.span.clone(),
                });
            }
            Ty::String | Ty::Str => {
                self.lower_expr(arg);
                // &String/&str: load through.
                if matches!(aty, Ty::Ref { .. }) && matches!(base, Ty::String) {
                    let ptr_ty = self.ptr_ty_id(&base);
                    self.emit(Inst::LoadPtrAt {
                        ptr_ty,
                        volatile: false,
                        atomic: false,
                        source: expr.span.clone(),
                    });
                }
            }
            Ty::Float(_) | Ty::FloatVar => {
                self.lower_expr(arg);
                self.emit_cast(&base, &Ty::Float(super::super::types::FloatKind::F64));
                self.emit(Inst::BuiltinAt {
                    op: StdlibBuiltinOp::FormatF64,
                    aux_ty: None,
                    source: expr.span.clone(),
                });
            }
            t if t.is_int() => {
                self.lower_expr(arg);
                // Display auto-deref: `&i32` prints as `i32`.
                let mut cur_aty = aty.clone();
                while matches!(cur_aty, Ty::Ref { .. }) {
                    let inner = match &cur_aty {
                        Ty::Ref { inner, .. } => (**inner).clone(),
                        _ => unreachable!(),
                    };
                    if inner.is_int() {
                        let ptr_ty = self.ptr_ty_id(&inner);
                        self.emit(Inst::LoadPtrAt {
                            ptr_ty,
                            volatile: false,
                            atomic: false,
                            source: expr.span.clone(),
                        });
                        cur_aty = inner;
                    } else {
                        break;
                    }
                }
                let signed = !matches!(t, Ty::Int(k) if !k.is_signed());
                if signed {
                    self.emit_cast(&base, &Ty::Int(super::super::types::IntKind::I64));
                    self.emit(Inst::BuiltinAt {
                        op: StdlibBuiltinOp::FormatI64,
                        aux_ty: None,
                        source: expr.span.clone(),
                    });
                } else {
                    self.emit_cast(&base, &Ty::Int(super::super::types::IntKind::U64));
                    self.emit(Inst::BuiltinAt {
                        op: StdlibBuiltinOp::FormatU64,
                        aux_ty: None,
                        source: expr.span.clone(),
                    });
                }
            }
            Ty::Ref { .. } => {
                // Dereference thin reference layers (`&T`, `&&str`), keeping fat values
                // (`&str`, `&[T]`) which already ARE the value.
                self.lower_expr(arg);
                let mut cur = aty.clone();
                loop {
                    match &cur {
                        Ty::Ref { inner, .. }
                            if !matches!(inner.as_ref(), Ty::Str | Ty::Slice(_) | Ty::Vec(_)) =>
                        {
                            let ptr_ty = self.ptr_ty_id(inner);
                            self.emit(Inst::LoadPtrAt {
                                ptr_ty,
                                volatile: false,
                                atomic: false,
                                source: expr.span.clone(),
                            });
                            cur = (**inner).clone();
                        }
                        _ => break,
                    }
                }
                let base = peel_ty(&cur);
                match &base {
                    Ty::Str | Ty::String => {}
                    Ty::Bool | Ty::Char => self.display_value_of(&base, expr),
                    t if t.is_int() || t.is_float() => self.display_value_of(&base, expr),
                    _ => {
                        self.emit(Inst::Drop);
                        self.const_string("<value>");
                    }
                }
            }
            _ => {
                // Custom Display impl: call it if present; otherwise Debug fallback.
                self.lower_expr(arg);
                self.display_value_of(&base, expr);
            }
        }
    }
}
