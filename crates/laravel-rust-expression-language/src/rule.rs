use std::sync::Arc;

use laravel::{
    context::Context,
    validation::{Field, Rule, RuleError, ValidationRule},
};

use crate::{ExpressionLanguage, Names, ParseFlags};

/// Validates a string using Symfony's `ExpressionLanguage::lint()`.
///
/// The rule uses the application's [`ExpressionLanguage`] when registered. If resolving
/// that service fails, validation rejects the expression. Without a registration it uses
/// the default language. Pair it with `required` for a mandatory field.
///
/// ```
/// use laravel::validation::{Rule, Rules};
/// use laravel_rust_expression_language::ExpressionRule;
///
/// let _rules = Rules::new().field(
///     "condition",
///     [Rule::required(), ExpressionRule::new().names(["total"]).into()],
/// );
/// ```
#[derive(Clone, Default)]
#[non_exhaustive]
pub struct ExpressionRule {
    names: Names,
    flags: ParseFlags,
    language: Option<Arc<ExpressionLanguage>>,
}

impl ExpressionRule {
    /// Creates a strict lint rule with no allowed variables, for example `ExpressionRule::new()`.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the variable names passed to Symfony's `lint()`, for example `.names(["total", "tax"])`.
    #[must_use]
    pub fn names(mut self, names: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.names = names.into_iter().collect();
        self
    }

    /// Sets Symfony's parser flags, for example `.flags(ParseFlags::IGNORE_UNKNOWN_VARIABLES)`.
    #[must_use]
    pub fn flags(mut self, flags: ParseFlags) -> Self {
        self.flags = flags;
        self
    }

    /// Uses an explicit instance of Symfony's expression language, for example
    /// `.with_language(ExpressionLanguage::new())`. Clones of the rule share the instance.
    #[must_use]
    pub fn with_language(mut self, language: ExpressionLanguage) -> Self {
        self.language = Some(Arc::new(language));
        self
    }

    async fn accepts(&self, expression: &str) -> bool {
        if let Some(language) = &self.language {
            return language.lint(expression, &self.names, self.flags).is_ok();
        }
        if Context::current().is_some() {
            match laravel::resolve::<ExpressionLanguage>().await {
                Ok(language) => return language.lint(expression, &self.names, self.flags).is_ok(),
                Err(error) => {
                    let missing_prefix = format!(
                        "there's no `{}` service",
                        std::any::type_name::<ExpressionLanguage>()
                    );
                    let rendered = format!("{error:#}");
                    let Some(rest) = rendered.strip_prefix(&missing_prefix) else {
                        return false;
                    };
                    if !rest.starts_with(':') && !rest.starts_with(", which ") {
                        return false;
                    }
                }
            }
        }
        ExpressionLanguage::new()
            .lint(expression, &self.names, self.flags)
            .is_ok()
    }
}

impl ValidationRule for ExpressionRule {
    async fn validate(&self, field: &Field<'_>) -> Result<(), RuleError> {
        if let Some(expression) = field.value.and_then(|value| value.as_str())
            && self.accepts(expression).await
        {
            return Ok(());
        }
        Err(field.reject("The :attribute must be a valid expression."))
    }
}

impl From<ExpressionRule> for Rule {
    fn from(rule: ExpressionRule) -> Self {
        Self::custom(rule)
    }
}
