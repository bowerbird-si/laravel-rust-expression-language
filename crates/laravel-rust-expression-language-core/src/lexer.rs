// Based on Lexer and TokenStream from symfony/expression-language v8.2.1 (MIT).
use std::fmt;

use crate::{Error, LimitKind, Limits};

/// Symfony `Token` type.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum TokenKind {
    /// Identifier.
    Name,
    /// Numeric literal.
    Number,
    /// String literal.
    String,
    /// Symbolic or word operator.
    Operator,
    /// Bracket or other punctuation.
    Punctuation,
    /// End of expression.
    Eof,
}

impl fmt::Display for TokenKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Name => "name",
            Self::Number => "number",
            Self::String => "string",
            Self::Operator => "operator",
            Self::Punctuation => "punctuation",
            Self::Eof => "end of expression",
        })
    }
}

/// Value carried by a Symfony `Token`.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum TokenValue {
    /// End marker.
    Null,
    /// PHP integer literal.
    Int(i64),
    /// PHP floating-point literal.
    Float(f64),
    /// Decoded string literal or token text.
    String(String),
}

impl fmt::Display for TokenValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Null => Ok(()),
            Self::Int(value) => value.fmt(f),
            Self::Float(value) => f.write_str(&crate::value::float_text(*value, false)),
            Self::String(value) => f.write_str(value),
        }
    }
}

/// A Symfony `Token` with its source position.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Token {
    /// Token type.
    pub kind: TokenKind,
    /// Token payload.
    pub value: TokenValue,
    /// One-based byte position.
    pub cursor: usize,
}

impl Token {
    pub(crate) fn text(&self) -> &str {
        match &self.value {
            TokenValue::String(value) => value,
            _ => "",
        }
    }
}

/// Symfony `TokenStream`, including the end marker and normalized source.
#[derive(Clone, Debug)]
pub struct TokenStream {
    pub(crate) tokens: Vec<Token>,
    pub(crate) expression: String,
}

impl TokenStream {
    /// Returns tokens, including the end marker.
    pub fn tokens(&self) -> &[Token] {
        &self.tokens
    }

    /// Returns the expression used for PHP-style syntax diagnostics.
    pub fn expression(&self) -> &str {
        &self.expression
    }
}

/// Symfony `Lexer` with configurable source and token budgets.
#[derive(Clone, Debug, Default)]
pub struct Lexer {
    limits: Limits,
}

impl Lexer {
    /// Constructs a lexer with the given budgets.
    pub fn new(limits: Limits) -> Self {
        Self { limits }
    }

    /// Implements Symfony `Lexer::tokenize()`.
    pub fn tokenize(&self, source: &str) -> Result<TokenStream, Error> {
        if source.len() > self.limits.max_expression_len {
            return Err(Error::limit(
                LimitKind::ExpressionLength,
                self.limits.max_expression_len,
            ));
        }

        let expression = source.replace(['\r', '\n', '\t', '\x0b', '\x0c'], " ");
        let bytes = expression.as_bytes();
        let mut brackets = Vec::new();
        let mut tokens = Vec::new();
        let mut cursor = 0;
        while cursor < bytes.len() {
            let at = cursor;
            let rest = &bytes[at..];
            let first = bytes[at];
            if first == b' ' {
                cursor += 1;
                continue;
            }
            if rest.starts_with(b"/*") {
                cursor += expression[at + 2..]
                    .find("*/")
                    .ok_or_else(|| Error::syntax("Unclosed comment", at, &expression))?
                    + 4;
                continue;
            }
            if tokens.len() == self.limits.max_tokens {
                return Err(Error::limit(LimitKind::Tokens, self.limits.max_tokens));
            }
            let mut cursor_end = at + 1;
            let mut kind = TokenKind::Punctuation;
            let mut value = None;
            if let Some(len) = number_len(rest) {
                cursor_end = at + len;
                kind = TokenKind::Number;
                let digits = expression[at..cursor_end].replace('_', "");
                value = Some(match digits.parse::<i64>() {
                    Ok(value) => TokenValue::Int(value),
                    Err(_) => TokenValue::Float(
                        digits
                            .parse()
                            .map_err(|_| Error::syntax("Invalid number", at, &expression))?,
                    ),
                });
            } else if b"([{".contains(&first) {
                brackets.push((first, at));
            } else if let Some(close) = b")]}".iter().position(|&b| b == first) {
                let Some((open, opening_cursor)) = brackets.pop() else {
                    return Err(Error::syntax(
                        &format!("Unexpected \"{}\"", char::from(first)),
                        at,
                        &expression,
                    ));
                };
                if open != b"([{"[close] {
                    return Err(unclosed(open, opening_cursor, &expression));
                }
            } else if let Some((text, end)) = decode_string(source.as_bytes(), at) {
                cursor_end = end;
                kind = TokenKind::String;
                value = Some(TokenValue::String(text));
            } else if let Some(len) = operator_len(bytes, at) {
                cursor_end = at + len;
                kind = TokenKind::Operator;
            } else if rest.starts_with(b"?.") || rest.starts_with(b"??") {
                cursor_end = at + 2;
            } else if b".,?:".contains(&first) {
                // Single-character punctuation.
            } else if is_name_start(first) {
                cursor_end = at
                    + rest
                        .iter()
                        .take_while(|&&b| is_name_start(b) || b.is_ascii_digit())
                        .count();
                kind = TokenKind::Name;
            } else {
                return Err(Error::syntax(
                    &format!("Unexpected character \"{}\"", char::from(first)),
                    at,
                    &expression,
                ));
            }
            let value = value.unwrap_or_else(|| TokenValue::String(expression[at..cursor_end].into()));
            tokens.push(Token {
                kind,
                value,
                cursor: at + 1,
            });
            cursor = cursor_end;
        }
        if let Some((open, at)) = brackets.pop() {
            return Err(unclosed(open, at, &expression));
        }
        tokens.push(Token {
            kind: TokenKind::Eof,
            value: TokenValue::Null,
            cursor: cursor + 1,
        });
        Ok(TokenStream { tokens, expression })
    }
}

