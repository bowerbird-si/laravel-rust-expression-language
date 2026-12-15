//! Compiles and runs the code examples shown across `docs/*.md` and `docs/home.toml`.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::thread;

use laravel::{
    Application,
    validation::{Rule, Rules},
};
use laravel_rust_expression_language::{
    ConstantFunctionProvider, EnumValue, Error, ExpressionFunction, ExpressionLanguage,
    ExpressionLanguageServiceProvider, ExpressionRule, Limits, MapKey, Names, ParseFlags, SimpleObject,
    Value, Variables,
};
use serde_json::{Map, json};

#[test]
fn docs_getting_started_minimal_evaluation() {
    let language = ExpressionLanguage::new();
    let variables = Variables::from([
        ("total".into(), Value::Int(120)),
        ("tier".into(), Value::String("vip".into())),
    ]);

    let out = language
        .evaluate("total >= 100 and tier in ['vip', 'staff']", &variables)
        .unwrap();
    assert!(out.strict_eq(&Value::Bool(true)));
}

#[tokio::test]
async fn docs_getting_started_laravel_setup() {
    let discounted = ExpressionFunction::new("discounted", |_, args| match args {
        [Value::Int(total)] => Ok(Value::Int(total.saturating_sub(10))),
        _ => Err(Error::Type {
            message: "discounted() expects one integer".into(),
        }),
    });

    let app = Application::configure()
        .with_providers(|providers| {
            providers.add(
                ExpressionLanguageServiceProvider::new()
                    .function(discounted)
                    .limits(Limits::default().with_max_range_len(10)),
            );
        })
        .create();
    app.boot().await.unwrap();

    let language = app.resolve::<ExpressionLanguage>().await;
    let variables = Variables::from([("total".into(), Value::Int(55))]);
    let out = language.evaluate("discounted(total) < 50", &variables).unwrap();
    assert!(out.strict_eq(&Value::Bool(true)));
}

#[test]
fn docs_extending_custom_function_and_simple_object() {
    let mut language = ExpressionLanguage::new();
    language
        .add_function(ExpressionFunction::new("slug", |_vars, args| match args {
            [Value::String(text)] => Ok(Value::String(text.trim().to_ascii_lowercase().replace(' ', "-"))),
            _ => Err(Error::Type {
                message: "slug() expects one string".into(),
            }),
        }))
        .unwrap();
    let slug = language
        .evaluate("slug('Hello World')", &Variables::new())
        .unwrap();
    assert!(slug.strict_eq(&Value::String("hello-world".into())));

    let user = SimpleObject::new("User")
        .property("role", "editor")
        .property("active", true)
        .method("has_scope", |args| match args {
            [Value::String(scope)] => Ok(Value::Bool(scope == "posts:write")),
            _ => Err(Error::Type {
                message: "has_scope() expects one string".into(),
            }),
        })
        .build();

    let language = ExpressionLanguage::new();
    let variables = Variables::from([("user".into(), user)]);
    let allowed = language
        .evaluate("user.active and user.has_scope('posts:write')", &variables)
        .unwrap();
    assert!(allowed.strict_eq(&Value::Bool(true)));
}

#[test]
fn docs_cookbook_rollout_enabled() {
    let rollout_enabled = |plan: &str, seats: i64, beta_opt_in: bool| -> Result<bool, Error> {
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
    };

    assert!(rollout_enabled("pro", 12, false).unwrap());
    assert!(!rollout_enabled("free", 50, true).unwrap());
    assert!(rollout_enabled("starter", 2, true).unwrap());
}

#[tokio::test]
async fn docs_cookbook_validate_rule_submission() {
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
    app.boot().await.unwrap();

    let language = app.resolve::<ExpressionLanguage>().await;
    let variables = Variables::from([("amount".into(), Value::Int(i64::MAX))]);
    assert_eq!(
        language.evaluate("pct(200, 10)", &variables).unwrap(),
        Value::Int(20)
    );
    assert!(matches!(
        language.evaluate("pct(amount, 10)", &variables),
        Err(Error::Runtime { message }) if message == "pct() multiplication overflow"
    ));

    let passes = app
        .scope(async || {
            let rules = Rules::new().field(
                "condition",
                [
                    Rule::required(),
                    ExpressionRule::new().names(["subtotal", "country"]).into(),
                ],
            );
            let input = Map::from_iter([(
                "condition".into(),
                json!("pct(subtotal, 10) > 5 and country == 'BE'"),
            )]);
            rules.validate(&input).await.is_ok()
        })
        .await;
    assert!(passes);
}

#[test]
fn docs_cookbook_constant_and_enum_allowlist() {
    let active = EnumValue::backed("App\\OrderStatus", "Active", MapKey::String("active".into()));
    let mut entries = BTreeMap::new();
    entries.insert("App\\Roles::ROLE_ADMIN".into(), Value::String("admin".into()));
    entries.insert(ConstantFunctionProvider::enum_name(&active), Value::Enum(active));

    let constants =
        ConstantFunctionProvider::new(["App\\Roles::ROLE_*", "App\\OrderStatus::*"], entries).unwrap();
    let language = ExpressionLanguage::builder()
        .provider(&constants)
        .build()
        .unwrap();

    let variables = Variables::from([
        ("role".into(), Value::String("admin".into())),
        ("status".into(), Value::String("active".into())),
    ]);
    let allowed = language
        .evaluate(
            "role === constant('App\\\\Roles::ROLE_ADMIN') and status === enum('App\\\\OrderStatus::Active').value",
            &variables,
        )
        .unwrap();
    assert!(allowed.strict_eq(&Value::Bool(true)));
}

#[test]
fn docs_cookbook_concurrent_preparsed_batch() {
    let language = Arc::new(ExpressionLanguage::new());
    let names = Names::from_iter(["score"]);
    let parsed = Arc::new(
        language
            .parse("score >= 80 and score <= 100", &names, ParseFlags::NONE)
            .unwrap(),
    );

    let mut handles = Vec::new();
    for score in [75_i64, 80, 95, 101] {
        let language = Arc::clone(&language);
        let parsed = Arc::clone(&parsed);
        handles.push(thread::spawn(move || {
            let vars = Variables::from([("score".into(), Value::Int(score))]);
            let out = language.evaluate(&*parsed, &vars)?;
            Ok::<bool, Error>(out.strict_eq(&Value::Bool(true)))
        }));
    }

    let results: Vec<bool> = handles.into_iter().map(|h| h.join().unwrap().unwrap()).collect();
    assert_eq!(results, vec![false, true, true, false]);
}

#[test]
fn docs_migrating_from_php_side_by_side() {
    let mut language = ExpressionLanguage::new();
    language
        .add_function(ExpressionFunction::new("lower", |_vars, args| match args {
            [Value::String(s)] => Ok(Value::String(s.to_ascii_lowercase())),
            _ => Err(Error::Type {
                message: "lower() expects one string".into(),
            }),
        }))
        .unwrap();

    let variables = Variables::from([("role".into(), Value::String("ADMIN".into()))]);
    let out = language
        .evaluate("lower(role) in ['admin', 'editor']", &variables)
        .unwrap();
    assert!(out.strict_eq(&Value::Bool(true)));
}
