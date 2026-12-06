use super::*;

mod array;
mod channel;
mod four_byte;
mod function;
mod integer;
mod map_slice;
mod string;
mod three_byte;
mod two_byte;
mod utf8;
mod yield_env;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    pub(super) fn parse_for_range(&mut self) -> Go1Result<bool> {
        self.scopes.push(BTreeMap::new());
        self.local_consts.push(BTreeMap::new());
        let mut key_var: Option<Option<&'a Token<'a>>> = None;
        let mut val_var: Option<Option<&'a Token<'a>>> = None;
        let mut is_short = false;
        if !self.cursor.consume("range") {
            let k = if self.cursor.consume("_") {
                None
            } else {
                Some(self.cursor.expect_identifier()?)
            };
            key_var = Some(k);
            if self.cursor.consume(",") {
                let v = if self.cursor.consume("_") {
                    None
                } else {
                    Some(self.cursor.expect_identifier()?)
                };
                val_var = Some(v);
            }
            is_short = self.cursor.consume(":=");
            if !is_short {
                self.cursor.expect("=")?;
            }
            self.cursor.expect("range")?;
        }
        let coll = self.parse_expr(1)?;
        let coll_ty = coll.concrete_ty();
        let under = self.env.underlying(&coll_ty).clone();
        let rspan = coll.span.clone();
        let i64_id = self.env.table.i64_id();

        if matches!(under, GoType::Chan(..)) {
            return self.parse_range_channel(
                &coll, coll_ty, under, rspan, i64_id, key_var, val_var, is_short,
            );
        }

        if under.is_integer() {
            return self.parse_range_integer(
                &coll, coll_ty, under, rspan, i64_id, key_var, val_var, is_short,
            );
        }

        if under == GoType::String {
            return self.parse_range_string(
                &coll, coll_ty, under, rspan, i64_id, key_var, val_var, is_short,
            );
        }

        if matches!(under, GoType::Func { .. }) {
            if let Some(done) = self.parse_range_function(
                &coll,
                coll_ty.clone(),
                under.clone(),
                rspan.clone(),
                i64_id,
                key_var,
                val_var,
                is_short,
            )? {
                return Ok(done);
            }
        }

        let array_range_info = match &under {
            GoType::Array(ety, len) => Some(((**ety).clone(), *len, false)),
            GoType::Pointer(inner) => match self.env.underlying(inner) {
                GoType::Array(ety, len) => Some(((**ety).clone(), *len, true)),
                _ => None,
            },
            _ => None,
        };
        if let Some(array_info) = array_range_info {
            return self.parse_range_array(
                &coll, coll_ty, under, rspan, i64_id, key_var, val_var, is_short, array_info,
            );
        }

        self.parse_range_map_slice(
            &coll, coll_ty, under, rspan, i64_id, key_var, val_var, is_short,
        )
    }
}
