//! Evaluate a pricing condition with a custom function and a bounded range.

use laravel::Application;
use laravel_rust_expression_language::{
    Error, ExpressionFunction, ExpressionLanguage, ExpressionLanguageServiceProvider, LimitKind, Limits,
    Value, Variables,
};

#[tokio::main(flavor = "current_thread")]
async fn main() -> laravel::Result<()> {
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
    app.boot().await?;
    let language = app.resolve::<ExpressionLanguage>().await;

    let variables = Variables::from([("total".into(), Value::Int(55))]);
    let eligible = language.evaluate("discounted(total) < 50", &variables)?;
    assert!(eligible.strict_eq(&Value::Bool(true)));
    println!("Eligible for the offer");

    assert!(matches!(
        language.evaluate("1..100", &variables),
        Err(Error::LimitExceeded {
            limit: LimitKind::RangeLength,
            ..
        })
    ));
    println!("Range exceeded the configured limit");
    Ok(())
}
