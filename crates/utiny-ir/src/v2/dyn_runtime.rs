//! Deterministic runtime arenas & operations for ADR-017 `DynValue`, `Rc`, and `RefCell`.

use std::cmp::Ordering;

use serde::{Deserialize, Serialize};
use utiny_core::diagnostic::{Diagnostic, DiagnosticResult, SourceSpan};
use utiny_core::numerics::{canonicalize_f32, canonicalize_f64, sign_extend, truncate_bits};

use super::bigint::{BigIntError, DetBigInt};
use super::inst::{DynBinaryOp, DynContainerOp, DynLiteral, DynUnaryOp};
use super::memory::PtrHandle;
use super::types::{FloatWidth, IntWidth, TypeId, TypeKind, TypeTable};
use super::vm::VmValue;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "dyn_kind", rename_all = "snake_case")]
pub enum DynVal {
    Null,
    Bool(bool),
    Int(DetBigInt),
    Float(u64),
    Complex {
        re_bits: u64,
        im_bits: u64,
    },
    Str(Vec<u8>),
    Bytes(Vec<u8>),
    Tuple(Vec<DynVal>),
    List(u64),
    Dict(u64),
    Set(u64),
    Object {
        class_id: u32,
        attrs: u64,
    },
    Func {
        function: usize,
        env: Option<PtrHandle>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DynHashKey {
    Null,
    Int(DetBigInt),
    Float(u64),
    Str(Vec<u8>),
    Bytes(Vec<u8>),
    Tuple(Vec<DynHashKey>),
    Obj(u32, u64),
    Func(usize, Option<PtrHandle>),
}

#[derive(Debug, Clone)]
pub struct RcCell {
    pub elem_ty: TypeId,
    pub strong: usize,
    pub storage: PtrHandle,
    pub mutable: bool,
}

#[derive(Debug, Clone)]
pub struct RefCellState {
    pub elem_ty: TypeId,
    pub storage: PtrHandle,
    /// `0` = unborrowed, `> 0` = shared borrow count, `-1` = exclusive mutable borrow.
    pub borrow_state: i64,
}

#[derive(Debug, Default)]
pub struct DynArena {
    pub lists: Vec<Vec<DynVal>>,
    pub dicts: Vec<Vec<(DynHashKey, DynVal, DynVal)>>,
    pub sets: Vec<Vec<(DynHashKey, DynVal)>>,
    pub rc_cells: Vec<RcCell>,
    pub ref_cells: Vec<RefCellState>,
    pub alloc_items: usize,
    pub max_items: usize,
}

impl DynArena {
    pub fn new(max_memory_bytes: usize) -> Self {
        Self {
            lists: Vec::new(),
            dicts: Vec::new(),
            sets: Vec::new(),
            rc_cells: Vec::new(),
            ref_cells: Vec::new(),
            alloc_items: 0,
            max_items: (max_memory_bytes / 16).max(4096),
        }
    }

    fn charge(&mut self, count: usize, source: &SourceSpan) -> DiagnosticResult<()> {
        let next = self.alloc_items.saturating_add(count);
        if next > self.max_items {
            return Err(Diagnostic::runtime_fault(
                "E-VM-MEMORY-BUDGET",
                "dynamic container allocation exceeds VM memory budget",
                "reduce container size or increase max_memory_bytes",
                Some(source),
            ));
        }
        self.alloc_items = next;
        Ok(())
    }

    pub fn new_list(&mut self, items: Vec<DynVal>, source: &SourceSpan) -> DiagnosticResult<u64> {
        self.charge(items.len().max(1), source)?;
        let id = (self.lists.len() as u64) + 1;
        self.lists.push(items);
        Ok(id)
    }

    pub fn new_dict(
        &mut self,
        pairs: Vec<(DynVal, DynVal)>,
        source: &SourceSpan,
    ) -> DiagnosticResult<u64> {
        self.charge(pairs.len().max(1), source)?;
        let mut entries: Vec<(DynHashKey, DynVal, DynVal)> = Vec::new();
        for (k, v) in pairs {
            let hk = to_hash_key(&k, source)?;
            if let Some(slot) = entries.iter_mut().find(|(ehk, _, _)| *ehk == hk) {
                slot.2 = v;
            } else {
                entries.push((hk, k, v));
            }
        }
        let id = (self.dicts.len() as u64) + 1;
        self.dicts.push(entries);
        Ok(id)
    }

    pub fn new_set(&mut self, items: Vec<DynVal>, source: &SourceSpan) -> DiagnosticResult<u64> {
        self.charge(items.len().max(1), source)?;
        let mut entries: Vec<(DynHashKey, DynVal)> = Vec::new();
        for item in items {
            let hk = to_hash_key(&item, source)?;
            if !entries.iter().any(|(ehk, _)| *ehk == hk) {
                entries.push((hk, item));
            }
        }
        let id = (self.sets.len() as u64) + 1;
        self.sets.push(entries);
        Ok(id)
    }

    pub fn new_object(&mut self, class_id: u32, source: &SourceSpan) -> DiagnosticResult<DynVal> {
        let attrs = self.new_dict(Vec::new(), source)?;
        Ok(DynVal::Object { class_id, attrs })
    }

    pub fn list(&self, id: u64) -> Option<&Vec<DynVal>> {
        id.checked_sub(1).and_then(|i| self.lists.get(i as usize))
    }

    pub fn list_mut(&mut self, id: u64) -> Option<&mut Vec<DynVal>> {
        id.checked_sub(1)
            .and_then(|i| self.lists.get_mut(i as usize))
    }

    pub fn dict(&self, id: u64) -> Option<&Vec<(DynHashKey, DynVal, DynVal)>> {
        id.checked_sub(1).and_then(|i| self.dicts.get(i as usize))
    }

    pub fn dict_mut(&mut self, id: u64) -> Option<&mut Vec<(DynHashKey, DynVal, DynVal)>> {
        id.checked_sub(1)
            .and_then(|i| self.dicts.get_mut(i as usize))
    }

    pub fn set(&self, id: u64) -> Option<&Vec<(DynHashKey, DynVal)>> {
        id.checked_sub(1).and_then(|i| self.sets.get(i as usize))
    }

    pub fn set_mut(&mut self, id: u64) -> Option<&mut Vec<(DynHashKey, DynVal)>> {
        id.checked_sub(1)
            .and_then(|i| self.sets.get_mut(i as usize))
    }

    pub fn is_truthy(&self, v: &DynVal) -> bool {
        match v {
            DynVal::Null => false,
            DynVal::Bool(b) => *b,
            DynVal::Int(n) => !n.is_zero(),
            DynVal::Float(bits) => f64::from_bits(*bits) != 0.0,
            DynVal::Complex { re_bits, im_bits } => {
                f64::from_bits(*re_bits) != 0.0 || f64::from_bits(*im_bits) != 0.0
            }
            DynVal::Str(b) | DynVal::Bytes(b) => !b.is_empty(),
            DynVal::Tuple(t) => !t.is_empty(),
            DynVal::List(id) => self.list(*id).is_some_and(|l| !l.is_empty()),
            DynVal::Dict(id) => self.dict(*id).is_some_and(|d| !d.is_empty()),
            DynVal::Set(id) => self.set(*id).is_some_and(|s| !s.is_empty()),
            DynVal::Object { .. } | DynVal::Func { .. } => true,
        }
    }

    pub fn type_tag(v: &DynVal) -> i32 {
        match v {
            DynVal::Null => 0,
            DynVal::Bool(_) => 1,
            DynVal::Int(_) => 2,
            DynVal::Float(_) => 3,
            DynVal::Complex { .. } => 4,
            DynVal::Str(_) => 5,
            DynVal::Bytes(_) => 6,
            DynVal::Tuple(_) => 7,
            DynVal::List(_) => 8,
            DynVal::Dict(_) => 9,
            DynVal::Set(_) => 10,
            DynVal::Object { .. } => 11,
            DynVal::Func { .. } => 12,
        }
    }

    pub fn dyn_len(&self, v: &DynVal, source: &SourceSpan) -> DiagnosticResult<i64> {
        match v {
            DynVal::Str(b) => Ok(String::from_utf8_lossy(b).chars().count() as i64),
            DynVal::Bytes(b) => Ok(b.len() as i64),
            DynVal::Tuple(t) => Ok(t.len() as i64),
            DynVal::List(id) => Ok(self.list(*id).map_or(0, Vec::len) as i64),
            DynVal::Dict(id) => Ok(self.dict(*id).map_or(0, Vec::len) as i64),
            DynVal::Set(id) => Ok(self.set(*id).map_or(0, Vec::len) as i64),
            _ => Err(dyn_type_err("object has no len()", source)),
        }
    }

    pub fn format_val(&self, v: &DynVal, repr: bool, depth: usize) -> String {
        if depth > 16 {
            return "...".to_owned();
        }
        match v {
            DynVal::Null => "None".to_owned(),
            DynVal::Bool(b) => if *b { "True" } else { "False" }.to_owned(),
            DynVal::Int(n) => n.to_decimal(),
            DynVal::Float(bits) => format_py_float(f64::from_bits(*bits)),
            DynVal::Complex { re_bits, im_bits } => {
                let re = f64::from_bits(*re_bits);
                let im = f64::from_bits(*im_bits);
                if re == 0.0 && re.is_sign_positive() {
                    format!("{}j", format_py_float_compact(im))
                } else {
                    let sign = if im < 0.0 { "" } else { "+" };
                    format!(
                        "({}{sign}{}j)",
                        format_py_float_compact(re),
                        format_py_float_compact(im)
                    )
                }
            }
            DynVal::Str(bytes) => {
                let s = String::from_utf8_lossy(bytes).into_owned();
                if repr { format_py_str_repr(&s) } else { s }
            }
            DynVal::Bytes(bytes) => {
                let mut out = String::from("b'");
                for &b in bytes {
                    match b {
                        b'\\' => out.push_str("\\\\"),
                        b'\'' => out.push_str("\\'"),
                        b'\n' => out.push_str("\\n"),
                        b'\r' => out.push_str("\\r"),
                        b'\t' => out.push_str("\\t"),
                        0x20..=0x7e => out.push(b as char),
                        _ => out.push_str(&format!("\\x{b:02x}")),
                    }
                }
                out.push('\'');
                out
            }
            DynVal::Tuple(items) => {
                if items.is_empty() {
                    "()".to_owned()
                } else if items.len() == 1 {
                    format!("({},)", self.format_val(&items[0], true, depth + 1))
                } else {
                    let inner: Vec<String> = items
                        .iter()
                        .map(|x| self.format_val(x, true, depth + 1))
                        .collect();
                    format!("({})", inner.join(", "))
                }
            }
            DynVal::List(id) => {
                let items = self.list(*id).map(Vec::as_slice).unwrap_or(&[]);
                let inner: Vec<String> = items
                    .iter()
                    .map(|x| self.format_val(x, true, depth + 1))
                    .collect();
                format!("[{}]", inner.join(", "))
            }
            DynVal::Dict(id) => {
                let entries = self.dict(*id).map(Vec::as_slice).unwrap_or(&[]);
                let inner: Vec<String> = entries
                    .iter()
                    .map(|(_, k, val)| {
                        format!(
                            "{}: {}",
                            self.format_val(k, true, depth + 1),
                            self.format_val(val, true, depth + 1)
                        )
                    })
                    .collect();
                format!("{{{}}}", inner.join(", "))
            }
            DynVal::Set(id) => {
                let entries = self.set(*id).map(Vec::as_slice).unwrap_or(&[]);
                if entries.is_empty() {
                    "set()".to_owned()
                } else {
                    let inner: Vec<String> = entries
                        .iter()
                        .map(|(_, k)| self.format_val(k, true, depth + 1))
                        .collect();
                    format!("{{{}}}", inner.join(", "))
                }
            }
            DynVal::Object { class_id, .. } => format!("<object class#{class_id}>"),
            DynVal::Func { function, .. } => format!("<function #{function}>"),
        }
    }

    pub fn dyn_eq(&self, a: &DynVal, b: &DynVal, depth: usize) -> bool {
        if depth > 32 {
            return false;
        }
        match (a, b) {
            (DynVal::Null, DynVal::Null) => true,
            (DynVal::Bool(x), DynVal::Bool(y)) => x == y,
            (DynVal::Bool(x), DynVal::Int(y)) => DetBigInt::from_i64(i64::from(*x)) == *y,
            (DynVal::Int(x), DynVal::Bool(y)) => *x == DetBigInt::from_i64(i64::from(*y)),
            (DynVal::Int(x), DynVal::Int(y)) => x == y,
            (DynVal::Float(x), DynVal::Float(y)) => f64::from_bits(*x) == f64::from_bits(*y),
            (DynVal::Int(x), DynVal::Float(y)) => x.to_f64() == f64::from_bits(*y),
            (DynVal::Float(x), DynVal::Int(y)) => f64::from_bits(*x) == y.to_f64(),
            (DynVal::Bool(x), DynVal::Float(y)) => f64::from(u8::from(*x)) == f64::from_bits(*y),
            (DynVal::Float(x), DynVal::Bool(y)) => f64::from_bits(*x) == f64::from(u8::from(*y)),
            (
                DynVal::Complex {
                    re_bits: r1,
                    im_bits: i1,
                },
                DynVal::Complex {
                    re_bits: r2,
                    im_bits: i2,
                },
            ) => {
                f64::from_bits(*r1) == f64::from_bits(*r2)
                    && f64::from_bits(*i1) == f64::from_bits(*i2)
            }
            (DynVal::Str(x), DynVal::Str(y)) | (DynVal::Bytes(x), DynVal::Bytes(y)) => x == y,
            (DynVal::Tuple(x), DynVal::Tuple(y)) => {
                x.len() == y.len() && x.iter().zip(y).all(|(u, v)| self.dyn_eq(u, v, depth + 1))
            }
            (DynVal::List(x), DynVal::List(y)) => {
                if x == y {
                    return true;
                }
                match (self.list(*x), self.list(*y)) {
                    (Some(lx), Some(ly)) => {
                        lx.len() == ly.len()
                            && lx.iter().zip(ly).all(|(u, v)| self.dyn_eq(u, v, depth + 1))
                    }
                    _ => false,
                }
            }
            (DynVal::Dict(x), DynVal::Dict(y)) => {
                if x == y {
                    return true;
                }
                match (self.dict(*x), self.dict(*y)) {
                    (Some(dx), Some(dy)) => {
                        dx.len() == dy.len()
                            && dx.iter().all(|(hk, _, vx)| {
                                dy.iter()
                                    .find(|(hk2, _, _)| hk2 == hk)
                                    .is_some_and(|(_, _, vy)| self.dyn_eq(vx, vy, depth + 1))
                            })
                    }
                    _ => false,
                }
            }
            (DynVal::Set(x), DynVal::Set(y)) => {
                if x == y {
                    return true;
                }
                match (self.set(*x), self.set(*y)) {
                    (Some(sx), Some(sy)) => {
                        sx.len() == sy.len()
                            && sx.iter().all(|(hk, _)| sy.iter().any(|(hk2, _)| hk2 == hk))
                    }
                    _ => false,
                }
            }
            (
                DynVal::Object {
                    class_id: c1,
                    attrs: a1,
                },
                DynVal::Object {
                    class_id: c2,
                    attrs: a2,
                },
            ) => c1 == c2 && a1 == a2,
            (
                DynVal::Func {
                    function: f1,
                    env: e1,
                },
                DynVal::Func {
                    function: f2,
                    env: e2,
                },
            ) => f1 == f2 && e1 == e2,
            _ => false,
        }
    }

    pub fn dyn_cmp(
        &self,
        a: &DynVal,
        b: &DynVal,
        source: &SourceSpan,
        depth: usize,
    ) -> DiagnosticResult<Option<Ordering>> {
        if depth > 32 {
            return Err(dyn_type_err("maximum comparison depth exceeded", source));
        }
        match (a, b) {
            (DynVal::Int(x), DynVal::Int(y)) => Ok(Some(x.cmp(y))),
            (DynVal::Bool(x), DynVal::Bool(y)) => Ok(Some(x.cmp(y))),
            (DynVal::Bool(x), DynVal::Int(y)) => {
                Ok(Some(DetBigInt::from_i64(i64::from(*x)).cmp(y)))
            }
            (DynVal::Int(x), DynVal::Bool(y)) => {
                Ok(Some(x.cmp(&DetBigInt::from_i64(i64::from(*y)))))
            }
            (DynVal::Float(x), DynVal::Float(y)) => {
                Ok(f64::from_bits(*x).partial_cmp(&f64::from_bits(*y)))
            }
            (DynVal::Int(x), DynVal::Float(y)) => Ok(x.to_f64().partial_cmp(&f64::from_bits(*y))),
            (DynVal::Float(x), DynVal::Int(y)) => Ok(f64::from_bits(*x).partial_cmp(&y.to_f64())),
            (DynVal::Bool(x), DynVal::Float(y)) => {
                Ok(f64::from(u8::from(*x)).partial_cmp(&f64::from_bits(*y)))
            }
            (DynVal::Float(x), DynVal::Bool(y)) => {
                Ok(f64::from_bits(*x).partial_cmp(&f64::from(u8::from(*y))))
            }
            (DynVal::Str(x), DynVal::Str(y)) | (DynVal::Bytes(x), DynVal::Bytes(y)) => {
                Ok(Some(x.cmp(y)))
            }
            (DynVal::Tuple(x), DynVal::Tuple(y)) => {
                for (u, v) in x.iter().zip(y) {
                    match self.dyn_cmp(u, v, source, depth + 1)? {
                        Some(Ordering::Equal) => continue,
                        other => return Ok(other),
                    }
                }
                Ok(Some(x.len().cmp(&y.len())))
            }
            (DynVal::List(x), DynVal::List(y)) => {
                let lx = self.list(*x).map(Vec::as_slice).unwrap_or(&[]);
                let ly = self.list(*y).map(Vec::as_slice).unwrap_or(&[]);
                for (u, v) in lx.iter().zip(ly) {
                    match self.dyn_cmp(u, v, source, depth + 1)? {
                        Some(Ordering::Equal) => continue,
                        other => return Ok(other),
                    }
                }
                Ok(Some(lx.len().cmp(&ly.len())))
            }
            _ => Err(dyn_type_err(
                "ordering comparison not supported between these dynamic types",
                source,
            )),
        }
    }

    pub fn eval_unary(
        &mut self,
        op: DynUnaryOp,
        val: DynVal,
        source: &SourceSpan,
    ) -> DiagnosticResult<VmValue> {
        match op {
            DynUnaryOp::Truthy => Ok(VmValue::Bool {
                value: self.is_truthy(&val),
            }),
            DynUnaryOp::TypeTag => Ok(VmValue::Int {
                width: IntWidth::I32,
                signed: true,
                bits: Self::type_tag(&val) as u64,
            }),
            DynUnaryOp::Len => Ok(VmValue::Int {
                width: IntWidth::I64,
                signed: true,
                bits: self.dyn_len(&val, source)? as u64,
            }),
            DynUnaryOp::ToStr => Ok(VmValue::String {
                bytes: self.format_val(&val, false, 0).into_bytes(),
            }),
            DynUnaryOp::Repr => Ok(VmValue::String {
                bytes: self.format_val(&val, true, 0).into_bytes(),
            }),
            DynUnaryOp::Not => Ok(VmValue::Dyn(DynVal::Bool(!self.is_truthy(&val)))),
            DynUnaryOp::Clone => Ok(VmValue::Dyn(val)),
            DynUnaryOp::Pos => match val {
                DynVal::Bool(b) => Ok(VmValue::Dyn(DynVal::Int(DetBigInt::from_i64(i64::from(b))))),
                DynVal::Int(_) | DynVal::Float(_) | DynVal::Complex { .. } => Ok(VmValue::Dyn(val)),
                _ => Err(dyn_type_err("bad operand type for unary +", source)),
            },
            DynUnaryOp::Neg => match val {
                DynVal::Bool(b) => Ok(VmValue::Dyn(DynVal::Int(DetBigInt::from_i64(-i64::from(
                    b,
                ))))),
                DynVal::Int(n) => Ok(VmValue::Dyn(DynVal::Int(n.neg()))),
                DynVal::Float(bits) => Ok(VmValue::Dyn(DynVal::Float(canonicalize_f64(
                    -f64::from_bits(bits),
                )))),
                DynVal::Complex { re_bits, im_bits } => Ok(VmValue::Dyn(DynVal::Complex {
                    re_bits: canonicalize_f64(-f64::from_bits(re_bits)),
                    im_bits: canonicalize_f64(-f64::from_bits(im_bits)),
                })),
                _ => Err(dyn_type_err("bad operand type for unary -", source)),
            },
            DynUnaryOp::BitNot => match val {
                DynVal::Bool(b) => Ok(VmValue::Dyn(DynVal::Int(
                    DetBigInt::from_i64(i64::from(b))
                        .bitnot()
                        .map_err(|e| bigint_err(e, source))?,
                ))),
                DynVal::Int(n) => Ok(VmValue::Dyn(DynVal::Int(
                    n.bitnot().map_err(|e| bigint_err(e, source))?,
                ))),
                _ => Err(dyn_type_err("bad operand type for unary ~", source)),
            },
        }
    }

    pub fn eval_binary(
        &mut self,
        op: DynBinaryOp,
        lhs: DynVal,
        rhs: DynVal,
        source: &SourceSpan,
    ) -> DiagnosticResult<VmValue> {
        match op {
            DynBinaryOp::Is => Ok(VmValue::Bool {
                value: dyn_is(&lhs, &rhs),
            }),
            DynBinaryOp::Eq => Ok(VmValue::Bool {
                value: self.dyn_eq(&lhs, &rhs, 0),
            }),
            DynBinaryOp::Ne => Ok(VmValue::Bool {
                value: !self.dyn_eq(&lhs, &rhs, 0),
            }),
            DynBinaryOp::Lt | DynBinaryOp::Le | DynBinaryOp::Gt | DynBinaryOp::Ge => {
                let ord = self.dyn_cmp(&lhs, &rhs, source, 0)?;
                let b = matches!(
                    (op, ord),
                    (DynBinaryOp::Lt, Some(Ordering::Less))
                        | (DynBinaryOp::Le, Some(Ordering::Less | Ordering::Equal))
                        | (DynBinaryOp::Gt, Some(Ordering::Greater))
                        | (DynBinaryOp::Ge, Some(Ordering::Greater | Ordering::Equal))
                );
                Ok(VmValue::Bool { value: b })
            }
            DynBinaryOp::Contains => {
                let found = match &rhs {
                    DynVal::Str(hay) => match &lhs {
                        DynVal::Str(needle) => {
                            let h = String::from_utf8_lossy(hay);
                            let n = String::from_utf8_lossy(needle);
                            h.contains(n.as_ref())
                        }
                        _ => {
                            return Err(dyn_type_err(
                                "'in <string>' requires string as left operand",
                                source,
                            ));
                        }
                    },
                    DynVal::Bytes(hay) => match &lhs {
                        DynVal::Bytes(needle) => {
                            hay.windows(needle.len().max(1)).any(|w| {
                                if needle.is_empty() {
                                    true
                                } else {
                                    w == needle.as_slice()
                                }
                            }) || needle.is_empty()
                        }
                        DynVal::Int(n) => n
                            .to_u64()
                            .is_some_and(|v| v <= 255 && hay.contains(&(v as u8))),
                        _ => false,
                    },
                    DynVal::Tuple(items) => items.iter().any(|x| self.dyn_eq(x, &lhs, 0)),
                    DynVal::List(id) => self
                        .list(*id)
                        .is_some_and(|items| items.iter().any(|x| self.dyn_eq(x, &lhs, 0))),
                    DynVal::Dict(id) => {
                        let hk = to_hash_key(&lhs, source)?;
                        self.dict(*id)
                            .is_some_and(|entries| entries.iter().any(|(ehk, _, _)| *ehk == hk))
                    }
                    DynVal::Set(id) => {
                        let hk = to_hash_key(&lhs, source)?;
                        self.set(*id)
                            .is_some_and(|entries| entries.iter().any(|(ehk, _)| *ehk == hk))
                    }
                    _ => return Err(dyn_type_err("argument is not iterable for `in`", source)),
                };
                Ok(VmValue::Bool { value: found })
            }
            DynBinaryOp::GetItem => self.eval_get_item(&lhs, &rhs, source).map(VmValue::Dyn),
            DynBinaryOp::Add => self.eval_add(lhs, rhs, source).map(VmValue::Dyn),
            DynBinaryOp::Sub => self.eval_sub(lhs, rhs, source).map(VmValue::Dyn),
            DynBinaryOp::Mul => self.eval_mul(lhs, rhs, source).map(VmValue::Dyn),
            DynBinaryOp::TrueDiv => self.eval_truediv(lhs, rhs, source).map(VmValue::Dyn),
            DynBinaryOp::FloorDiv => self.eval_floordiv(lhs, rhs, source).map(VmValue::Dyn),
            DynBinaryOp::Mod => self.eval_mod(lhs, rhs, source).map(VmValue::Dyn),
            DynBinaryOp::Pow => self.eval_pow(lhs, rhs, source).map(VmValue::Dyn),
            DynBinaryOp::BitAnd | DynBinaryOp::BitOr | DynBinaryOp::BitXor => {
                self.eval_bitop(op, lhs, rhs, source).map(VmValue::Dyn)
            }
            DynBinaryOp::Shl | DynBinaryOp::Shr => {
                let a = dyn_as_bigint(&lhs, source)?;
                let b = dyn_as_bigint(&rhs, source)?;
                let res = if op == DynBinaryOp::Shl {
                    a.checked_shl(&b)
                } else {
                    a.checked_shr(&b)
                }
                .map_err(|e| bigint_err(e, source))?;
                Ok(VmValue::Dyn(DynVal::Int(res)))
            }
        }
    }

    fn eval_get_item(
        &self,
        container: &DynVal,
        key: &DynVal,
        source: &SourceSpan,
    ) -> DiagnosticResult<DynVal> {
        match container {
            DynVal::Str(bytes) => {
                let idx = dyn_as_i64(key, source)?;
                let chars: Vec<char> = String::from_utf8_lossy(bytes).chars().collect();
                let pos = resolve_seq_index(idx, chars.len(), source)?;
                Ok(DynVal::Str(chars[pos].to_string().into_bytes()))
            }
            DynVal::Bytes(bytes) => {
                let idx = dyn_as_i64(key, source)?;
                let pos = resolve_seq_index(idx, bytes.len(), source)?;
                Ok(DynVal::Int(DetBigInt::from_u64(u64::from(bytes[pos]))))
            }
            DynVal::Tuple(items) => {
                let idx = dyn_as_i64(key, source)?;
                let pos = resolve_seq_index(idx, items.len(), source)?;
                Ok(items[pos].clone())
            }
            DynVal::List(id) => {
                let idx = dyn_as_i64(key, source)?;
                let items = self
                    .list(*id)
                    .ok_or_else(|| dyn_type_err("invalid list handle", source))?;
                let pos = resolve_seq_index(idx, items.len(), source)?;
                Ok(items[pos].clone())
            }
            DynVal::Dict(id) => {
                let hk = to_hash_key(key, source)?;
                let entries = self
                    .dict(*id)
                    .ok_or_else(|| dyn_type_err("invalid dict handle", source))?;
                entries
                    .iter()
                    .find(|(ehk, _, _)| *ehk == hk)
                    .map(|(_, _, v)| v.clone())
                    .ok_or_else(|| {
                        Diagnostic::runtime_fault(
                            "E-VM-DYN-TYPE",
                            format!("KeyError: {}", self.format_val(key, true, 0)),
                            "check key presence with `in` or `.get()`",
                            Some(source),
                        )
                    })
            }
            _ => Err(dyn_type_err("object is not subscriptable", source)),
        }
    }

    fn eval_add(
        &mut self,
        lhs: DynVal,
        rhs: DynVal,
        source: &SourceSpan,
    ) -> DiagnosticResult<DynVal> {
        match (lhs, rhs) {
            (DynVal::Str(mut a), DynVal::Str(b)) => {
                a.extend_from_slice(&b);
                Ok(DynVal::Str(a))
            }
            (DynVal::Bytes(mut a), DynVal::Bytes(b)) => {
                a.extend_from_slice(&b);
                Ok(DynVal::Bytes(a))
            }
            (DynVal::Tuple(mut a), DynVal::Tuple(b)) => {
                a.extend(b);
                Ok(DynVal::Tuple(a))
            }
            (DynVal::List(a), DynVal::List(b)) => {
                let mut combined = self.list(a).cloned().unwrap_or_default();
                if let Some(lb) = self.list(b) {
                    combined.extend(lb.iter().cloned());
                }
                let id = self.new_list(combined, source)?;
                Ok(DynVal::List(id))
            }
            (a, b) => eval_numeric_add(a, b, source),
        }
    }

    fn eval_sub(
        &mut self,
        lhs: DynVal,
        rhs: DynVal,
        source: &SourceSpan,
    ) -> DiagnosticResult<DynVal> {
        if let (DynVal::Set(a), DynVal::Set(b)) = (&lhs, &rhs) {
            let sa = self.set(*a).cloned().unwrap_or_default();
            let sb = self.set(*b).cloned().unwrap_or_default();
            let diff: Vec<DynVal> = sa
                .into_iter()
                .filter(|(hk, _)| !sb.iter().any(|(hk2, _)| hk2 == hk))
                .map(|(_, v)| v)
                .collect();
            let id = self.new_set(diff, source)?;
            return Ok(DynVal::Set(id));
        }
        eval_numeric_sub(lhs, rhs, source)
    }

    fn eval_mul(
        &mut self,
        lhs: DynVal,
        rhs: DynVal,
        source: &SourceSpan,
    ) -> DiagnosticResult<DynVal> {
        match (&lhs, &rhs) {
            (DynVal::Str(s), DynVal::Int(_) | DynVal::Bool(_)) => {
                let n = dyn_as_i64(&rhs, source)?.max(0) as usize;
                self.charge(s.len().saturating_mul(n) / 16 + 1, source)?;
                Ok(DynVal::Str(s.repeat(n)))
            }
            (DynVal::Int(_) | DynVal::Bool(_), DynVal::Str(s)) => {
                let n = dyn_as_i64(&lhs, source)?.max(0) as usize;
                self.charge(s.len().saturating_mul(n) / 16 + 1, source)?;
                Ok(DynVal::Str(s.repeat(n)))
            }
            (DynVal::List(id), DynVal::Int(_) | DynVal::Bool(_)) => {
                let n = dyn_as_i64(&rhs, source)?.max(0) as usize;
                let items = self.list(*id).cloned().unwrap_or_default();
                let mut out = Vec::with_capacity(items.len().saturating_mul(n));
                for _ in 0..n {
                    out.extend(items.iter().cloned());
                }
                let nid = self.new_list(out, source)?;
                Ok(DynVal::List(nid))
            }
            (DynVal::Int(_) | DynVal::Bool(_), DynVal::List(id)) => {
                let n = dyn_as_i64(&lhs, source)?.max(0) as usize;
                let items = self.list(*id).cloned().unwrap_or_default();
                let mut out = Vec::with_capacity(items.len().saturating_mul(n));
                for _ in 0..n {
                    out.extend(items.iter().cloned());
                }
                let nid = self.new_list(out, source)?;
                Ok(DynVal::List(nid))
            }
            (DynVal::Tuple(items), DynVal::Int(_) | DynVal::Bool(_)) => {
                let n = dyn_as_i64(&rhs, source)?.max(0) as usize;
                let mut out = Vec::with_capacity(items.len().saturating_mul(n));
                for _ in 0..n {
                    out.extend(items.iter().cloned());
                }
                Ok(DynVal::Tuple(out))
            }
            _ => eval_numeric_mul(lhs, rhs, source),
        }
    }

    fn eval_truediv(
        &self,
        lhs: DynVal,
        rhs: DynVal,
        source: &SourceSpan,
    ) -> DiagnosticResult<DynVal> {
        if let (Some((r1, i1)), Some((r2, i2))) = (as_complex(&lhs), as_complex(&rhs)) {
            if matches!(lhs, DynVal::Complex { .. }) || matches!(rhs, DynVal::Complex { .. }) {
                let denom = r2 * r2 + i2 * i2;
                if denom == 0.0 {
                    return Err(div_zero_err(source));
                }
                return Ok(DynVal::Complex {
                    re_bits: canonicalize_f64((r1 * r2 + i1 * i2) / denom),
                    im_bits: canonicalize_f64((i1 * r2 - r1 * i2) / denom),
                });
            }
        }
        let a = dyn_as_f64(&lhs, source)?;
        let b = dyn_as_f64(&rhs, source)?;
        if b == 0.0 {
            return Err(div_zero_err(source));
        }
        Ok(DynVal::Float(canonicalize_f64(a / b)))
    }

    fn eval_floordiv(
        &self,
        lhs: DynVal,
        rhs: DynVal,
        source: &SourceSpan,
    ) -> DiagnosticResult<DynVal> {
        if is_int_like(&lhs) && is_int_like(&rhs) {
            let a = dyn_as_bigint(&lhs, source)?;
            let b = dyn_as_bigint(&rhs, source)?;
            let (q, _) = a.floor_div_mod(&b).map_err(|e| bigint_err(e, source))?;
            return Ok(DynVal::Int(q));
        }
        let a = dyn_as_f64(&lhs, source)?;
        let b = dyn_as_f64(&rhs, source)?;
        if b == 0.0 {
            return Err(div_zero_err(source));
        }
        Ok(DynVal::Float(canonicalize_f64((a / b).floor())))
    }

    fn eval_mod(&self, lhs: DynVal, rhs: DynVal, source: &SourceSpan) -> DiagnosticResult<DynVal> {
        if is_int_like(&lhs) && is_int_like(&rhs) {
            let a = dyn_as_bigint(&lhs, source)?;
            let b = dyn_as_bigint(&rhs, source)?;
            let (_, r) = a.floor_div_mod(&b).map_err(|e| bigint_err(e, source))?;
            return Ok(DynVal::Int(r));
        }
        let a = dyn_as_f64(&lhs, source)?;
        let b = dyn_as_f64(&rhs, source)?;
        if b == 0.0 {
            return Err(div_zero_err(source));
        }
        let mut r = a % b;
        if r != 0.0 && ((r < 0.0) != (b < 0.0)) {
            r += b;
        }
        Ok(DynVal::Float(canonicalize_f64(r)))
    }

    fn eval_pow(&self, lhs: DynVal, rhs: DynVal, source: &SourceSpan) -> DiagnosticResult<DynVal> {
        if is_int_like(&lhs) && is_int_like(&rhs) {
            let a = dyn_as_bigint(&lhs, source)?;
            let b = dyn_as_bigint(&rhs, source)?;
            if !b.is_negative() {
                if let Some(exp) = b.to_u64().and_then(|e| u32::try_from(e).ok()) {
                    let p = a.checked_pow(exp).map_err(|e| bigint_err(e, source))?;
                    return Ok(DynVal::Int(p));
                }
            }
        }
        let a = dyn_as_f64(&lhs, source)?;
        let b = dyn_as_f64(&rhs, source)?;
        if a == 0.0 && b < 0.0 {
            return Err(div_zero_err(source));
        }
        Ok(DynVal::Float(canonicalize_f64(a.powf(b))))
    }

    fn eval_bitop(
        &mut self,
        op: DynBinaryOp,
        lhs: DynVal,
        rhs: DynVal,
        source: &SourceSpan,
    ) -> DiagnosticResult<DynVal> {
        if let (DynVal::Bool(a), DynVal::Bool(b)) = (&lhs, &rhs) {
            let res = match op {
                DynBinaryOp::BitAnd => *a && *b,
                DynBinaryOp::BitOr => *a || *b,
                DynBinaryOp::BitXor => *a ^ *b,
                _ => unreachable!(),
            };
            return Ok(DynVal::Bool(res));
        }
        if let (DynVal::Dict(a), DynVal::Dict(b)) = (&lhs, &rhs) {
            if op == DynBinaryOp::BitOr {
                let mut pairs: Vec<(DynVal, DynVal)> = self
                    .dict(*a)
                    .cloned()
                    .unwrap_or_default()
                    .into_iter()
                    .map(|(_, k, v)| (k, v))
                    .collect();
                for (_, k, v) in self.dict(*b).cloned().unwrap_or_default() {
                    pairs.push((k, v));
                }
                let id = self.new_dict(pairs, source)?;
                return Ok(DynVal::Dict(id));
            }
        }
        if let (DynVal::Set(a), DynVal::Set(b)) = (&lhs, &rhs) {
            let sa = self.set(*a).cloned().unwrap_or_default();
            let sb = self.set(*b).cloned().unwrap_or_default();
            let items: Vec<DynVal> = match op {
                DynBinaryOp::BitOr => sa.into_iter().chain(sb).map(|(_, v)| v).collect(),
                DynBinaryOp::BitAnd => sa
                    .into_iter()
                    .filter(|(hk, _)| sb.iter().any(|(hk2, _)| hk2 == hk))
                    .map(|(_, v)| v)
                    .collect(),
                DynBinaryOp::BitXor => sa
                    .iter()
                    .filter(|(hk, _)| !sb.iter().any(|(hk2, _)| hk2 == hk))
                    .chain(
                        sb.iter()
                            .filter(|(hk, _)| !sa.iter().any(|(hk2, _)| hk2 == hk)),
                    )
                    .map(|(_, v)| v.clone())
                    .collect(),
                _ => unreachable!(),
            };
            let id = self.new_set(items, source)?;
            return Ok(DynVal::Set(id));
        }
        let a = dyn_as_bigint(&lhs, source)?;
        let b = dyn_as_bigint(&rhs, source)?;
        let res = match op {
            DynBinaryOp::BitAnd => a.bitand(&b),
            DynBinaryOp::BitOr => a.bitor(&b),
            DynBinaryOp::BitXor => a.bitxor(&b),
            _ => unreachable!(),
        }
        .map_err(|e| bigint_err(e, source))?;
        Ok(DynVal::Int(res))
    }

    pub fn eval_container_non_call(
        &mut self,
        op: DynContainerOp,
        args: Vec<DynVal>,
        source: &SourceSpan,
    ) -> DiagnosticResult<Option<VmValue>> {
        match op {
            DynContainerOp::MakeTuple => Ok(Some(VmValue::Dyn(DynVal::Tuple(args)))),
            DynContainerOp::MakeList => {
                let id = self.new_list(args, source)?;
                Ok(Some(VmValue::Dyn(DynVal::List(id))))
            }
            DynContainerOp::MakeSet => {
                let id = self.new_set(args, source)?;
                Ok(Some(VmValue::Dyn(DynVal::Set(id))))
            }
            DynContainerOp::MakeDict => {
                let mut pairs = Vec::with_capacity(args.len() / 2);
                let mut it = args.into_iter();
                while let (Some(k), Some(v)) = (it.next(), it.next()) {
                    pairs.push((k, v));
                }
                let id = self.new_dict(pairs, source)?;
                Ok(Some(VmValue::Dyn(DynVal::Dict(id))))
            }
            DynContainerOp::MakeObject { class_id } => {
                let obj = self.new_object(class_id, source)?;
                Ok(Some(VmValue::Dyn(obj)))
            }
            DynContainerOp::ListPush => {
                let DynVal::List(id) = args[0] else {
                    return Err(dyn_type_err("ListPush requires list", source));
                };
                self.charge(1, source)?;
                if let Some(list) = self.list_mut(id) {
                    list.push(args[1].clone());
                }
                Ok(None)
            }
            DynContainerOp::ListPop => {
                let DynVal::List(id) = args[0] else {
                    return Err(dyn_type_err("ListPop requires list", source));
                };
                let val = self
                    .list_mut(id)
                    .and_then(Vec::pop)
                    .ok_or_else(|| dyn_type_err("pop from empty list", source))?;
                Ok(Some(VmValue::Dyn(val)))
            }
            DynContainerOp::ListExtend => {
                let DynVal::List(id) = args[0] else {
                    return Err(dyn_type_err("ListExtend requires list", source));
                };
                let extra = self.to_vec_items(&args[1], source)?;
                self.charge(extra.len(), source)?;
                if let Some(list) = self.list_mut(id) {
                    list.extend(extra);
                }
                Ok(None)
            }
            DynContainerOp::ListInsert => {
                let DynVal::List(id) = args[0] else {
                    return Err(dyn_type_err("ListInsert requires list", source));
                };
                let raw_idx = dyn_as_i64(&args[1], source)?;
                self.charge(1, source)?;
                if let Some(list) = self.list_mut(id) {
                    let len = list.len() as i64;
                    let clamped = if raw_idx < 0 {
                        (len + raw_idx).max(0) as usize
                    } else {
                        raw_idx.min(len) as usize
                    };
                    list.insert(clamped, args[2].clone());
                }
                Ok(None)
            }
            DynContainerOp::ListRemove => {
                let DynVal::List(id) = args[0] else {
                    return Err(dyn_type_err("ListRemove requires list", source));
                };
                let target = args[1].clone();
                let pos = self
                    .list(id)
                    .and_then(|l| l.iter().position(|x| self.dyn_eq(x, &target, 0)))
                    .ok_or_else(|| dyn_type_err("list.remove(x): x not in list", source))?;
                if let Some(list) = self.list_mut(id) {
                    list.remove(pos);
                }
                Ok(None)
            }
            DynContainerOp::ListReverse => {
                let DynVal::List(id) = args[0] else {
                    return Err(dyn_type_err("ListReverse requires list", source));
                };
                if let Some(list) = self.list_mut(id) {
                    list.reverse();
                }
                Ok(None)
            }
            DynContainerOp::ListSort => {
                let DynVal::List(id) = args[0] else {
                    return Err(dyn_type_err("ListSort requires list", source));
                };
                let mut items = self.list(id).cloned().unwrap_or_default();
                let mut sort_err: Option<Box<Diagnostic>> = None;
                items.sort_by(|a, b| {
                    if sort_err.is_some() {
                        return Ordering::Equal;
                    }
                    match self.dyn_cmp(a, b, source, 0) {
                        Ok(Some(ord)) => ord,
                        Ok(None) => Ordering::Equal,
                        Err(e) => {
                            sort_err = Some(e);
                            Ordering::Equal
                        }
                    }
                });
                if let Some(e) = sort_err {
                    return Err(e);
                }
                if let Some(list) = self.list_mut(id) {
                    *list = items;
                }
                Ok(None)
            }
            DynContainerOp::SliceGet => {
                let start = opt_i64(&args[1], source)?;
                let stop = opt_i64(&args[2], source)?;
                let step = opt_i64(&args[3], source)?.unwrap_or(1);
                if step == 0 {
                    return Err(dyn_type_err("slice step cannot be zero", source));
                }
                let res = match &args[0] {
                    DynVal::Str(bytes) => {
                        let chars: Vec<char> = String::from_utf8_lossy(bytes).chars().collect();
                        let idxs = compute_slice_indices(chars.len(), start, stop, step);
                        let s: String = idxs.into_iter().map(|i| chars[i]).collect();
                        DynVal::Str(s.into_bytes())
                    }
                    DynVal::Bytes(bytes) => {
                        let idxs = compute_slice_indices(bytes.len(), start, stop, step);
                        DynVal::Bytes(idxs.into_iter().map(|i| bytes[i]).collect())
                    }
                    DynVal::Tuple(items) => {
                        let idxs = compute_slice_indices(items.len(), start, stop, step);
                        DynVal::Tuple(idxs.into_iter().map(|i| items[i].clone()).collect())
                    }
                    DynVal::List(id) => {
                        let items = self.list(*id).cloned().unwrap_or_default();
                        let idxs = compute_slice_indices(items.len(), start, stop, step);
                        let out: Vec<DynVal> = idxs.into_iter().map(|i| items[i].clone()).collect();
                        let nid = self.new_list(out, source)?;
                        DynVal::List(nid)
                    }
                    _ => return Err(dyn_type_err("object is not sliceable", source)),
                };
                Ok(Some(VmValue::Dyn(res)))
            }
            DynContainerOp::SliceSet => {
                let DynVal::List(id) = args[0] else {
                    return Err(dyn_type_err("SliceSet requires mutable list", source));
                };
                let start = opt_i64(&args[1], source)?;
                let stop = opt_i64(&args[2], source)?;
                let step = opt_i64(&args[3], source)?.unwrap_or(1);
                if step == 0 {
                    return Err(dyn_type_err("slice step cannot be zero", source));
                }
                let replacement = self.to_vec_items(&args[4], source)?;
                let len = self.list(id).map_or(0, Vec::len);
                if step == 1 {
                    let s = clamp_slice_bound(start.unwrap_or(0), len);
                    let e = clamp_slice_bound(stop.unwrap_or(len as i64), len).max(s);
                    if let Some(list) = self.list_mut(id) {
                        list.splice(s..e, replacement);
                    }
                } else {
                    let idxs = compute_slice_indices(len, start, stop, step);
                    if idxs.len() != replacement.len() {
                        return Err(dyn_type_err(
                            "attempt to assign sequence of mismatched size to extended slice",
                            source,
                        ));
                    }
                    if let Some(list) = self.list_mut(id) {
                        for (pos, val) in idxs.into_iter().zip(replacement) {
                            list[pos] = val;
                        }
                    }
                }
                Ok(None)
            }
            DynContainerOp::SetItem => {
                match &args[0] {
                    DynVal::List(id) => {
                        let idx = dyn_as_i64(&args[1], source)?;
                        let len = self.list(*id).map_or(0, Vec::len);
                        let pos = resolve_seq_index(idx, len, source)?;
                        if let Some(list) = self.list_mut(*id) {
                            list[pos] = args[2].clone();
                        }
                    }
                    DynVal::Dict(id) => {
                        let hk = to_hash_key(&args[1], source)?;
                        self.charge(1, source)?;
                        if let Some(entries) = self.dict_mut(*id) {
                            if let Some(slot) = entries.iter_mut().find(|(ehk, _, _)| *ehk == hk) {
                                slot.2 = args[2].clone();
                            } else {
                                entries.push((hk, args[1].clone(), args[2].clone()));
                            }
                        }
                    }
                    _ => {
                        return Err(dyn_type_err(
                            "object does not support item assignment",
                            source,
                        ));
                    }
                }
                Ok(None)
            }
            DynContainerOp::DelItem => {
                match &args[0] {
                    DynVal::List(id) => {
                        let idx = dyn_as_i64(&args[1], source)?;
                        let len = self.list(*id).map_or(0, Vec::len);
                        let pos = resolve_seq_index(idx, len, source)?;
                        if let Some(list) = self.list_mut(*id) {
                            list.remove(pos);
                        }
                    }
                    DynVal::Dict(id) => {
                        let hk = to_hash_key(&args[1], source)?;
                        if let Some(entries) = self.dict_mut(*id) {
                            let pos = entries
                                .iter()
                                .position(|(ehk, _, _)| *ehk == hk)
                                .ok_or_else(|| dyn_type_err("KeyError on del", source))?;
                            entries.remove(pos);
                        }
                    }
                    _ => {
                        return Err(dyn_type_err(
                            "object does not support item deletion",
                            source,
                        ));
                    }
                }
                Ok(None)
            }
            DynContainerOp::DictKeys => {
                let DynVal::Dict(id) = args[0] else {
                    return Err(dyn_type_err("DictKeys requires dict", source));
                };
                let keys: Vec<DynVal> = self
                    .dict(id)
                    .map(|e| e.iter().map(|(_, k, _)| k.clone()).collect())
                    .unwrap_or_default();
                let lid = self.new_list(keys, source)?;
                Ok(Some(VmValue::Dyn(DynVal::List(lid))))
            }
            DynContainerOp::DictValues => {
                let DynVal::Dict(id) = args[0] else {
                    return Err(dyn_type_err("DictValues requires dict", source));
                };
                let vals: Vec<DynVal> = self
                    .dict(id)
                    .map(|e| e.iter().map(|(_, _, v)| v.clone()).collect())
                    .unwrap_or_default();
                let lid = self.new_list(vals, source)?;
                Ok(Some(VmValue::Dyn(DynVal::List(lid))))
            }
            DynContainerOp::DictItems => {
                let DynVal::Dict(id) = args[0] else {
                    return Err(dyn_type_err("DictItems requires dict", source));
                };
                let items: Vec<DynVal> = self
                    .dict(id)
                    .map(|e| {
                        e.iter()
                            .map(|(_, k, v)| DynVal::Tuple(vec![k.clone(), v.clone()]))
                            .collect()
                    })
                    .unwrap_or_default();
                let lid = self.new_list(items, source)?;
                Ok(Some(VmValue::Dyn(DynVal::List(lid))))
            }
            DynContainerOp::DictGetDefault => {
                let DynVal::Dict(id) = args[0] else {
                    return Err(dyn_type_err("DictGetDefault requires dict", source));
                };
                let hk = to_hash_key(&args[1], source)?;
                let found = self
                    .dict(id)
                    .and_then(|e| e.iter().find(|(ehk, _, _)| *ehk == hk))
                    .map(|(_, _, v)| v.clone())
                    .unwrap_or_else(|| args[2].clone());
                Ok(Some(VmValue::Dyn(found)))
            }
            DynContainerOp::DictPop => {
                let DynVal::Dict(id) = args[0] else {
                    return Err(dyn_type_err("DictPop requires dict", source));
                };
                let hk = to_hash_key(&args[1], source)?;
                let removed = self.dict_mut(id).and_then(|e| {
                    e.iter()
                        .position(|(ehk, _, _)| *ehk == hk)
                        .map(|p| e.remove(p).2)
                });
                Ok(Some(VmValue::Dyn(
                    removed.unwrap_or_else(|| args[2].clone()),
                )))
            }
            DynContainerOp::DictUpdate => {
                let DynVal::Dict(id) = args[0] else {
                    return Err(dyn_type_err("DictUpdate requires dict", source));
                };
                let DynVal::Dict(other_id) = args[1] else {
                    return Err(dyn_type_err("DictUpdate source must be dict", source));
                };
                let other_entries = self.dict(other_id).cloned().unwrap_or_default();
                self.charge(other_entries.len(), source)?;
                if let Some(dst) = self.dict_mut(id) {
                    for (hk, k, v) in other_entries {
                        if let Some(slot) = dst.iter_mut().find(|(ehk, _, _)| *ehk == hk) {
                            slot.2 = v;
                        } else {
                            dst.push((hk, k, v));
                        }
                    }
                }
                Ok(None)
            }
            DynContainerOp::SetAdd => {
                let DynVal::Set(id) = args[0] else {
                    return Err(dyn_type_err("SetAdd requires set", source));
                };
                let hk = to_hash_key(&args[1], source)?;
                self.charge(1, source)?;
                if let Some(entries) = self.set_mut(id) {
                    if !entries.iter().any(|(ehk, _)| *ehk == hk) {
                        entries.push((hk, args[1].clone()));
                    }
                }
                Ok(None)
            }
            DynContainerOp::SetDiscard => {
                let DynVal::Set(id) = args[0] else {
                    return Err(dyn_type_err("SetDiscard requires set", source));
                };
                let hk = to_hash_key(&args[1], source)?;
                if let Some(entries) = self.set_mut(id) {
                    if let Some(p) = entries.iter().position(|(ehk, _)| *ehk == hk) {
                        entries.remove(p);
                    }
                }
                Ok(None)
            }
            DynContainerOp::SetUnion => self
                .eval_bitop(DynBinaryOp::BitOr, args[0].clone(), args[1].clone(), source)
                .map(|v| Some(VmValue::Dyn(v))),
            DynContainerOp::SetInter => self
                .eval_bitop(
                    DynBinaryOp::BitAnd,
                    args[0].clone(),
                    args[1].clone(),
                    source,
                )
                .map(|v| Some(VmValue::Dyn(v))),
            DynContainerOp::SetDiff => self
                .eval_sub(args[0].clone(), args[1].clone(), source)
                .map(|v| Some(VmValue::Dyn(v))),
            DynContainerOp::ObjClassId => {
                let cid = match args[0] {
                    DynVal::Object { class_id, .. } => i64::from(class_id),
                    _ => -1,
                };
                Ok(Some(VmValue::Int {
                    width: IntWidth::I64,
                    signed: true,
                    bits: cid as u64,
                }))
            }
            DynContainerOp::ObjGetAttr => {
                let DynVal::Object { attrs, .. } = args[0] else {
                    return Err(dyn_type_err("ObjGetAttr requires object", source));
                };
                let hk = to_hash_key(&args[1], source)?;
                let val = self
                    .dict(attrs)
                    .and_then(|e| e.iter().find(|(ehk, _, _)| *ehk == hk))
                    .map(|(_, _, v)| v.clone())
                    .ok_or_else(|| {
                        dyn_type_err(
                            &format!(
                                "AttributeError: missing attribute {}",
                                self.format_val(&args[1], true, 0)
                            ),
                            source,
                        )
                    })?;
                Ok(Some(VmValue::Dyn(val)))
            }
            DynContainerOp::ObjSetAttr => {
                let DynVal::Object { attrs, .. } = args[0] else {
                    return Err(dyn_type_err("ObjSetAttr requires object", source));
                };
                let hk = to_hash_key(&args[1], source)?;
                self.charge(1, source)?;
                if let Some(entries) = self.dict_mut(attrs) {
                    if let Some(slot) = entries.iter_mut().find(|(ehk, _, _)| *ehk == hk) {
                        slot.2 = args[2].clone();
                    } else {
                        entries.push((hk, args[1].clone(), args[2].clone()));
                    }
                }
                Ok(None)
            }
            DynContainerOp::ObjHasAttr => {
                let DynVal::Object { attrs, .. } = args[0] else {
                    return Ok(Some(VmValue::Bool { value: false }));
                };
                let hk = to_hash_key(&args[1], source)?;
                let has = self
                    .dict(attrs)
                    .is_some_and(|e| e.iter().any(|(ehk, _, _)| *ehk == hk));
                Ok(Some(VmValue::Bool { value: has }))
            }
            DynContainerOp::ObjDelAttr => {
                let DynVal::Object { attrs, .. } = args[0] else {
                    return Err(dyn_type_err("ObjDelAttr requires object", source));
                };
                let hk = to_hash_key(&args[1], source)?;
                if let Some(entries) = self.dict_mut(attrs) {
                    let pos = entries
                        .iter()
                        .position(|(ehk, _, _)| *ehk == hk)
                        .ok_or_else(|| dyn_type_err("AttributeError on delattr", source))?;
                    entries.remove(pos);
                }
                Ok(None)
            }
            DynContainerOp::ObjAttrsDict => {
                let DynVal::Object { attrs, .. } = args[0] else {
                    return Err(dyn_type_err("ObjAttrsDict requires object", source));
                };
                Ok(Some(VmValue::Dyn(DynVal::Dict(attrs))))
            }
            DynContainerOp::CallDyn => unreachable!("CallDyn handled directly in VM loop"),
        }
    }

    fn to_vec_items(&self, v: &DynVal, source: &SourceSpan) -> DiagnosticResult<Vec<DynVal>> {
        match v {
            DynVal::List(id) => Ok(self.list(*id).cloned().unwrap_or_default()),
            DynVal::Tuple(items) => Ok(items.clone()),
            DynVal::Set(id) => Ok(self
                .set(*id)
                .map(|e| e.iter().map(|(_, k)| k.clone()).collect())
                .unwrap_or_default()),
            DynVal::Dict(id) => Ok(self
                .dict(*id)
                .map(|e| e.iter().map(|(_, k, _)| k.clone()).collect())
                .unwrap_or_default()),
            DynVal::Str(bytes) => Ok(String::from_utf8_lossy(bytes)
                .chars()
                .map(|c| DynVal::Str(c.to_string().into_bytes()))
                .collect()),
            DynVal::Bytes(bytes) => Ok(bytes
                .iter()
                .map(|&b| DynVal::Int(DetBigInt::from_u64(u64::from(b))))
                .collect()),
            _ => Err(dyn_type_err("object is not iterable", source)),
        }
    }
}

pub fn box_vm_value(val: VmValue) -> DynVal {
    match val {
        VmValue::Bool { value } => DynVal::Bool(value),
        VmValue::Int {
            width,
            signed,
            bits,
        } => {
            if signed {
                DynVal::Int(DetBigInt::from_i64(sign_extend(bits, width.bits())))
            } else {
                DynVal::Int(DetBigInt::from_u64(truncate_bits(bits, width.bits())))
            }
        }
        VmValue::Float32 { bits } => {
            DynVal::Float(canonicalize_f64(f64::from(f32::from_bits(bits))))
        }
        VmValue::Float64 { bits } => DynVal::Float(bits),
        VmValue::Complex64 { re_bits, im_bits } => DynVal::Complex {
            re_bits: canonicalize_f64(f64::from(f32::from_bits(re_bits))),
            im_bits: canonicalize_f64(f64::from(f32::from_bits(im_bits))),
        },
        VmValue::Complex128 { re_bits, im_bits } => DynVal::Complex { re_bits, im_bits },
        VmValue::String { bytes } => DynVal::Str(bytes),
        VmValue::FuncPtr { function: Some(f) } => DynVal::Func {
            function: f,
            env: None,
        },
        VmValue::Closure {
            function: Some(f),
            env,
        } => DynVal::Func { function: f, env },
        VmValue::Dyn(d) => d,
        _ => DynVal::Null,
    }
}

pub fn unbox_dyn_value(
    table: &TypeTable,
    to_ty: TypeId,
    val: DynVal,
    source: &SourceSpan,
) -> DiagnosticResult<VmValue> {
    let resolved = table.unwrap_named(to_ty);
    match (table.get(resolved).expect("verified ty"), val) {
        (TypeKind::Bool, DynVal::Bool(value)) => Ok(VmValue::Bool { value }),
        (TypeKind::Int { width, signed }, DynVal::Int(n)) => {
            unbox_int_bigint(*width, *signed, &n, source)
        }
        (TypeKind::Int { width, signed }, DynVal::Bool(b)) => {
            unbox_int_bigint(*width, *signed, &DetBigInt::from_i64(i64::from(b)), source)
        }
        (
            TypeKind::Float {
                width: FloatWidth::F64,
            },
            DynVal::Float(bits),
        ) => Ok(VmValue::Float64 { bits }),
        (
            TypeKind::Float {
                width: FloatWidth::F64,
            },
            DynVal::Int(n),
        ) => Ok(VmValue::Float64 {
            bits: canonicalize_f64(n.to_f64()),
        }),
        (
            TypeKind::Float {
                width: FloatWidth::F32,
            },
            DynVal::Float(bits),
        ) => Ok(VmValue::Float32 {
            bits: canonicalize_f32(f64::from_bits(bits) as f32),
        }),
        (
            TypeKind::Complex {
                elem: FloatWidth::F64,
            },
            DynVal::Complex { re_bits, im_bits },
        ) => Ok(VmValue::Complex128 { re_bits, im_bits }),
        (TypeKind::String, DynVal::Str(bytes)) => Ok(VmValue::String { bytes }),
        (
            TypeKind::Func {
                is_closure: false, ..
            },
            DynVal::Func { function, .. },
        ) => Ok(VmValue::FuncPtr {
            function: Some(function),
        }),
        (
            TypeKind::Func {
                is_closure: true, ..
            },
            DynVal::Func { function, env },
        ) => Ok(VmValue::Closure {
            function: Some(function),
            env,
        }),
        _ => Err(dyn_type_err(
            "cannot unbox dynamic value to target static type",
            source,
        )),
    }
}

pub fn eval_dyn_const(lit: &DynLiteral) -> DynVal {
    match lit {
        DynLiteral::Null => DynVal::Null,
        DynLiteral::Bool(b) => DynVal::Bool(*b),
        DynLiteral::BigInt(dec) => {
            DynVal::Int(DetBigInt::parse_decimal(dec).expect("verified BigInt literal"))
        }
        DynLiteral::Float(bits) => DynVal::Float(canonicalize_f64(f64::from_bits(*bits))),
        DynLiteral::Complex { re_bits, im_bits } => DynVal::Complex {
            re_bits: canonicalize_f64(f64::from_bits(*re_bits)),
            im_bits: canonicalize_f64(f64::from_bits(*im_bits)),
        },
        DynLiteral::Str(b) => DynVal::Str(b.clone()),
        DynLiteral::Bytes(b) => DynVal::Bytes(b.clone()),
    }
}

fn unbox_int_bigint(
    width: IntWidth,
    signed: bool,
    n: &DetBigInt,
    source: &SourceSpan,
) -> DiagnosticResult<VmValue> {
    if signed {
        let Some(v) = n.to_i64() else {
            return Err(dyn_type_err("integer exceeds target signed width", source));
        };
        let min = -(1_i128 << (width.bits() - 1));
        let max = (1_i128 << (width.bits() - 1)) - 1;
        if i128::from(v) < min || i128::from(v) > max {
            return Err(dyn_type_err("integer exceeds target signed width", source));
        }
        Ok(VmValue::Int {
            width,
            signed: true,
            bits: truncate_bits(v as u64, width.bits()),
        })
    } else {
        let Some(v) = n.to_u64() else {
            return Err(dyn_type_err(
                "integer exceeds target unsigned width",
                source,
            ));
        };
        let max = if width.bits() == 64 {
            u64::MAX
        } else {
            (1_u64 << width.bits()) - 1
        };
        if v > max {
            return Err(dyn_type_err(
                "integer exceeds target unsigned width",
                source,
            ));
        }
        Ok(VmValue::Int {
            width,
            signed: false,
            bits: truncate_bits(v, width.bits()),
        })
    }
}

pub fn to_hash_key(v: &DynVal, source: &SourceSpan) -> DiagnosticResult<DynHashKey> {
    match v {
        DynVal::Null => Ok(DynHashKey::Null),
        DynVal::Bool(b) => Ok(DynHashKey::Int(DetBigInt::from_i64(i64::from(*b)))),
        DynVal::Int(n) => Ok(DynHashKey::Int(n.clone())),
        DynVal::Float(bits) => {
            let x = f64::from_bits(*bits);
            if x.is_finite() && x.fract() == 0.0 && x >= (i64::MIN as f64) && x <= (i64::MAX as f64)
            {
                Ok(DynHashKey::Int(DetBigInt::from_i64(x as i64)))
            } else {
                Ok(DynHashKey::Float(canonicalize_f64(if x == 0.0 {
                    0.0
                } else {
                    x
                })))
            }
        }
        DynVal::Str(b) => Ok(DynHashKey::Str(b.clone())),
        DynVal::Bytes(b) => Ok(DynHashKey::Bytes(b.clone())),
        DynVal::Tuple(items) => {
            let mut ks = Vec::with_capacity(items.len());
            for item in items {
                ks.push(to_hash_key(item, source)?);
            }
            Ok(DynHashKey::Tuple(ks))
        }
        DynVal::Object { class_id, attrs } => Ok(DynHashKey::Obj(*class_id, *attrs)),
        DynVal::Func { function, env } => Ok(DynHashKey::Func(*function, *env)),
        DynVal::List(_) | DynVal::Dict(_) | DynVal::Set(_) | DynVal::Complex { .. } => {
            Err(dyn_type_err("unhashable type for dict/set key", source))
        }
    }
}

fn dyn_is(a: &DynVal, b: &DynVal) -> bool {
    match (a, b) {
        (DynVal::Null, DynVal::Null) => true,
        (DynVal::Bool(x), DynVal::Bool(y)) => x == y,
        (DynVal::List(x), DynVal::List(y)) => x == y,
        (DynVal::Dict(x), DynVal::Dict(y)) => x == y,
        (DynVal::Set(x), DynVal::Set(y)) => x == y,
        (DynVal::Object { attrs: x, .. }, DynVal::Object { attrs: y, .. }) => x == y,
        (
            DynVal::Func {
                function: f1,
                env: e1,
            },
            DynVal::Func {
                function: f2,
                env: e2,
            },
        ) => f1 == f2 && e1 == e2,
        _ => a == b,
    }
}

fn is_int_like(v: &DynVal) -> bool {
    matches!(v, DynVal::Int(_) | DynVal::Bool(_))
}

fn dyn_as_bigint(v: &DynVal, source: &SourceSpan) -> DiagnosticResult<DetBigInt> {
    match v {
        DynVal::Int(n) => Ok(n.clone()),
        DynVal::Bool(b) => Ok(DetBigInt::from_i64(i64::from(*b))),
        _ => Err(dyn_type_err("expected integer operand", source)),
    }
}

fn dyn_as_i64(v: &DynVal, source: &SourceSpan) -> DiagnosticResult<i64> {
    dyn_as_bigint(v, source)?
        .to_i64()
        .ok_or_else(|| dyn_type_err("integer index out of 64-bit range", source))
}

fn opt_i64(v: &DynVal, source: &SourceSpan) -> DiagnosticResult<Option<i64>> {
    if matches!(v, DynVal::Null) {
        Ok(None)
    } else {
        Ok(Some(dyn_as_i64(v, source)?))
    }
}

fn dyn_as_f64(v: &DynVal, source: &SourceSpan) -> DiagnosticResult<f64> {
    match v {
        DynVal::Float(bits) => Ok(f64::from_bits(*bits)),
        DynVal::Int(n) => Ok(n.to_f64()),
        DynVal::Bool(b) => Ok(f64::from(u8::from(*b))),
        _ => Err(dyn_type_err("expected numeric operand", source)),
    }
}

fn as_complex(v: &DynVal) -> Option<(f64, f64)> {
    match v {
        DynVal::Complex { re_bits, im_bits } => {
            Some((f64::from_bits(*re_bits), f64::from_bits(*im_bits)))
        }
        DynVal::Float(bits) => Some((f64::from_bits(*bits), 0.0)),
        DynVal::Int(n) => Some((n.to_f64(), 0.0)),
        DynVal::Bool(b) => Some((f64::from(u8::from(*b)), 0.0)),
        _ => None,
    }
}

fn eval_numeric_add(lhs: DynVal, rhs: DynVal, source: &SourceSpan) -> DiagnosticResult<DynVal> {
    if is_int_like(&lhs) && is_int_like(&rhs) {
        let a = dyn_as_bigint(&lhs, source)?;
        let b = dyn_as_bigint(&rhs, source)?;
        return Ok(DynVal::Int(
            a.checked_add(&b).map_err(|e| bigint_err(e, source))?,
        ));
    }
    if matches!(lhs, DynVal::Complex { .. }) || matches!(rhs, DynVal::Complex { .. }) {
        let (r1, i1) = as_complex(&lhs).ok_or_else(|| dyn_type_err("unsupported +", source))?;
        let (r2, i2) = as_complex(&rhs).ok_or_else(|| dyn_type_err("unsupported +", source))?;
        return Ok(DynVal::Complex {
            re_bits: canonicalize_f64(r1 + r2),
            im_bits: canonicalize_f64(i1 + i2),
        });
    }
    let a = dyn_as_f64(&lhs, source)?;
    let b = dyn_as_f64(&rhs, source)?;
    Ok(DynVal::Float(canonicalize_f64(a + b)))
}

fn eval_numeric_sub(lhs: DynVal, rhs: DynVal, source: &SourceSpan) -> DiagnosticResult<DynVal> {
    if is_int_like(&lhs) && is_int_like(&rhs) {
        let a = dyn_as_bigint(&lhs, source)?;
        let b = dyn_as_bigint(&rhs, source)?;
        return Ok(DynVal::Int(
            a.checked_sub(&b).map_err(|e| bigint_err(e, source))?,
        ));
    }
    if matches!(lhs, DynVal::Complex { .. }) || matches!(rhs, DynVal::Complex { .. }) {
        let (r1, i1) = as_complex(&lhs).ok_or_else(|| dyn_type_err("unsupported -", source))?;
        let (r2, i2) = as_complex(&rhs).ok_or_else(|| dyn_type_err("unsupported -", source))?;
        return Ok(DynVal::Complex {
            re_bits: canonicalize_f64(r1 - r2),
            im_bits: canonicalize_f64(i1 - i2),
        });
    }
    let a = dyn_as_f64(&lhs, source)?;
    let b = dyn_as_f64(&rhs, source)?;
    Ok(DynVal::Float(canonicalize_f64(a - b)))
}

fn eval_numeric_mul(lhs: DynVal, rhs: DynVal, source: &SourceSpan) -> DiagnosticResult<DynVal> {
    if is_int_like(&lhs) && is_int_like(&rhs) {
        let a = dyn_as_bigint(&lhs, source)?;
        let b = dyn_as_bigint(&rhs, source)?;
        return Ok(DynVal::Int(
            a.checked_mul(&b).map_err(|e| bigint_err(e, source))?,
        ));
    }
    if matches!(lhs, DynVal::Complex { .. }) || matches!(rhs, DynVal::Complex { .. }) {
        let (r1, i1) = as_complex(&lhs).ok_or_else(|| dyn_type_err("unsupported *", source))?;
        let (r2, i2) = as_complex(&rhs).ok_or_else(|| dyn_type_err("unsupported *", source))?;
        return Ok(DynVal::Complex {
            re_bits: canonicalize_f64(r1 * r2 - i1 * i2),
            im_bits: canonicalize_f64(r1 * i2 + i1 * r2),
        });
    }
    let a = dyn_as_f64(&lhs, source)?;
    let b = dyn_as_f64(&rhs, source)?;
    Ok(DynVal::Float(canonicalize_f64(a * b)))
}

fn resolve_seq_index(idx: i64, len: usize, source: &SourceSpan) -> DiagnosticResult<usize> {
    let l = len as i64;
    let adj = if idx < 0 { l + idx } else { idx };
    if adj < 0 || adj >= l {
        return Err(Diagnostic::runtime_fault(
            "E-VM-ARRAY-BOUNDS",
            format!("sequence index {idx} out of range for length {len}"),
            "check sequence bounds before indexing",
            Some(source),
        ));
    }
    Ok(adj as usize)
}

fn clamp_slice_bound(bound: i64, len: usize) -> usize {
    let l = len as i64;
    let adj = if bound < 0 { l + bound } else { bound };
    adj.clamp(0, l) as usize
}

fn compute_slice_indices(
    len: usize,
    start: Option<i64>,
    stop: Option<i64>,
    step: i64,
) -> Vec<usize> {
    let l = len as i64;
    let mut out = Vec::new();
    if step > 0 {
        let mut s = match start {
            Some(v) => {
                let adj = if v < 0 { l + v } else { v };
                adj.clamp(0, l)
            }
            None => 0,
        };
        let e = match stop {
            Some(v) => {
                let adj = if v < 0 { l + v } else { v };
                adj.clamp(0, l)
            }
            None => l,
        };
        while s < e {
            out.push(s as usize);
            s += step;
        }
    } else {
        let mut s = match start {
            Some(v) => {
                let adj = if v < 0 { l + v } else { v };
                if adj < 0 {
                    -1
                } else if adj >= l {
                    l - 1
                } else {
                    adj
                }
            }
            None => l - 1,
        };
        let e = match stop {
            Some(v) => {
                let adj = if v < 0 { l + v } else { v };
                if adj < -1 {
                    -1
                } else if adj >= l {
                    l - 1
                } else {
                    adj
                }
            }
            None => -1,
        };
        while s > e {
            out.push(s as usize);
            s += step;
        }
    }
    out
}

fn format_py_float(x: f64) -> String {
    if x.is_nan() {
        "nan".to_owned()
    } else if x.is_infinite() {
        if x.is_sign_positive() {
            "inf".to_owned()
        } else {
            "-inf".to_owned()
        }
    } else if x == 0.0 {
        if x.is_sign_negative() {
            "-0.0".to_owned()
        } else {
            "0.0".to_owned()
        }
    } else {
        let s = format!("{x}");
        if s.contains('.') || s.contains('e') || s.contains('E') {
            s
        } else {
            format!("{s}.0")
        }
    }
}

fn format_py_float_compact(x: f64) -> String {
    if x.fract() == 0.0 && x.is_finite() && x.abs() < 1e16 {
        format!("{}", x as i64)
    } else {
        format!("{x}")
    }
}

fn format_py_str_repr(s: &str) -> String {
    let quote = if s.contains('\'') && !s.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::new();
    out.push(quote);
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == quote => {
                out.push('\\');
                out.push(quote);
            }
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

fn dyn_type_err(msg: &str, source: &SourceSpan) -> Box<Diagnostic> {
    Diagnostic::runtime_fault(
        "E-VM-DYN-TYPE",
        msg,
        "ensure dynamic values match the expected runtime types",
        Some(source),
    )
}

fn div_zero_err(source: &SourceSpan) -> Box<Diagnostic> {
    Diagnostic::runtime_fault(
        "E-VM-DIVIDE-BY-ZERO",
        "division or modulo by zero",
        "ensure divisor is non-zero",
        Some(source),
    )
}

fn bigint_err(err: BigIntError, source: &SourceSpan) -> Box<Diagnostic> {
    match err {
        BigIntError::DivisionByZero => div_zero_err(source),
        BigIntError::NegativeShift => Diagnostic::runtime_fault(
            "E-VM-NEGATIVE-SHIFT",
            "negative shift count",
            "use a non-negative shift count",
            Some(source),
        ),
        BigIntError::BudgetExceeded => Diagnostic::runtime_fault(
            "E-VM-MEMORY-BUDGET",
            "arbitrary-precision integer exceeds 65,536-bit budget",
            "reduce integer bit length",
            Some(source),
        ),
        BigIntError::InvalidLiteral => dyn_type_err("invalid integer literal", source),
    }
}
