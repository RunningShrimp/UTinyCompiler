//! Truthiness, runtime type tags and length of dynamic values.

use super::*;

use super::errors::dyn_type_err;
use utiny_core::diagnostic::{DiagnosticResult, SourceSpan};

impl DynArena {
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
}
