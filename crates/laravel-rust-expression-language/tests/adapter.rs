//! Integration tests for the Laravel expression-language adapter.

use std::{collections::BTreeMap, sync::Arc};

use laravel::{
    Application,
    config::Env,
    validation::{Rule, Rules, ValidationError},
};
use laravel_rust_expression_language::*;
use serde_json::{Map, json};

#[tokio::test]
async fn provider_boots_a_shared_language_with_custom_functions_and_cache() -> Result<(), Error> {
    let cache = Arc::new(LruExpressionCache::new(4));
    let constants =
        ConstantFunctionProvider::new(["BASE"], BTreeMap::from([("BASE".into(), Value::Int(40))]))?;
    let app = Application::configure()
        .replace_env(Env::default())
        .with_providers(|providers| {
            providers.add(
                ExpressionLanguageServiceProvider::new()
                    .function(ExpressionFunction::new("offset", |_, _| Ok(Value::Int(2))))
                    .provider(constants)
                    .cache(cache.clone()),
            );
        })
        .create();

    app.boot().await.unwrap();
    let language = Arc::<ExpressionLanguage>::from(app.resolve::<ExpressionLanguage>().await);
    let resolved_again = app.resolve::<ExpressionLanguage>().await.into();
    assert!(Arc::ptr_eq(&language, &resolved_again));

    let result = language.evaluate("constant('BASE') + offset()", &Variables::new())?;
    assert!(result.strict_eq(&Value::Int(42)));
    assert_eq!(cache.len(), 1);
    Ok(())
}

#[tokio::test]
async fn environment_budget_is_discovered_and_applied() -> laravel::Result<()> {
    let app = Application::configure()
        .replace_env(Env::default())
        .with_env("EXPRESSION_LANGUAGE_MAX_RANGE_LEN", "2")
        .with_providers(|providers| {
            providers.add(ExpressionLanguageServiceProvider::new());
        })
        .create();

    app.boot().await?;
    app.scope(async || {
        let config = laravel::config::config();
        let config = config.section::<ExpressionLanguageConfig>();
        let mut expected = ExpressionLanguageConfig::default();
        expected.max_range_len = 2;
        assert_eq!(config, &expected);

        let language = laravel::resolve::<ExpressionLanguage>().await?;
        assert!(language.evaluate("1..2", &Variables::new()).is_ok());
        assert!(matches!(
            language.evaluate("1..3", &Variables::new()),
            Err(Error::LimitExceeded {
                limit: LimitKind::RangeLength,
                ..
            })
        ));
        Ok(())
    })
    .await
}

#[tokio::test]
async fn invalid_config_fails_at_boot() {
    let app = Application::configure()
        .replace_env(Env::default())
        .with_env("EXPRESSION_LANGUAGE_MAX_NESTING_DEPTH", "0")
        .with_providers(|providers| {
            providers.add(ExpressionLanguageServiceProvider::new());
        })
        .create();

    let error = app.boot().await.unwrap_err();
    assert_eq!(error.status().as_u16(), 500);
    assert!(format!("{error:#}").contains("max_nesting_depth must be positive."));
}

#[tokio::test]
async fn explicit_limits_replace_environment_budgets() -> laravel::Result<()> {
    let app = Application::configure()
        .replace_env(Env::default())
        .with_env("EXPRESSION_LANGUAGE_MAX_NESTING_DEPTH", "0")
        .with_env("EXPRESSION_LANGUAGE_MAX_RANGE_LEN", "100")
        .with_providers(|providers| {
            providers.add(
                ExpressionLanguageServiceProvider::new().limits(Limits::default().with_max_range_len(3)),
            );
        })
        .create();

    app.boot().await?;
    let language = app.resolve::<ExpressionLanguage>().await;
    assert!(language.evaluate("1..3", &Variables::new()).is_ok());
    assert!(matches!(
        language.evaluate("1..4", &Variables::new()),
        Err(Error::LimitExceeded {
            limit: LimitKind::RangeLength,
            ..
        })
    ));
    Ok(())
}

fn rules(rule: ExpressionRule) -> Rules {
    Rules::new().field("condition", [Rule::from(rule)])
}

fn input(value: serde_json::Value) -> Map<String, serde_json::Value> {
    Map::from_iter([("condition".into(), value)])
}

