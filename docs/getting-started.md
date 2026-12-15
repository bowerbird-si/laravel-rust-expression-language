# Getting started

Install `laravel-rust-expression-language`, evaluate an expression with variables, and bind the service provider in a Laravel for Rust app.

## Prerequisites

- Rust 1.99 or newer (edition 2024).
- `laravel-rust` 0.3 when using the Laravel adapter (`laravel-rust-expression-language`).
- If you do not use Laravel, depend directly on the framework-free `laravel-rust-expression-language-core` crate.

## Installation

Add the Laravel adapter to `Cargo.toml`:

```toml
[dependencies]
laravel-rust = { version = "0.3", default-features = false }
laravel-rust-expression-language = { git = "https://github.com/bowerbird-si/laravel-rust-expression-language" }
```

For a framework-free Rust binary or library, depend on the core crate instead:

```toml
[dependencies]
laravel-rust-expression-language-core = { git = "https://github.com/bowerbird-si/laravel-rust-expression-language" }
```

## Minimal evaluation

Create an `ExpressionLanguage`, pass a `Variables` map, and call `evaluate()`:

```rust
use laravel_rust_expression_language::{Error, ExpressionLanguage, Value, Variables};

fn check_order_discount() -> Result<Value, Error> {
    let language = ExpressionLanguage::new();
    let variables = Variables::from([
        ("total".into(), Value::Int(120)),
        ("tier".into(), Value::String("vip".into())),
    ]);

    language.evaluate("total >= 100 and tier in ['vip', 'staff']", &variables)
}
```

`evaluate()` returns `Ok(Value::Bool(true))`. Every error path returns a typed `Error` (`Error::Syntax`, `Error::Runtime`, `Error::DivisionByZero`, `Error::LimitExceeded`, and others).

## Laravel setup

Register `ExpressionLanguageServiceProvider` on your `Application`. It discovers `ExpressionLanguageConfig` from `EXPRESSION_LANGUAGE_*` environment variables, validates the limits during `boot()`, and binds a shared `ExpressionLanguage` singleton into the container:

```rust
use laravel::Application;
use laravel_rust_expression_language::{
    Error, ExpressionFunction, ExpressionLanguage, ExpressionLanguageServiceProvider, Limits, Value,
    Variables,
};

async fn evaluate_in_laravel() -> laravel::Result<Value> {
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
    Ok(language.evaluate("discounted(total) < 50", &variables)?)
}
```

## Next

- Read [Syntax and operators](syntax-and-operators.md) for the full operator precedence table and value rules.
- Read [Extending the language](extending.md) to expose objects, constants, custom functions, and external caches.
- Read [Security and limits](security.md) before evaluating user-supplied expressions.
