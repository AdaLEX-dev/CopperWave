//! Zero-dependency S-expression lexer and parser for KiCad `.kicad_pcb` files.
//!
//! The parser is iterative-friendly (bounded recursion), never panics on
//! malformed input, and reports byte spans with 1-based line/column positions.
//! Comments beginning with `;` outside strings are skipped.

use std::fmt;

/// Maximum list nesting depth accepted by the parser.
pub const MAX_NESTING_DEPTH: usize = 256;

/// Byte span with 1-based line and column of the first character.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    /// Byte offset of the first character in the source.
    pub start: usize,
    /// Byte offset one past the last character in the source.
    pub end: usize,
    /// 1-based line of the first character.
    pub line: u32,
    /// 1-based column (in Unicode scalar values) of the first character.
    pub column: u32,
}

impl Span {
    /// Combines two spans (from the start of `a` to the end of `b`).
    pub fn merge(a: Span, b: Span) -> Span {
        Span {
            start: a.start,
            end: b.end,
            line: a.line,
            column: a.column,
        }
    }
}

/// A parsed S-expression node.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SExprKind {
    /// Unquoted atom such as `segment`, `100.5`, or `F.Cu` (though layer names
    /// are normally quoted strings).
    Atom(String),
    /// Quoted string with escapes decoded.
    Str(String),
    /// Parenthesized list of child expressions.
    List(Vec<SExpr>),
}

/// S-expression node with its source span.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SExpr {
    /// Node payload.
    pub kind: SExprKind,
    /// Source span.
    pub span: Span,
}

impl SExpr {
    /// Returns text for either an atom or a quoted string.
    pub fn text(&self) -> Option<&str> {
        match &self.kind {
            SExprKind::Atom(value) | SExprKind::Str(value) => Some(value),
            SExprKind::List(_) => None,
        }
    }

    /// Returns the atom text if this node is an unquoted atom.
    pub fn atom(&self) -> Option<&str> {
        match &self.kind {
            SExprKind::Atom(value) => Some(value),
            _ => None,
        }
    }

    /// Returns the decoded string if this node is a quoted string.
    pub fn string(&self) -> Option<&str> {
        match &self.kind {
            SExprKind::Str(value) => Some(value),
            _ => None,
        }
    }

    /// Returns the child slice if this node is a list.
    pub fn list(&self) -> Option<&[SExpr]> {
        match &self.kind {
            SExprKind::List(items) => Some(items),
            _ => None,
        }
    }

    /// Returns the list head text (`Some` for lists whose first item is an
    /// atom or string).
    pub fn head(&self) -> Option<&str> {
        self.list()?.first()?.text()
    }

    /// Returns the first child that is a list with the given head text.
    pub fn child(&self, name: &str) -> Option<&SExpr> {
        self.list()?.iter().find(|item| item.head() == Some(name))
    }

    /// Iterates over direct child lists with the given head text.
    pub fn children<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a SExpr> + 'a {
        self.list()
            .into_iter()
            .flatten()
            .filter(move |item| item.head() == Some(name))
    }
}

/// Parser error with a source span and human-readable message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SexprError {
    /// Description of the syntax error.
    pub message: String,
    /// Location of the error.
    pub span: Span,
}

impl SexprError {
    /// Creates a syntax error at the given span.
    pub fn new(message: impl Into<String>, span: Span) -> Self {
        Self {
            message: message.into(),
            span,
        }
    }
}

impl fmt::Display for SexprError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{} at line {}, column {}",
            self.message, self.span.line, self.span.column
        )
    }
}

impl std::error::Error for SexprError {}

/// Parses all top-level S-expressions in `input`.
///
/// A valid KiCad board contains exactly one top-level list; use [`parse_single`]
/// when that is required.
pub fn parse_sexprs(input: &str) -> Result<Vec<SExpr>, SexprError> {
    Parser::new(input).parse_all()
}

/// Parses exactly one top-level S-expression from `input`.
pub fn parse_single(input: &str) -> Result<SExpr, SexprError> {
    let mut parser = Parser::new(input);
    parser.skip_trivia();
    let first = match parser.peek_char() {
        Some(_) => parser.parse_expr(0)?,
        None => {
            return Err(SexprError::new(
                "empty input: expected one S-expression",
                parser.current_span(),
            ));
        }
    };
    parser.skip_trivia();
    if parser.peek_char().is_some() {
        let span = parser.current_span();
        return Err(SexprError::new(
            "unexpected extra top-level expression",
            span,
        ));
    }
    Ok(first)
}

struct Parser<'a> {
    input: &'a str,
    pos: usize,
    line: u32,
    column: u32,
}

