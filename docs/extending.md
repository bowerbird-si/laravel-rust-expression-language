# Extending the language

Add custom functions, function providers, allowlisted constants and enums, caller-exposed objects, and external AST caches.

## Custom functions

Register custom evaluators before the first `parse()`, `lint()`, or `evaluate()` call. Calling `register()`, `add_function()`, or `register_provider()` afterwards returns `Error::Logic`.

```rust
use laravel_rust_expression_language::{Error, ExpressionFunction, ExpressionLanguage, Value, Variables};

fn register_slug_function() -> Result<Value, Error> {
    let mut language = ExpressionLanguage::new();
    language.add_function(ExpressionFunction::new("slug", |_vars, args| match args {
        [Value::String(text)] => Ok(Value::String(text.trim().to_ascii_lowercase().replace(' ', "-"))),
        _ => Err(Error::Type {
            message: "slug() expects one string".into(),
        }),
    }))?;

    language.evaluate("slug('Hello World')", &Variables::new())
}
```

Built-in functions are limited to `min()`, `max()`, and `count()`.

## Function providers

Implement `ExpressionFunctionProvider` to group related functions and register them on `ExpressionLanguage::builder().provider(&provider)` or `ExpressionLanguageServiceProvider::new().provider(provider)`.

## Allowlisted constants and enums

Unrestricted `constant()` and `enum()` are not registered by default. Opt in with `ConstantFunctionProvider`, supplying both the allowlist patterns and an explicit registry map:

- `*` matches any sequence of characters except `::`.
- `App\Roles::ROLE_*` matches `App\Roles::ROLE_` and `App\Roles::ROLE_ADMIN`.
- `self::`, `static::`, and `parent::` are always rejected regardless of wildcard patterns.
- Passing a bare registered class name without `::*` returns `Error::InvalidArgument`.

`EnumValue::unit(class, name)` creates a unit enum case (exposing `.name`), and `EnumValue::backed(class, name, MapKey::String(...))` creates a backed enum case (exposing `.name` and `.value`).

## Exposing objects

Expressions cannot reflect over arbitrary Rust structs. Expose properties and methods explicitly with `SimpleObject` or by implementing `ObjectAccessor`:

```rust
use laravel_rust_expression_language::{Error, ExpressionLanguage, SimpleObject, Value, Variables};

fn evaluate_on_simple_object() -> Result<Value, Error> {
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
    language.evaluate("user.active and user.has_scope('posts:write')", &variables)
}
```

Reading an unregistered `SimpleObject` property or a missing key on a `List` or `Map` yields `Value::Null`. Calling an unregistered method returns `Error::Runtime`. If an accessor stores properties, implement `ObjectAccessor::get_property_ref()` so the evaluator can check each borrowed value before cloning it.

## Parsed-expression caching

`ExpressionLanguage` keeps an in-memory LRU cache (`LruExpressionCache`, 1,024 entries by default) keyed by expression text, sorted variable names/aliases, and `ParseFlags`. Implement `ExpressionCache` and pass `Arc<dyn ExpressionCache>` to `ExpressionLanguage::builder().cache(...)` or `ExpressionLanguageServiceProvider::new().cache(...)` to plug in a shared or custom cache store.
