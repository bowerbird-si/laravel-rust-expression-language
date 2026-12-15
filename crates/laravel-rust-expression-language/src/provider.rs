use std::sync::Arc;

use laravel::{
    config::{Config, Env},
    container::{Container, Registrar},
    foundation::ServiceProvider,
};

use crate::{
    ExpressionCache, ExpressionFunction, ExpressionFunctionProvider, ExpressionLanguage,
    ExpressionLanguageConfig, Limits,
};

/// Binds one shared Symfony-style [`ExpressionLanguage`] per Laravel application.
///
/// ```
/// use laravel::Application;
/// use laravel_rust_expression_language::ExpressionLanguageServiceProvider;
///
/// let _builder = Application::configure().with_providers(|providers| {
///     providers.add(ExpressionLanguageServiceProvider::new());
/// });
/// ```
#[derive(Clone, Default)]
#[non_exhaustive]
pub struct ExpressionLanguageServiceProvider {
    functions: Vec<ExpressionFunction>,
    cache: Option<Arc<dyn ExpressionCache>>,
    limits: Option<Limits>,
}

impl ExpressionLanguageServiceProvider {
    /// Creates a provider with the built-in functions and environment-configured budgets,
    /// for example `providers.add(ExpressionLanguageServiceProvider::new())`.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a function to the shared language, like Symfony's `ExpressionLanguage::addFunction()`.
    ///
    /// ```
    /// use laravel_rust_expression_language::{ExpressionFunction, ExpressionLanguageServiceProvider, Value};
    ///
    /// let _provider = ExpressionLanguageServiceProvider::new()
    ///     .function(ExpressionFunction::new("answer", |_, _| Ok(Value::Int(42))));
    /// ```
    #[must_use]
    pub fn function(mut self, function: ExpressionFunction) -> Self {
        self.functions.push(function);
        self
    }

    /// Adds a provider's functions, like Symfony's `ExpressionLanguage::registerProvider()`.
    /// For example, `.provider(constants)` installs a configured [`crate::ConstantFunctionProvider`].
    /// Functions are collected when this method runs, in builder call order.
    #[must_use]
    pub fn provider(mut self, provider: impl ExpressionFunctionProvider + 'static) -> Self {
        self.functions.extend(provider.functions());
        self
    }

    /// Sets the external cache pool used by Symfony's `ExpressionLanguage` constructor,
    /// for example `.cache(Arc::new(LruExpressionCache::new(128)))`.
    #[must_use]
    pub fn cache(mut self, cache: Arc<dyn ExpressionCache>) -> Self {
        self.cache = Some(cache);
        self
    }

    /// Replaces the budgets from [`ExpressionLanguageConfig`], for example
    /// `.limits(Limits::default().with_max_eval_steps(500))`.
    #[must_use]
    pub fn limits(mut self, limits: Limits) -> Self {
        self.limits = Some(limits);
        self
    }
}

impl ServiceProvider for ExpressionLanguageServiceProvider {
    fn config(&self, config: &mut Config, env: &Env) {
        config.discover(env!("CARGO_CRATE_NAME"), env);
    }

    fn register(&self, app: &mut Registrar) {
        let provider = self.clone();
        app.singleton(move |app: Container| {
            let ExpressionLanguageServiceProvider {
                functions,
                cache,
                limits,
            } = provider.clone();
            async move {
                let limits =
                    limits.unwrap_or_else(|| app.config().section::<ExpressionLanguageConfig>().to_limits());
                let mut builder = ExpressionLanguage::builder().limits(limits);
                for function in functions {
                    builder = builder.function(function);
                }
                if let Some(cache) = cache {
                    builder = builder.cache(cache);
                }
                builder.build().map_err(Into::into)
            }
        });
    }

    async fn boot(&self, app: &Container) -> laravel::Result<()> {
        if self.limits.is_none() {
            app.config().section::<ExpressionLanguageConfig>().validate()?;
        }
        app.resolve::<ExpressionLanguage>().await?;
        Ok(())
    }
}
