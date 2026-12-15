//! Rust port of symfony/expression-language: parse, lint and evaluate expressions with bounded execution.
//!
//! Upstream: <https://github.com/symfony/expression-language>
//!
//! ```
//! assert_eq!(laravel_rust_expression_language::version(), env!("CARGO_PKG_VERSION"));
//! ```
#![forbid(unsafe_code)]
#![deny(missing_docs, clippy::unwrap_used, clippy::expect_used)]

mod config;
mod provider;
mod rule;

pub use config::ExpressionLanguageConfig;
pub use laravel_rust_expression_language_core::*;
pub use provider::ExpressionLanguageServiceProvider;
pub use rule::ExpressionRule;

/// The version of this crate.
///
/// ```
/// assert!(!laravel_rust_expression_language::version().is_empty());
/// ```
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[cfg(test)]
mod tests {
    #[test]
    fn version_is_set() {
        assert_eq!(super::version(), env!("CARGO_PKG_VERSION"));
    }
}
