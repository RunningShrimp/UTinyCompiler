//! Generic slice-backed token stream with checkpoint/rewind and bounded recovery.

use crate::depth::RecoveryBudget;

/// Deterministic slice-backed token stream shared by recursive-descent parsers.
#[derive(Debug, Clone)]
pub struct TokenStream<'a, T> {
    tokens: &'a [T],
    pos: usize,
}

impl<'a, T> TokenStream<'a, T> {
    pub fn new(tokens: &'a [T]) -> Self {
        Self { tokens, pos: 0 }
    }

    pub fn pos(&self) -> usize {
        self.pos
    }

    pub fn len(&self) -> usize {
        self.tokens.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tokens.is_empty()
    }

    pub fn is_eof(&self) -> bool {
        self.pos >= self.tokens.len()
    }

    pub fn peek(&self) -> Option<&'a T> {
        self.tokens.get(self.pos)
    }

    pub fn peek_nth(&self, offset: usize) -> Option<&'a T> {
        self.pos
            .checked_add(offset)
            .and_then(|idx| self.tokens.get(idx))
    }

    pub fn bump(&mut self) -> Option<&'a T> {
        let tok = self.tokens.get(self.pos)?;
        self.pos += 1;
        Some(tok)
    }

    pub fn bump_if(&mut self, pred: impl FnOnce(&T) -> bool) -> Option<&'a T> {
        let tok = self.peek()?;
        if pred(tok) {
            self.pos += 1;
            Some(tok)
        } else {
            None
        }
    }

    pub fn checkpoint(&self) -> usize {
        self.pos
    }

    pub fn rewind(&mut self, checkpoint: usize) {
        self.pos = checkpoint.min(self.tokens.len());
    }

    pub fn remaining(&self) -> &'a [T] {
        &self.tokens[self.pos..]
    }

    /// Advances until `pred(token)` holds, charging one step from `budget` per
    /// skipped token. Returns `true` only if a matching token is reached.
    /// If `budget` is exhausted before matching, drains to EOF and returns
    /// `false`; if EOF is reached without matching, returns `false`.
    pub fn sync_until(
        &mut self,
        mut pred: impl FnMut(&T) -> bool,
        budget: &mut RecoveryBudget,
    ) -> bool {
        while let Some(tok) = self.peek() {
            if pred(tok) {
                return true;
            }
            if !budget.try_step() {
                self.pos = self.tokens.len();
                return false;
            }
            self.pos += 1;
        }
        false
    }
}