fn unclosed(open: u8, cursor: usize, expression: &str) -> Error {
    Error::syntax(&format!("Unclosed \"{}\"", char::from(open)), cursor, expression)
}

pub(crate) fn is_name_start(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || byte == b'_' || byte >= 0x7f
}

fn operator_len(bytes: &[u8], at: usize) -> Option<usize> {
    const SYMBOLS: &[&str] = &[
        "===", "!==", "||", "&&", "==", "!=", ">=", "<=", "..", "**", "<<", ">>", "!", "|", "^", "&", "<",
        ">", "+", "-", "~", "*", "/", "%",
    ];
    const WORDS: &[&str] = &[
        "starts with",
        "ends with",
        "contains",
        "matches",
        "not in",
        "not",
        "xor",
        "and",
        "or",
        "in",
    ];
    let rest = &bytes[at..];
    let boundary = |byte: &u8| matches!(byte, b' ' | b'(');
    if at == 0 || boundary(&bytes[at - 1]) {
        for word in WORDS {
            if rest.starts_with(word.as_bytes()) && rest.get(word.len()).is_some_and(boundary) {
                return Some(word.len());
            }
        }
    }
    SYMBOLS
        .iter()
        .find(|symbol| rest.starts_with(symbol.as_bytes()))
        .map(|op| op.len())
}

fn digits_end(bytes: &[u8], start: usize) -> usize {
    let mut at = start;
    while bytes.get(at).is_some_and(u8::is_ascii_digit) {
        at += 1;
        if bytes.get(at) == Some(&b'_') && bytes.get(at + 1).is_some_and(u8::is_ascii_digit) {
            at += 1;
        }
    }
    at
}

fn number_len(bytes: &[u8]) -> Option<usize> {
    let mut end = digits_end(bytes, 0);
    if bytes.get(end) == Some(&b'.') && bytes.get(end + 1) != Some(&b'.') {
        end = digits_end(bytes, end + 1);
    }
    if end == 0 || (end == 1 && bytes[0] == b'.') {
        return None;
    }
    if matches!(bytes.get(end), Some(b'e' | b'E')) {
        let start = end + 1 + usize::from(matches!(bytes.get(end + 1), Some(b'+' | b'-')));
        let exp_end = digits_end(bytes, start);
        if exp_end > start {
            end = exp_end;
        }
    }
    Some(end)
}

fn decode_string(bytes: &[u8], start: usize) -> Option<(String, usize)> {
    let quote = bytes[start];
    if !matches!(quote, b'\'' | b'"') {
        return None;
    }
    let mut decoded = Vec::new();
    let mut at = start + 1;
    while let Some(&byte) = bytes.get(at) {
        at += 1;
        if byte == quote {
            return Some((String::from_utf8_lossy(&decoded).into_owned(), at));
        }
        if byte != b'\\' {
            decoded.push(byte);
            continue;
        }
        let escape = *bytes.get(at)?;
        at += 1;
        decoded.push(match escape {
            b'a' => 7,
            b'b' => 8,
            b'f' => 12,
            b'n' => 10,
            b'r' => 13,
            b't' => 9,
            b'v' => 11,
            b'x' if bytes.get(at).is_some_and(u8::is_ascii_hexdigit) => {
                escape_number(bytes, &mut at, 16, 2, 0)
            }
            b'0'..=b'7' => escape_number(bytes, &mut at, 8, 2, escape - b'0'),
            _ => escape,
        });
    }
    None
}

fn escape_number(bytes: &[u8], at: &mut usize, base: u8, extra: usize, mut value: u8) -> u8 {
    for _ in 0..extra {
        let Some(digit) = bytes
            .get(*at)
            .and_then(|&b| char::from(b).to_digit(u32::from(base)))
        else {
            break;
        };
        value = value.wrapping_mul(base).wrapping_add(digit as u8);
        *at += 1;
    }
    value
}
