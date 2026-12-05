use super::*;

pub(super) fn is_exported(name: &str) -> bool {
    name.as_bytes().first().is_some_and(u8::is_ascii_uppercase)
}

pub fn make_source_span(file: &str, span: Range<usize>) -> SourceSpan {
    SourceSpan {
        file: file.to_owned(),
        start: span.start,
        end: span.end,
    }
}
