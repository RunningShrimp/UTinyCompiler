use std::fmt;

use super::DetBigInt;

impl fmt::Display for DetBigInt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_decimal())
    }
}

impl DetBigInt {
    pub fn to_decimal(&self) -> String {
        if self.is_zero() {
            return "0".to_owned();
        }
        let mut cur = self.abs();
        let mut chunks: Vec<u32> = Vec::new();
        while !cur.limbs.is_empty() {
            let (q, rem) = cur.div_rem_small(1_000_000_000);
            chunks.push(rem);
            cur.limbs = q;
        }
        let mut out = String::new();
        if self.neg {
            out.push('-');
        }
        if let Some(&first) = chunks.last() {
            out.push_str(&first.to_string());
            for &c in chunks[..chunks.len() - 1].iter().rev() {
                out.push_str(&format!("{c:09}"));
            }
        }
        out
    }
}
