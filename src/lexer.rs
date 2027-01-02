use crate::diagnostic::{Diagnostic, SourceSpan};

#[derive(Debug, Clone, PartialEq)]
pub enum TokenKind {
    Ident(String),
    Integer(u64),
    Float32(f32),
    Float(f64),
    StringLit(String),
    Fn,
    Async,
    AsyncNative,
    Await,
    Extern,
    Mod,
    Use,
    As,
    Pub,
    Enum,
    Struct,
    Trait,
    Impl,
    Match,
    Let,
    Const,
    If,
    Else,
    While,
    Loop,
    For,
    In,
    Break,
    Continue,
    Return,
    True,
    False,
    Null,
    I64,
    F32,
    F64,
    Bool,
    Str,
    Unit,
    LParen,
    RParen,
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    DotDot,
    Dot,
    Colon,
    DoubleColon,
    Comma,
    Semicolon,
    Arrow,
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Bang,
    Question,
    Equal,
    EqualEqual,
    BangEqual,
    Less,
    LessEqual,
    Greater,
    GreaterEqual,
    Amp,
    Caret,
    Pipe,
    ShiftLeft,
    ShiftRight,
    AndAnd,
    OrOr,
    Lifetime(String),
    Eof,
}

#[derive(Debug, Clone)]
pub struct Token {
    pub kind: TokenKind,
    pub line: usize,
    pub column: usize,
    pub end_column: usize,
    pub file: Option<usize>,
}

impl Token {
    fn describe(&self) -> String {
        match &self.kind {
            TokenKind::Ident(s) => format!("identifier `{s}`"),
            TokenKind::Integer(n) => format!("integer `{n}`"),
            TokenKind::Float32(n) => format!("f32 floating-point literal `{n}`"),
            TokenKind::Float(n) => format!("floating-point literal `{n}`"),
            TokenKind::StringLit(s) => format!("string literal {s:?}"),
            TokenKind::Lifetime(name) => format!("lifetime `'{name}`"),
            kind => format!("`{}`", token_name(kind)),
        }
    }
}

fn token_name(kind: &TokenKind) -> &'static str {
    match kind {
        TokenKind::Fn => "fn",
        TokenKind::Async => "async",
        TokenKind::AsyncNative => "async_native",
        TokenKind::Await => "await",
        TokenKind::Extern => "extern",
        TokenKind::Mod => "mod",
        TokenKind::Use => "use",
        TokenKind::As => "as",
        TokenKind::Pub => "pub",
        TokenKind::Enum => "enum",
        TokenKind::Struct => "struct",
        TokenKind::Trait => "trait",
        TokenKind::Impl => "impl",
        TokenKind::Match => "match",
        TokenKind::Let => "let",
        TokenKind::Const => "const",
        TokenKind::If => "if",
        TokenKind::Else => "else",
        TokenKind::While => "while",
        TokenKind::Loop => "loop",
        TokenKind::For => "for",
        TokenKind::In => "in",
        TokenKind::Break => "break",
        TokenKind::Continue => "continue",
        TokenKind::Return => "return",
        TokenKind::True => "true",
        TokenKind::False => "false",
        TokenKind::Null => "null",
        TokenKind::I64 => "i64",
        TokenKind::F32 => "f32",
        TokenKind::F64 => "f64",
        TokenKind::Bool => "bool",
        TokenKind::Str => "str",
        TokenKind::Unit => "unit",
        TokenKind::LParen => "(",
        TokenKind::RParen => ")",
        TokenKind::LBrace => "{",
        TokenKind::RBrace => "}",
        TokenKind::LBracket => "[",
        TokenKind::RBracket => "]",
        TokenKind::DotDot => "..",
        TokenKind::Dot => ".",
        TokenKind::Colon => ":",
        TokenKind::DoubleColon => "::",
        TokenKind::Comma => ",",
        TokenKind::Semicolon => ";",
        TokenKind::Arrow => "->",
        TokenKind::Plus => "+",
        TokenKind::Minus => "-",
        TokenKind::Star => "*",
        TokenKind::Slash => "/",
        TokenKind::Percent => "%",
        TokenKind::Bang => "!",
        TokenKind::Question => "?",
        TokenKind::Equal => "=",
        TokenKind::EqualEqual => "==",
        TokenKind::BangEqual => "!=",
        TokenKind::Less => "<",
        TokenKind::LessEqual => "<=",
        TokenKind::Greater => ">",
        TokenKind::GreaterEqual => ">=",
        TokenKind::Amp => "&",
        TokenKind::Caret => "^",
        TokenKind::Pipe => "|",
        TokenKind::ShiftLeft => "<<",
        TokenKind::ShiftRight => ">>",
        TokenKind::AndAnd => "&&",
        TokenKind::OrOr => "||",
        TokenKind::Lifetime(_) => "lifetime",
        TokenKind::Eof => "end of file",
        TokenKind::Ident(_) => "identifier",
        TokenKind::Integer(_) => "integer",
        TokenKind::Float32(_) => "f32 floating-point literal",
        TokenKind::Float(_) => "floating-point literal",
        TokenKind::StringLit(_) => "string literal",
    }
}

