use laravel::config::Section;

use crate::{Error, Limits};

/// Configures resource budgets for the Laravel binding of Symfony's `ExpressionLanguage`.
///
/// Each `EXPRESSION_LANGUAGE_*` environment variable defaults to the corresponding core budget.
///
/// ```
/// use laravel_rust_expression_language::ExpressionLanguageConfig;
///
/// let mut config = ExpressionLanguageConfig::default();
/// config.max_eval_steps = 500;
/// assert!(config.validate().is_ok());
/// assert_eq!(config.to_limits().max_eval_steps, 500);
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Section)]
#[non_exhaustive]
pub struct ExpressionLanguageConfig {
    /// Maximum expression bytes, for example 65,536 by default.
    #[env("EXPRESSION_LANGUAGE_MAX_EXPRESSION_LEN", default = Limits::default().max_expression_len)]
    pub max_expression_len: usize,
    /// Maximum tokens before the end marker, for example 4,096 by default.
    #[env("EXPRESSION_LANGUAGE_MAX_TOKENS", default = Limits::default().max_tokens)]
    pub max_tokens: usize,
    /// Maximum parser and AST depth, for example 256 by default.
    #[env("EXPRESSION_LANGUAGE_MAX_NESTING_DEPTH", default = Limits::default().max_nesting_depth)]
    pub max_nesting_depth: usize,
    /// Maximum evaluation steps, for example 10,000 by default.
    #[env("EXPRESSION_LANGUAGE_MAX_EVAL_STEPS", default = Limits::default().max_eval_steps)]
    pub max_eval_steps: usize,
    /// Maximum entries in a range, for example 10,000 by default.
    #[env("EXPRESSION_LANGUAGE_MAX_RANGE_LEN", default = Limits::default().max_range_len)]
    pub max_range_len: usize,
    /// Maximum bytes in a value string, for example 1,048,576 by default.
    #[env("EXPRESSION_LANGUAGE_MAX_STRING_LEN", default = Limits::default().max_string_len)]
    pub max_string_len: usize,
    /// Maximum entries in a collection, for example 10,000 by default.
    #[env("EXPRESSION_LANGUAGE_MAX_COLLECTION_LEN", default = Limits::default().max_collection_len)]
    pub max_collection_len: usize,
    /// Maximum regex pattern bytes, for example 4,096 by default.
    #[env("EXPRESSION_LANGUAGE_MAX_REGEX_PATTERN_LEN", default = Limits::default().max_regex_pattern_len)]
    pub max_regex_pattern_len: usize,
    /// Maximum bytes in a compiled regex, for example 262,144 by default.
    #[env("EXPRESSION_LANGUAGE_MAX_REGEX_SIZE_BYTES", default = Limits::default().max_regex_size_bytes)]
    pub max_regex_size_bytes: usize,
    /// Maximum bytes in the regex DFA cache, for example 524,288 by default.
    #[env("EXPRESSION_LANGUAGE_MAX_REGEX_DFA_SIZE_BYTES", default = Limits::default().max_regex_dfa_size_bytes)]
    pub max_regex_dfa_size_bytes: usize,
    /// Maximum regex subject bytes, for example 65,536 by default.
    #[env("EXPRESSION_LANGUAGE_MAX_REGEX_SUBJECT_BYTES", default = Limits::default().max_regex_subject_bytes)]
    pub max_regex_subject_bytes: usize,
    /// Maximum parsed expressions in the local cache. Set to zero to disable the local cache.
    #[env("EXPRESSION_LANGUAGE_MAX_CACHE_ENTRIES", default = Limits::default().max_cache_entries)]
    pub max_cache_entries: usize,
}

impl ExpressionLanguageConfig {
    /// Converts the Laravel section to core budgets, for example `config.to_limits()`.
    #[must_use]
    pub fn to_limits(&self) -> Limits {
        Limits::default()
            .with_max_expression_len(self.max_expression_len)
            .with_max_tokens(self.max_tokens)
            .with_max_nesting_depth(self.max_nesting_depth)
            .with_max_eval_steps(self.max_eval_steps)
            .with_max_range_len(self.max_range_len)
            .with_max_string_len(self.max_string_len)
            .with_max_collection_len(self.max_collection_len)
            .with_max_regex_pattern_len(self.max_regex_pattern_len)
            .with_max_regex_size_bytes(self.max_regex_size_bytes)
            .with_max_regex_dfa_size_bytes(self.max_regex_dfa_size_bytes)
            .with_max_regex_subject_bytes(self.max_regex_subject_bytes)
            .with_max_cache_entries(self.max_cache_entries)
    }

    /// Checks the configured budgets. For example, a zero nesting depth returns
    /// [`Error::InvalidArgument`], corresponding to PHP's `InvalidArgumentException`.
    ///
    /// # Errors
    ///
    /// Returns an error when the nesting depth is zero.
    pub fn validate(&self) -> Result<(), Error> {
        self.to_limits().validate()
    }
}
