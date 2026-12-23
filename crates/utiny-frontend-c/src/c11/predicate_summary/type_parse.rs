//! Cast-type recognition for simple predicate bodies.

use super::super::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Scalar {
    pub(super) bits: u16,
    pub(super) unsigned: bool,
    pub(super) pointer: bool,
    pub(super) boolean: bool,
}

impl Scalar {
    pub(super) fn pointer() -> Self {
        Self {
            bits: 64,
            unsigned: true,
            pointer: true,
            boolean: false,
        }
    }

    pub(super) fn normalize_const(&self, value: i128) -> Option<i128> {
        if self.boolean {
            return Some(i128::from(value != 0));
        }
        if self.bits == 0 || self.bits > 64 {
            return None;
        }
        let mask: u128 = if self.bits == 64 {
            u64::MAX as u128
        } else {
            (1u128 << self.bits) - 1
        };
        let raw = (value as u128) & mask;
        if self.pointer || self.unsigned {
            return Some(raw as i128);
        }
        let sign = 1u128 << (self.bits - 1);
        if raw & sign != 0 {
            Some(raw as i128 - (1i128 << self.bits))
        } else {
            Some(raw as i128)
        }
    }
}

pub(super) fn scalar_from_c11_type(ty: &C11Type, env: &C11TypeEnv) -> Option<Scalar> {
    let t = ty.strip_aligned();
    if matches!(t, C11Type::Pointer { .. } | C11Type::FuncPtr { .. }) {
        return Some(Scalar::pointer());
    }
    if matches!(t, C11Type::Bool) {
        return Some(Scalar {
            bits: 1,
            unsigned: true,
            pointer: false,
            boolean: true,
        });
    }
    if matches!(
        t,
        C11Type::Int128 | C11Type::UInt128 | C11Type::BitInt { .. }
    ) {
        return None;
    }
    let (width, signed) = t.int_info(env)?;
    Some(Scalar {
        bits: u16::from(width.bits()),
        unsigned: !signed,
        pointer: false,
        boolean: false,
    })
}

/// Parses a parenthesized cast type at `pos` (`tokens[pos]` is `(`).
/// Returns the scalar target and the index just past `)`.
pub(super) fn parse_cast_at(
    tokens: &[Token],
    pos: usize,
    param_name: &str,
    env: &C11TypeEnv,
) -> Option<(Scalar, usize)> {
    if !is_sym(tokens.get(pos), "(") {
        return None;
    }
    let mut end = pos + 1;
    while end < tokens.len() && !is_sym(tokens.get(end), ")") {
        if is_sym(tokens.get(end), "(") {
            return None;
        }
        end += 1;
    }
    if end >= tokens.len() || end == pos + 1 {
        return None;
    }
    let scalar = parse_type_tokens(&tokens[pos + 1..end], param_name, env)?;
    Some((scalar, end + 1))
}

enum Base {
    Void,
    Bool,
    Char,
    Short,
    Int,
    Long(u8),
    Typedef(C11Type),
    Record,
}

fn parse_type_tokens(tokens: &[Token], param_name: &str, env: &C11TypeEnv) -> Option<Scalar> {
    let mut unsigned = false;
    let mut signed = false;
    let mut short = false;
    let mut base: Option<Base> = None;
    let mut pointer = false;
    let mut i = 0;
    while i < tokens.len() {
        match &tokens[i].kind {
            TokenKind::Keyword(k) => match k.as_str() {
                "const" | "volatile" | "restrict" | "_Atomic" => {}
                "unsigned" => unsigned = true,
                "signed" => signed = true,
                "short" => short = true,
                "long" => match &mut base {
                    Some(Base::Long(n)) => *n = (*n).saturating_add(1),
                    None => base = Some(Base::Long(1)),
                    _ => return None,
                },
                "char" => set_base(&mut base, Base::Char)?,
                "int" => {
                    if base.is_none() {
                        base = Some(Base::Int);
                    } else if !matches!(base, Some(Base::Int) | Some(Base::Long(_))) {
                        return None;
                    }
                }
                "void" => set_base(&mut base, Base::Void)?,
                "_Bool" => set_base(&mut base, Base::Bool)?,
                "struct" | "union" | "enum" => {
                    set_base(&mut base, Base::Record)?;
                    if matches!(
                        tokens.get(i + 1).map(|t| &t.kind),
                        Some(TokenKind::Ident(_))
                    ) {
                        i += 1;
                    }
                }
                _ => return None,
            },
            TokenKind::Symbol(s) if s == "*" => pointer = true,
            TokenKind::Symbol(s) if s == "(" || s == ")" => return None,
            TokenKind::Ident(name) => {
                if matches!(
                    name.as_str(),
                    "__force" | "__user" | "__kernel" | "__iomem" | "__percpu" | "__rcu"
                ) {
                    i += 1;
                    continue;
                }
                if name == param_name || base.is_some() || signed || unsigned || short {
                    return None;
                }
                let ty = lookup_typedef(name, env)?;
                base = Some(Base::Typedef(ty));
            }
            _ => return None,
        }
        i += 1;
    }
    let base = match base {
        Some(base) => base,
        None if short => Base::Short,
        None if unsigned || signed => Base::Int,
        None => return None,
    };
    if pointer {
        return Some(Scalar::pointer());
    }
    match base {
        Base::Void | Base::Record => None,
        Base::Bool => Some(Scalar {
            bits: 1,
            unsigned: true,
            pointer: false,
            boolean: true,
        }),
        Base::Typedef(ty) => scalar_from_c11_type(&ty, env),
        Base::Char => {
            let ty = if unsigned {
                C11Type::UChar
            } else if signed {
                C11Type::SChar
            } else {
                C11Type::Char
            };
            scalar_from_int_type(&ty, env)
        }
        Base::Short => {
            let ty = if unsigned {
                C11Type::UShort
            } else {
                C11Type::Short
            };
            scalar_from_int_type(&ty, env)
        }
        Base::Int => {
            let ty = if unsigned {
                C11Type::UInt
            } else {
                C11Type::Int
            };
            scalar_from_int_type(&ty, env)
        }
        Base::Long(count) => {
            let ty = match (count >= 2, unsigned) {
                (true, true) => C11Type::ULongLong,
                (true, false) => C11Type::LongLong,
                (false, true) => C11Type::ULong,
                (false, false) => C11Type::Long,
            };
            scalar_from_int_type(&ty, env)
        }
    }
}

fn set_base(slot: &mut Option<Base>, next: Base) -> Option<()> {
    if slot.is_some() {
        return None;
    }
    *slot = Some(next);
    Some(())
}

fn scalar_from_int_type(ty: &C11Type, env: &C11TypeEnv) -> Option<Scalar> {
    let (width, signed) = ty.int_info(env)?;
    Some(Scalar {
        bits: u16::from(width.bits()),
        unsigned: !signed,
        pointer: false,
        boolean: false,
    })
}

fn lookup_typedef(name: &str, env: &C11TypeEnv) -> Option<C11Type> {
    env.local_typedef_scopes
        .iter()
        .rev()
        .find_map(|scope| scope.get(name))
        .or_else(|| env.typedefs.get(name))
        .map(|binding| binding.ty.clone())
}

fn is_sym(tok: Option<&Token>, want: &str) -> bool {
    matches!(tok.map(|t| &t.kind), Some(TokenKind::Symbol(s)) if s == want)
}
