//! Framework-free expression parsing and evaluation.
//!
//! ```
//! use laravel_rust_expression_language_core::{ExpressionLanguage, Value, Variables};
//! let language = ExpressionLanguage::new();
//! let result = language.evaluate("min(6, 2 * 2)", &Variables::new())?;
//! assert!(result.strict_eq(&Value::Int(4)));
//! # Ok::<(), laravel_rust_expression_language_core::Error>(())
//! ```

#![forbid(unsafe_code)]
#![deny(missing_docs, clippy::unwrap_used, clippy::expect_used)]

mod ast;
mod error;
mod eval;
mod language;
mod lexer;
mod limits;
mod operators;
mod parser;
mod regex_match;
mod value;

pub use ast::{Node, ParsedExpression};
pub use error::{Error, LimitKind};
pub use language::{
    ConstantFunctionProvider, ExpressionCache, ExpressionFunction, ExpressionFunctionProvider,
    ExpressionInput, ExpressionLanguage, ExpressionLanguageBuilder, LruExpressionCache,
};
pub use lexer::{Lexer, Token, TokenKind, TokenStream, TokenValue};
pub use limits::Limits;
pub use parser::{Names, ParseFlags, Parser};
pub use value::{EnumValue, MapKey, ObjectAccessor, SimpleObject, Value, Variables};
