//! Tokenizer for OpenPlug audio DSP source files.
use crate::diag::{Diagnostic, SourceMap, Span};

#[derive(Debug, Clone, PartialEq)]
pub enum TokenKind {
    // Keywords
    Plugin,
    Param,
    Telemetry,
    State,
    Voice,
    Fn,
    Tool,
    View,
    Let,
    If,
    Else,
    For,
    In,
    Return,
    Emit,
    True,
    False,

    // Identifiers & Literals
    Ident(String),
    Int(i64),
    Float(f64),
    Str(String),

    // Delimiters
    LBrace,
    RBrace,
    LParen,
    RParen,
    LBracket,
    RBracket,

    // Punctuation
    Comma,
    Semi,
    Colon,
    Dot,
    DotDot,
    Arrow,

    // Operators
    Eq,
    PlusEq,
    MinusEq,
    StarEq,
    SlashEq,
    EqEq,
    BangEq,
    Lt,
    LtEq,
    Gt,
    GtEq,
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    AndAnd,
    OrOr,
    Bang,

    Eof,
}

#[derive(Debug, Clone)]
pub struct Token {
    pub kind: TokenKind,
    pub span: Span,
}

pub fn tokenize(source: &str, map: &SourceMap<'_>) -> Result<Vec<Token>, Vec<Diagnostic>> {
    let mut tokens = Vec::new();
    let mut errors = Vec::new();
    let bytes = source.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;

    while i < len {
        let b = bytes[i];
        // Whitespace
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        // Line comment
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'/' {
            i += 2;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        // Block comment
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            let start = i;
            i += 2;
            let mut depth = 1usize;
            while i + 1 < len && depth > 0 {
                if bytes[i] == b'/' && bytes[i + 1] == b'*' {
                    depth += 1;
                    i += 2;
                } else if bytes[i] == b'*' && bytes[i + 1] == b'/' {
                    depth -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            if depth > 0 {
                errors.push(map.diag(
                    Span::new(start, len),
                    "unterminated block comment",
                    Some("add `*/` to close the comment".into()),
                ));
                break;
            }
            continue;
        }

        // String literal
        if b == b'"' {
            let start = i;
            i += 1;
            let mut out = String::new();
            let mut closed = false;
            while i < len {
                let ch = source[i..].chars().next().unwrap();
                i += ch.len_utf8();
                if ch == '"' {
                    closed = true;
                    break;
                }
                if ch == '\\' {
                    if i >= len {
                        break;
                    }
                    let esc = source[i..].chars().next().unwrap();
                    i += esc.len_utf8();
                    match esc {
                        '"' => out.push('"'),
                        '\\' => out.push('\\'),
                        'n' => out.push('\n'),
                        'r' => out.push('\r'),
                        't' => out.push('\t'),
                        other => {
                            errors.push(map.diag(
                                Span::new(i - other.len_utf8() - 1, i),
                                format!("unknown string escape `\\{other}`"),
                                Some("supported escapes are `\\\"`, `\\\\`, `\\n`, `\\t`".into()),
                            ));
                        }
                    }
                } else if ch == '\n' {
                    errors.push(map.diag(
                        Span::new(start, i),
                        "unterminated string literal",
                        Some("close the string with `\"` on the same line".into()),
                    ));
                    closed = true;
                    break;
                } else {
                    out.push(ch);
                }
            }
            if !closed {
                errors.push(map.diag(
                    Span::new(start, len),
                    "unterminated string literal",
                    Some("add a closing `\"`".into()),
                ));
            }
            tokens.push(Token {
                kind: TokenKind::Str(out),
                span: Span::new(start, i),
            });
            continue;
        }

        // Numbers (int or float; keep `0..10` as Int, DotDot, Int!)
        if b.is_ascii_digit() {
            let start = i;
            while i < len && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
                i += 1;
            }
            let mut is_float = false;
            if i + 1 < len && bytes[i] == b'.' && bytes[i + 1].is_ascii_digit() {
                is_float = true;
                i += 1;
                while i < len && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
                    i += 1;
                }
            }
            if i < len && (bytes[i] == b'e' || bytes[i] == b'E') {
                is_float = true;
                i += 1;
                if i < len && (bytes[i] == b'+' || bytes[i] == b'-') {
                    i += 1;
                }
                let exp_start = i;
                while i < len && bytes[i].is_ascii_digit() {
                    i += 1;
                }
                if i == exp_start {
                    errors.push(map.diag(
                        Span::new(start, i),
                        "expected digits in exponent",
                        Some("example: `1e-3` or `2.5e4`".into()),
                    ));
                }
            }
            let raw = source[start..i].replace('_', "");
            let kind = if is_float {
                match raw.parse::<f64>() {
                    Ok(v) if v.is_finite() => TokenKind::Float(v),
                    _ => {
                        errors.push(map.diag(
                            Span::new(start, i),
                            format!("invalid float literal `{raw}`"),
                            None,
                        ));
                        TokenKind::Float(0.0)
                    }
                }
            } else {
                match raw.parse::<i64>() {
                    Ok(v) => TokenKind::Int(v),
                    Err(_) => {
                        errors.push(map.diag(
                            Span::new(start, i),
                            format!("integer literal `{raw}` out of range"),
                            None,
                        ));
                        TokenKind::Int(0)
                    }
                }
            };
            tokens.push(Token {
                kind,
                span: Span::new(start, i),
            });
            continue;
        }

        // Identifiers & Keywords
        if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let text = &source[start..i];
            let kind = match text {
                "plugin" => TokenKind::Plugin,
                "param" => TokenKind::Param,
                "telemetry" => TokenKind::Telemetry,
                "state" => TokenKind::State,
                "voice" => TokenKind::Voice,
                "fn" => TokenKind::Fn,
                "tool" => TokenKind::Tool,
                "view" => TokenKind::View,
                "let" => TokenKind::Let,
                "if" => TokenKind::If,
                "else" => TokenKind::Else,
                "for" => TokenKind::For,
                "in" => TokenKind::In,
                "return" => TokenKind::Return,
                "emit" => TokenKind::Emit,
                "true" => TokenKind::True,
                "false" => TokenKind::False,
                _ => TokenKind::Ident(text.to_string()),
            };
            tokens.push(Token {
                kind,
                span: Span::new(start, i),
            });
            continue;
        }

        // Two-character & single-character operators/punctuation
        let start = i;
        let next = bytes.get(i + 1).copied();
        let (kind, adv) = match (b, next) {
            (b'.', Some(b'.')) => (TokenKind::DotDot, 2),
            (b'-', Some(b'>')) => (TokenKind::Arrow, 2),
            (b'+', Some(b'=')) => (TokenKind::PlusEq, 2),
            (b'-', Some(b'=')) => (TokenKind::MinusEq, 2),
            (b'*', Some(b'=')) => (TokenKind::StarEq, 2),
            (b'/', Some(b'=')) => (TokenKind::SlashEq, 2),
            (b'=', Some(b'=')) => (TokenKind::EqEq, 2),
            (b'!', Some(b'=')) => (TokenKind::BangEq, 2),
            (b'<', Some(b'=')) => (TokenKind::LtEq, 2),
            (b'>', Some(b'=')) => (TokenKind::GtEq, 2),
            (b'&', Some(b'&')) => (TokenKind::AndAnd, 2),
            (b'|', Some(b'|')) => (TokenKind::OrOr, 2),
            (b'{', _) => (TokenKind::LBrace, 1),
            (b'}', _) => (TokenKind::RBrace, 1),
            (b'(', _) => (TokenKind::LParen, 1),
            (b')', _) => (TokenKind::RParen, 1),
            (b'[', _) => (TokenKind::LBracket, 1),
            (b']', _) => (TokenKind::RBracket, 1),
            (b',', _) => (TokenKind::Comma, 1),
            (b';', _) => (TokenKind::Semi, 1),
            (b':', _) => (TokenKind::Colon, 1),
            (b'.', _) => (TokenKind::Dot, 1),
            (b'=', _) => (TokenKind::Eq, 1),
            (b'<', _) => (TokenKind::Lt, 1),
            (b'>', _) => (TokenKind::Gt, 1),
            (b'+', _) => (TokenKind::Plus, 1),
            (b'-', _) => (TokenKind::Minus, 1),
            (b'*', _) => (TokenKind::Star, 1),
            (b'/', _) => (TokenKind::Slash, 1),
            (b'%', _) => (TokenKind::Percent, 1),
            (b'!', _) => (TokenKind::Bang, 1),
            _ => {
                let ch = source[i..].chars().next().unwrap();
                i += ch.len_utf8();
                errors.push(map.diag(
                    Span::new(start, i),
                    format!("unexpected character `{ch}`"),
                    None,
                ));
                continue;
            }
        };
        i += adv;
        tokens.push(Token {
            kind,
            span: Span::new(start, i),
        });
    }

    tokens.push(Token {
        kind: TokenKind::Eof,
        span: Span::new(len, len),
    });

    if errors.is_empty() {
        Ok(tokens)
    } else {
        Err(errors)
    }
}