fn assert_invalid(result: Result<(), ValidationError>) {
    let Err(ValidationError::Invalid(errors)) = result else {
        panic!("expected an invalid expression, got {result:?}");
    };
    assert_eq!(
        errors.errors()["condition"],
        ["The condition must be a valid expression."]
    );
}

#[tokio::test]
async fn rule_validates_syntax_and_resolves_only_known_names_by_default() {
    let rules = rules(ExpressionRule::new().names(["total"]));
    assert!(rules.validate(&input(json!("min(total, 10) > 0"))).await.is_ok());

    for invalid in [
        json!("total +"),
        json!("private_variable"),
        json!("private_function()"),
        json!(42),
    ] {
        assert_invalid(rules.validate(&input(invalid)).await);
    }
}

#[tokio::test]
async fn rule_honors_each_parse_flag_and_still_checks_syntax() {
    let variables = rules(ExpressionRule::new().flags(ParseFlags::IGNORE_UNKNOWN_VARIABLES));
    assert!(variables.validate(&input(json!("total > 0"))).await.is_ok());
    assert_invalid(variables.validate(&input(json!("missing()"))).await);

    let functions = rules(ExpressionRule::new().flags(ParseFlags::IGNORE_UNKNOWN_FUNCTIONS));
    assert!(functions.validate(&input(json!("missing()"))).await.is_ok());
    assert_invalid(functions.validate(&input(json!("total > 0"))).await);

    let both = rules(
        ExpressionRule::new()
            .flags(ParseFlags::IGNORE_UNKNOWN_FUNCTIONS | ParseFlags::IGNORE_UNKNOWN_VARIABLES),
    );
    assert!(both.validate(&input(json!("missing(total)"))).await.is_ok());
    assert_invalid(both.validate(&input(json!("missing(total"))).await);
}

#[tokio::test]
async fn rule_uses_the_application_language_unless_given_an_explicit_instance() -> laravel::Result<()> {
    let app = Application::configure()
        .replace_env(Env::default())
        .with_providers(|providers| {
            providers.add(
                ExpressionLanguageServiceProvider::new()
                    .function(ExpressionFunction::new("app_function", |_, _| {
                        panic!("lint must not evaluate a function")
                    })),
            );
        })
        .create();

    app.boot().await?;
    app.scope(async || {
        let app_input = input(json!("app_function()"));
        assert!(rules(ExpressionRule::new()).validate(&app_input).await.is_ok());

        let mut language = ExpressionLanguage::new();
        language
            .register("local_function", |_, _| Ok(Value::Bool(true)))
            .unwrap();
        let explicit = rules(ExpressionRule::new().with_language(language));
        assert!(explicit.validate(&input(json!("local_function()"))).await.is_ok());
        assert_invalid(explicit.validate(&app_input).await);
    })
    .await;
    Ok(())
}

#[tokio::test]
async fn rule_falls_back_to_built_ins_inside_an_app_without_the_provider() {
    let app = Application::configure().replace_env(Env::default()).create();
    app.scope(async || {
        let rules = rules(ExpressionRule::new());
        assert!(rules.validate(&input(json!("min(1, 2)"))).await.is_ok());
        assert_invalid(rules.validate(&input(json!("app_function()"))).await);
    })
    .await;
}

#[tokio::test]
async fn rule_rejects_an_expression_when_the_registered_factory_fails() -> laravel::Result<()> {
    let app = Application::configure()
        .replace_env(Env::default())
        .with_services(|services| {
            services.singleton(|_| async {
                Err::<ExpressionLanguage, _>(laravel::abort_with(500, "broken factory"))
            });
        })
        .create();
    app.boot().await?;
    app.scope(async || {
        assert_invalid(
            rules(ExpressionRule::new())
                .validate(&input(json!("1 + 1")))
                .await,
        );
    })
    .await;
    Ok(())
}

#[tokio::test]
async fn rule_falls_back_when_provider_is_absent_inside_another_service_factory() -> laravel::Result<()> {
    struct CheckedAtStartup;

    let app = Application::configure()
        .replace_env(Env::default())
        .with_services(|services| {
            services.singleton(|_| async {
                rules(ExpressionRule::new())
                    .validate(&input(json!("1 + 1")))
                    .await
                    .map_err(|error| laravel::abort_with(500, format!("{error:?}")))?;
                Ok(CheckedAtStartup)
            });
        })
        .create();
    app.boot().await?;
    let _service = app.resolve::<CheckedAtStartup>().await;
    Ok(())
}