/// Decode the whole UTF-8 scalar value starting at `index`.
///
/// Diagnostics must never report a single byte of a multi-byte character: the
/// leading byte rendered as Latin-1 turns `λ` into `Î`. Invalid UTF-8 cannot
/// reach the lexer (source is read as `str`), so an `index` that is out of
/// bounds or not on a character boundary only falls back to the replacement
/// character instead of panicking on a diagnostic path.
fn scalar_at(input: &str, index: usize) -> char {
    input
        .get(index..)
        .and_then(|rest| rest.chars().next())
        .unwrap_or(char::REPLACEMENT_CHARACTER)
}

#[cfg(test)]
pub fn lex(input: &str) -> Result<Vec<Token>, Diagnostic> {
    lex_named(input, None)
}

pub fn lex_named(input: &str, source_id: Option<usize>) -> Result<Vec<Token>, Diagnostic> {
    let bytes = input.as_bytes();
    let (mut i, mut line, mut column) = (0usize, 1usize, 1usize);
    let mut tokens = Vec::new();
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            if b == b'\n' {
                line += 1;
                column = 1;
            } else {
                column += 1;
            }
            i += 1;
            continue;
        }
        if b == b'/' && bytes.get(i + 1) == Some(&b'/') {
            while i < bytes.len() && bytes[i] != b'\n' {
                if bytes[i] & 0xC0 != 0x80 {
                    column += 1;
                }
                i += 1;
            }
            continue;
        }
        if b == b'/' && bytes.get(i + 1) == Some(&b'*') {
            let start_line = line;
            let start_column = column;
            i += 2;
            column += 2;
            let mut closed = false;
            while i < bytes.len() {
                if bytes[i] == b'*' && bytes.get(i + 1) == Some(&b'/') {
                    i += 2;
                    column += 2;
                    closed = true;
                    break;
                }
                if bytes[i] == b'\n' {
                    line += 1;
                    column = 1;
                    i += 1;
                } else {
                    if bytes[i] & 0xC0 != 0x80 {
                        column += 1;
                    }
                    i += 1;
                }
            }
            if !closed {
                return Err(Diagnostic::at(
                    SourceSpan {
                        line: start_line,
                        column: start_column,
                        end_column: column,
                        file: source_id,
                    },
                    "unterminated block comment",
                ));
            }
            continue;
        }

        let start_line = line;
        let start_column = column;
        let token = if b == b'\'' {
            i += 1;
            column += 1;
            let start = i;
            if i >= bytes.len() || !(bytes[i].is_ascii_alphabetic() || bytes[i] == b'_') {
                return Err(Diagnostic::at(
                    SourceSpan {
                        line: start_line,
                        column: start_column,
                        end_column: column,
                        file: source_id,
                    },
                    "expected a lifetime name after `'`",
                ));
            }
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
                column += 1;
            }
            TokenKind::Lifetime(input[start..i].to_owned())
        } else if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
                column += 1;
            }
            let text = &input[start..i];
            match text {
                "fn" => TokenKind::Fn,
                "async" => TokenKind::Async,
                "async_native" => TokenKind::AsyncNative,
                "await" => TokenKind::Await,
                "extern" => TokenKind::Extern,
                "mod" => TokenKind::Mod,
                "use" => TokenKind::Use,
                "as" => TokenKind::As,
                "pub" => TokenKind::Pub,
                "enum" => TokenKind::Enum,
                "struct" => TokenKind::Struct,
                "trait" => TokenKind::Trait,
                "impl" => TokenKind::Impl,
                "match" => TokenKind::Match,
                "let" => TokenKind::Let,
                "const" => TokenKind::Const,
                "if" => TokenKind::If,
                "else" => TokenKind::Else,
                "while" => TokenKind::While,
                "loop" => TokenKind::Loop,
                "for" => TokenKind::For,
                "in" => TokenKind::In,
                "break" => TokenKind::Break,
                "continue" => TokenKind::Continue,
                "return" => TokenKind::Return,
                "true" => TokenKind::True,
                "false" => TokenKind::False,
                "null" => TokenKind::Null,
                "i64" => TokenKind::I64,
                "f32" => TokenKind::F32,
                "f64" => TokenKind::F64,
                "bool" => TokenKind::Bool,
                "str" => TokenKind::Str,
                "unit" => TokenKind::Unit,
                _ => TokenKind::Ident(text.to_owned()),
            }
        } else if b.is_ascii_digit() {
            let start = i;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
                column += 1;
            }
            let mut is_float = false;
            if bytes.get(i) == Some(&b'.')
                && bytes.get(i + 1).is_some_and(u8::is_ascii_digit)
                && bytes.get(i + 1) != Some(&b'.')
            {
                is_float = true;
                i += 1;
                column += 1;
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    i += 1;
                    column += 1;
                }
            }
            if matches!(bytes.get(i), Some(b'e' | b'E')) {
                is_float = true;
                i += 1;
                column += 1;
                if matches!(bytes.get(i), Some(b'+' | b'-')) {
                    i += 1;
                    column += 1;
                }
                let exponent_start = i;
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    i += 1;
                    column += 1;
                }
                if exponent_start == i {
                    return Err(Diagnostic::at(
                        SourceSpan {
                            line: start_line,
                            column: start_column,
                            end_column: column,
                            file: source_id,
                        },
                        "floating-point exponent must contain at least one digit",
                    ));
                }
            }
            let number_end = i;
            let is_f32 = bytes.get(i..i + 3) == Some(b"f32");
            if is_f32 {
                i += 3;
                column += 3;
                if bytes
                    .get(i)
                    .is_some_and(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
                {
                    return Err(Diagnostic::at(
                        SourceSpan {
                            line: start_line,
                            column: start_column,
                            end_column: column + 1,
                            file: source_id,
                        },
                        "invalid numeric literal suffix",
                    ));
                }
            }
            let text = &input[start..number_end];
            if is_f32 {
                let value = text.parse::<f32>().map_err(|_| {
                    Diagnostic::at(
                        SourceSpan {
                            line: start_line,
                            column: start_column,
                            end_column: column,
                            file: source_id,
                        },
                        "invalid f32 literal",
                    )
                })?;
                if !value.is_finite() {
                    return Err(Diagnostic::at(
                        SourceSpan {
                            line: start_line,
                            column: start_column,
                            end_column: column,
                            file: source_id,
                        },
                        "f32 literal is out of range",
                    ));
                }
                TokenKind::Float32(value)
            } else if is_float {
                let value = text.parse::<f64>().map_err(|_| {
                    Diagnostic::at(
                        SourceSpan {
                            line: start_line,
                            column: start_column,
                            end_column: column,
                            file: source_id,
                        },
                        "invalid f64 literal",
                    )
                })?;
                if !value.is_finite() {
                    return Err(Diagnostic::at(
                        SourceSpan {
                            line: start_line,
                            column: start_column,
                            end_column: column,
                            file: source_id,
                        },
                        "f64 literal is out of range",
                    ));
                }
                TokenKind::Float(value)
            } else {
                TokenKind::Integer(text.parse::<u64>().map_err(|_| {
                    Diagnostic::at(
                        SourceSpan {
                            line: start_line,
                            column: start_column,
                            end_column: column,
                            file: source_id,
                        },
                        "integer literal is out of range",
                    )
                })?)
            }
        } else if b == b'"' {
            i += 1;
            column += 1;
            let mut value = Vec::new();
            loop {
                match bytes.get(i) {
                    None | Some(b'\n') => {
                        return Err(Diagnostic::at(
                            SourceSpan {
                                line: start_line,
                                column: start_column,
                                end_column: column,
                                file: source_id,
                            },
                            "unterminated string literal",
                        ));
                    }
                    Some(b'"') => {
                        i += 1;
                        column += 1;
                        break;
                    }
                    Some(b'\\') => {
                        let escape_column = column;
                        let escaped = match bytes.get(i + 1) {
                            Some(b'n') => b'\n',
                            Some(b't') => b'\t',
                            Some(b'r') => b'\r',
                            Some(b'\\') => b'\\',
                            Some(b'"') => b'"',
                            Some(b'0') => {
                                return Err(Diagnostic::at(
                                    SourceSpan {
                                        line,
                                        column: escape_column,
                                        end_column: escape_column + 2,
                                        file: source_id,
                                    },
                                    "NUL characters are not supported in string literals",
                                ));
                            }
                            None | Some(b'\n') => {
                                return Err(Diagnostic::at(
                                    SourceSpan {
                                        line: start_line,
                                        column: start_column,
                                        end_column: column + 1,
                                        file: source_id,
                                    },
                                    "unterminated string literal",
                                ));
                            }
                            Some(_) => {
                                let escape = scalar_at(input, i + 1);
                                return Err(Diagnostic::at(
                                    SourceSpan {
                                        line,
                                        column: escape_column,
                                        // The backslash and the escaped scalar value
                                        // occupy two columns no matter how many UTF-8
                                        // bytes that value needs.
                                        end_column: escape_column + 2,
                                        file: source_id,
                                    },
                                    format!(
                                        "unknown escape sequence `\\{}`",
                                        escape.escape_debug()
                                    ),
                                )
                                .with_note(
                                    "supported string escapes are `\\n`, `\\t`, `\\r`, `\\\\`, and `\\\"`",
                                )
                                .with_help("write a literal backslash as `\\\\`"));
                            }
                        };
                        value.push(escaped);
                        i += 2;
                        column += 2;
                    }
                    Some(&0) => {
                        // Raw NUL bytes are rejected for the same reason `\0` is:
                        // strings are lowered to NUL-terminated C strings, so an
                        // embedded NUL would silently truncate at runtime while
                        // compile-time constant comparison still saw the full value.
                        return Err(Diagnostic::at(
                            SourceSpan {
                                line,
                                column,
                                end_column: column + 1,
                                file: source_id,
                            },
                            "NUL characters are not supported in string literals",
                        ));
                    }
                    Some(&byte) => {
                        value.push(byte);
                        i += 1;
                        // Count columns in characters, not UTF-8 continuation bytes.
                        if byte & 0xC0 != 0x80 {
                            column += 1;
                        }
                    }
                }
            }
            TokenKind::StringLit(
                String::from_utf8(value).expect("string literal built from valid UTF-8 source"),
            )
        } else {
            let (kind, width) = match b {
                b'(' => (TokenKind::LParen, 1),
                b')' => (TokenKind::RParen, 1),
                b'{' => (TokenKind::LBrace, 1),
                b'}' => (TokenKind::RBrace, 1),
                b'[' => (TokenKind::LBracket, 1),
                b']' => (TokenKind::RBracket, 1),
                b'.' if bytes.get(i + 1) == Some(&b'.') => (TokenKind::DotDot, 2),
                b'.' => (TokenKind::Dot, 1),
                b':' if bytes.get(i + 1) == Some(&b':') => (TokenKind::DoubleColon, 2),
                b':' => (TokenKind::Colon, 1),
                b',' => (TokenKind::Comma, 1),
                b';' => (TokenKind::Semicolon, 1),
                b'+' => (TokenKind::Plus, 1),
                b'*' => (TokenKind::Star, 1),
                b'/' => (TokenKind::Slash, 1),
                b'%' => (TokenKind::Percent, 1),
                b'-' if bytes.get(i + 1) == Some(&b'>') => (TokenKind::Arrow, 2),
                b'-' => (TokenKind::Minus, 1),
                b'!' if bytes.get(i + 1) == Some(&b'=') => (TokenKind::BangEqual, 2),
                b'!' => (TokenKind::Bang, 1),
                b'?' => (TokenKind::Question, 1),
                b'=' if bytes.get(i + 1) == Some(&b'=') => (TokenKind::EqualEqual, 2),
                b'=' => (TokenKind::Equal, 1),
                b'<' if bytes.get(i + 1) == Some(&b'=') => (TokenKind::LessEqual, 2),
                b'<' if bytes.get(i + 1) == Some(&b'<') => (TokenKind::ShiftLeft, 2),
                b'<' => (TokenKind::Less, 1),
                b'>' if bytes.get(i + 1) == Some(&b'=') => (TokenKind::GreaterEqual, 2),
                b'>' if bytes.get(i + 1) == Some(&b'>') => (TokenKind::ShiftRight, 2),
                b'>' => (TokenKind::Greater, 1),
                b'&' if bytes.get(i + 1) == Some(&b'&') => (TokenKind::AndAnd, 2),
                b'&' => (TokenKind::Amp, 1),
                b'|' if bytes.get(i + 1) == Some(&b'|') => (TokenKind::OrOr, 2),
                b'|' => (TokenKind::Pipe, 1),
                b'^' => (TokenKind::Caret, 1),
                _ => {
                    let character = scalar_at(input, i);
                    return Err(Diagnostic::at(
                        SourceSpan {
                            line,
                            column,
                            end_column: column + 1,
                            file: source_id,
                        },
                        format!("unexpected character `{}`", character.escape_debug()),
                    ));
                }
            };
            i += width;
            column += width;
            kind
        };
        tokens.push(Token {
            kind: token,
            line: start_line,
            column: start_column,
            end_column: column,
            file: source_id,
        });
    }
    tokens.push(Token {
        kind: TokenKind::Eof,
        line,
        column,
        end_column: column,
        file: source_id,
    });
    Ok(tokens)
}

