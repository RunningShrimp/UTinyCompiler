use super::*;

impl<'a> Parser<'a> {
    pub(super) fn parse_call_args(&mut self) -> Vec<Expr> {
        let mut args = Vec::new();
        while !self.at_eof() && !self.at(&TokenKind::RParen) {
            args.push(self.parse_expr(true));
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        self.expect(&TokenKind::RParen, "`)`");
        args
    }
}
