//! Rust port of symfony/expression-language: parse, lint and evaluate expressions with bounded execution.
//!
//! Upstream: <https://github.com/symfony/expression-language>
//!
//! ```
//! assert_eq!(laravel_rust_expression_language::version(), env!("CARGO_PKG_VERSION"));
//! ```
#![forbid(unsafe_code)]
#![deny(missing_docs)]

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