pub fn unexpected(token: &Token, expected: &str) -> Diagnostic {
    Diagnostic::at(
        SourceSpan {
            line: token.line,
            column: token.column,
            end_column: token.end_column,
            file: token.file,
        },
        format!("expected {expected}, found {}", token.describe()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scalar_at_decodes_multi_byte_characters_from_their_leading_byte() {
        let source = "λ€";
        assert_eq!(scalar_at(source, 0), 'λ');
        assert_eq!(scalar_at(source, 2), '€');
        assert_eq!(scalar_at(source, 5), char::REPLACEMENT_CHARACTER);
    }

    #[test]
    fn unexpected_characters_are_reported_as_whole_scalar_values() {
        let mut diagnostic = lex("λ").unwrap_err().message;
        assert_eq!(diagnostic, "unexpected character `λ`");
        diagnostic = lex("\u{7}").unwrap_err().message;
        assert_eq!(diagnostic, "unexpected character `\\u{7}`");
    }

    #[test]
    fn unknown_escapes_report_the_whole_scalar_value() {
        assert_eq!(
            lex(r#""\λ""#).unwrap_err().message,
            "unknown escape sequence `\\λ`"
        );
        assert_eq!(
            lex(r#""\€""#).unwrap_err().message,
            "unknown escape sequence `\\€`"
        );
    }

    #[test]
    fn multi_byte_characters_inside_string_literals_still_lex() {
        let tokens = lex(r#""héllo λ""#).unwrap();
        assert_eq!(tokens[0].kind, TokenKind::StringLit("héllo λ".to_owned()));
    }

    #[test]
    fn non_ascii_error_columns_count_characters_not_bytes() {
        let diagnostic = lex_named("abcde €", Some(0)).unwrap_err();
        let span = diagnostic.span.expect("character errors carry a span");
        assert_eq!((span.line, span.column, span.end_column), (1, 7, 8));

        // The multi-byte prefix must not shift byte offsets into the columns.
        let diagnostic = lex_named("héllo €", Some(0)).unwrap_err();
        let span = diagnostic.span.expect("character errors carry a span");
        assert_eq!((span.line, span.column, span.end_column), (1, 2, 3));
        assert_eq!(diagnostic.message, "unexpected character `é`");
    }
}
