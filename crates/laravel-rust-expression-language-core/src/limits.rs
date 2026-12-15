use crate::Error;

/// Resource budgets for lexing, parsing, evaluation and caching.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Limits {
    /// Maximum expression bytes.
    pub max_expression_len: usize,
    /// Maximum tokens before the end marker.
    pub max_tokens: usize,
    /// Maximum parser and AST depth.
    pub max_nesting_depth: usize,
    /// Maximum evaluation steps.
    pub max_eval_steps: usize,
    /// Maximum entries in a range.
    pub max_range_len: usize,
    /// Maximum bytes in a value string.
    pub max_string_len: usize,
    /// Maximum entries in a collection.
    pub max_collection_len: usize,
    /// Maximum regex pattern bytes.
    pub max_regex_pattern_len: usize,
    /// Maximum bytes in the compiled regex.
    pub max_regex_size_bytes: usize,
    /// Maximum bytes in the regex DFA cache.
    pub max_regex_dfa_size_bytes: usize,
    /// Maximum regex subject bytes.
    pub max_regex_subject_bytes: usize,
    /// Maximum parsed expressions in the local cache.
    pub max_cache_entries: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_expression_len: 65_536,
            max_tokens: 4_096,
            max_nesting_depth: 256,
            max_eval_steps: 10_000,
            max_range_len: 10_000,
            max_string_len: 1_048_576,
            max_collection_len: 10_000,
            max_regex_pattern_len: 4_096,
            max_regex_size_bytes: 262_144,
            max_regex_dfa_size_bytes: 524_288,
            max_regex_subject_bytes: 65_536,
            max_cache_entries: 1_024,
        }
    }
}

impl Limits {
    /// Sets the maximum expression bytes.
    #[must_use]
    pub fn with_max_expression_len(mut self, max: usize) -> Self {
        self.max_expression_len = max;
        self
    }

    /// Sets the maximum tokens before the end marker.
    #[must_use]
    pub fn with_max_tokens(mut self, max: usize) -> Self {
        self.max_tokens = max;
        self
    }

    /// Sets the maximum parser and AST depth.
    #[must_use]
    pub fn with_max_nesting_depth(mut self, max: usize) -> Self {
        self.max_nesting_depth = max;
        self
    }

    /// Sets the maximum evaluation steps.
    #[must_use]
    pub fn with_max_eval_steps(mut self, max: usize) -> Self {
        self.max_eval_steps = max;
        self
    }

    /// Sets the maximum entries in a range.
    #[must_use]
    pub fn with_max_range_len(mut self, max: usize) -> Self {
        self.max_range_len = max;
        self
    }

    /// Sets the maximum bytes in a value string.
    #[must_use]
    pub fn with_max_string_len(mut self, max: usize) -> Self {
        self.max_string_len = max;
        self
    }

    /// Sets the maximum entries in a collection.
    #[must_use]
    pub fn with_max_collection_len(mut self, max: usize) -> Self {
        self.max_collection_len = max;
        self
    }

    /// Sets the maximum regex pattern bytes.
    #[must_use]
    pub fn with_max_regex_pattern_len(mut self, max: usize) -> Self {
        self.max_regex_pattern_len = max;
        self
    }

    /// Sets the maximum bytes in the compiled regex.
    #[must_use]
    pub fn with_max_regex_size_bytes(mut self, max: usize) -> Self {
        self.max_regex_size_bytes = max;
        self
    }

    /// Sets the maximum bytes in the regex DFA cache.
    #[must_use]
    pub fn with_max_regex_dfa_size_bytes(mut self, max: usize) -> Self {
        self.max_regex_dfa_size_bytes = max;
        self
    }

    /// Sets the maximum regex subject bytes.
    #[must_use]
    pub fn with_max_regex_subject_bytes(mut self, max: usize) -> Self {
        self.max_regex_subject_bytes = max;
        self
    }

    /// Sets the maximum parsed expressions in the local cache.
    #[must_use]
    pub fn with_max_cache_entries(mut self, max: usize) -> Self {
        self.max_cache_entries = max;
        self
    }

    /// Checks the parser depth budget. Other zero budgets prohibit the corresponding work.
    pub fn validate(&self) -> Result<(), Error> {
        if self.max_nesting_depth == 0 {
            return Err(Error::InvalidArgument {
                message: "max_nesting_depth must be positive.".into(),
            });
        }
        Ok(())
    }
}
