// Error formatting follows symfony/expression-language v8.2.1 (MIT).
use thiserror::Error;

/// Resource budget that stopped an operation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum LimitKind {
    /// Budget for expression bytes.
    ExpressionLength,
    /// Budget for tokens before the end marker.
    Tokens,
    /// Budget for parser and AST depth.
    NestingDepth,
    /// Budget for evaluation steps.
    EvalSteps,
    /// Budget for entries in a range.
    RangeLength,
    /// Budget for bytes in a value string.
    StringLength,
    /// Budget for entries in a collection.
    CollectionLength,
    /// Budget for regex pattern bytes.
    RegexPatternLength,
    /// Budget for bytes in the compiled regex.
    RegexSize,
    /// Budget for bytes in the regex DFA cache.
    RegexDfaSize,
    /// Budget for regex subject bytes.
    RegexSubjectLength,
    /// Budget for parsed expressions in the local cache.
    CacheEntries,
}

/// Expression language error, corresponding to Symfony's exceptions.
#[derive(Clone, Debug, Eq, Error, PartialEq)]
#[non_exhaustive]
pub enum Error {
    /// Symfony's `SyntaxError`.
    #[error("{message}")]
    Syntax {
        /// Full diagnostic, including position and suggestions.
        message: String,
        /// Byte position, with Symfony's cursor convention.
        cursor: Option<usize>,
        /// Expression shown in the diagnostic.
        expression: String,
    },
    /// PHP or Symfony `RuntimeException`.
    #[error("{message}")]
    Runtime {
        /// Diagnostic message.
        message: String,
    },
    /// PHP or Symfony `DivisionByZeroError`.
    #[error("{message}")]
    DivisionByZero {
        /// Diagnostic message.
        message: String,
    },
    /// PHP or Symfony `LogicException`.
    #[error("{message}")]
    Logic {
        /// Diagnostic message.
        message: String,
    },
    /// PHP or Symfony `TypeError`.
    #[error("{message}")]
    Type {
        /// Diagnostic message.
        message: String,
    },
    /// PHP or Symfony `InvalidArgumentException`.
    #[error("{message}")]
    InvalidArgument {
        /// Diagnostic message.
        message: String,
    },
    /// A configured resource budget was exceeded.
    #[error("{message}")]
    LimitExceeded {
        /// Budget that was exceeded.
        limit: LimitKind,
        /// Diagnostic message.
        message: String,
    },
}

impl Error {
    pub(crate) fn syntax(message: &str, cursor: usize, expression: &str) -> Self {
        let message = format!("{} around position {cursor}", message.trim_end_matches('.'));
        let message = match expression {
            "" | "0" => format!("{message}."),
            _ => format!("{message} for expression `{expression}`."),
        };
        Self::Syntax {
            message,
            cursor: Some(cursor),
            expression: expression.into(),
        }
    }

    pub(crate) fn limit(limit: LimitKind, max: usize) -> Self {
        Self::LimitExceeded {
            limit,
            message: format!("{limit:?} limit of {max} exceeded."),
        }
    }

    pub(crate) fn runtime(message: impl Into<String>) -> Self {
        Self::Runtime {
            message: message.into(),
        }
    }

    pub(crate) fn type_error(message: impl Into<String>) -> Self {
        Self::Type {
            message: message.into(),
        }
    }
}