impl<'a> Parser<'a> {
    fn new(input: &'a str) -> Self {
        // A UTF-8 BOM at the start of a file is ignored without shifting the
        // line/column coordinates of the first token.
        let pos = if input.starts_with('\u{feff}') { 3 } else { 0 };
        Self {
            input,
            pos,
            line: 1,
            column: 1,
        }
    }

    fn peek_char(&self) -> Option<char> {
        self.input[self.pos..].chars().next()
    }

    fn bump(&mut self) -> Option<char> {
        let ch = self.peek_char()?;
        self.pos += ch.len_utf8();
        if ch == '\n' {
            self.line += 1;
            self.column = 1;
        } else {
            self.column += 1;
        }
        Some(ch)
    }

    fn current_span(&self) -> Span {
        Span {
            start: self.pos,
            end: self.pos,
            line: self.line,
            column: self.column,
        }
    }

    fn skip_trivia(&mut self) {
        loop {
            match self.peek_char() {
                Some(ch) if ch.is_whitespace() => {
                    self.bump();
                }
                Some(';') => {
                    while let Some(ch) = self.peek_char() {
                        if ch == '\n' {
                            break;
                        }
                        self.bump();
                    }
                }
                _ => break,
            }
        }
    }

    fn parse_all(&mut self) -> Result<Vec<SExpr>, SexprError> {
        let mut expressions = Vec::new();
        self.skip_trivia();
        while self.peek_char().is_some() {
            expressions.push(self.parse_expr(0)?);
            self.skip_trivia();
        }
        Ok(expressions)
    }

    fn parse_expr(&mut self, depth: usize) -> Result<SExpr, SexprError> {
        self.skip_trivia();
        let start_pos = self.pos;
        let start_line = self.line;
        let start_column = self.column;
        let Some(ch) = self.peek_char() else {
            return Err(SexprError::new(
                "unexpected end of input",
                self.current_span(),
            ));
        };
        match ch {
            '(' => {
                if depth >= MAX_NESTING_DEPTH {
                    return Err(SexprError::new(
                        format!(
                            "maximum S-expression nesting depth ({MAX_NESTING_DEPTH}) exceeded"
                        ),
                        self.current_span(),
                    ));
                }
                self.bump();
                self.parse_list(start_pos, start_line, start_column, depth)
            }
            ')' => Err(SexprError::new("unexpected ')'", self.current_span())),
            '"' => self.parse_string(start_pos, start_column),
            _ => self.parse_atom(start_pos, start_column),
        }
    }

    fn parse_list(
        &mut self,
        start_pos: usize,
        start_line: u32,
        start_column: u32,
        depth: usize,
    ) -> Result<SExpr, SexprError> {
        let mut items = Vec::new();
        loop {
            self.skip_trivia();
            match self.peek_char() {
                None => {
                    return Err(SexprError::new(
                        "unterminated list: missing ')'",
                        Span {
                            start: start_pos,
                            end: start_pos + 1,
                            line: start_line,
                            column: start_column,
                        },
                    ));
                }
                Some(')') => {
                    self.bump();
                    return Ok(SExpr {
                        kind: SExprKind::List(items),
                        span: Span {
                            start: start_pos,
                            end: self.pos,
                            line: start_line,
                            column: start_column,
                        },
                    });
                }
                Some(_) => {
                    items.push(self.parse_expr(depth + 1)?);
                }
            }
        }
    }

    fn parse_string(&mut self, start_pos: usize, start_column: u32) -> Result<SExpr, SexprError> {
        let start_line = self.line;
        self.bump(); // opening quote
        let mut value = String::new();
        loop {
            match self.peek_char() {
                None => {
                    return Err(SexprError::new(
                        "unterminated quoted string",
                        Span {
                            start: start_pos,
                            end: self.pos,
                            line: start_line,
                            column: start_column,
                        },
                    ));
                }
                Some('"') => {
                    self.bump();
                    return Ok(SExpr {
                        kind: SExprKind::Str(value),
                        span: Span {
                            start: start_pos,
                            end: self.pos,
                            line: start_line,
                            column: start_column,
                        },
                    });
                }
                Some('\\') => {
                    self.bump();
                    match self.bump() {
                        None => {
                            return Err(SexprError::new(
                                "unterminated escape sequence in quoted string",
                                Span {
                                    start: start_pos,
                                    end: self.pos,
                                    line: start_line,
                                    column: start_column,
                                },
                            ));
                        }
                        Some('n') => value.push('\n'),
                        Some('r') => value.push('\r'),
                        Some('t') => value.push('\t'),
                        Some('\\') => value.push('\\'),
                        Some('"') => value.push('"'),
                        Some('/') => value.push('/'),
                        Some(other) => {
                            // Preserve unknown escapes verbatim for forward
                            // compatibility with newer KiCad string escapes.
                            value.push('\\');
                            value.push(other);
                        }
                    }
                }
                Some(_) => {
                    if let Some(ch) = self.bump() {
                        value.push(ch);
                    }
                }
            }
        }
    }

