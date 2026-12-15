# Cookbook

Complete recipes for feature flags, Laravel form validation, constant and enum allowlists, and concurrent pre-parsed evaluation.

## Recipe 1: Evaluate a feature-flag rule with an exposed object

**Goal:** Decide whether an account qualifies for a rollout rule without exposing arbitrary Rust struct fields.

**Setup:** Depends only on `laravel-rust-expression-language` (or `laravel-rust-expression-language-core`).

```rust
use laravel_rust_expression_language::{Error, ExpressionLanguage, SimpleObject, Value, Variables};

pub fn rollout_enabled(plan: &str, seats: i64, beta_opt_in: bool) -> Result<bool, Error> {
    let account = SimpleObject::new("Account")
        .property("plan", plan)
        .property("seats", seats)
        .property("beta_opt_in", beta_opt_in)
        .method("is_paid", {
            let paid = plan != "free";
            move |_args| Ok(Value::Bool(paid))
        })
        .build();

    let language = ExpressionLanguage::new();
    let variables = Variables::from([("account".into(), account)]);
    let result = language.evaluate(
        "account.is_paid() and (account.seats >= 10 or account.beta_opt_in)",
        &variables,
    )?;

    Ok(result.is_truthy())
}
```

**How it works and pitfalls:** `SimpleObject` only exposes the properties and closures you attach. If an expression tries to access an unlisted field such as `account.api_token`, `evaluate()` returns `Error::Runtime`. Always check `result.is_truthy()` or match `Value::Bool` explicitly so non-boolean results do not silently pass unintended checks.

## Recipe 2: Validate user-authored expressions in a Laravel form

**Goal:** Reject malformed expressions and unknown variables or functions when saving a rule in a Laravel for Rust application.

**Setup:** Register `ExpressionLanguageServiceProvider` on your `Application` with any custom functions your rules allow, then attach `ExpressionRule` to your `Rules` definition.

```rust
use laravel::{
    Application,
    validation::{Rule, Rules},
};
use laravel_rust_expression_language::{
    Error, ExpressionFunction, ExpressionLanguageServiceProvider, ExpressionRule, Value,
};
use serde_json::{Map, json};

pub async fn validate_rule_submission(expression: &str) -> laravel::Result<bool> {
    let pct = ExpressionFunction::new("pct", |_, args| match args {
        [Value::Int(amount), Value::Int(rate)] => amount
            .checked_mul(*rate)
            .map(|product| Value::Int(product / 100))
            .ok_or_else(|| Error::Runtime {
                message: "pct() multiplication overflow".into(),
            }),
        _ => Err(Error::Type {
            message: "pct() expects two integers".into(),
        }),
    });

    let app = Application::configure()
        .with_providers(|providers| {
            providers.add(ExpressionLanguageServiceProvider::new().function(pct));
        })
        .create();
    app.boot().await?;

    let passes = app
        .scope(async || {
            let rules = Rules::new().field(
                "condition",
                [
                    Rule::required(),
                    ExpressionRule::new().names(["subtotal", "country"]).into(),
                ],
            );
            let input = Map::from_iter([("condition".into(), json!(expression))]);
            rules.validate(&input).await.is_ok()
        })
        .await;
    Ok(passes)
}
```

**How it works and pitfalls:** Inside an active application scope, `ExpressionRule` resolves the container's `ExpressionLanguage` singleton so custom functions registered on the service provider are recognized during linting. On failure, `ExpressionRule` returns `"The :attribute must be a valid expression."` without exposing internal parser details to end users.

## Recipe 3: Allowlist application constants and backed enums

**Goal:** Let expressions compare against explicit application roles and status enums while blocking everything else.

**Setup:** Build a `ConstantFunctionProvider` with both the value registry and the allowed patterns, then register it on the builder or service provider.

```rust
use std::collections::BTreeMap;

use laravel_rust_expression_language::{
    ConstantFunctionProvider, EnumValue, Error, ExpressionLanguage, MapKey, Value, Variables,
};

pub fn check_role_and_status(role: &str, status: &str) -> Result<bool, Error> {
    let active = EnumValue::backed(
        "App\\OrderStatus",
        "Active",
        MapKey::String("active".into()),
    );
    let mut entries = BTreeMap::new();
    entries.insert("App\\Roles::ROLE_ADMIN".into(), Value::String("admin".into()));
    entries.insert(
        ConstantFunctionProvider::enum_name(&active),
        Value::Enum(active),
    );

    let constants = ConstantFunctionProvider::new(
        ["App\\Roles::ROLE_*", "App\\OrderStatus::*"],
        entries,
    )?;
    let language = ExpressionLanguage::builder()
        .provider(&constants)
        .build()?;

    let variables = Variables::from([
        ("role".into(), Value::String(role.into())),
        ("status".into(), Value::String(status.into())),
    ]);
    let allowed = language.evaluate(
        "role === constant('App\\\\Roles::ROLE_ADMIN') and status === enum('App\\\\OrderStatus::Active').value",
        &variables,
    )?;

    Ok(allowed.strict_eq(&Value::Bool(true)))
}
```

**How it works and pitfalls:** Remember to escape backslashes inside quoted expression strings (`'App\\\\Roles::ROLE_ADMIN'`). Any name not matching the allowlist—including `self::`, `static::`, and `parent::`—returns `Error::Runtime`.

## Recipe 4: Pre-parse once and evaluate across threads

**Goal:** Parse a rule once at startup or cache load and evaluate it concurrently across requests with zero reparsing.

**Setup:** Call `parse()` to obtain a `ParsedExpression`, wrap it in `Arc` (or `.clone()`), and share both `ExpressionLanguage` and `ParsedExpression` across threads.

```rust
use std::sync::Arc;
use std::thread;

use laravel_rust_expression_language::{
    Error, ExpressionLanguage, Names, ParseFlags, Value, Variables,
};

pub fn evaluate_batch(scores: Vec<i64>) -> Result<Vec<bool>, Error> {
    let language = Arc::new(ExpressionLanguage::new());
    let names = Names::from_iter(["score"]);
    let parsed = Arc::new(language.parse("score >= 80 and score <= 100", &names, ParseFlags::NONE)?);

    let mut handles = Vec::new();
    for score in scores {
        let language = Arc::clone(&language);
        let parsed = Arc::clone(&parsed);
        handles.push(thread::spawn(move || {
            let vars = Variables::from([("score".into(), Value::Int(score))]);
            let out = language.evaluate(&*parsed, &vars)?;
            Ok::<bool, Error>(out.strict_eq(&Value::Bool(true)))
        }));
    }

    let mut results = Vec::new();
    for handle in handles {
        let value = handle.join().map_err(|_| Error::Runtime {
            message: "worker thread panicked".into(),
        })??;
        results.push(value);
    }
    Ok(results)
}
```

**How it works and pitfalls:** `ParsedExpression` is immutable and carries no evaluation-time mutable flags (including for `?.` null-safe chains), so sharing one `Arc<ParsedExpression>` across threads is race-free and never leaks short-circuit state between evaluations.