    fn parse_atom(&mut self, start_pos: usize, start_column: u32) -> Result<SExpr, SexprError> {
        let start_line = self.line;
        let mut value = String::new();
        while let Some(ch) = self.peek_char() {
            if ch.is_whitespace() || matches!(ch, '(' | ')' | '"' | ';') {
                break;
            }
            self.bump();
            value.push(ch);
        }
        if value.is_empty() {
            return Err(SexprError::new(
                format!("unexpected character '{}'", self.peek_char().unwrap_or('?')),
                self.current_span(),
            ));
        }
        Ok(SExpr {
            kind: SExprKind::Atom(value),
            span: Span {
                start: start_pos,
                end: self.pos,
                line: start_line,
                column: start_column,
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_nested_lists_atoms_and_spans() {
        let text = "(kicad_pcb (version 20260114)\n  (layers (0 \"F.Cu\" signal)))";
        let root = parse_single(text).unwrap();
        assert_eq!(root.head(), Some("kicad_pcb"));
        assert_eq!(root.span.line, 1);
        assert_eq!(root.span.column, 1);
        let items = root.list().unwrap();
        assert_eq!(items[1].head(), Some("version"));
        assert_eq!(items[1].list().unwrap()[1].atom(), Some("20260114"));
        let layers = items[2].list().unwrap();
        let f_cu = layers[1].list().unwrap();
        assert_eq!(f_cu[1].string(), Some("F.Cu"));
        assert_eq!(f_cu[1].span.line, 2);
        assert_eq!(f_cu[1].span.column, 14);
        assert_eq!(f_cu[1].span.start, text.find("\"F.Cu\"").unwrap());
    }

    #[test]
    fn decodes_string_escapes_and_skips_comments() {
        let root = parse_single("(test \"a \\\"quoted\\\" \\\\ value\\n\" ; comment ( )\n (ok 1))")
            .unwrap();
        let items = root.list().unwrap();
        assert_eq!(items[1].string(), Some("a \"quoted\" \\ value\n"));
        assert_eq!(items[2].head(), Some("ok"));
    }

    #[test]
    fn reports_unbalanced_and_unterminated_errors_with_positions() {
        let err = parse_single("(kicad_pcb\n  (version 1)").unwrap_err();
        assert!(err.message.contains("unterminated list"));
        assert_eq!((err.span.line, err.span.column), (1, 1));

        let err = parse_single("(a 1))").unwrap_err();
        assert!(err.message.contains("extra top-level"));
        assert_eq!((err.span.line, err.span.column), (1, 6));

        let err = parse_single(")").unwrap_err();
        assert!(err.message.contains("unexpected ')'"));
        assert_eq!((err.span.line, err.span.column), (1, 1));

        let err = parse_single("(a \"oops)").unwrap_err();
        assert!(err.message.contains("unterminated quoted string"));
        assert_eq!((err.span.line, err.span.column), (1, 4));

        let err = parse_single("").unwrap_err();
        assert!(err.message.contains("empty input"));
        assert_eq!(err.span.line, 1);

        let err = parse_single("(a 1) (b 2)").unwrap_err();
        assert!(err.message.contains("extra top-level"));
        assert_eq!((err.span.line, err.span.column), (1, 7));
    }

    #[test]
    fn enforces_nesting_depth_and_never_panics_on_truncated_input() {
        let deep = "(".repeat(MAX_NESTING_DEPTH + 5) + &")".repeat(MAX_NESTING_DEPTH + 5);
        let err = parse_single(&deep).unwrap_err();
        assert!(err.message.contains("nesting depth"));

        let valid = "(kicad_pcb (version 1) (net 0 \"\") (footprint \"x\" (pad \"1\" smd rect)))";
        for (index, _) in valid.char_indices() {
            let _ = parse_sexprs(&valid[..index]);
        }
        for garbage in [
            "(",
            ")",
            "\"",
            "\\",
            "((()))",
            "((a) \"b\\",
            "; only comment",
            "\u{feff}(a 1)",
        ] {
            let _ = parse_sexprs(garbage);
        }
        let bom = parse_single("\u{feff}(a 1)").unwrap();
        assert_eq!(bom.span.column, 1);
        assert_eq!(bom.head(), Some("a"));
    }

    #[test]
    fn at_atom_stops_before_comment() {
        let exprs = parse_sexprs("foo;comment\nbar").unwrap();
        assert_eq!(exprs.len(), 2);
        assert_eq!(exprs[0].atom(), Some("foo"));
        assert_eq!(exprs[1].atom(), Some("bar"));
    }
}
